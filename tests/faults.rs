//! Fault mode: R5 (`lost-write`), the writer and the safety checks of `docs/HANDOFF.md`, and gates G4 and G5.
//! The made-up cluster covers the rules; `examples/fake-vx` covers the real commands and the CLI.

#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use drill::cluster::{Look, Witness};
use drill::judge::{Kind, lost_write};
use drill::ops::{Op, Rng, all, generate};
use drill::trial::{Outcome, Trial, fault_trial};
use made_up::{MadeUp, block_on};
use serde_json::Value;

// The made-up cluster is shared with `tests/trial.rs`; this test uses only a part of it.
#[allow(dead_code)]
mod made_up;

/// A witness in fault mode: memory from `/witness/value`, blocks read back from `/blocks`.
fn blocks_witness(memory: &[u64], blocks: &[u64]) -> Witness {
    Witness {
        memory: memory.to_vec(),
        disk: Vec::new(),
        blocks: blocks.to_vec(),
    }
}

fn run(cluster: &MadeUp, sequence: &[Op]) -> anyhow::Result<Trial> {
    block_on(fault_trial(cluster, sequence))
}

// --- R5: a gap in the memory of the fork that is not on its disk ---

#[test]
fn a_gap_in_the_middle_is_lost_write() {
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 4])))
        .source_witness(blocks_witness(&[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(result.findings.len(), 1);
    assert_eq!(result.findings[0].kind, Kind::LostWrite);
    assert_eq!(result.findings[0].step, 0);
    assert!(
        !result.findings[0]
            .reason
            .chars()
            .any(|c| c.is_ascii_digit()),
        "{}",
        result.findings[0].reason
    );
    let json = serde_json::to_value(&result).expect("JSON");
    assert_eq!(json["findings"][0]["kind"], "lost-write");
}

#[test]
fn a_gap_at_the_end_is_lost_write() {
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3])))
        .source_witness(blocks_witness(&[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5]));
    let result = run(&cluster, &[Op::Crash, Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(result.findings.len(), 1);
    assert_eq!(result.findings[0].kind, Kind::LostWrite);
    assert_eq!(result.findings[0].step, 1);
}

#[test]
fn lost_write_reason_names_no_numbers() {
    assert!(lost_write(&blocks_witness(&[1, 2, 3, 4], &[1, 2, 4])).is_some());
    assert!(lost_write(&blocks_witness(&[1, 2, 3, 4], &[1, 2, 3])).is_some());
    assert_eq!(
        lost_write(&blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4])),
        None
    );
    // A number may appear twice, and a block no one asked for is not a loss.
    assert_eq!(
        lost_write(&blocks_witness(&[1, 2, 2, 3, 4], &[1, 2, 3, 4])),
        None
    );
    assert_eq!(lost_write(&blocks_witness(&[1, 2, 3], &[1, 2, 3, 9])), None);
}

// --- A write that failed and was repeated: no finding ---

#[test]
fn a_write_that_failed_and_was_repeated_is_no_finding() {
    // The writer repeats a failed block write before it notes n in memory, so the blocks never fall behind.
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4])))
        .source_witness(blocks_witness(&[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(result.findings.is_empty(), "{:?}", result.findings);
    assert!(result.unclear.is_empty(), "{:?}", result.unclear);
}

// --- A writer that stopped: unclear ---

#[test]
fn a_stopped_writer_is_unclear() {
    // Memory of the fork is 4, all of 1..4 are on its disk, and the writer's numbers stopped at 4.
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4])))
        .source_witness(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Unclear);
    assert!(result.findings.is_empty(), "{:?}", result.findings);
    assert!(
        result
            .unclear
            .iter()
            .any(|reason| reason.contains("stopped rising")),
        "{:?}",
        result.unclear
    );
}

#[test]
fn a_writer_that_never_wrote_is_unclear() {
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[], &[])))
        .source_witness(blocks_witness(&[], &[]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Unclear);
    assert!(result.findings.is_empty());
}

#[test]
fn a_writer_that_lived_past_the_capture_passes() {
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4])))
        .source_witness(blocks_witness(&[1, 2, 3, 4, 5], &[1, 2, 3, 4, 5]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(result.findings.is_empty());
    assert!(result.unclear.is_empty());
}

#[test]
fn a_lost_write_wins_over_a_stopped_writer() {
    let cluster = MadeUp::new()
        .point(0, Look::Runs(blocks_witness(&[1, 2, 3, 4], &[1, 2, 4])))
        .source_witness(blocks_witness(&[1, 2, 3, 4], &[1, 2, 3, 4]));
    let result = run(&cluster, &[Op::Capture]).expect("trial");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(result.findings[0].kind, Kind::LostWrite);
    assert!(result.unclear.is_empty(), "{:?}", result.unclear);
}

// --- Generators never use crash; all(4) is unchanged ---

#[test]
fn all_of_four_still_has_780_sequences_without_crash() {
    let sequences = all(4);
    assert_eq!(sequences.len(), 780);
    assert!(sequences.iter().flatten().all(|op| *op != Op::Crash));
    let mut random = Rng::new(7);
    for length in 1..=8 {
        for _ in 0..100 {
            assert!(
                !generate(&mut random, length).contains(&Op::Crash),
                "generate made a crash"
            );
        }
    }
    assert_eq!("crash".parse::<Op>().expect("crash parses"), Op::Crash);
    assert_eq!(Op::Crash.as_str(), "crash");
    assert_eq!(Op::Crash.to_string(), "crash");
}

// --- The CLI against examples/fake-vx ---

fn fake_vx() -> PathBuf {
    let exe = env::current_exe().expect("this test binary");
    let fake = exe
        .parent()
        .expect("deps")
        .parent()
        .expect("debug")
        .join("examples")
        .join("fake-vx");
    assert!(
        fake.exists(),
        "run `cargo build --locked --example fake-vx` first: {}",
        fake.display()
    );
    fake
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A fake `sudo`: records the call, kills `virtax-storage` with `crashed`, and reports it active unless
/// `storage-down` exists.
const SUDO: &str = r#"#!/bin/sh
mkdir -p "$FAKE_VX_DIR"
echo "sudo $*" >> "$FAKE_VX_DIR/calls"
case "$*" in
  *"kill -s KILL virtax-storage"*) echo 1 > "$FAKE_VX_DIR/crashed" ;;
  *"is-active --quiet virtax-storage"*)
    if [ -e "$FAKE_VX_DIR/storage-down" ]; then exit 3; fi
    exit 0 ;;
  *) exit 1 ;;
esac
exit 0
"#;

struct Bench {
    dir: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!(
            "drill-faults-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).expect("a temporary directory");
        symlink(fake_vx(), dir.join("bin").join("vx")).expect("a vx link");
        let sudo = dir.join("bin").join("sudo");
        fs::write(&sudo, SUDO).expect("a fake sudo");
        fs::set_permissions(&sudo, fs::Permissions::from_mode(0o755)).expect("executable sudo");
        fs::create_dir_all(dir.join("work")).expect("a work directory");
        Self { dir }
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state")
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn control(&self, name: &str) {
        fs::create_dir_all(self.state()).expect("a state directory");
        fs::write(self.state().join(name), "1").expect("a control file");
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.state().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn report(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.work().join("results").join("replay.json"))
            .expect("results/replay.json");
        serde_json::from_str(&text).expect("a list of trials")
    }

    fn command(&self, args: &[&str], api: Option<&str>) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            env::var("PATH").unwrap_or_default()
        );
        let mut command = Command::new(env!("CARGO_BIN_EXE_drill"));
        command
            .args(args)
            .current_dir(self.work())
            .env("PATH", path)
            .env("FAKE_VX_DIR", self.state())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match api {
            Some(api) => command.env("VIRTAX_API", api),
            None => command.env_remove("VIRTAX_API"),
        };
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args, Some("127.0.0.1"))
            .output()
            .expect("drill ran")
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_virtax_api_that_is_not_this_server_is_refused() {
    let bench = Bench::new();
    for api in [None, Some("203.0.113.1"), Some("unreachable.invalid")] {
        let output = bench
            .command(&["replay", "--disposable", "--faults", "capture"], api)
            .output()
            .expect("drill ran");
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{api:?}: {said}");
        assert!(said.contains("VIRTAX_API"), "{api:?}: {said}");
        assert!(bench.calls().is_empty(), "{api:?}: {:?}", bench.calls());
        assert!(!bench.work().join("results").exists(), "{api:?}");
    }
}

#[test]
fn crash_is_only_an_operation_of_replay_faults() {
    let bench = Bench::new();
    let output = bench.run(&["replay", "--disposable", "crash", "capture"]);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{said}");
    assert!(said.contains("crash"), "{said}");
    assert!(bench.calls().is_empty(), "{:?}", bench.calls());
    assert!(!bench.work().join("results").exists());
}

#[test]
fn g4_passes_for_crash_capture() {
    let bench = Bench::new();
    let output = bench.run(&[
        "replay",
        "--disposable",
        "--faults",
        "--times",
        "5",
        "crash",
        "capture",
    ]);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {said}");
    let trials = bench.report();
    assert_eq!(trials.len(), 5);
    assert!(
        trials
            .iter()
            .all(|trial| trial["sequence"] == serde_json::json!(["crash", "capture"])),
        "{trials:?}"
    );
    let lost = trials
        .iter()
        .filter(|trial| {
            trial["findings"].as_array().is_some_and(|findings| {
                findings
                    .iter()
                    .any(|finding| finding["kind"] == "lost-write")
            })
        })
        .count();
    assert!(lost >= 1, "G4 failed: {trials:?}");
    assert_eq!(lost, 5, "every crash capture lost a write: {trials:?}");
}

#[test]
fn g5_passes_for_capture() {
    let bench = Bench::new();
    let output = bench.run(&[
        "replay",
        "--disposable",
        "--faults",
        "--times",
        "5",
        "capture",
    ]);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {said}");
    let trials = bench.report();
    assert_eq!(trials.len(), 5);
    assert!(
        trials.iter().all(|trial| trial["outcome"] == "passed"),
        "{trials:?}"
    );

    // The tool waits for virtax-storage before every trial and before it looks at a point.
    let calls = bench.calls();
    let active: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call.contains("systemctl is-active --quiet virtax-storage"))
        .map(|(at, _)| at)
        .collect();
    assert!(!active.is_empty(), "{calls:?}");
    for (at, call) in calls.iter().enumerate() {
        if call.starts_with("machine create ") && call.contains("--point") {
            let capture = calls[..at]
                .iter()
                .rposition(|call| call.starts_with("machine capture "))
                .unwrap_or_else(|| panic!("a fork without a capture: {calls:?}"));
            assert!(
                active.iter().any(|&wait| wait > capture && wait < at),
                "no wait for virtax-storage before the look at {at}: {calls:?}"
            );
        }
        if call.starts_with("machine create ") && !call.contains("--point") {
            assert!(
                active.iter().any(|&wait| wait < at),
                "no wait for virtax-storage before the trial at {at}: {calls:?}"
            );
        }
    }
}

#[test]
fn the_crash_is_sent_to_virtax_storage_once() {
    let bench = Bench::new();
    let output = bench.run(&["replay", "--disposable", "--faults", "crash", "capture"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let calls = bench.calls();
    let kills: Vec<&String> = calls
        .iter()
        .filter(|call| call.contains("kill -s KILL virtax-storage"))
        .collect();
    assert_eq!(kills.len(), 1, "{calls:?}");
    // The capture follows the crash.
    let kill = calls
        .iter()
        .position(|call| call.contains("kill -s KILL virtax-storage"))
        .expect("a kill");
    let capture = calls
        .iter()
        .rposition(|call| call.starts_with("machine capture "))
        .expect("a capture");
    assert!(kill < capture, "{calls:?}");
}

#[test]
fn the_tool_waits_for_virtax_storage_to_return() {
    let bench = Bench::new();
    bench.control("storage-down");
    let mut child = bench
        .command(
            &["replay", "--disposable", "--faults", "capture"],
            Some("127.0.0.1"),
        )
        .spawn()
        .expect("drill started");
    std::thread::sleep(Duration::from_millis(500));
    let calls = bench.calls();
    assert!(
        calls.iter().all(|call| call.starts_with("sudo ")),
        "vx ran while virtax-storage was down: {calls:?}"
    );
    fs::remove_file(bench.state().join("storage-down")).expect("remove storage-down");
    let deadline = Instant::now() + Duration::from_secs(60);
    let output = loop {
        match child.try_wait().expect("the drill process") {
            Some(_) => break child.wait_with_output().expect("drill output"),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("drill did not finish");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_writer_runs_in_the_source_and_its_blocks_are_read_in_the_fork() {
    let bench = Bench::new();
    let output = bench.run(&["replay", "--disposable", "--faults", "capture"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let calls = bench.calls();
    let create = calls
        .iter()
        .find(|call| call.starts_with("machine create ") && !call.contains("--point"))
        .expect("a source machine");
    assert!(create.contains("of=/blocks"), "{create}");
    let execs: Vec<&String> = calls
        .iter()
        .filter(|call| call.starts_with("machine exec "))
        .collect();
    assert!(
        execs.iter().any(|call| call.contains("if [ -e /blocks ]")),
        "{execs:?}"
    );
}
