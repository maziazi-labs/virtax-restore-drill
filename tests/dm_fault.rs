//! Unit and CLI validation tests for kernel `dm-flakey` table parsing and `--check-gc`.

use std::process::Command;

use drill::dm_fault::{DmFault, DmTable, validate_gc_sequence};
use drill::ops::Op;

#[test]
fn dm_table_parses_stock_and_feature_lines() {
    let stock = "0 134217728 flakey /dev/loop0 0 1 0\n";
    let parsed = DmTable::parse(stock).expect("valid stock dm-flakey table");
    assert_eq!(parsed.sectors, 134_217_728);
    assert_eq!(parsed.backing_dev, "/dev/loop0");
    assert_eq!(
        parsed.healthy_table(),
        "0 134217728 flakey /dev/loop0 0 1 0"
    );
    assert_eq!(
        parsed.drop_writes_table(),
        "0 134217728 flakey /dev/loop0 0 0 1 1 drop_writes"
    );
    assert_eq!(
        parsed.error_writes_table(),
        "0 134217728 flakey /dev/loop0 0 0 1 1 error_writes"
    );

    // Kernel dmsetup output on Ubuntu 26.04 includes major:minor and default feature args.
    let kernel_out = "0 134217728 flakey 7:2 0 1 0 2 error_reads error_writes\n";
    let parsed = DmTable::parse(kernel_out).expect("valid kernel dm-flakey table");
    assert_eq!(parsed.sectors, 134_217_728);
    assert_eq!(parsed.backing_dev, "7:2");
    assert_eq!(
        parsed.drop_writes_table(),
        "0 134217728 flakey 7:2 0 0 1 1 drop_writes"
    );
}

#[test]
fn dm_table_rejects_invalid_tables() {
    assert!(DmTable::parse("").is_err());
    assert!(DmTable::parse("0 134217728 linear 7:2 0").is_err());
    assert!(DmTable::parse("0 0 flakey 7:2 0 1 0").is_err());
    assert!(DmTable::parse("0 notanumber flakey 7:2 0 1 0").is_err());
}

#[test]
fn validate_gc_sequence_requires_at_least_two_captures() {
    assert!(validate_gc_sequence(&[]).is_err());
    assert!(validate_gc_sequence(&[Op::Write, Op::Capture]).is_err());
    assert!(validate_gc_sequence(&[Op::Write, Op::Capture, Op::Write, Op::Capture]).is_ok());
    assert!(validate_gc_sequence(&[Op::Capture, Op::Capture, Op::Capture]).is_ok());
}

#[test]
fn dm_fault_display_matches_kebab_case() {
    assert_eq!(DmFault::DropWrites.to_string(), "drop-writes");
    assert_eq!(DmFault::ErrorWrites.to_string(), "error-writes");
    assert_eq!(DmFault::CorruptByte.to_string(), "corrupt-byte");
}

#[test]
fn cli_rejects_conflicting_fault_flags_and_single_capture_gc() {
    let bin = env!("CARGO_BIN_EXE_drill");

    let conflict = Command::new(bin)
        .args([
            "replay",
            "--disposable",
            "--faults",
            "--dm-fault",
            "drop-writes",
            "capture",
        ])
        .output()
        .expect("drill runs");
    assert_eq!(conflict.status.code(), Some(2));

    let single_gc = Command::new(bin)
        .args(["replay", "--disposable", "--check-gc", "write", "capture"])
        .output()
        .expect("drill runs");
    assert_eq!(single_gc.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&single_gc.stderr);
    assert!(
        stderr.contains("at least 2 capture"),
        "expected GC validation message, got: {stderr}"
    );
}
