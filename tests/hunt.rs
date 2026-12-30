//! The search on made-up clusters, against "The sweep", "Shrinking", "Limits and cleanup" and "Commands" of
//! `docs/HANDOFF.md`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use drill::cluster::{Cluster, Look, Source, Trouble, Witness};
use drill::hunt::{About, Ended, Limits, Mode, Report, hunt};
use drill::judge::Kind;
use drill::ops::Op;
use serde_json::Value;

use made_up::{MadeUp, Step, block_on};

#[allow(dead_code)]
mod made_up;

/// How many trials a made-up cluster ran, so `save` can be checked after every trial.
trait Counted {
    fn cleans(&self) -> usize;
}

impl Counted for MadeUp {
    fn cleans(&self) -> usize {
        MadeUp::cleans(self)
    }
}

impl Counted for Planted {
    fn cleans(&self) -> usize {
        self.state.borrow().cleans
    }
}

fn about(mode: Mode) -> About {
    About {
        mode,
        virtax: "0.1.20".into(),
        run: "1/10".into(),
        planned: 4,
    }
}

fn limits() -> Limits {
    Limits {
        search: Duration::from_secs(60),
        shrink: Duration::from_secs(60),
    }
}

/// Runs `hunt`, checks that `save` was called after every trial, and returns the report with its last saved JSON.
fn save_every_trial(
    cluster: &(impl Cluster + Counted),
    mode: Mode,
    sequences: Vec<Vec<Op>>,
    limits: Limits,
) -> (Report, Value) {
    let saves = std::cell::Cell::new(0);
    let mut saved: Option<Value> = None;
    let report = block_on(hunt(
        cluster,
        about(mode),
        sequences.into_iter(),
        limits,
        |report| {
            saves.set(saves.get() + 1);
            saved = Some(serde_json::to_value(report)?);
            Ok(())
        },
    ))
    .expect("hunt succeeded");
    assert!(
        saves.get() >= cluster.cleans(),
        "save after every trial: {} saves for {} trials",
        saves.get(),
        cluster.cleans()
    );
    let last = saved.expect("at least one save");
    assert_eq!(
        last,
        serde_json::to_value(&report).expect("serializes"),
        "last save is the report"
    );
    (report, last)
}

fn op(name: &str) -> Op {
    name.parse().expect("known operation")
}

fn ops(names: &[&str]) -> Vec<Op> {
    names.iter().map(|name| op(name)).collect()
}

fn sequence(report: &Report, names: &[&str]) -> bool {
    report
        .results
        .iter()
        .any(|result| result.sequence == ops(names))
}

#[test]
fn every_value_of_ended() {
    let (done, _) = save_every_trial(
        &MadeUp::new(),
        Mode::Sweep,
        vec![ops(&["capture"])],
        limits(),
    );
    assert_eq!(done.ended, Ended::Done);
    assert_eq!(done.results.len(), 1);

    let (time, _) = save_every_trial(
        &MadeUp::new(),
        Mode::Sweep,
        vec![ops(&["capture"])],
        Limits {
            search: Duration::ZERO,
            shrink: Duration::ZERO,
        },
    );
    assert_eq!(time.ended, Ended::Time);
    assert!(time.results.is_empty());

    // A seed ends in `done` when its time is over, not in `time`.
    let (seed, _) = save_every_trial(
        &MadeUp::new(),
        Mode::Seed,
        vec![ops(&["capture"])],
        Limits {
            search: Duration::ZERO,
            shrink: Duration::ZERO,
        },
    );
    assert_eq!(seed.ended, Ended::Done);
    assert!(seed.results.is_empty());

    let (errors, _) = save_every_trial(
        &MadeUp::new().start(Step::Unclear("no room".into())),
        Mode::Sweep,
        vec![ops(&["capture"])],
        limits(),
    );
    assert_eq!(errors.ended, Ended::Errors);

    let (leftovers, _) = save_every_trial(
        &MadeUp::new().leftover(3),
        Mode::Sweep,
        vec![ops(&["capture"])],
        limits(),
    );
    assert_eq!(leftovers.ended, Ended::Leftovers);

    // The first trial loses the source; then `write capture` is tried and fails too.
    let sick_cluster = MadeUp::new()
        .step(1, Step::Lost("gone".into()))
        .step(3, Step::Stuck("api down".into()));
    let (sick, _) = save_every_trial(
        &sick_cluster,
        Mode::Sweep,
        vec![ops(&["write", "capture"])],
        limits(),
    );
    assert_eq!(sick.ended, Ended::Sick);
    assert_eq!(sick_cluster.step_calls(), 4);
}

#[test]
fn refused_and_unclear_are_tried_twice_more_and_only_the_last_counts() {
    let cluster = MadeUp::new()
        .step(1, Step::Refused("busy".into()))
        .step(3, Step::Unclear("no capacity".into()));
    let (report, _) = save_every_trial(
        &cluster,
        Mode::Sweep,
        vec![ops(&["write", "capture"])],
        limits(),
    );
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(cluster.step_calls(), 6, "three tries of two operations");
    assert_eq!(cluster.cleans(), 3);
    assert_eq!(report.results.len(), 1);
    assert_eq!(
        report.results[0].outcome,
        drill::trial::Outcome::Passed,
        "only the last result counts"
    );
}

#[test]
fn a_failure_without_plug_shares_its_reason_and_is_still_repeated_by_itself() {
    // The first two trials fail with the same reason; the health check and the repeats are healthy.
    let cluster = Planted::new(|trial, step, _| {
        if (trial == 0 || trial == 2) && step == 0 {
            Step::Lost("machine gone".into())
        } else {
            Step::Done
        }
    });
    let (report, json) = save_every_trial(
        &cluster,
        Mode::Sweep,
        vec![ops(&["write", "capture"]), ops(&["capture", "write"])],
        limits(),
    );
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(report.results.len(), 2);
    assert_eq!(report.groups.len(), 1, "same kind and reason");
    assert_eq!(
        report.groups[0].sequences,
        vec![ops(&["write", "capture"]), ops(&["capture", "write"])]
    );
    assert!(
        !report.groups[0].needs_capture,
        "source-lost needs no capture"
    );
    assert_eq!(
        report.repeats.len(),
        2,
        "each failing sequence is repeated by itself"
    );
    for repeat in &report.repeats {
        assert_eq!(repeat.kind, Kind::SourceLost);
        assert_eq!(repeat.reason, "machine gone");
        assert_eq!(repeat.count.of, 5);
        assert_eq!(repeat.count.failed, 0);
    }
    assert_ne!(
        report.repeats[0].count.sequence,
        report.repeats[1].count.sequence
    );
    assert_eq!(json["repeats"].as_array().map(Vec::len), Some(2));
    assert_eq!(json["groups"][0]["kind"], "source-lost");
    assert_eq!(
        json["groups"][0]["sequences"][0],
        serde_json::json!(["write", "capture"])
    );
    assert_eq!(json["groups"][0]["needs_capture"], false);
    assert_eq!(json["ended"], "done");
}

#[test]
fn a_sequence_that_failed_once_and_did_not_repeat_stays_in_the_report() {
    let cluster = Planted::new(|trial, step, _| {
        if trial == 0 && step == 0 {
            Step::Lost("once".into())
        } else {
            Step::Done
        }
    });
    let (report, _) = save_every_trial(
        &cluster,
        Mode::Sweep,
        vec![ops(&["capture", "capture"])],
        limits(),
    );
    assert_eq!(report.ended, Ended::Done);
    assert!(sequence(&report, &["capture", "capture"]));
    assert_eq!(report.results[0].findings.len(), 1);
    assert_eq!(report.results[0].findings[0].kind, Kind::SourceLost);
    assert_eq!(report.repeats.len(), 1);
    assert_eq!(
        (report.repeats[0].count.failed, report.repeats[0].count.of),
        (0, 5)
    );
    let confirmed = report.groups[0].confirmed.as_ref().expect("confirmed");
    assert_eq!(confirmed.main.failed, 0);
}

#[test]
fn the_search_finds_and_shrinks_the_planted_bug() {
    // A capture immediately followed by `plug` leaves a dead point.
    let cluster = Planted::new(|_, _, _| Step::Done).dead_after_capture_plug();
    let candidates = vec![
        ops(&["capture", "capture", "plug"]),
        ops(&["capture", "capture", "pause"]),
        ops(&["write", "capture", "capture", "plug"]),
    ];
    let (report, json) = save_every_trial(&cluster, Mode::Sweep, candidates, limits());
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(report.results.len(), 3);
    assert_eq!(report.groups.len(), 1);
    let group = &report.groups[0];
    assert_eq!(group.kind, Kind::DeadPoint);
    assert!(group.needs_capture);
    assert!(
        group
            .sequences
            .contains(&ops(&["capture", "capture", "plug"]))
    );
    let confirmed = group.confirmed.as_ref().expect("shrunk and confirmed");
    assert_eq!(confirmed.main.sequence, ops(&["capture", "plug"]));
    assert!(confirmed.main.failed >= 3, "fails at least 3 of 5");
    assert_eq!(confirmed.main.of, 5);
    assert_eq!(
        confirmed.shorter,
        [drill::shrink::Count {
            sequence: ops(&["capture"]),
            failed: 0,
            of: 5,
        }]
    );
    assert_eq!(confirmed.minimal, drill::shrink::Minimal::Yes);
    assert_eq!(
        json["groups"][0]["confirmed"]["main"]["sequence"],
        serde_json::json!(["capture", "plug"])
    );
    assert_eq!(json["groups"][0]["confirmed"]["minimal"], "yes");
}

#[test]
fn a_group_without_enough_time_is_reported_without_shrinking() {
    // Each trial takes 5 ms; the sweep ends before the second sequence and leaves no shrink time.
    let cluster = Planted::new(|_, _, _| Step::Done)
        .dead_after_capture_plug()
        .delay(Duration::from_millis(5));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let sequences = vec![
        ops(&["capture", "capture", "plug"]),
        ops(&["capture", "plug"]),
    ];
    let mut saved = None;
    let report = runtime
        .block_on(hunt(
            &cluster,
            about(Mode::Sweep),
            sequences.into_iter(),
            Limits {
                search: Duration::from_millis(1),
                shrink: Duration::ZERO,
            },
            |report| {
                saved = Some(serde_json::to_value(report)?);
                Ok(())
            },
        ))
        .expect("hunt succeeded");
    assert_eq!(report.ended, Ended::Time);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.groups.len(), 1);
    assert!(report.groups[0].confirmed.is_none());
    assert_eq!(
        saved.expect("save"),
        serde_json::to_value(&report).expect("serializes")
    );
}

#[test]
fn a_health_check_is_not_repeated_for_a_machine_already_counted() {
    // One machine stays behind across three trials: only the first leftover starts a health check.
    let cluster = Planted::new(|_, _, _| Step::Done).leftover(1);
    let (report, _) = save_every_trial(
        &cluster,
        Mode::Sweep,
        vec![ops(&["capture"]), ops(&["write", "capture"])],
        limits(),
    );
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(cluster.cleans(), 3);
    assert_eq!(cluster.starts(), 3, "one extra source for the health check");
}

#[test]
fn a_repeat_counts_only_the_same_signature() {
    // The main trial loses the source; all five repeat runs fail with a different signature.
    let cluster = Planted::new(|trial, step, _| match (trial, step) {
        (0, 0) => Step::Lost("gone".into()),
        (2..=10, 0) if trial % 2 == 0 => Step::Stuck("no answer".into()),
        _ => Step::Done,
    });
    let (report, _) = save_every_trial(&cluster, Mode::Sweep, vec![ops(&["capture"])], limits());
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.repeats.len(), 1);
    assert_eq!(report.repeats[0].kind, Kind::SourceLost);
    assert_eq!(
        (report.repeats[0].count.failed, report.repeats[0].count.of),
        (0, 0)
    );
}

#[test]
fn a_health_check_runs_again_after_a_leftover_is_cleaned_and_returns() {
    // One machine is left behind on trial 0, cleaned during the health check, then another on trial 2.
    let left = Planted::new(|_, _, _| Step::Done).leftovers();
    left.replace(1);
    let set_left = Rc::clone(&left);
    let cluster = Planted::new(move |trial, _, _| {
        set_left.replace(if trial % 2 == 0 { 0 } else { 1 });
        Step::Done
    })
    .leftover_cell(left);
    let (report, _) = save_every_trial(
        &cluster,
        Mode::Sweep,
        vec![ops(&["capture"]), ops(&["write", "capture"])],
        limits(),
    );
    assert_eq!(report.ended, Ended::Done);
    assert_eq!(cluster.cleans(), 4, "two main trials and two health checks");
    assert_eq!(cluster.starts(), 4);
}

type Rule = Box<dyn Fn(usize, usize, &[Op]) -> Step>;

/// A `Cluster` whose operations follow a script and whose points can be made dead by the planted bug.
#[derive(Clone)]
struct Planted {
    state: Rc<RefCell<State>>,
}

struct State {
    trial: usize,
    step: usize,
    called: Vec<Op>,
    cleans: usize,
    memory: Vec<u64>,
    disk: Vec<u64>,
    points: BTreeMap<String, Look>,
    last_point: Option<String>,
    next_point: usize,
    leftover: Rc<Cell<usize>>,
    delay: Duration,
    dead_after_capture_plug: bool,
    rule: Rule,
}

impl Planted {
    fn new(rule: impl Fn(usize, usize, &[Op]) -> Step + 'static) -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                trial: 0,
                step: 0,
                called: Vec::new(),
                cleans: 0,
                memory: vec![0],
                disk: vec![0],
                points: BTreeMap::new(),
                last_point: None,
                next_point: 0,
                leftover: Rc::new(Cell::new(0)),
                delay: Duration::ZERO,
                dead_after_capture_plug: false,
                rule: Box::new(rule),
            })),
        }
    }

    fn dead_after_capture_plug(self) -> Self {
        self.state.borrow_mut().dead_after_capture_plug = true;
        self
    }

    fn leftover_cell(self, leftover: Rc<Cell<usize>>) -> Self {
        self.state.borrow_mut().leftover = leftover;
        self
    }

    fn delay(self, delay: Duration) -> Self {
        self.state.borrow_mut().delay = delay;
        self
    }

    fn leftover(self, count: usize) -> Self {
        self.leftovers().replace(count);
        self
    }

    fn leftovers(&self) -> Rc<Cell<usize>> {
        Rc::clone(&self.state.borrow().leftover)
    }

    fn starts(&self) -> usize {
        self.state.borrow().trial
    }

    async fn step(&self) -> Result<(), Trouble> {
        let (behavior, delay) = {
            let mut state = self.state.borrow_mut();
            let step = state.step;
            state.step += 1;
            let behavior = (state.rule)(state.trial - 1, step, &state.called);
            (behavior, state.delay)
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        match behavior {
            Step::Done | Step::Slow => Ok(()),
            Step::Refused(reason) => Err(Trouble::Refused(reason)),
            Step::Stuck(reason) => Err(Trouble::Stuck(reason)),
            Step::Lost(reason) => Err(Trouble::Lost(reason)),
            Step::Unclear(reason) => Err(Trouble::Unclear(reason)),
            Step::Broken(reason) => Err(Trouble::Broken(anyhow::anyhow!(reason))),
        }
    }
}

impl Cluster for Planted {
    type Source = Self;

    async fn clean(&self) -> anyhow::Result<usize> {
        let mut state = self.state.borrow_mut();
        state.cleans += 1;
        Ok(state.leftover.get())
    }

    async fn start(&self) -> Result<Self::Source, Trouble> {
        let mut state = self.state.borrow_mut();
        state.trial += 1;
        state.step = 0;
        state.called.clear();
        state.memory = vec![0];
        state.disk = vec![0];
        Ok(self.clone())
    }

    async fn look(&self, point: &str) -> anyhow::Result<Look> {
        Ok(self
            .state
            .borrow()
            .points
            .get(point)
            .cloned()
            .unwrap_or_else(|| {
                Look::Runs(Witness {
                    memory: vec![0],
                    disk: vec![0],
                    blocks: Vec::new(),
                })
            }))
    }

    async fn close(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

impl Source for Planted {
    async fn write(&mut self, value: u64) -> Result<(), Trouble> {
        self.state.borrow_mut().called.push(Op::Write);
        self.step().await?;
        let mut state = self.state.borrow_mut();
        state.disk.push(value);
        state.memory.push(value);
        Ok(())
    }

    async fn capture(&mut self) -> Result<String, Trouble> {
        self.state.borrow_mut().called.push(Op::Capture);
        self.step().await?;
        let mut state = self.state.borrow_mut();
        let id = format!("pt_{}", state.next_point);
        state.next_point += 1;
        let look = Look::Runs(Witness {
            memory: state.memory.clone(),
            disk: state.disk.clone(),
            blocks: Vec::new(),
        });
        state.points.insert(id.clone(), look);
        state.last_point = Some(id.clone());
        Ok(id)
    }

    async fn plug(&mut self) -> Result<(), Trouble> {
        self.state.borrow_mut().called.push(Op::Plug);
        self.step().await?;
        let mut state = self.state.borrow_mut();
        if state.dead_after_capture_plug
            && state.called.len() >= 2
            && state.called[state.called.len() - 2] == Op::Capture
            && let Some(id) = state.last_point.clone()
        {
            state.points.insert(
                id,
                Look::Dead("devices where the machine has a pending capture".into()),
            );
        }
        Ok(())
    }

    async fn unplug(&mut self) -> Result<(), Trouble> {
        self.state.borrow_mut().called.push(Op::Unplug);
        self.step().await
    }

    async fn hibernate(&mut self) -> Result<bool, Trouble> {
        self.state.borrow_mut().called.push(Op::Hibernate);
        self.step().await.map(|()| false)
    }

    async fn pause(&mut self) -> Result<(), Trouble> {
        self.state.borrow_mut().called.push(Op::Pause);
        self.step().await
    }

    async fn crash(&mut self) -> Result<(), Trouble> {
        self.step().await
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        self.step().await?;
        let state = self.state.borrow();
        Ok(Witness {
            memory: state.memory.clone(),
            disk: state.disk.clone(),
            blocks: Vec::new(),
        })
    }
}
