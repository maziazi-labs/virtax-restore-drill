//! The rules for a finding, against the conditions of `docs/HANDOFF.md` and `spike/search.ts`.

use drill::cluster::{Look, Witness};
use drill::judge::{Finding, Kind, judge, signature, wrong_with};

fn witness(memory: &[u64], disk: &[u64]) -> Witness {
    Witness {
        memory: memory.to_vec(),
        disk: disk.to_vec(),
    }
}

fn wrong(look: &Look, completed: &[u64], asked: &[u64], step: usize) -> Option<Finding> {
    judge(look, completed, asked, step)
}

#[test]
fn the_first_write_is_lost_and_the_second_one_is_there() {
    // Two completed writes, 0 and 1, were asked for; the fork still holds only 0.
    let seen = Look::Runs(witness(&[0], &[0]));
    let finding = wrong(&seen, &[0, 1], &[0, 1], 2).expect("wrong data");
    assert_eq!(finding.kind, Kind::WrongData);
    assert_eq!(finding.step, 2);
    assert!(
        !finding.reason.chars().any(|c| c.is_ascii_digit()),
        "{}",
        finding.reason
    );
}

#[test]
fn a_number_is_in_memory_and_not_on_disk() {
    let seen = Look::Runs(witness(&[0, 1], &[0]));
    let finding = wrong(&seen, &[0, 1], &[0, 1], 1).expect("wrong data");
    assert_eq!(finding.kind, Kind::WrongData);
    assert!(
        !finding.reason.chars().any(|c| c.is_ascii_digit()),
        "{}",
        finding.reason
    );
    // The direct question too.
    assert!(wrong_with(&witness(&[0, 1], &[0]), &[0, 1], &[0, 1]).is_some());
}

#[test]
fn a_write_that_failed_and_is_there_anyway_is_no_finding() {
    // 0 was completed, 1 was asked for but its write failed; the fork holds both.
    let seen = Look::Runs(witness(&[0, 1], &[0, 1]));
    assert_eq!(wrong(&seen, &[0], &[0, 1], 1), None);
    // And it may be absent.
    let absent = Look::Runs(witness(&[0], &[0]));
    assert_eq!(wrong(&absent, &[0], &[0, 1], 1), None);
}

#[test]
fn a_number_that_nobody_asked_for_is_wrong_data() {
    let seen = Look::Runs(witness(&[0, 1, 2], &[0, 1, 2]));
    let finding = wrong(&seen, &[0, 1], &[0, 1], 2).expect("wrong data");
    assert_eq!(finding.kind, Kind::WrongData);
    assert!(
        !finding.reason.chars().any(|c| c.is_ascii_digit()),
        "{}",
        finding.reason
    );
    // On disk only is also never asked for.
    let disk = Look::Runs(witness(&[0], &[0, 9]));
    assert!(wrong(&disk, &[0], &[0], 1).is_some());
}

#[test]
fn two_losses_of_different_size_have_the_same_signature() {
    let one = Finding {
        kind: Kind::WrongData,
        step: 3,
        reason: "has write 1, not 1 to 2".into(),
    };
    let two = Finding {
        kind: Kind::WrongData,
        step: 7,
        reason: "has write 12, not 1 to 40".into(),
    };
    assert_eq!(signature(&one), signature(&two));
    // The kind is part of the signature.
    let other = Finding {
        kind: Kind::DeadPoint,
        ..one.clone()
    };
    assert_ne!(signature(&one), signature(&other));
}

#[test]
fn a_failed_or_unclear_look_is_not_a_finding() {
    assert_eq!(wrong(&Look::Failed("x".into()), &[0], &[0], 1), None);
    assert_eq!(wrong(&Look::Unclear("no room".into()), &[0], &[0], 1), None);
}

#[test]
fn a_dead_point_and_a_stuck_look_are_findings_with_their_reason() {
    let dead = wrong(
        &Look::Dead("the state has 6 devices where the machine has 5".into()),
        &[],
        &[],
        2,
    )
    .expect("dead point");
    assert_eq!(dead.kind, Kind::DeadPoint);
    assert_eq!(dead.step, 2);
    assert_eq!(
        dead.reason,
        "the state has 6 devices where the machine has 5"
    );
    let stuck = wrong(&Look::Stuck("waiting".into()), &[], &[], 0).expect("stuck");
    assert_eq!(stuck.kind, Kind::Stuck);
    assert_eq!(stuck.reason, "waiting");
}

#[test]
fn the_signature_leaves_out_ids_and_numbers_as_the_spike_does() {
    let at = |kind, reason: &str| {
        signature(&Finding {
            kind,
            step: 0,
            reason: reason.into(),
        })
    };
    assert_eq!(
        at(Kind::DeadPoint, "mch_4e2d has 6 of 5"),
        at(Kind::DeadPoint, "mch_9a1c has 7 of 5")
    );
    assert_eq!(
        at(Kind::DeadPoint, "mch_4e2d has 6 of 5"),
        "dead-point: ID has N of N"
    );
    assert_eq!(
        at(Kind::WrongData, "has write 1, not 1 to 2"),
        "wrong-data: has write N, not N to N"
    );
    assert_eq!(at(Kind::Stuck, "no reason"), "stuck: no reason");
    // An ID is exactly three lowercase letters, an underscore, and then letters or digits.
    assert_eq!(at(Kind::Stuck, "xabc_def"), "stuck: xabc_def");
    assert_eq!(at(Kind::Stuck, "abc_def_"), "stuck: abc_def_");
    assert_eq!(at(Kind::Stuck, "abc_def-12"), "stuck: ID-N");
}

#[test]
fn findings_serialize_with_kebab_case_kinds_and_their_field_names() {
    let finding = Finding {
        kind: Kind::DeadPoint,
        step: 3,
        reason: "no devices".into(),
    };
    let json = serde_json::to_value(&finding).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({"kind": "dead-point", "step": 3, "reason": "no devices"})
    );
    for (kind, name) in [
        (Kind::DeadPoint, "dead-point"),
        (Kind::WrongData, "wrong-data"),
        (Kind::Stuck, "stuck"),
        (Kind::SourceLost, "source-lost"),
    ] {
        assert_eq!(kind.as_str(), name);
        assert_eq!(
            serde_json::to_value(kind).expect("serialize"),
            serde_json::json!(name)
        );
    }
}

#[test]
fn a_duplicate_number_counts_once() {
    // A number may appear twice, in memory and on disk, and that is not a problem.
    let seen = Look::Runs(witness(&[0, 0, 1], &[0, 0, 1]));
    assert_eq!(wrong(&seen, &[0, 1], &[0, 1], 2), None);
}

#[test]
fn the_signature_matches_the_spike() {
    let at = |kind, reason: &str| {
        signature(&Finding {
            kind,
            step: 0,
            reason: reason.into(),
        })
    };
    // Generated by `signature` of spike/search.ts.
    let cases: &[(Kind, &str, &str)] = &[
        (
            Kind::DeadPoint,
            "mch_4e2d has 6 of 5",
            "dead-point: ID has N of N",
        ),
        (
            Kind::DeadPoint,
            "the point pnt_Ab12 was not ready in 120 s",
            "dead-point: the point ID was not ready in N s",
        ),
        (Kind::DeadPoint, "no reason", "dead-point: no reason"),
        (Kind::Stuck, "abc_def-12", "stuck: ID-N"),
        (Kind::Stuck, "xabc_def", "stuck: xabc_def"),
        (Kind::Stuck, "abc_def_", "stuck: abc_def_"),
        (Kind::Stuck, "abc_def_ghi", "stuck: abc_def_ghi"),
        (Kind::Stuck, "abcd_def", "stuck: abcd_def"),
        (Kind::Stuck, "abc_123", "stuck: ID"),
        (Kind::Stuck, "abc_", "stuck: abc_"),
        (Kind::Stuck, "abc_def_12_x", "stuck: abc_def_N_x"),
        (Kind::Stuck, "404 abc_def 42", "stuck: N ID N"),
        (Kind::Stuck, "ABC_def 1", "stuck: ABC_def N"),
        (Kind::Stuck, "abc-def 2", "stuck: abc-def N"),
        (Kind::Stuck, "abc_Def 3", "stuck: ID N"),
        (
            Kind::Stuck,
            "work_1234 abc_def9 mch_01 99ms",
            "stuck: work_N ID ID Nms",
        ),
        (Kind::Stuck, "é abc_def é", "stuck: é ID é"),
        (Kind::Stuck, "abc_defé", "stuck: IDé"),
        (Kind::Stuck, "abc_é", "stuck: abc_é"),
        (Kind::Stuck, "_abc_def", "stuck: _abc_def"),
        (Kind::Stuck, "a_bc_def", "stuck: a_bc_def"),
        (Kind::Stuck, "abc_def__ghi", "stuck: abc_def__ghi"),
        (Kind::Stuck, "abc_def.gpt", "stuck: ID.gpt"),
        (
            Kind::Stuck,
            "line\nbreak abc_def\nend",
            "stuck: line\nbreak ID\nend",
        ),
        (
            Kind::WrongData,
            "has write 12, not 1 to 40",
            "wrong-data: has write N, not N to N",
        ),
        (Kind::WrongData, "", "wrong-data: "),
        (
            Kind::SourceLost,
            "mch_4e2d is gone after 61 s",
            "source-lost: ID is gone after N s",
        ),
    ];
    for (kind, reason, expected) in cases {
        assert_eq!(at(*kind, reason), *expected, "{reason:?}");
    }
}
