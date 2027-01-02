//! The report on disk and its Markdown summary, against "The sweep" and "Commands" of `docs/HANDOFF.md`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use drill::hunt::{About, Ended, Group, Mode, Repeat, Report};
use drill::judge::Kind;
use drill::ops::Op;
use drill::report::{exit_code, file_name, path, remove_in, summary, temp_path, write_in};
use drill::shrink::{Confirmed, Count, Minimal};
use drill::trial::{Outcome, Trial};
use serde_json::Value;

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "drill-report-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn ops(names: &[&str]) -> Vec<Op> {
    names
        .iter()
        .map(|name| name.parse::<Op>().expect("known operation"))
        .collect()
}

fn about(mode: Mode, run: &str) -> About {
    About {
        mode,
        virtax: "0.1.20".into(),
        run: run.into(),
        planned: match mode {
            Mode::Sweep => 780,
            Mode::Seed => 0,
        },
    }
}

fn trial(names: &[&str], outcome: Outcome) -> Trial {
    Trial {
        sequence: ops(names),
        outcome,
        findings: Vec::new(),
        refused: Vec::new(),
        points: Vec::new(),
        unclear: Vec::new(),
        slow: Vec::new(),
        started: true,
        leftover: 0,
        seconds: 1.0,
        faults: false,
        dm_fault: None,
        workload: None,
        check_gc: false,
        check_cow: false,
    }
}

fn report(about: About) -> Report {
    Report {
        about,
        ended: Ended::Done,
        results: Vec::new(),
        repeats: Vec::new(),
        groups: Vec::new(),
    }
}

#[test]
fn the_name_is_sweep_k_or_seed_n() {
    assert_eq!(file_name(&about(Mode::Sweep, "1/10")), "sweep-1.json");
    assert_eq!(file_name(&about(Mode::Sweep, "7/10")), "sweep-7.json");
    assert_eq!(file_name(&about(Mode::Sweep, "1/1")), "sweep-1.json");
    assert_eq!(file_name(&about(Mode::Seed, "3")), "seed-3.json");
    assert_eq!(
        path(&about(Mode::Sweep, "2/10")),
        PathBuf::from("results/sweep-2.json")
    );
    assert_eq!(
        path(&about(Mode::Seed, "9")),
        PathBuf::from("results/seed-9.json")
    );
}

#[test]
fn writing_goes_through_a_temporary_file_and_a_rename() {
    let dir = temp_dir();
    let mut first = report(about(Mode::Sweep, "1/10"));
    first.results.push(trial(&["write"], Outcome::Passed));
    let written = write_in(&dir, &first).expect("the report was written");
    assert_eq!(written, dir.join("sweep-1.json"));
    let text = fs::read_to_string(&written).expect("the report is on disk");
    assert!(text.ends_with('\n'), "the file ends with a line end");
    let json: Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(
        json,
        serde_json::to_value(&first).expect("the report serializes")
    );
    let names = file_names(&dir);
    assert_eq!(
        names,
        vec!["sweep-1.json".to_owned()],
        "no temporary file left behind"
    );

    // A later save replaces the whole file, never half of it.
    let mut second = report(about(Mode::Sweep, "1/10"));
    second.ended = Ended::Time;
    second.results.push(trial(&["write"], Outcome::Passed));
    second.results.push(trial(&["capture"], Outcome::Failed));
    let written = write_in(&dir, &second).expect("the second report was written");
    let text = fs::read_to_string(&written).expect("the second report is on disk");
    let json: Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(json["ended"], "time");
    assert_eq!(json["results"].as_array().map(Vec::len), Some(2));
    assert_eq!(file_names(&dir), vec!["sweep-1.json".to_owned()]);
}

#[test]
fn a_stale_temporary_file_is_replaced_and_remove_cleans_both() {
    let dir = temp_dir();
    fs::create_dir_all(&dir).expect("a temp dir");
    let about = about(Mode::Sweep, "1/10");
    fs::write(dir.join(".sweep-1.json.tmp"), "half").expect("a stale temp file");
    let report = report(about.clone());
    write_in(&dir, &report).expect("the report was written");
    assert_eq!(file_names(&dir), vec!["sweep-1.json".to_owned()]);
    assert_eq!(
        temp_path(&about),
        PathBuf::from("results/.sweep-1.json.tmp")
    );

    // `remove_in` clears both the report and a temporary file left by a killed write.
    fs::write(dir.join(".sweep-1.json.tmp"), "half").expect("a stale temp file");
    remove_in(&dir, &about);
    assert_eq!(file_names(&dir), Vec::<String>::new());
}

fn file_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("the directory exists")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn the_summary_shows_all_four_outcomes_and_never_says_safe() {
    let empty = report(about(Mode::Sweep, "1/10"));
    let text = summary(&empty);
    for outcome in ["failed", "passed", "refused", "unclear"] {
        assert!(
            text.contains(&format!("| `{outcome}` | 0 |")),
            "missing outcome {outcome} in:\n{text}"
        );
    }
    assert!(text.contains("did not fail in one try"), "{text}");
    assert!(!text.to_lowercase().contains("safe"), "{text}");
}

#[test]
fn the_summary_tells_what_was_found() {
    let mut with_failure = report(about(Mode::Sweep, "1/10"));
    with_failure.ended = Ended::Time;
    with_failure.results = vec![
        trial(&["capture", "plug"], Outcome::Failed),
        trial(&["write"], Outcome::Passed),
        trial(&["plug", "pause"], Outcome::Refused),
        trial(&["hibernate"], Outcome::Unclear),
    ];
    with_failure.results[0]
        .findings
        .push(drill::judge::Finding {
            kind: Kind::DeadPoint,
            step: 1,
            reason: "devices where the machine has 2 and the state has 3".into(),
        });
    with_failure.results[2].refused.push(drill::trial::Refusal {
        step: 1,
        op: Op::Pause,
        said: "busy".into(),
    });
    with_failure.results[3]
        .unclear
        .push("no worker has room".into());
    with_failure.groups.push(Group {
        kind: Kind::DeadPoint,
        reason: "devices where the machine has 2 and the state has 3".into(),
        needs_capture: true,
        sequences: vec![ops(&["capture", "plug"])],
        confirmed: Some(Confirmed {
            main: Count {
                sequence: ops(&["capture", "plug"]),
                failed: 4,
                of: 5,
            },
            minimal: Minimal::Yes,
            shorter: vec![Count {
                sequence: ops(&["capture"]),
                failed: 0,
                of: 5,
            }],
            longer: Some(Count {
                sequence: ops(&["capture", "capture", "plug"]),
                failed: 5,
                of: 5,
            }),
        }),
    });
    with_failure.repeats.push(Repeat {
        count: Count {
            sequence: ops(&["write", "capture"]),
            failed: 0,
            of: 5,
        },
        kind: Kind::SourceLost,
        reason: "machine gone".into(),
    });

    let text = summary(&with_failure);
    assert!(text.contains("Ended: `time`"), "{text}");
    for (outcome, count) in [("failed", 1), ("passed", 1), ("refused", 1), ("unclear", 1)] {
        assert!(
            text.contains(&format!("| `{outcome}` | {count} |")),
            "missing {outcome} in:\n{text}"
        );
    }
    assert!(text.contains("did not fail in one try"), "{text}");
    assert!(!text.to_lowercase().contains("safe"), "{text}");
    assert!(text.contains("**dead-point**"), "{text}");
    assert!(
        text.contains("devices where the machine has 2 and the state has 3"),
        "{text}"
    );
    assert!(
        text.contains("shortest: `capture plug` failed 4 of 5; minimal: yes"),
        "{text}"
    );
    assert!(text.contains("shorter: `capture` failed 0 of 5"), "{text}");
    assert!(
        text.contains("longer: `capture capture plug` failed 5 of 5"),
        "{text}"
    );
    assert!(
        text.contains("`write capture` — source-lost: machine gone (0 of 5 failed)"),
        "{text}"
    );
    assert!(text.contains("unclear: no worker has room"), "{text}");
}

#[test]
fn exit_code_is_0_only_for_done() {
    assert_eq!(exit_code(Ended::Done), 0);
    for ended in [Ended::Time, Ended::Errors, Ended::Leftovers, Ended::Sick] {
        assert_eq!(exit_code(ended), 1, "{ended:?}");
    }
}
