//! Shrinking a failure and confirming it, against "Shrinking" of `docs/HANDOFF.md`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use drill::ops::Op;
use drill::shrink::{Confirmed, Count, Minimal, confirm, shrink};
use drill::trial::Outcome;

fn block_on<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(future).poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("shrink suspended"),
    }
}

#[test]
fn a_bug_that_needs_no_capture_shrinks_without_a_capture() {
    let sequence = [Op::Write, Op::Capture, Op::Hibernate, Op::Pause];
    let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
        Ok(if candidate.contains(&Op::Hibernate) {
            Outcome::Failed
        } else {
            Outcome::Passed
        })
    };
    let accepted = block_on(shrink(&sequence, attempt, false, || false)).expect("shrink");
    assert_eq!(
        accepted,
        vec![
            sequence.to_vec(),
            vec![Op::Hibernate, Op::Pause],
            vec![Op::Hibernate],
        ]
    );
    assert!(!accepted.last().expect("shortest").contains(&Op::Capture));
}

#[test]
fn a_candidate_without_capture_is_not_tried_when_it_needs_one() {
    let sequence = [Op::Write, Op::Capture, Op::Hibernate, Op::Pause];
    let tried = RefCell::new(Vec::new());
    let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
        tried.borrow_mut().push(candidate.to_vec());
        Ok(if candidate.contains(&Op::Hibernate) {
            Outcome::Failed
        } else {
            Outcome::Passed
        })
    };
    let accepted = block_on(shrink(&sequence, attempt, true, || false)).expect("shrink");
    assert_eq!(
        accepted,
        vec![
            sequence.to_vec(),
            vec![Op::Capture, Op::Hibernate, Op::Pause],
            vec![Op::Capture, Op::Hibernate],
        ]
    );
    assert!(
        tried
            .borrow()
            .iter()
            .all(|candidate| candidate.contains(&Op::Capture)),
        "a candidate without capture was tried"
    );
}

#[test]
fn a_bug_that_comes_half_of_the_time_is_accepted_in_two_tries() {
    let sequence = [Op::Write, Op::Capture, Op::Pause];
    let calls: RefCell<HashMap<Vec<Op>, usize>> = RefCell::new(HashMap::new());
    let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
        let count = {
            let mut calls = calls.borrow_mut();
            let count = calls.entry(candidate.to_vec()).or_insert(0);
            *count += 1;
            *count
        };
        Ok(if candidate.contains(&Op::Capture) && count % 2 == 0 {
            Outcome::Failed
        } else {
            Outcome::Passed
        })
    };
    let accepted = block_on(shrink(&sequence, attempt, false, || false)).expect("shrink");
    assert_eq!(
        accepted,
        vec![
            sequence.to_vec(),
            vec![Op::Capture, Op::Pause],
            vec![Op::Capture],
        ]
    );
    assert_eq!(
        calls.borrow().get(&vec![Op::Pause]),
        Some(&2),
        "a candidate that did not fail in two tries is rejected"
    );
}

#[test]
fn shrinking_to_a_sequence_that_seldom_fails_still_reports_the_longer_one() {
    let original = vec![Op::Capture, Op::Capture, Op::Plug];
    let longer = vec![Op::Capture, Op::Capture, Op::Plug];
    let shorter = vec![Op::Capture, Op::Plug];
    let calls: RefCell<HashMap<Vec<Op>, usize>> = RefCell::new(HashMap::new());

    let outcome = |candidate: &[Op], count: usize| {
        let fails =
            candidate == longer.as_slice() || (candidate == shorter.as_slice() && count <= 3);
        if fails {
            Outcome::Failed
        } else {
            Outcome::Passed
        }
    };

    let accepted = {
        let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
            let mut calls = calls.borrow_mut();
            let count = calls.entry(candidate.to_vec()).or_insert(0);
            *count += 1;
            Ok(outcome(candidate, *count))
        };
        block_on(shrink(&original, attempt, true, || false)).expect("shrink")
    };
    assert_eq!(accepted, vec![longer.clone(), shorter.clone()]);

    let confirmed = {
        let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
            let mut calls = calls.borrow_mut();
            let count = calls.entry(candidate.to_vec()).or_insert(0);
            *count += 1;
            Ok(outcome(candidate, *count))
        };
        block_on(confirm(&accepted, attempt, true, || false)).expect("confirm")
    };
    assert_eq!(
        confirmed.main,
        Count {
            sequence: shorter.clone(),
            failed: 2,
            of: 5,
        }
    );
    assert_eq!(
        confirmed.longer,
        Some(Count {
            sequence: longer,
            failed: 5,
            of: 5,
        })
    );
    assert_eq!(
        confirmed.shorter,
        vec![Count {
            sequence: vec![Op::Capture],
            failed: 0,
            of: 5,
        }]
    );
    assert_eq!(confirmed.minimal, Minimal::Unknown);
}

#[test]
fn repeated_refused_is_not_in_of() {
    let sequence = [Op::Capture];
    let outcomes = [
        Outcome::Failed,
        Outcome::Refused,
        Outcome::Unclear,
        Outcome::Passed,
        Outcome::Refused,
    ];
    let calls = Cell::new(0);
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> {
        let index = calls.get();
        calls.set(index + 1);
        Ok(outcomes[index])
    };
    let accepted = vec![sequence.to_vec()];
    let confirmed = block_on(confirm(&accepted, attempt, true, || false)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence: sequence.to_vec(),
            failed: 1,
            of: 2,
        }
    );
    assert_eq!(calls.get(), 5, "all five runs happened");
    assert_eq!(confirmed.minimal, Minimal::Unknown);
}

#[test]
fn minimal_is_yes_when_no_shorter_version_fails() {
    let main = vec![Op::Write, Op::Capture];
    let capture_only = vec![Op::Capture];
    let write_only = vec![Op::Write];
    let calls: RefCell<HashMap<Vec<Op>, usize>> = RefCell::new(HashMap::new());
    let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
        let mut calls = calls.borrow_mut();
        let count = calls.entry(candidate.to_vec()).or_insert(0);
        *count += 1;
        let outcome = if candidate == main.as_slice() {
            match *count {
                1..=3 => Outcome::Failed,
                4 => Outcome::Refused,
                _ => Outcome::Unclear,
            }
        } else if candidate == write_only.as_slice() {
            match *count {
                1 | 2 => Outcome::Refused,
                3 => Outcome::Unclear,
                _ => Outcome::Passed,
            }
        } else {
            Outcome::Passed
        };
        Ok(outcome)
    };
    let accepted = vec![main.clone()];
    let confirmed = block_on(confirm(&accepted, attempt, false, || false)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence: main,
            failed: 3,
            of: 3,
        }
    );
    assert_eq!(
        confirmed.shorter,
        vec![
            Count {
                sequence: capture_only,
                failed: 0,
                of: 5,
            },
            Count {
                sequence: write_only,
                failed: 0,
                of: 2,
            },
        ]
    );
    assert_eq!(confirmed.minimal, Minimal::Yes);
    assert_eq!(confirmed.longer, None);
}

#[test]
fn a_shorter_version_that_fails_makes_minimal_no_and_capture_is_filtered() {
    let main = vec![Op::Write, Op::Capture];
    let capture_only = vec![Op::Capture];
    let tried: RefCell<HashMap<Vec<Op>, usize>> = RefCell::new(HashMap::new());
    let attempt = async |candidate: &[Op]| -> anyhow::Result<Outcome> {
        let mut tried = tried.borrow_mut();
        let count = tried.entry(candidate.to_vec()).or_insert(0);
        *count += 1;
        let fails =
            candidate == main.as_slice() || (candidate == capture_only.as_slice() && *count == 1);
        Ok(if fails {
            Outcome::Failed
        } else {
            Outcome::Passed
        })
    };
    let accepted = vec![main.clone()];
    let confirmed = block_on(confirm(&accepted, attempt, true, || false)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence: main,
            failed: 5,
            of: 5,
        }
    );
    assert_eq!(
        confirmed.shorter,
        vec![Count {
            sequence: capture_only,
            failed: 1,
            of: 5,
        }]
    );
    assert_eq!(confirmed.minimal, Minimal::No);
    assert_eq!(tried.borrow().get(&vec![Op::Write]), None);
}

#[test]
fn minimal_is_unknown_when_time_runs_out() {
    let sequence = [Op::Write, Op::Capture];
    let calls = Cell::new(0);
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> {
        calls.set(calls.get() + 1);
        Ok(Outcome::Failed)
    };
    let expired = || calls.get() >= 2;
    let accepted = vec![sequence.to_vec()];
    let confirmed = block_on(confirm(&accepted, attempt, true, expired)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence: sequence.to_vec(),
            failed: 2,
            of: 2,
        }
    );
    assert_eq!(confirmed.minimal, Minimal::Unknown);
    assert!(confirmed.shorter.is_empty());
    assert_eq!(confirmed.longer, None);
    assert_eq!(calls.get(), 2);
}

#[test]
fn a_shorter_version_that_failed_makes_minimal_no_even_if_time_runs_out() {
    let main = vec![Op::Write, Op::Capture, Op::Pause];
    let calls = Cell::new(0);
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> {
        calls.set(calls.get() + 1);
        Ok(Outcome::Failed)
    };
    let expired = || calls.get() >= 10;
    let accepted = vec![main.clone()];
    let confirmed = block_on(confirm(&accepted, attempt, false, expired)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence: main,
            failed: 5,
            of: 5,
        }
    );
    assert_eq!(
        confirmed.shorter,
        vec![Count {
            sequence: vec![Op::Capture, Op::Pause],
            failed: 5,
            of: 5,
        }]
    );
    assert_eq!(confirmed.minimal, Minimal::No);
}

#[test]
fn minimal_is_unknown_when_no_shorter_version_was_tried() {
    let sequence = vec![Op::Capture];
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> { Ok(Outcome::Failed) };
    let accepted = vec![sequence.clone()];
    let confirmed = block_on(confirm(&accepted, attempt, true, || false)).expect("confirm");
    assert_eq!(
        confirmed.main,
        Count {
            sequence,
            failed: 5,
            of: 5,
        }
    );
    assert!(confirmed.shorter.is_empty());
    assert_eq!(confirmed.minimal, Minimal::Unknown);
}

#[test]
fn shrink_stops_when_time_runs_out_and_keeps_what_it_accepted() {
    let sequence = [Op::Write, Op::Write, Op::Capture];
    let calls = Cell::new(0);
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> {
        calls.set(calls.get() + 1);
        Ok(Outcome::Failed)
    };
    let expired = || calls.get() >= 1;
    let accepted = block_on(shrink(&sequence, attempt, false, expired)).expect("shrink");
    assert_eq!(
        accepted,
        vec![sequence.to_vec(), vec![Op::Write, Op::Capture]]
    );
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_broken_tool_is_passed_on() {
    let sequence = [Op::Write, Op::Capture];
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> { anyhow::bail!("pipe broke") };
    let error = block_on(shrink(&sequence, attempt, false, || false)).expect_err("broken tool");
    assert_eq!(error.to_string(), "pipe broke");

    let accepted = vec![vec![Op::Capture]];
    let attempt = async |_: &[Op]| -> anyhow::Result<Outcome> { anyhow::bail!("pipe broke") };
    let error = block_on(confirm(&accepted, attempt, true, || false)).expect_err("broken tool");
    assert_eq!(error.to_string(), "pipe broke");
}

#[test]
fn confirmed_serializes_with_kebab_case_minimal_and_field_names() {
    let confirmed = Confirmed {
        main: Count {
            sequence: vec![Op::Capture],
            failed: 3,
            of: 5,
        },
        minimal: Minimal::Yes,
        shorter: vec![Count {
            sequence: vec![Op::Write],
            failed: 0,
            of: 5,
        }],
        longer: Some(Count {
            sequence: vec![Op::Capture, Op::Capture],
            failed: 4,
            of: 5,
        }),
    };
    let json = serde_json::to_value(&confirmed).expect("serializes");
    assert_eq!(
        json,
        serde_json::json!({
            "main": {"sequence": ["capture"], "failed": 3, "of": 5},
            "minimal": "yes",
            "shorter": [{"sequence": ["write"], "failed": 0, "of": 5}],
            "longer": {"sequence": ["capture", "capture"], "failed": 4, "of": 5}
        })
    );
    for (minimal, name) in [
        (Minimal::Yes, "yes"),
        (Minimal::No, "no"),
        (Minimal::Unknown, "unknown"),
    ] {
        assert_eq!(
            serde_json::to_value(minimal).expect("serializes"),
            serde_json::json!(name)
        );
    }
}
