//! The shared contract between the search and virtax. Only `virtax.rs` and `vx.rs` know virtax; everything else sees a
//! [`Cluster`], so it can be tested against a made-up one. Changing this file is a contract change: see
//! `docs/CONTRIBUTING.md`.

// The search runs on one thread, so the futures need no `Send` bound.
#![allow(async_fn_in_trait)]

/// Why an operation did not get done.
#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    /// Virtax said no, with a reason. Never a finding.
    #[error("refused: {0}")]
    Refused(String),
    /// No answer in time, while the API still answers. A finding.
    #[error("stuck: {0}")]
    Stuck(String),
    /// The source machine does not come back. A finding.
    #[error("lost: {0}")]
    Lost(String),
    /// No room, or the API does not answer. Says nothing about virtax, so the trial does not count.
    #[error("unclear: {0}")]
    Unclear(String),
    /// The drill itself is broken. Never becomes the result of a trial: pass it on, up to exit 70.
    #[error(transparent)]
    Broken(#[from] anyhow::Error),
}

/// The numbers found in a machine. A file that is known not to exist is an empty list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Witness {
    pub memory: Vec<u64>,
    pub disk: Vec<u64>,
    /// The numbers read from `/blocks` in fault mode. Empty in normal trials.
    pub blocks: Vec<u64>,
}

/// What a fork of one point showed. The text is the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Runs(Witness),
    /// Virtax gave a reason why the fork does not start.
    Dead(String),
    /// A time limit, without a reason from virtax.
    Stuck(String),
    /// The point itself says that it failed.
    Failed(String),
    Unclear(String),
}

/// The machine that is captured.
pub trait Source {
    async fn write(&mut self, value: u64) -> Result<(), Trouble>;
    /// Answers the ID of the point.
    async fn capture(&mut self) -> Result<String, Trouble>;
    async fn plug(&mut self) -> Result<(), Trouble>;
    async fn unplug(&mut self) -> Result<(), Trouble>;
    /// Hibernates and wakes. Answers true when the wake was slow.
    async fn hibernate(&mut self) -> Result<bool, Trouble>;
    /// Waits 5 seconds. This is not `vx machine pause`.
    async fn pause(&mut self) -> Result<(), Trouble>;
    /// Kills `virtax-storage` during a fault-mode trial.
    async fn crash(&mut self) -> Result<(), Trouble>;
    async fn read(&mut self) -> Result<Witness, Trouble>;
}

/// An error of the methods that answer [`anyhow::Result`] means that the drill itself is broken.
pub trait Cluster {
    type Source: Source;

    /// Removes what trials left behind. Answers how many machines could not be removed.
    async fn clean(&self) -> anyhow::Result<usize>;
    /// Makes a source machine that has written 0 and has been up for 5 seconds.
    async fn start(&self) -> Result<Self::Source, Trouble>;
    async fn look(&self, point: &str) -> anyhow::Result<Look>;
    async fn close(&self) -> anyhow::Result<()>;
}
