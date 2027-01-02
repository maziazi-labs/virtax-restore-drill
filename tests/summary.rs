//! Adding up the ten reports of a sweep, against "Gates" and "Commands" of `docs/HANDOFF.md`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use drill::ops::{Op, all, shard};
use drill::summary::summarize;
use serde_json::{Value, json};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Bench {
    dir: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "drill-summary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary directory");
        Self { dir }
    }

    fn dir(&self) -> &Path {
        &self.dir
    }

    fn write(&self, sweep: &Sweep) {
        sweep.write(&self.dir);
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct Sweep {
    outcomes: HashMap<Vec<Op>, &'static str>,
    repeats: Vec<Value>,
    groups: Vec<Value>,
    missing_shards: Vec<usize>,
    extra_results: Vec<Value>,
}

impl Sweep {
    fn new() -> Self {
        let outcomes = all(4)
            .into_iter()
            .map(|sequence| (sequence, "passed"))
            .collect();
        Self {
            outcomes,
            repeats: Vec::new(),
            groups: Vec::new(),
            missing_shards: Vec::new(),
            extra_results: Vec::new(),
        }
    }

    fn outcome(mut self, sequence: &[&str], outcome: &'static str) -> Self {
        self.outcomes.insert(ops(sequence), outcome);
        self
    }

    fn set(&mut self, sequence: Vec<Op>, outcome: &'static str) {
        self.outcomes.insert(sequence, outcome);
    }

    fn never_run(mut self, sequence: &[&str]) -> Self {
        self.outcomes.remove(&ops(sequence));
        self
    }

    fn repeat(mut self, sequence: &[&str], failed: usize, of: usize) -> Self {
        self.repeats.push(json!({
            "count": {"sequence": sequence, "failed": failed, "of": of},
            "kind": "dead-point",
            "reason": "the machine did not start",
        }));
        self
    }

    fn group(mut self, group: Value) -> Self {
        self.groups.push(group);
        self
    }

    fn missing(mut self, shard: usize) -> Self {
        self.missing_shards.push(shard);
        self
    }

    fn extra(mut self, sequence: &[&str], outcome: &'static str) -> Self {
        self.extra_results.push(json!({
            "sequence": sequence,
            "outcome": outcome,
        }));
        self
    }

    fn write(&self, dir: &Path) {
        let sequences = all(4);
        for k in 1..=10 {
            if self.missing_shards.contains(&k) {
                continue;
            }
            let mut results: Vec<Value> = shard(sequences.clone(), k, 10)
                .into_iter()
                .filter_map(|sequence| {
                    self.outcomes.get(&sequence).map(|outcome| {
                        json!({
                            "sequence": sequence.iter().map(|op| op.as_str()).collect::<Vec<_>>(),
                            "outcome": outcome,
                        })
                    })
                })
                .collect();
            if k == 1 {
                results.extend(self.extra_results.iter().cloned());
            }
            let report = json!({
                "about": {"mode": "sweep", "virtax": "0.1.20", "run": format!("{k}/10"), "planned": 780},
                "ended": "done",
                "results": results,
                "repeats": if k == 1 { self.repeats.clone() } else { Vec::new() },
                "groups": if k == 1 { self.groups.clone() } else { Vec::new() },
            });
            fs::write(
                dir.join(format!("sweep-{k}.json")),
                format!(
                    "{}\n",
                    serde_json::to_string_pretty(&report).expect("serializes")
                ),
            )
            .expect("a report file");
        }
    }
}

fn ops(names: &[&str]) -> Vec<Op> {
    names
        .iter()
        .map(|name| name.parse().expect("known operation"))
        .collect()
}

fn count(sequence: &[&str], failed: usize, of: usize) -> Value {
    json!({"sequence": sequence, "failed": failed, "of": of})
}

fn group_2058(confirmed: Value) -> Value {
    json!({
        "kind": "dead-point",
        "reason": "the machine did not start",
        "needs_capture": true,
        "sequences": [["capture", "capture", "plug"]],
        "confirmed": confirmed,
    })
}

/// A sweep that meets K1 and the sweep half of K2, unless a test changes it.
fn clean_sweep() -> Sweep {
    Sweep::new()
        .outcome(&["capture", "capture", "plug"], "failed")
        .group(group_2058(json!({
            "main": count(&["capture", "capture", "plug"], 3, 5),
            "minimal": "yes",
            "shorter": [count(&["capture"], 0, 5)],
            "longer": null,
        })))
}

fn run(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_drill"))
        .arg("summary")
        .arg(dir)
        .output()
        .expect("drill was built")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("utf-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8")
}

#[test]
fn a_clean_sweep_meets_k1_and_k2() {
    let bench = Bench::new();
    bench.write(&clean_sweep());
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {out}\nstderr: {}",
        stderr(&output)
    );
    assert!(out.contains("total: 780"), "{out}");
    assert!(out.contains("failed: 1"), "{out}");
    assert!(out.contains("passed: 779"), "{out}");
    assert!(out.contains("refused: 0"), "{out}");
    assert!(out.contains("unclear: 0"), "{out}");
    assert!(out.contains("missing shards: none"), "{out}");
    assert!(out.contains("failed sequences: 1"), "{out}");
    assert!(out.contains("  capture capture plug"), "{out}");
    assert!(out.contains("never run: 0"), "{out}");
    assert!(
        out.contains("#2058: capture capture plug, dead-point, 3 of 5"),
        "{out}"
    );
    assert!(out.contains("K1: met"), "{out}");
    assert!(out.contains("K2 (sweep): met"), "{out}");

    let summary = summarize(bench.dir()).expect("summary");
    assert_eq!(summary.total, 780);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.passed, 779);
    assert!(summary.never_run.is_empty());
    assert!(summary.k1.met);
    assert!(summary.k2.met);
    assert!(summary.met());
}

#[test]
fn every_outcome_is_counted() {
    let bench = Bench::new();
    bench.write(
        &clean_sweep()
            .outcome(&["write"], "refused")
            .outcome(&["pause"], "unclear"),
    );
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{out}");
    assert!(out.contains("failed: 1"), "{out}");
    assert!(out.contains("passed: 777"), "{out}");
    assert!(out.contains("refused: 1"), "{out}");
    assert!(out.contains("unclear: 1"), "{out}");
    let summary = summarize(bench.dir()).expect("summary");
    assert_eq!(
        summary.failed + summary.passed + summary.refused + summary.unclear,
        780
    );
}

#[test]
fn a_missing_shard_gives_1() {
    let bench = Bench::new();
    bench.write(&clean_sweep().missing(10));
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {out}\nstderr: {}",
        stderr(&output)
    );
    assert!(out.contains("missing shards: sweep-10.json"), "{out}");
    assert!(out.contains("never run: 78"), "{out}");
    let summary = summarize(bench.dir()).expect("summary");
    assert_eq!(summary.missing_shards, vec![10]);
    assert!(!summary.met());
}

#[test]
fn a_sequence_in_no_report_gives_1() {
    let bench = Bench::new();
    bench.write(&clean_sweep().never_run(&["write"]));
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {out}\nstderr: {}",
        stderr(&output)
    );
    assert!(out.contains("total: 780"), "{out}");
    assert!(out.contains("never run: 1"), "{out}");
    assert!(out.contains("  write"), "{out}");
    assert!(out.contains("K1: not met"), "{out}");
    assert!(out.contains("1 sequence is in no report"), "{out}");
    let summary = summarize(bench.dir()).expect("summary");
    assert_eq!(summary.never_run, vec![ops(&["write"])]);
    assert!(!summary.k1.met);
    assert!(summary.k2.met);
}

#[test]
fn a_repeated_failure_without_plug_gives_1() {
    let bench = Bench::new();
    bench.write(
        &clean_sweep()
            .outcome(&["capture"], "failed")
            .repeat(&["capture"], 2, 5),
    );
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {out}\nstderr: {}",
        stderr(&output)
    );
    assert!(out.contains("K2 (sweep): not met"), "{out}");
    assert!(out.contains("capture failed again in its repeats"), "{out}");
    let summary = summarize(bench.dir()).expect("summary");
    assert!(summary.k1.met);
    assert!(!summary.k2.met);
}

#[test]
fn fewer_than_five_judged_repeats_gives_1() {
    for (with_repeat, expected) in [
        (true, "capture was judged 4 of 5 repeats"),
        (false, "capture was judged 0 of 5 repeats"),
    ] {
        let bench = Bench::new();
        let mut sweep = clean_sweep().outcome(&["capture"], "failed");
        if with_repeat {
            sweep = sweep.repeat(&["capture"], 0, 4);
        }
        bench.write(&sweep);
        let output = run(bench.dir());
        let out = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(1),
            "stdout: {out}\nstderr: {}",
            stderr(&output)
        );
        assert!(out.contains("K2 (sweep): not met"), "{out}");
        assert!(out.contains(expected), "{out}");
        let summary = summarize(bench.dir()).expect("summary");
        assert!(summary.k1.met);
        assert!(!summary.k2.met);
    }
}

#[test]
fn a_repeated_failure_with_plug_does_not_fail_k2() {
    let bench = Bench::new();
    bench.write(
        &clean_sweep()
            .outcome(&["capture", "plug"], "failed")
            .repeat(&["capture", "plug"], 5, 5),
    );
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {out}\nstderr: {}",
        stderr(&output)
    );
    assert!(out.contains("K2 (sweep): met"), "{out}");
}

#[test]
fn k1_needs_at_least_702_passed_or_failed() {
    for (refused, code) in [(78, 0), (79, 1)] {
        let bench = Bench::new();
        let mut sweep = clean_sweep();
        for sequence in all(4).into_iter().take(refused) {
            sweep.set(sequence, "refused");
        }
        bench.write(&sweep);
        let output = run(bench.dir());
        let out = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{refused} refused: stdout: {out}\nstderr: {}",
            stderr(&output)
        );
        assert!(
            out.contains(&format!("refused: {refused}")),
            "{refused}: {out}"
        );
        if code == 0 {
            assert!(out.contains("K1: met"), "{out}");
        } else {
            assert!(out.contains("K1: not met"), "{out}");
            assert!(out.contains("701 of 780 sequences"), "{out}");
        }
    }
}

#[test]
fn bug_2058_is_found_in_the_main_result_the_longer_one_and_a_shorter_one() {
    let cases = [
        (
            "main",
            json!({
                "main": count(&["capture", "capture", "plug"], 3, 5),
                "minimal": "yes",
                "shorter": [],
                "longer": null,
            }),
            ops(&["capture", "capture", "plug"]),
        ),
        (
            "capture plug in main",
            json!({
                "main": count(&["capture", "plug"], 3, 5),
                "minimal": "yes",
                "shorter": [],
                "longer": null,
            }),
            ops(&["capture", "plug"]),
        ),
        (
            "longer",
            json!({
                "main": count(&["capture", "plug"], 2, 5),
                "minimal": "unknown",
                "shorter": [],
                "longer": count(&["capture", "capture", "plug"], 5, 5),
            }),
            ops(&["capture", "capture", "plug"]),
        ),
        (
            "shorter",
            json!({
                "main": count(&["write", "capture", "capture", "plug"], 5, 5),
                "minimal": "no",
                "shorter": [count(&["capture", "capture", "plug"], 3, 5)],
                "longer": null,
            }),
            ops(&["capture", "capture", "plug"]),
        ),
    ];
    for (place, confirmed, expected) in cases {
        let bench = Bench::new();
        bench.write(
            &Sweep::new()
                .outcome(&["capture", "capture", "plug"], "failed")
                .group(group_2058(confirmed)),
        );
        let output = run(bench.dir());
        let out = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{place}: stdout: {out}\nstderr: {}",
            stderr(&output)
        );
        assert!(out.contains("K1: met"), "{place}: {out}");
        let found = expected
            .iter()
            .map(|op| op.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            out.contains(&format!("#2058: {found}, dead-point,")),
            "{place}: {out}"
        );
        let summary = summarize(bench.dir()).expect("summary");
        assert!(summary.k1.met, "{place}");
        assert_eq!(
            summary.found_2058.map(|found| found.sequence),
            Some(expected),
            "{place}"
        );
    }
}

#[test]
fn bug_2058_with_fewer_than_3_of_5_does_not_meet_k1() {
    for (failed, of) in [(2, 5), (3, 4)] {
        let bench = Bench::new();
        bench.write(&Sweep::new().group(group_2058(json!({
            "main": count(&["capture", "capture", "plug"], failed, of),
            "minimal": "unknown",
            "shorter": [],
            "longer": null,
        }))));
        let output = run(bench.dir());
        let out = stdout(&output);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{failed} of {of}: stdout: {out}\nstderr: {}",
            stderr(&output)
        );
        assert!(out.contains("K1: not met"), "{out}");
        assert!(out.contains("#2058: not found"), "{out}");
        let summary = summarize(bench.dir()).expect("summary");
        assert!(!summary.k1.met);
    }
}

#[test]
fn a_2058_count_in_a_group_of_another_kind_does_not_count() {
    let bench = Bench::new();
    bench.write(&Sweep::new().group(json!({
        "kind": "wrong-data",
        "reason": "a number in memory is not on disk",
        "needs_capture": true,
        "sequences": [["capture", "capture", "plug"]],
        "confirmed": {
            "main": count(&["capture", "capture", "plug"], 3, 5),
            "minimal": "yes",
            "shorter": [],
            "longer": null,
        },
    })));
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(output.status.code(), Some(1), "{out}");
    assert!(out.contains("K1: not met"), "{out}");
    assert!(out.contains("#2058: not found"), "{out}");
}

#[test]
fn the_total_comes_from_all_four_not_from_the_reports() {
    let bench = Bench::new();
    bench.write(&clean_sweep().extra(&["write"], "passed"));
    let output = run(bench.dir());
    let out = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{out}");
    assert!(out.contains("total: 780"), "{out}");
    assert!(out.contains("failed: 1"), "{out}");
    assert!(out.contains("passed: 779"), "{out}");
    let summary = summarize(bench.dir()).expect("summary");
    assert_eq!(
        summary.failed + summary.passed + summary.refused + summary.unclear,
        780
    );
}

#[test]
fn summary_vs_compares_nested_replay_and_sweep_reports() {
    let base = Bench::new();
    let cand = Bench::new();

    fs::create_dir_all(base.dir().join("job-0")).expect("base subdir");
    fs::create_dir_all(cand.dir().join("job-0")).expect("cand subdir");

    // Baseline: capture capture plug fails 2/2 (dead-point); write capture passes 2/2.
    let base_replay = json!([
        {
            "sequence": ["capture", "capture", "plug"],
            "outcome": "failed",
            "findings": [{"kind": "dead-point", "step": 1, "reason": "mismatch"}]
        },
        {
            "sequence": ["capture", "capture", "plug"],
            "outcome": "failed",
            "findings": [{"kind": "dead-point", "step": 1, "reason": "mismatch"}]
        },
        {
            "sequence": ["write", "capture"],
            "outcome": "passed",
            "findings": []
        }
    ]);
    fs::write(
        base.dir().join("job-0/replay-0.json"),
        serde_json::to_string_pretty(&base_replay).expect("json"),
    )
    .expect("write base");

    // Candidate: capture capture plug passes 2/2 (FIXED); write capture still passes (PASS);
    // new dm-fault error-writes fails 1/1 (NEW).
    let cand_replay = json!([
        {
            "sequence": ["capture", "capture", "plug"],
            "outcome": "passed",
            "findings": []
        },
        {
            "sequence": ["capture", "capture", "plug"],
            "outcome": "passed",
            "findings": []
        },
        {
            "sequence": ["write", "capture"],
            "outcome": "passed",
            "findings": []
        },
        {
            "sequence": ["write", "capture"],
            "outcome": "failed",
            "dm_fault": "error-writes",
            "findings": [{"kind": "stuck", "step": 1, "reason": "timed out"}]
        }
    ]);
    fs::write(
        cand.dir().join("job-0/replay-0.json"),
        serde_json::to_string_pretty(&cand_replay).expect("json"),
    )
    .expect("write cand");

    let output = Command::new(env!("CARGO_BIN_EXE_drill"))
        .args(["summary", "--vs"])
        .arg(base.dir())
        .arg(cand.dir())
        .output()
        .expect("drill summary --vs");
    let out = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "stdout:\n{out}");
    assert!(
        out.contains("| `capture capture plug` | `proof` | 2/2 (`dead-point`) | 0/2 | **FIXED** |"),
        "{out}"
    );
    assert!(
        out.contains("| `write capture` | `dm-fault=error-writes` | — | 1/1 (`stuck`) | **NEW** |"),
        "{out}"
    );
    assert!(
        out.contains("| `write capture` | `proof` | 0/1 | 0/1 | **PASS** |"),
        "{out}"
    );
    assert!(!out.to_lowercase().contains("safe"), "{out}");

    // Now introduce a regression on `write capture` (proof): must exit 1.
    let regressed = json!([
        {
            "sequence": ["write", "capture"],
            "outcome": "failed",
            "findings": [{"kind": "lost-write", "step": 1, "reason": "lost"}]
        }
    ]);
    fs::write(
        cand.dir().join("job-0/replay-0.json"),
        serde_json::to_string_pretty(&regressed).expect("json"),
    )
    .expect("write regressed");
    let reg_out = Command::new(env!("CARGO_BIN_EXE_drill"))
        .args(["summary", "--vs"])
        .arg(base.dir())
        .arg(cand.dir())
        .output()
        .expect("drill summary --vs regressed");
    let text = stdout(&reg_out);
    assert_eq!(reg_out.status.code(), Some(1), "stdout:\n{text}");
    assert!(text.contains("**REGRESSED**"), "{text}");
}
