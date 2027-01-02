//! Unit and CLI validation tests for the SQLite WAL durability and COW isolation oracle.

use std::process::Command;

use drill::judge::Kind;
use drill::workload::{
    SqliteForkReport, SqliteLedgerRow, Workload, judge_cow_isolation, judge_sqlite_fork,
    parse_sqlite_fork_output, payload_for, sha256_hex,
};

#[test]
fn sha256_matches_nist_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

fn valid_row(tx_id: u64) -> SqliteLedgerRow {
    let payload = payload_for(tx_id);
    assert_eq!(payload.len(), 4096);
    let sha256 = sha256_hex(payload.as_bytes());
    SqliteLedgerRow {
        tx_id,
        payload_len: payload.len(),
        sha256,
        payload,
    }
}

#[test]
fn parse_and_judge_healthy_sqlite_fork() {
    let r0 = valid_row(0);
    let r1 = valid_row(1);
    let raw = format!(
        "INTEGRITY=ok\nRAM_SEQ=1\nCOW_MARKER=ORIG\nROW=0|{}|{}|{}\nROW=1|{}|{}|{}\n",
        r0.payload_len, r0.sha256, r0.payload, r1.payload_len, r1.sha256, r1.payload
    );
    let parsed = parse_sqlite_fork_output(&raw).expect("valid fork report");
    assert_eq!(parsed.integrity, "ok");
    assert_eq!(parsed.ram_seq, Some(1));
    assert_eq!(parsed.cow_marker.as_deref(), Some("ORIG"));
    assert_eq!(parsed.rows.len(), 2);
    assert!(judge_sqlite_fork(&parsed, &[0, 1], &[0, 1, 2], 1).is_none());
    assert!(judge_cow_isolation(&parsed, &[0, 1], &[0, 1, 2], 1, "fork-B").is_none());
}

#[test]
fn judge_catches_integrity_corruption_lost_write_ram_ahead_and_cow_bleed() {
    let r0 = valid_row(0);
    let r1 = valid_row(1);

    // 1. PRAGMA integrity_check failure -> WrongValue
    let bad_integrity = SqliteForkReport {
        integrity: "*** in database main *** page 3: btreeInitPage() returns error code 11".into(),
        ram_seq: Some(1),
        cow_marker: Some("ORIG".into()),
        rows: vec![r0.clone(), r1.clone()],
    };
    let finding = judge_sqlite_fork(&bad_integrity, &[0, 1], &[0, 1], 1).expect("finding");
    assert_eq!(finding.kind, Kind::WrongData);

    // 2. Corrupted payload byte -> WrongValue
    let mut bad_row = r1.clone();
    bad_row.payload.replace_range(0..1, "Z");
    let corrupted = SqliteForkReport {
        integrity: "ok".into(),
        ram_seq: Some(1),
        cow_marker: Some("ORIG".into()),
        rows: vec![r0.clone(), bad_row],
    };
    let finding = judge_sqlite_fork(&corrupted, &[0, 1], &[0, 1], 1).expect("finding");
    assert_eq!(finding.kind, Kind::WrongData);

    // 3. Missing mandatory committed tx -> LostWrite
    let lost = SqliteForkReport {
        integrity: "ok".into(),
        ram_seq: Some(0),
        cow_marker: Some("ORIG".into()),
        rows: vec![r0.clone()],
    };
    let finding = judge_sqlite_fork(&lost, &[0, 1], &[0, 1], 1).expect("finding");
    assert_eq!(finding.kind, Kind::LostWrite);

    // 4. RAM witness ahead of recovered disk WAL -> LostWrite
    let ram_ahead = SqliteForkReport {
        integrity: "ok".into(),
        ram_seq: Some(2),
        cow_marker: Some("ORIG".into()),
        rows: vec![r0.clone(), r1.clone()],
    };
    let finding = judge_sqlite_fork(&ram_ahead, &[0, 1], &[0, 1, 2], 1).expect("finding");
    assert_eq!(finding.kind, Kind::LostWrite);

    // 5. COW RAM marker bleed -> WrongValue
    let cow_ram_bleed = SqliteForkReport {
        integrity: "ok".into(),
        ram_seq: Some(1),
        cow_marker: Some("POISON_A".into()),
        rows: vec![r0.clone(), r1.clone()],
    };
    let finding = judge_cow_isolation(&cow_ram_bleed, &[0, 1], &[0, 1], 1, "fork-B").expect("cow");
    assert_eq!(finding.kind, Kind::WrongData);

    // 6. COW disk poison row bleed -> WrongValue
    let cow_disk_bleed = SqliteForkReport {
        integrity: "ok".into(),
        ram_seq: Some(1),
        cow_marker: Some("ORIG".into()),
        rows: vec![
            r0,
            r1,
            SqliteLedgerRow {
                tx_id: 999_999,
                payload_len: 6,
                sha256: "POISON".into(),
                payload: "POISON".into(),
            },
        ],
    };
    let finding = judge_cow_isolation(&cow_disk_bleed, &[0, 1], &[0, 1], 1, "fork-C").expect("cow");
    assert_eq!(finding.kind, Kind::WrongData);
}

#[test]
fn workload_display_and_cli_validation() {
    assert_eq!(Workload::Proof.to_string(), "proof");
    assert_eq!(Workload::Sqlite.to_string(), "sqlite");

    let bin = env!("CARGO_BIN_EXE_drill");

    // --check-cow without --workload sqlite -> exit 2
    let cow_proof = Command::new(bin)
        .args(["replay", "--disposable", "--check-cow", "write", "capture"])
        .output()
        .expect("drill runs");
    assert_eq!(cow_proof.status.code(), Some(2));

    // --workload sqlite + --faults -> exit 2
    let sql_faults = Command::new(bin)
        .args([
            "replay",
            "--disposable",
            "--workload",
            "sqlite",
            "--faults",
            "capture",
        ])
        .output()
        .expect("drill runs");
    assert_eq!(sql_faults.status.code(), Some(2));
}
