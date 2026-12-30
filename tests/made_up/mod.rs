//! A made-up `Cluster` for testing the search without virtax.
//! Every operation and every point can be told what to do: succeed, fail with one of the four errors, or give a
//! certain `Look`. A fault can also come only sometimes.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use drill::cluster::{Cluster, Look, Source, Trouble, Witness};
use drill::ops::Rng;

/// Runs an async test to completion. Nothing in the made-up cluster suspends, so one poll is enough.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(future).poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("made-up cluster suspended"),
    }
}

/// What one step of a sequence does.
#[derive(Debug, Clone)]
pub enum Step {
    Done,
    /// A wake that took more than 60 seconds.
    Slow,
    Refused(String),
    Stuck(String),
    Lost(String),
    Unclear(String),
    /// The drill itself is broken; `trial` passes this on as an error.
    Broken(String),
}

impl Step {
    fn into_trouble(self) -> Result<bool, Trouble> {
        match self {
            Self::Done => Ok(false),
            Self::Slow => Ok(true),
            Self::Refused(said) => Err(Trouble::Refused(said)),
            Self::Stuck(reason) => Err(Trouble::Stuck(reason)),
            Self::Lost(reason) => Err(Trouble::Lost(reason)),
            Self::Unclear(reason) => Err(Trouble::Unclear(reason)),
            Self::Broken(reason) => Err(Trouble::Broken(anyhow::anyhow!(reason))),
        }
    }
}

/// A fault that comes only on some calls, so a bug that appears only sometimes can be tested.
#[derive(Debug, Clone)]
pub struct Sometimes {
    pub behavior: Step,
    pub chance: f64,
}

#[derive(Debug)]
struct State {
    leftover: usize,
    start: Step,
    steps: Vec<Step>,
    read: Step,
    points: Vec<Option<Look>>,
    source_witness: Option<Witness>,
    sometimes: Option<Sometimes>,
    rng: Rng,
    memory: Vec<u64>,
    disk: Vec<u64>,
    looks: BTreeMap<String, Look>,
    next_point: usize,
    step_calls: usize,
    cleans: usize,
}

/// A `Cluster` whose answers are set by the test. By default every operation succeeds, every point starts with the
/// writes made before its capture, and the source machine keeps those writes.
#[derive(Clone)]
pub struct MadeUp(Rc<RefCell<State>>);

/// The source machine of [`MadeUp`].
pub struct Machine(Rc<RefCell<State>>);

fn healthy() -> Witness {
    Witness {
        memory: vec![0],
        disk: vec![0],
        blocks: Vec::new(),
    }
}

fn step_from(state: &Rc<RefCell<State>>, configured: Step) -> Result<bool, Trouble> {
    let mut s = state.borrow_mut();
    let fault = s
        .sometimes
        .as_ref()
        .map(|fault| (fault.chance, fault.behavior.clone()));
    let behavior = match fault {
        Some((chance, behavior)) if s.rng.next_f64() < chance => behavior,
        _ => configured,
    };
    behavior.into_trouble()
}

fn next_step(state: &Rc<RefCell<State>>) -> Result<bool, Trouble> {
    let mut s = state.borrow_mut();
    let at = s.step_calls;
    s.step_calls += 1;
    let configured = s.steps.get(at).cloned().unwrap_or(Step::Done);
    drop(s);
    step_from(state, configured)
}

impl MadeUp {
    /// A cluster with seed 1 for its sometimes-faults.
    pub fn new() -> Self {
        Self::with_seed(1)
    }

    /// A cluster whose sometimes-faults follow the given seed.
    pub fn with_seed(seed: u32) -> Self {
        Self(Rc::new(RefCell::new(State {
            leftover: 0,
            start: Step::Done,
            steps: Vec::new(),
            read: Step::Done,
            points: Vec::new(),
            source_witness: None,
            sometimes: None,
            rng: Rng::new(seed),
            memory: vec![0],
            disk: vec![0],
            looks: BTreeMap::new(),
            next_point: 0,
            step_calls: 0,
            cleans: 0,
        })))
    }

    /// How many machines `clean()` says it could not remove.
    pub fn leftover(self, count: usize) -> Self {
        self.0.borrow_mut().leftover = count;
        self
    }

    /// What making the source machine does.
    pub fn start(self, step: Step) -> Self {
        self.0.borrow_mut().start = step;
        self
    }

    /// What the step at `at` of the sequence does.
    pub fn step(self, at: usize, step: Step) -> Self {
        {
            let mut s = self.0.borrow_mut();
            if s.steps.len() <= at {
                s.steps.resize_with(at + 1, || Step::Done);
            }
            s.steps[at] = step;
        }
        self
    }

    /// What reading the last witness of the source machine does.
    pub fn read_step(self, step: Step) -> Self {
        self.0.borrow_mut().read = step;
        self
    }

    /// The look of the point taken at `at`, instead of the honest one.
    pub fn point(self, at: usize, look: Look) -> Self {
        {
            let mut s = self.0.borrow_mut();
            if s.points.len() <= at {
                s.points.resize_with(at + 1, || None);
            }
            s.points[at] = Some(look);
        }
        self
    }

    /// The witness read from the source machine at the end, instead of the honest one.
    pub fn source_witness(self, witness: Witness) -> Self {
        self.0.borrow_mut().source_witness = Some(witness);
        self
    }

    /// Injects a fault with probability `chance` on each operation.
    pub fn sometimes(self, behavior: Step, chance: f64) -> Self {
        self.0.borrow_mut().sometimes = Some(Sometimes { behavior, chance });
        self
    }

    /// How many times `clean()` ran.
    pub fn cleans(&self) -> usize {
        self.0.borrow().cleans
    }

    /// How many operations were called.
    pub fn step_calls(&self) -> usize {
        self.0.borrow().step_calls
    }
}

impl Default for MadeUp {
    fn default() -> Self {
        Self::new()
    }
}

impl Cluster for MadeUp {
    type Source = Machine;

    async fn clean(&self) -> anyhow::Result<usize> {
        let mut s = self.0.borrow_mut();
        s.cleans += 1;
        Ok(s.leftover)
    }

    async fn start(&self) -> Result<Self::Source, Trouble> {
        let start = self.0.borrow().start.clone();
        start.into_trouble().map(|_| Machine(Rc::clone(&self.0)))
    }

    async fn look(&self, point: &str) -> anyhow::Result<Look> {
        Ok(self
            .0
            .borrow()
            .looks
            .get(point)
            .cloned()
            .unwrap_or_else(|| Look::Runs(healthy())))
    }

    async fn close(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

impl Source for Machine {
    async fn write(&mut self, value: u64) -> Result<(), Trouble> {
        next_step(&self.0)?;
        let mut s = self.0.borrow_mut();
        s.memory.push(value);
        s.disk.push(value);
        Ok(())
    }

    async fn capture(&mut self) -> Result<String, Trouble> {
        next_step(&self.0)?;
        let mut s = self.0.borrow_mut();
        let id = format!("pt_{}", s.next_point);
        let look = s
            .points
            .get(s.next_point)
            .and_then(|look| look.clone())
            .unwrap_or_else(|| {
                Look::Runs(Witness {
                    memory: s.memory.clone(),
                    disk: s.disk.clone(),
                    blocks: Vec::new(),
                })
            });
        s.next_point += 1;
        s.looks.insert(id.clone(), look);
        Ok(id)
    }

    async fn plug(&mut self) -> Result<(), Trouble> {
        next_step(&self.0).map(|_| ())
    }

    async fn unplug(&mut self) -> Result<(), Trouble> {
        next_step(&self.0).map(|_| ())
    }

    async fn hibernate(&mut self) -> Result<bool, Trouble> {
        next_step(&self.0)
    }

    async fn pause(&mut self) -> Result<(), Trouble> {
        next_step(&self.0).map(|_| ())
    }

    async fn crash(&mut self) -> Result<(), Trouble> {
        next_step(&self.0).map(|_| ())
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        let configured = self.0.borrow().read.clone();
        step_from(&self.0, configured)?;
        let s = self.0.borrow();
        Ok(s.source_witness.clone().unwrap_or_else(|| Witness {
            memory: s.memory.clone(),
            disk: s.disk.clone(),
            blocks: Vec::new(),
        }))
    }
}
