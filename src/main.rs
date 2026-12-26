//! The command line of the drill: `docs/HANDOFF.md`, "Commands".

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, Parser, Subcommand};

use drill::cluster::{Cluster, Look, Source, Trouble, Witness};
use drill::ops::Op;
use drill::summary::summarize;
use drill::trial::{Outcome, Trial, trial};
use drill::virtax::{Virtax, connect};

/// Of a tool that is broken. Never 1: that is a finding.
const BROKEN: u8 = 70;
/// The same as clap's own.
const USAGE: u8 = 2;
/// A finding in at least one try.
const FINDING: u8 = 1;
/// K1 or K2 was not met, or a shard is missing.
const NOT_MET: u8 = 1;
/// No finding, but at least one try was refused or unclear.
const UNJUDGED: u8 = 3;

/// Finds the operations after which a ready virtax point does not restore.
#[derive(Parser)]
#[command(name = "drill", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Search for sequences that break a restore (not built yet)
    Hunt,
    /// Run one sequence of operations
    Replay(Replay),
    /// Add up the ten reports of a sweep and judge K1 and the sweep half of K2
    Summary(Summary),
    /// Check one point of your own (not built yet)
    Check,
}

/// `drill summary DIRECTORY`
#[derive(Args)]
struct Summary {
    /// The directory that holds sweep-1.json to sweep-10.json
    directory: PathBuf,
}

/// `drill replay --disposable [--times 1] [--faults] OPERATION...`
#[derive(Args)]
struct Replay {
    /// The cluster may be thrown away: replay makes and deletes machines
    #[arg(long)]
    disposable: bool,
    /// How many times to run the sequence
    #[arg(long, default_value_t = 1)]
    times: u32,
    /// Replay with a storage crash (not built yet)
    #[arg(long)]
    faults: bool,
    /// The operations of the sequence, in order
    #[arg(value_name = "OPERATION", required = true)]
    operations: Vec<String>,
}

fn run(cli: Cli) -> anyhow::Result<u8> {
    match cli.command {
        Command::Hunt => {
            eprintln!("drill: hunt is not built yet");
            Ok(USAGE)
        }
        Command::Replay(args) => replay(args),
        Command::Summary(args) => summary(&args.directory),
        Command::Check => {
            eprintln!("drill: check is not built yet");
            Ok(USAGE)
        }
    }
}

/// Prints the summary and answers 0 only when no shard is missing and K1 and K2 are met.
fn summary(directory: &Path) -> anyhow::Result<u8> {
    let summary = summarize(directory)?;
    print!("{summary}");
    Ok(if summary.met() { 0 } else { NOT_MET })
}

/// Checks the command line, then runs the sequence `times` times and answers the exit code.
fn replay(args: Replay) -> anyhow::Result<u8> {
    if !args.disposable {
        eprintln!("drill: replay needs --disposable");
        return Ok(USAGE);
    }
    if args.faults {
        eprintln!("drill: replay --faults is not built yet");
        return Ok(USAGE);
    }
    if args.times == 0 {
        eprintln!("drill: --times must be at least 1");
        return Ok(USAGE);
    }
    let mut sequence = Vec::with_capacity(args.operations.len());
    for name in &args.operations {
        match name.parse::<Op>() {
            Ok(op) => sequence.push(op),
            Err(error) => {
                eprintln!("drill: {error}");
                return Ok(USAGE);
            }
        }
    }
    if !drill::ops::valid(&sequence) {
        let names: Vec<&str> = sequence.iter().map(|op| op.as_str()).collect();
        eprintln!("drill: invalid sequence: {}", names.join(" "));
        return Ok(USAGE);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_replay(&sequence, args.times))
}

/// Connects, runs the tries, writes `results/replay.json` after every try, and always closes the cluster.
async fn run_replay(sequence: &[Op], times: u32) -> anyhow::Result<u8> {
    let began = Instant::now();
    // A report of an earlier run must not look like the report of this one when it stops before the first try.
    let _ = fs::remove_file(Path::new("results").join("replay.json"));
    let inner = connect().await?;
    let cluster = Logged { inner, began };
    cluster.note("connect: done");
    let mut trials: Vec<Trial> = Vec::new();
    let mut found = false;
    let mut unjudged = false;
    let outcome = run_tries(
        &cluster,
        sequence,
        times,
        &mut trials,
        &mut found,
        &mut unjudged,
    )
    .await;
    let closed = cluster.close().await;
    outcome?;
    closed?;
    if found {
        Ok(FINDING)
    } else if unjudged {
        Ok(UNJUDGED)
    } else {
        Ok(0)
    }
}

async fn run_tries(
    cluster: &Logged,
    sequence: &[Op],
    times: u32,
    trials: &mut Vec<Trial>,
    found: &mut bool,
    unjudged: &mut bool,
) -> anyhow::Result<()> {
    let names: Vec<&str> = sequence.iter().map(|op| op.as_str()).collect();
    for attempt in 1..=times {
        cluster.note(&format!("try {attempt}/{times}: {}", names.join(" ")));
        let done = trial(cluster, sequence).await?;
        cluster.note(&format!(
            "try {attempt}/{times}: {} in {:.3} s, findings {}, refused {}, unclear {}, leftover {}",
            outcome_name(done.outcome),
            done.seconds,
            done.findings.len(),
            done.refused.len(),
            done.unclear.len(),
            done.leftover
        ));
        if !done.findings.is_empty() || done.outcome == Outcome::Failed {
            *found = true;
        } else if matches!(done.outcome, Outcome::Refused | Outcome::Unclear) {
            *unjudged = true;
        }
        trials.push(done);
        write_trials(trials)?;
    }
    Ok(())
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Failed => "failed",
        Outcome::Passed => "passed",
        Outcome::Refused => "refused",
        Outcome::Unclear => "unclear",
    }
}

/// Writes the list of trials to `results/replay.json`, again after every try.
fn write_trials(trials: &[Trial]) -> anyhow::Result<()> {
    let dir = Path::new("results");
    fs::create_dir_all(dir)?;
    let text = format!("{}\n", serde_json::to_string_pretty(trials)?);
    fs::write(dir.join("replay.json"), text)?;
    Ok(())
}

/// Prints one line with the time since the run began, in seconds.
fn note(began: Instant, line: &str) {
    eprintln!("{:8.3}s {line}", began.elapsed().as_secs_f64());
}

/// What a call answered, for the log line.
fn said<T>(result: &Result<T, Trouble>, when_ok: impl FnOnce(&T) -> String) -> String {
    match result {
        Ok(value) => when_ok(value),
        Err(trouble) => trouble.to_string(),
    }
}

/// Logs every call of the cluster, so a run can be compared with the spike.
struct Logged {
    inner: Virtax,
    began: Instant,
}

impl Logged {
    fn note(&self, line: &str) {
        note(self.began, line);
    }
}

impl Cluster for Logged {
    type Source = LoggedSource;

    async fn clean(&self) -> anyhow::Result<usize> {
        let result = self.inner.clean().await;
        match &result {
            Ok(left) => self.note(&format!("clean: {left} machines could not be removed")),
            Err(error) => self.note(&format!("clean: broken: {error:#}")),
        }
        result
    }

    async fn start(&self) -> Result<Self::Source, Trouble> {
        let result = self.inner.start().await;
        self.note(&format!("start: {}", said(&result, |_| "done".to_owned())));
        result.map(|inner| LoggedSource {
            inner,
            began: self.began,
        })
    }

    async fn look(&self, point: &str) -> anyhow::Result<Look> {
        let result = self.inner.look(point).await;
        match &result {
            Ok(look) => self.note(&format!("look {point}: {look:?}")),
            Err(error) => self.note(&format!("look {point}: broken: {error:#}")),
        }
        result
    }

    async fn close(&self) -> anyhow::Result<()> {
        let result = self.inner.close().await;
        match &result {
            Ok(()) => self.note("close: done"),
            Err(error) => self.note(&format!("close: broken: {error:#}")),
        }
        result
    }
}

/// Logs every call of one source machine.
struct LoggedSource {
    inner: <Virtax as Cluster>::Source,
    began: Instant,
}

impl LoggedSource {
    fn note(&self, line: &str) {
        note(self.began, line);
    }

    fn note_result<T>(
        &self,
        label: &str,
        result: &Result<T, Trouble>,
        ok: impl FnOnce(&T) -> String,
    ) {
        self.note(&format!("{label}: {}", said(result, ok)));
    }
}

impl Source for LoggedSource {
    async fn write(&mut self, value: u64) -> Result<(), Trouble> {
        let result = self.inner.write(value).await;
        self.note_result(&format!("write {value}"), &result, |_| "done".to_owned());
        result
    }

    async fn capture(&mut self) -> Result<String, Trouble> {
        let result = self.inner.capture().await;
        self.note_result("capture", &result, |id| id.clone());
        result
    }

    async fn plug(&mut self) -> Result<(), Trouble> {
        let result = self.inner.plug().await;
        self.note_result("plug", &result, |_| "done".to_owned());
        result
    }

    async fn unplug(&mut self) -> Result<(), Trouble> {
        let result = self.inner.unplug().await;
        self.note_result("unplug", &result, |_| "done".to_owned());
        result
    }

    async fn hibernate(&mut self) -> Result<bool, Trouble> {
        let result = self.inner.hibernate().await;
        self.note_result("hibernate", &result, |slow| {
            if *slow {
                "done (slow)".to_owned()
            } else {
                "done".to_owned()
            }
        });
        result
    }

    async fn pause(&mut self) -> Result<(), Trouble> {
        let result = self.inner.pause().await;
        self.note_result("pause", &result, |_| "done".to_owned());
        result
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        let result = self.inner.read().await;
        self.note_result("read", &result, |witness| {
            format!("memory {:?}, disk {:?}", witness.memory, witness.disk)
        });
        result
    }
}

fn main() -> ExitCode {
    // A panic would exit with 101, which no caller knows.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::exit(i32::from(BROKEN));
    }));
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("drill: {error:#}");
            ExitCode::from(BROKEN)
        }
    }
}
