//! The command line of the drill: `docs/HANDOFF.md`, "Commands".

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};

use drill::check::LockHeld;
use drill::cluster::{Cluster, Look, Source, Trouble, Witness};
use drill::dm_fault::{DmFault, run_dm_or_gc_trial, validate_gc_sequence};
use drill::hunt::{About, Limits, Mode, Report, hunt as search};
use drill::ops::{Op, Rng, all, generate, shard};
use drill::report;
use drill::summary::{compare, summarize};
use drill::trial::{Outcome, Trial, fault_trial, trial};
use drill::virtax::{Virtax, api_is_this_server, connect, connect_with};
use drill::workload::{Workload, run_sqlite_trial};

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
    /// Search for sequences that break a restore
    Hunt(Hunt),
    /// Run one sequence of operations
    Replay(Replay),
    /// Add up the ten reports of a sweep and judge K1 and the sweep half of K2
    Summary(Summary),
    /// Check one point of your own
    Check(Check),
}

/// `drill check POINT [--check "COMMAND"]` or `drill check --sweep-orphans`
#[derive(Args)]
struct Check {
    /// The point to check
    point: Option<String>,
    /// The command to run in a fork of the point
    #[arg(long = "check")]
    command: Option<String>,
    /// Remove orphaned `drill-check-*` resources left by crashed runs and exit
    #[arg(long)]
    sweep_orphans: bool,
}

/// `drill hunt --disposable [--up-to 4] [--shard K/N] [--seconds 3600] [--shrink-seconds 2400]`
/// `drill hunt --disposable --seed N [--length 8] [--seconds 1680] [--shrink-seconds 2400]`
#[derive(Args)]
struct Hunt {
    /// The cluster may be thrown away: hunt makes and deletes machines
    #[arg(long)]
    disposable: bool,
    /// The longest sequence of a sweep, in operations
    #[arg(long)]
    up_to: Option<usize>,
    /// The part of the sweep that this run does, as K/N
    #[arg(long)]
    shard: Option<String>,
    /// Run random sequences of this seed instead of the sweep
    #[arg(long)]
    seed: Option<u32>,
    /// Operations in a random sequence of a seed
    #[arg(long)]
    length: Option<usize>,
    /// Seconds to search before shrinking starts
    #[arg(long)]
    seconds: Option<u64>,
    /// Seconds allowed for shrinking after the search
    #[arg(long)]
    shrink_seconds: Option<u64>,
}

/// `drill summary DIRECTORY [--vs BASELINE_DIR]`
#[derive(Args)]
struct Summary {
    /// The directory that holds sweep-1.json to sweep-10.json (or candidate reports when `--vs` is given)
    directory: PathBuf,
    /// Baseline report directory to compare against; outputs a Markdown regression diff table
    #[arg(long)]
    vs: Option<PathBuf>,
}

/// `drill replay --disposable [--times 1] [--faults | --dm-fault MODE] [--workload proof|sqlite] [--check-gc] [--check-cow] OPERATION...`
#[derive(Args)]
struct Replay {
    /// The cluster may be thrown away: replay makes and deletes machines
    #[arg(long)]
    disposable: bool,
    /// How many times to run the sequence
    #[arg(long, default_value_t = 1)]
    times: u32,
    /// Replay with a storage crash: the source runs a writer, and only `crash` and the other operations can be used
    #[arg(long)]
    faults: bool,
    /// Replay with a kernel dm-flakey block fault or offline pool bit-flip
    #[arg(long, value_enum, conflicts_with = "faults")]
    dm_fault: Option<DmFault>,
    /// Guest workload to verify (default: proof)
    #[arg(long, value_enum, default_value_t = Workload::Proof)]
    workload: Workload,
    /// Remove the first captured point and verify the later point still restores intact (requires >= 2 captures)
    #[arg(long)]
    check_gc: bool,
    /// Fork two sibling clones and a fresh third clone to verify zero copy-on-write cross-fork bleeding
    #[arg(long)]
    check_cow: bool,
    /// The operations of the sequence, in order
    #[arg(value_name = "OPERATION", required = true)]
    operations: Vec<String>,
}

fn run(cli: Cli) -> anyhow::Result<u8> {
    match cli.command {
        Command::Hunt(args) => hunt(args),
        Command::Replay(args) => replay(args),
        Command::Summary(args) => summary(&args),
        Command::Check(args) => check(args),
    }
}

/// Checks one point (or sweeps orphaned `drill-check-*` resources) and answers the exit code.
fn check(args: Check) -> anyhow::Result<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if args.sweep_orphans {
        if args.point.is_some() || args.command.is_some() {
            eprintln!("drill: --sweep-orphans cannot be combined with a point or --check");
            return Ok(USAGE);
        }
        return match runtime.block_on(drill::check::sweep_orphans()) {
            Ok(leftovers) => {
                for leftover in &leftovers {
                    eprintln!(
                        "left behind {} {}: remove it with `{}`",
                        leftover.kind, leftover.id, leftover.command
                    );
                }
                println!("swept orphans: {} left behind", leftovers.len());
                Ok(0)
            }
            Err(error) if error.downcast_ref::<LockHeld>().is_some() => {
                eprintln!("drill: {error}");
                Ok(USAGE)
            }
            Err(error) => Err(error),
        };
    }
    let Some(point) = args.point else {
        eprintln!("drill: check needs POINT or --sweep-orphans");
        return Ok(USAGE);
    };
    match runtime.block_on(drill::check::check(&point, args.command.as_deref())) {
        Ok(verdict) => {
            println!("{}", verdict.as_str());
            Ok(verdict.exit_code())
        }
        Err(error) if error.downcast_ref::<LockHeld>().is_some() => {
            eprintln!("drill: {error}");
            Ok(USAGE)
        }
        Err(error) => Err(error),
    }
}

/// Prints the summary (or `--vs` Markdown regression diff) and answers its exit code.
fn summary(args: &Summary) -> anyhow::Result<u8> {
    if let Some(baseline) = &args.vs {
        let diff = compare(&args.directory, baseline)?;
        print!("{diff}");
        return Ok(if diff.has_regression() { NOT_MET } else { 0 });
    }
    let summary = summarize(&args.directory)?;
    print!("{summary}");
    Ok(if summary.met() { 0 } else { NOT_MET })
}

/// Checks the command line, then runs the hunt and answers its exit code.
fn hunt(args: Hunt) -> anyhow::Result<u8> {
    if !args.disposable {
        eprintln!("drill: hunt needs --disposable");
        return Ok(USAGE);
    }
    if args.shard.is_some() && args.seed.is_some() {
        eprintln!("drill: --shard cannot be used with --seed");
        return Ok(USAGE);
    }
    let shard_range = match &args.shard {
        Some(text) => match parse_shard(text) {
            Ok(shard) => Some(shard),
            Err(message) => {
                eprintln!("drill: {message}");
                return Ok(USAGE);
            }
        },
        None => None,
    };
    let seed = match args.seed {
        Some(0) => {
            eprintln!("drill: --seed must be at least 1");
            return Ok(USAGE);
        }
        other => other,
    };
    let length = args.length.unwrap_or(8);
    if seed.is_some() && length == 0 {
        eprintln!("drill: --length must be at least 1");
        return Ok(USAGE);
    }
    let up_to = args.up_to.unwrap_or(4);
    if seed.is_none() && up_to == 0 {
        eprintln!("drill: --up-to must be at least 1");
        return Ok(USAGE);
    }
    let seconds = args
        .seconds
        .unwrap_or(if seed.is_some() { 1680 } else { 3600 });
    let shrink_seconds = args.shrink_seconds.unwrap_or(2400);
    let virtax = env::var("VIRTAX_VERSION").unwrap_or_else(|_| "unknown".to_owned());
    let (about, sequences): (About, Box<dyn Iterator<Item = Vec<Op>>>) = match seed {
        Some(seed) => {
            let mut random = Rng::new(seed);
            let sequences = std::iter::from_fn(move || Some(generate(&mut random, length)));
            (
                About {
                    mode: Mode::Seed,
                    virtax,
                    run: seed.to_string(),
                    planned: 0,
                },
                Box::new(sequences),
            )
        }
        None => {
            let (k, n) = shard_range.unwrap_or((1, 1));
            let sequences = shard(all(up_to), k, n);
            let planned = sequences.len();
            (
                About {
                    mode: Mode::Sweep,
                    virtax,
                    run: format!("{k}/{n}"),
                    planned,
                },
                Box::new(sequences.into_iter()),
            )
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_hunt(
        about,
        sequences,
        Limits {
            search: Duration::from_secs(seconds),
            shrink: Duration::from_secs(shrink_seconds),
        },
    ))
}

/// Parses `K/N` of the sweep: both positive and `K <= N`.
fn parse_shard(text: &str) -> Result<(usize, usize), String> {
    let Some((k, n)) = text.split_once('/') else {
        return Err(format!("--shard must be K/N with 1 <= K <= N: {text}"));
    };
    let (Ok(k), Ok(n)) = (k.parse::<usize>(), n.parse::<usize>()) else {
        return Err(format!("--shard must be K/N with 1 <= K <= N: {text}"));
    };
    if n == 0 || k == 0 || k > n {
        return Err(format!("--shard must be K/N with 1 <= K <= N: {text}"));
    }
    Ok((k, n))
}

/// Connects, runs the hunt, writes the report after every trial, prints a summary and closes the cluster.
async fn run_hunt(
    about: About,
    sequences: impl Iterator<Item = Vec<Op>>,
    limits: Limits,
) -> anyhow::Result<u8> {
    let began = Instant::now();
    let inner = connect().await?;
    let cluster = Logged { inner, began };
    cluster.note("connect: done");
    // A report of an earlier run must not look like the report of this one when it stops before the first trial.
    // It is removed only after the connection works, so a failed connection does not lose the earlier report.
    report::remove(&about);
    let save = |report: &Report| -> anyhow::Result<()> {
        let path = report::write(report)?;
        note(
            began,
            &format!(
                "report: {} trials, ended {:?}, saved {}",
                report.results.len(),
                report.ended,
                path.display()
            ),
        );
        Ok(())
    };
    let outcome = search(&cluster, about, sequences, limits, save).await;
    let closed = cluster.close().await;
    let report = outcome?;
    closed?;
    report::print_summary(&report);
    Ok(report::exit_code(report.ended))
}

/// Checks the command line, then runs the sequence `times` times and answers the exit code.
fn replay(args: Replay) -> anyhow::Result<u8> {
    if !args.disposable {
        eprintln!("drill: replay needs --disposable");
        return Ok(USAGE);
    }
    if args.times == 0 {
        eprintln!("drill: --times must be at least 1");
        return Ok(USAGE);
    }
    if (args.faults || args.dm_fault.is_some()) && !api_is_this_server() {
        let api = env::var("VIRTAX_API").unwrap_or_default();
        let flag = if args.faults {
            "--faults"
        } else {
            "--dm-fault"
        };
        eprintln!("drill: VIRTAX_API must be an address of this server for {flag}, not '{api}'");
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
    if !args.faults && sequence.contains(&Op::Crash) {
        eprintln!("drill: crash is only an operation of replay --faults");
        return Ok(USAGE);
    }
    if args.check_gc
        && let Err(message) = validate_gc_sequence(&sequence)
    {
        eprintln!("drill: {message}");
        return Ok(USAGE);
    }
    if args.check_cow && !sequence.contains(&Op::Capture) {
        eprintln!("drill: --check-cow requires at least 1 capture operation");
        return Ok(USAGE);
    }
    if args.check_cow && args.workload != Workload::Sqlite {
        eprintln!("drill: --check-cow requires --workload sqlite");
        return Ok(USAGE);
    }
    if args.faults && args.workload == Workload::Sqlite {
        eprintln!("drill: --workload sqlite cannot be combined with --faults (use --dm-fault)");
        return Ok(USAGE);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if args.workload == Workload::Sqlite {
        runtime.block_on(run_sqlite_replay(
            &sequence,
            args.times,
            args.dm_fault,
            args.check_gc,
            args.check_cow,
        ))
    } else if args.dm_fault.is_some() || args.check_gc {
        runtime.block_on(run_dm_or_gc_replay(
            &sequence,
            args.times,
            args.dm_fault,
            args.check_gc,
        ))
    } else {
        runtime.block_on(run_replay(&sequence, args.times, args.faults))
    }
}

/// Runs `replay` when `--workload sqlite` is requested.
async fn run_sqlite_replay(
    sequence: &[Op],
    times: u32,
    dm_fault: Option<DmFault>,
    check_gc: bool,
    check_cow: bool,
) -> anyhow::Result<u8> {
    let began = Instant::now();
    let _ = fs::remove_file(Path::new("results").join("replay.json"));
    let names: Vec<&str> = sequence.iter().map(|op| op.as_str()).collect();
    let mut trials: Vec<Trial> = Vec::new();
    let mut found = false;
    let mut unjudged = false;
    for attempt in 1..=times {
        note(
            began,
            &format!(
                "try {attempt}/{times}: {} (workload=sqlite{}{}{})",
                names.join(" "),
                dm_fault
                    .map(|mode| format!(", dm-fault={mode}"))
                    .unwrap_or_default(),
                if check_gc { ", check-gc" } else { "" },
                if check_cow { ", check-cow" } else { "" },
            ),
        );
        let done = run_sqlite_trial(sequence, dm_fault, check_gc, check_cow).await?;
        note(
            began,
            &format!(
                "try {attempt}/{times}: {} in {:.3} s, findings {}, refused {}, unclear {}, leftover {}",
                outcome_name(done.outcome),
                done.seconds,
                done.findings.len(),
                done.refused.len(),
                done.unclear.len(),
                done.leftover
            ),
        );
        if !done.findings.is_empty() || done.outcome == Outcome::Failed {
            found = true;
        } else if matches!(done.outcome, Outcome::Refused | Outcome::Unclear) {
            unjudged = true;
        }
        trials.push(done);
        write_trials(&trials)?;
    }
    if found {
        Ok(FINDING)
    } else if unjudged {
        Ok(UNJUDGED)
    } else {
        Ok(0)
    }
}

/// Runs `replay` when `--dm-fault` and/or `--check-gc` are requested.
async fn run_dm_or_gc_replay(
    sequence: &[Op],
    times: u32,
    dm_fault: Option<DmFault>,
    check_gc: bool,
) -> anyhow::Result<u8> {
    let began = Instant::now();
    let _ = fs::remove_file(Path::new("results").join("replay.json"));
    let names: Vec<&str> = sequence.iter().map(|op| op.as_str()).collect();
    let mut trials: Vec<Trial> = Vec::new();
    let mut found = false;
    let mut unjudged = false;
    for attempt in 1..=times {
        note(
            began,
            &format!(
                "try {attempt}/{times}: {}{}{}",
                names.join(" "),
                dm_fault
                    .map(|mode| format!(" (dm-fault={mode})"))
                    .unwrap_or_default(),
                if check_gc { " (check-gc)" } else { "" }
            ),
        );
        let done = run_dm_or_gc_trial(sequence, dm_fault, check_gc).await?;
        note(
            began,
            &format!(
                "try {attempt}/{times}: {} in {:.3} s, findings {}, refused {}, unclear {}, leftover {}",
                outcome_name(done.outcome),
                done.seconds,
                done.findings.len(),
                done.refused.len(),
                done.unclear.len(),
                done.leftover
            ),
        );
        if !done.findings.is_empty() || done.outcome == Outcome::Failed {
            found = true;
        } else if matches!(done.outcome, Outcome::Refused | Outcome::Unclear) {
            unjudged = true;
        }
        trials.push(done);
        write_trials(&trials)?;
    }
    if found {
        Ok(FINDING)
    } else if unjudged {
        Ok(UNJUDGED)
    } else {
        Ok(0)
    }
}

/// Connects, runs the tries, writes `results/replay.json` after every try, and always closes the cluster.
async fn run_replay(sequence: &[Op], times: u32, faults: bool) -> anyhow::Result<u8> {
    let began = Instant::now();
    // A report of an earlier run must not look like the report of this one when it stops before the first try.
    let _ = fs::remove_file(Path::new("results").join("replay.json"));
    let inner = connect_with(faults).await?;
    let cluster = Logged { inner, began };
    cluster.note("connect: done");
    let mut trials: Vec<Trial> = Vec::new();
    let mut found = false;
    let mut unjudged = false;
    let outcome = run_tries(
        &cluster,
        sequence,
        times,
        faults,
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
    faults: bool,
    trials: &mut Vec<Trial>,
    found: &mut bool,
    unjudged: &mut bool,
) -> anyhow::Result<()> {
    let names: Vec<&str> = sequence.iter().map(|op| op.as_str()).collect();
    for attempt in 1..=times {
        cluster.note(&format!(
            "try {attempt}/{times}: {}{}",
            names.join(" "),
            if faults { " (faults)" } else { "" }
        ));
        let done = if faults {
            fault_trial(cluster, sequence).await?
        } else {
            trial(cluster, sequence).await?
        };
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

/// Logs every call of the cluster.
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

    async fn crash(&mut self) -> Result<(), Trouble> {
        let result = self.inner.crash().await;
        self.note_result("crash", &result, |_| "done".to_owned());
        result
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        let result = self.inner.read().await;
        self.note_result("read", &result, |witness| {
            if witness.blocks.is_empty() {
                format!("memory {:?}, disk {:?}", witness.memory, witness.disk)
            } else {
                format!(
                    "memory {:?}, disk {:?}, blocks {:?}",
                    witness.memory, witness.disk, witness.blocks
                )
            }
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
