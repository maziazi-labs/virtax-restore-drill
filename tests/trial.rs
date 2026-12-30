//! One trial on a made-up cluster: outcomes, errors, findings and the seven steps of `docs/HANDOFF.md`.

use drill::cluster::Witness;
use drill::judge::{Finding, Kind};
use drill::ops::Op;
use drill::trial::{Outcome, PointSeen, Refusal, Trial, trial};
use made_up::{MadeUp, Step, block_on};

mod made_up;

fn run(cluster: &MadeUp, sequence: &[Op]) -> anyhow::Result<Trial> {
    block_on(trial(cluster, sequence))
}

#[test]
fn clean_runs_first_and_leftover_is_recorded() {
    let cluster = MadeUp::new().leftover(2);
    let result = run(&cluster, &[Op::Write]).expect("trial succeeded");
    assert_eq!(cluster.cleans(), 1);
    assert_eq!(result.leftover, 2);
    assert!(result.started);
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(result.seconds >= 0.0);
}

#[test]
fn a_refused_capture_gives_refused_not_passed() {
    let cluster = MadeUp::new().step(1, Step::Refused("no room for a point".into()));
    let result = run(&cluster, &[Op::Write, Op::Capture, Op::Write]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Refused);
    assert_eq!(
        result.refused,
        [Refusal {
            step: 1,
            op: Op::Capture,
            said: "no room for a point".into(),
        }]
    );
    assert!(result.findings.is_empty());
    assert!(result.points.is_empty());
    assert_eq!(
        cluster.step_calls(),
        3,
        "refused does not stop the sequence"
    );
}

#[test]
fn a_point_that_says_failed_gives_refused() {
    let cluster = MadeUp::new().point(0, drill::cluster::Look::Failed("point failed".into()));
    let result = run(&cluster, &[Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Refused);
    assert!(result.findings.is_empty());
    assert_eq!(
        result.points,
        [PointSeen {
            step: 0,
            state: "failed".into()
        }]
    );
    assert!(result.unclear.is_empty());
}

#[test]
fn unclear_never_becomes_passed_and_wins_over_refused() {
    let cluster = MadeUp::new()
        .step(0, Step::Refused("busy".into()))
        .point(0, drill::cluster::Look::Unclear("api down".into()));
    let result = run(&cluster, &[Op::Capture, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Unclear);
    assert_eq!(result.refused.len(), 1);
    assert_eq!(result.unclear, ["api down"]);
    assert!(result.findings.is_empty());
    assert_eq!(
        result.points,
        [PointSeen {
            step: 1,
            state: "unclear".into()
        }]
    );
}

#[test]
fn an_unclear_operation_stops_the_sequence_and_wins_over_refused() {
    let cluster = MadeUp::new()
        .step(0, Step::Refused("busy".into()))
        .step(1, Step::Unclear("no capacity".into()));
    let result = run(&cluster, &[Op::Write, Op::Write, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Unclear);
    assert_eq!(result.refused.len(), 1);
    assert_eq!(result.unclear, ["no capacity"]);
    assert!(result.findings.is_empty());
    assert_eq!(cluster.step_calls(), 2);
}

#[test]
fn no_source_machine_gives_started_false() {
    let cluster = MadeUp::new().start(Step::Unclear("no room".into()));
    let result = run(&cluster, &[Op::Write, Op::Capture]).expect("trial succeeded");
    assert!(!result.started);
    assert_eq!(result.outcome, Outcome::Unclear);
    assert_eq!(result.unclear, ["no room"]);
    assert_eq!(cluster.step_calls(), 0);
}

#[test]
fn broken_is_passed_on_and_is_not_a_result() {
    let cluster = MadeUp::new().step(0, Step::Broken("pipe broke".into()));
    let error = run(&cluster, &[Op::Write, Op::Capture]).expect_err("broken tool");
    assert_eq!(error.to_string(), "pipe broke");

    let cluster = MadeUp::new().start(Step::Broken("cluster broke".into()));
    let error = run(&cluster, &[Op::Write]).expect_err("broken tool");
    assert_eq!(error.to_string(), "cluster broke");

    let cluster = MadeUp::new().read_step(Step::Broken("read broke".into()));
    let error = run(&cluster, &[Op::Capture]).expect_err("broken tool");
    assert_eq!(error.to_string(), "read broke");
}

#[test]
fn stuck_lost_and_unclear_from_read_are_judged_at_the_sequence_length() {
    let sequence = [Op::Capture];
    for (fault, kind) in [
        (Step::Stuck("no answer".into()), Some(Kind::Stuck)),
        (Step::Lost("machine gone".into()), Some(Kind::SourceLost)),
        (Step::Unclear("no room".into()), None),
    ] {
        let cluster = MadeUp::new().read_step(fault);
        let result = run(&cluster, &sequence).expect("trial succeeded");
        match kind {
            Some(kind) => {
                assert_eq!(result.outcome, Outcome::Failed);
                assert_eq!(result.findings.len(), 1, "{kind:?}");
                assert_eq!(result.findings[0].kind, kind);
                assert_eq!(result.findings[0].step, sequence.len());
                assert!(result.unclear.is_empty());
            }
            None => {
                assert_eq!(result.outcome, Outcome::Unclear);
                assert!(result.findings.is_empty());
                assert_eq!(result.unclear.len(), 1);
            }
        }
    }
}

#[test]
fn stuck_lost_and_unclear_stop_the_sequence_but_refused_does_not() {
    for (fault, kind) in [
        (Step::Stuck("no answer".into()), Some(Kind::Stuck)),
        (Step::Lost("machine gone".into()), Some(Kind::SourceLost)),
        (Step::Unclear("no room".into()), None),
    ] {
        let cluster = MadeUp::new().step(0, fault);
        let result = run(&cluster, &[Op::Write, Op::Capture]).expect("trial succeeded");
        assert_eq!(cluster.step_calls(), 1, "{kind:?}");
        match kind {
            Some(kind) => {
                assert_eq!(result.outcome, Outcome::Failed);
                assert_eq!(result.findings.len(), 1);
                assert_eq!(result.findings[0].kind, kind);
                assert_eq!(result.findings[0].step, 0);
                assert!(result.unclear.is_empty());
            }
            None => {
                assert_eq!(result.outcome, Outcome::Unclear);
                assert!(result.findings.is_empty());
                assert_eq!(result.unclear.len(), 1);
            }
        }
    }
}

#[test]
fn points_are_judged_with_the_writes_before_their_capture() {
    let cluster = MadeUp::new().point(
        1,
        drill::cluster::Look::Runs(Witness {
            memory: vec![0, 1, 2],
            disk: vec![0, 1],
            blocks: Vec::new(),
        }),
    );
    let result =
        run(&cluster, &[Op::Write, Op::Capture, Op::Write, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(
        result.findings,
        [Finding {
            kind: Kind::WrongData,
            step: 3,
            reason: "a completed number is not on disk".into(),
        }]
    );
    assert_eq!(
        result.points,
        [
            PointSeen {
                step: 1,
                state: "runs".into()
            },
            PointSeen {
                step: 3,
                state: "runs".into()
            },
        ]
    );
}

#[test]
fn a_point_may_hold_a_write_asked_later_in_the_sequence() {
    let cluster = MadeUp::new().point(
        0,
        drill::cluster::Look::Runs(Witness {
            memory: vec![0, 1],
            disk: vec![0, 1],
            blocks: Vec::new(),
        }),
    );
    let result = run(&cluster, &[Op::Capture, Op::Write]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(result.findings.is_empty());
    assert_eq!(
        result.points,
        [PointSeen {
            step: 0,
            state: "runs".into()
        }]
    );
}

#[test]
fn dead_and_stuck_looks_become_findings() {
    let cluster = MadeUp::new()
        .point(0, drill::cluster::Look::Dead("mch_abc has 5 of 4".into()))
        .point(1, drill::cluster::Look::Stuck("no answer".into()));
    let result = run(&cluster, &[Op::Capture, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(
        result.findings,
        [
            Finding {
                kind: Kind::DeadPoint,
                step: 0,
                reason: "mch_abc has 5 of 4".into()
            },
            Finding {
                kind: Kind::Stuck,
                step: 1,
                reason: "no answer".into()
            },
        ]
    );
    assert_eq!(
        result.points,
        [
            PointSeen {
                step: 0,
                state: "dead".into()
            },
            PointSeen {
                step: 1,
                state: "stuck".into()
            },
        ]
    );
}

#[test]
fn r4_source_lost_from_the_last_witness_uses_the_sequence_length_as_step() {
    let cluster = MadeUp::new().source_witness(Witness {
        memory: vec![0, 1],
        disk: vec![0],
        blocks: Vec::new(),
    });
    let result = run(&cluster, &[Op::Write, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(
        result.findings,
        [Finding {
            kind: Kind::SourceLost,
            step: 2,
            reason: "a completed number is not on disk".into(),
        }]
    );
}

#[test]
fn a_slow_hibernate_is_noted() {
    let cluster = MadeUp::new().step(0, Step::Slow);
    let result = run(&cluster, &[Op::Hibernate, Op::Capture]).expect("trial succeeded");
    assert_eq!(result.outcome, Outcome::Passed);
    assert_eq!(result.slow, [0]);
}

#[test]
fn a_fault_that_comes_only_sometimes_is_seen_in_some_trials() {
    let mut failed = 0;
    let mut passed = 0;
    for seed in 1..=10 {
        let cluster = MadeUp::with_seed(seed).sometimes(Step::Lost("gone".into()), 0.4);
        match run(&cluster, &[Op::Capture])
            .expect("trial succeeded")
            .outcome
        {
            Outcome::Failed => failed += 1,
            Outcome::Passed => passed += 1,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    assert!(failed > 0, "the bug never showed");
    assert!(passed > 0, "the bug always showed");
}

#[test]
fn a_trial_serializes_with_kebab_case_outcomes_and_op_names() {
    let cluster = MadeUp::new().point(0, drill::cluster::Look::Dead("gone".into()));
    let result = run(&cluster, &[Op::Write, Op::Capture]).expect("trial succeeded");
    let json = serde_json::to_value(&result).expect("serializes");
    assert_eq!(json["sequence"], serde_json::json!(["write", "capture"]));
    assert_eq!(json["outcome"], "failed");
    assert_eq!(json["findings"][0]["kind"], "dead-point");
    assert_eq!(json["points"][0]["state"], "dead");
}
