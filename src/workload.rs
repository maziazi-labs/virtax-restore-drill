//! SQLite 3 WAL durability and copy-on-write (COW) isolation oracle (`--workload sqlite`, `--check-cow`).
//!
//! Uses `docker.io/library/alpine:3.21` (`uid=0`, ext4 rootfs, `apk add --no-cache sqlite`), a detached
//! `setsid sqlite3` daemon controlled over named FIFOs with `.once` output flushing, and strict
//! anti-false-pass fork verification (`pkill -9 sqlite3` + `drop_caches` with NO `sync` before
//! opening a fresh `sqlite3` process to force real WAL recovery).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use clap::ValueEnum;
use serde_json::Value;

use crate::cluster::{Look, Trouble};
use crate::dm_fault::{
    DmFault, DmFaultGuard, DmTable, apply_table, corrupt_one_pool_byte, discover_dm_table,
    xfstests_purge_and_remount,
};
use crate::judge::{Finding, Kind};
use crate::ops::Op;
use crate::trial::{Outcome, PointSeen, Refusal, Trial};
use crate::virtax::{ForkOptions, Started, with_fork};
use crate::vx::{inside, vx};

const DEFAULT_SQLITE_IMAGE: &str = "docker.io/library/alpine:3.21";
const SQL_PREFIX: &str = "drill-sql-";
const MAKE_LIMIT: Duration = Duration::from_secs(120);
const OP_LIMIT: Duration = Duration::from_secs(60);
const EXEC_LIMIT: Duration = Duration::from_secs(45);
const APK_LIMIT: Duration = Duration::from_secs(90);
const PAUSE_DURATION: Duration = Duration::from_secs(5);
const SETTLE_DURATION: Duration = Duration::from_secs(3);
const DROP_KILL_DELAY: Duration = Duration::from_millis(300);
const PAYLOAD_BYTES: usize = 4096;
const POISON_TX_ID: u64 = 999_999;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Guest workload used by `drill replay --workload`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Workload {
    /// Default BusyBox `/proof` + tmpfs `/witness/value` witness.
    Proof,
    /// Real SQLite 3 WAL ledger (`PRAGMA synchronous=FULL`, 4096B SHA-256 rows) on Alpine 3.21.
    Sqlite,
}

impl Workload {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proof => "proof",
            Self::Sqlite => "sqlite",
        }
    }
}

impl fmt::Display for Workload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One row read back from `ledger` after WAL recovery in a fork.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteLedgerRow {
    pub tx_id: u64,
    pub payload_len: usize,
    pub sha256: String,
    pub payload: String,
}

/// Parsed recovery report from a SQLite fork.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteForkReport {
    pub integrity: String,
    pub ram_seq: Option<u64>,
    pub cow_marker: Option<String>,
    pub rows: Vec<SqliteLedgerRow>,
}

/// Pure-Rust FIPS 180-4 SHA-256 hex digest (zero `unsafe`, zero external crates).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (idx, word) in w.iter_mut().take(16).enumerate() {
            let base = idx * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        use fmt::Write as _;
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

/// Deterministic 4096-byte ASCII payload for transaction `tx_id` (spans a full 4 KiB SQLite page).
pub fn payload_for(tx_id: u64) -> String {
    let chunk = format!("TX{tx_id:014x}");
    let mut out = String::with_capacity(PAYLOAD_BYTES);
    while out.len() < PAYLOAD_BYTES {
        out.push_str(&chunk);
    }
    out.truncate(PAYLOAD_BYTES);
    out
}

/// Parses the structured output emitted by the SQLite fork verification command.
pub fn parse_sqlite_fork_output(stdout: &str) -> Result<SqliteForkReport, String> {
    let mut integrity: Option<String> = None;
    let mut ram_seq: Option<u64> = None;
    let mut cow_marker: Option<String> = None;
    let mut rows = Vec::new();

    for raw in stdout.lines() {
        let line = raw.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("INTEGRITY=") {
            integrity = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("RAM_SEQ=") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                let parsed = trimmed
                    .parse::<u64>()
                    .map_err(|err| format!("invalid RAM_SEQ '{trimmed}': {err}"))?;
                ram_seq = Some(parsed);
            }
        } else if let Some(rest) = line.strip_prefix("COW_MARKER=") {
            cow_marker = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("ROW=") {
            let mut parts = rest.splitn(4, '|');
            let tx_str = parts
                .next()
                .ok_or_else(|| format!("malformed ROW line (missing tx_id): {line}"))?;
            let len_str = parts
                .next()
                .ok_or_else(|| format!("malformed ROW line (missing len): {line}"))?;
            let sha = parts
                .next()
                .ok_or_else(|| format!("malformed ROW line (missing sha256): {line}"))?;
            let payload = parts
                .next()
                .ok_or_else(|| format!("malformed ROW line (missing payload): {line}"))?;
            let tx_id = tx_str
                .parse::<u64>()
                .map_err(|err| format!("invalid tx_id '{tx_str}': {err}"))?;
            let payload_len = len_str
                .parse::<usize>()
                .map_err(|err| format!("invalid payload_len '{len_str}': {err}"))?;
            rows.push(SqliteLedgerRow {
                tx_id,
                payload_len,
                sha256: sha.to_owned(),
                payload: payload.to_owned(),
            });
        }
    }

    let integrity = integrity.ok_or_else(|| "missing INTEGRITY= line in fork output".to_owned())?;
    Ok(SqliteForkReport {
        integrity,
        ram_seq,
        cow_marker,
        rows,
    })
}

/// Judges a recovered SQLite WAL fork against committed transactions, checksums, contiguity,
/// and RAM-vs-disk monotonicity.
pub fn judge_sqlite_fork(
    report: &SqliteForkReport,
    mandatory_committed: &[u64],
    asked: &[u64],
    step: usize,
) -> Option<Finding> {
    if report.integrity != "ok" {
        return Some(Finding {
            kind: Kind::WrongData,
            step,
            reason: format!("sqlite PRAGMA integrity_check failed: {}", report.integrity),
        });
    }

    let asked_set: BTreeSet<u64> = asked.iter().copied().collect();
    let mut by_id: BTreeMap<u64, &SqliteLedgerRow> = BTreeMap::new();
    for row in &report.rows {
        if !asked_set.contains(&row.tx_id) {
            return Some(Finding {
                kind: Kind::WrongData,
                step,
                reason: format!("sqlite ledger holds unasked tx_id {}", row.tx_id),
            });
        }
        let expected_payload = payload_for(row.tx_id);
        let expected_sha = sha256_hex(expected_payload.as_bytes());
        if row.payload_len != PAYLOAD_BYTES
            || row.payload != expected_payload
            || row.sha256 != expected_sha
        {
            return Some(Finding {
                kind: Kind::WrongData,
                step,
                reason: format!(
                    "sqlite ledger row {} failed 4096B SHA-256 verification",
                    row.tx_id
                ),
            });
        }
        by_id.insert(row.tx_id, row);
    }

    for &tx_id in mandatory_committed {
        if !by_id.contains_key(&tx_id) {
            return Some(Finding {
                kind: Kind::LostWrite,
                step,
                reason: format!("sqlite ledger lost committed tx_id {tx_id}"),
            });
        }
    }

    if let Some(&max_disk) = by_id.keys().next_back() {
        for expected in 0..=max_disk {
            if asked_set.contains(&expected) && !by_id.contains_key(&expected) {
                return Some(Finding {
                    kind: Kind::LostWrite,
                    step,
                    reason: format!(
                        "sqlite ledger has gap at tx_id {expected} below max {max_disk}"
                    ),
                });
            }
        }
        if let Some(ram) = report.ram_seq
            && ram > max_disk
        {
            return Some(Finding {
                kind: Kind::LostWrite,
                step,
                reason: format!(
                    "sqlite RAM witness saw committed tx_id {ram} missing from recovered disk WAL (max {max_disk})"
                ),
            });
        }
    } else if let Some(ram) = report.ram_seq {
        return Some(Finding {
            kind: Kind::LostWrite,
            step,
            reason: format!(
                "sqlite RAM witness saw committed tx_id {ram} but recovered disk ledger is empty"
            ),
        });
    }

    None
}

/// Verifies a COW sibling/fresh fork saw neither the poison transaction nor the poisoned RAM marker.
pub fn judge_cow_isolation(
    report: &SqliteForkReport,
    mandatory_committed: &[u64],
    asked: &[u64],
    step: usize,
    label: &str,
) -> Option<Finding> {
    if report.cow_marker.as_deref() != Some("ORIG") {
        return Some(Finding {
            kind: Kind::WrongData,
            step,
            reason: format!(
                "COW RAM isolation breach on {label}: expected cow_marker=ORIG, got {:?}",
                report.cow_marker
            ),
        });
    }
    if report.rows.iter().any(|row| row.tx_id == POISON_TX_ID) {
        return Some(Finding {
            kind: Kind::WrongData,
            step,
            reason: format!(
                "COW disk isolation breach on {label}: sibling fork observed poison tx_id {POISON_TX_ID}"
            ),
        });
    }
    judge_sqlite_fork(report, mandatory_committed, asked, step)
}

fn new_name(tag: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{SQL_PREFIX}{tag}-{}-{millis}-{seq}", std::process::id())
}

fn id_of(text: &str, what: &str) -> Result<String, Trouble> {
    let value: Value = serde_json::from_str(text).map_err(|err| {
        Trouble::Broken(
            anyhow::Error::new(err).context(format!("{what} did not print JSON: {}", text.trim())),
        )
    })?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Trouble::Broken(anyhow::anyhow!("{what} printed no id: {}", text.trim())))
}

/// Runs one trial of `drill replay --workload sqlite`, optionally combined with `--dm-fault`,
/// `--check-gc`, and/or `--check-cow`.
pub async fn run_sqlite_trial(
    sequence: &[Op],
    dm_fault: Option<DmFault>,
    check_gc: bool,
    check_cow: bool,
) -> anyhow::Result<Trial> {
    let began = Instant::now();
    let dm_table = match dm_fault {
        Some(DmFault::DropWrites | DmFault::ErrorWrites) => Some(discover_dm_table().await?),
        Some(DmFault::CorruptByte) | None => None,
    };

    let leftover = cleanup_prefix(SQL_PREFIX).await?;
    let mut result = Trial {
        sequence: sequence.to_vec(),
        outcome: Outcome::Unclear,
        findings: Vec::new(),
        refused: Vec::new(),
        points: Vec::new(),
        unclear: Vec::new(),
        slow: Vec::new(),
        started: false,
        leftover,
        seconds: 0.0,
        faults: false,
        dm_fault: dm_fault.map(|mode| mode.as_str().to_owned()),
        workload: Some(Workload::Sqlite.as_str().to_owned()),
        check_gc,
        check_cow,
    };

    let run = execute_sqlite_trial(
        sequence,
        dm_fault,
        dm_table.as_ref(),
        check_gc,
        check_cow,
        &mut result,
    )
    .await;
    let _ = cleanup_prefix(SQL_PREFIX).await;
    run?;

    result.outcome = if !result.findings.is_empty() {
        Outcome::Failed
    } else if !result.unclear.is_empty() {
        Outcome::Unclear
    } else if !result.refused.is_empty()
        || result.points.iter().any(|point| point.state == "failed")
    {
        Outcome::Refused
    } else {
        Outcome::Passed
    };
    result.seconds = began.elapsed().as_secs_f64();
    Ok(result)
}

async fn execute_sqlite_trial(
    sequence: &[Op],
    dm_fault: Option<DmFault>,
    dm_table: Option<&DmTable>,
    check_gc: bool,
    check_cow: bool,
    result: &mut Trial,
) -> anyhow::Result<()> {
    let image = env::var("SQLITE_IMAGE").unwrap_or_else(|_| DEFAULT_SQLITE_IMAGE.to_owned());
    let net_name = new_name("net");
    let iso_name = new_name("iso");
    let img_name = new_name("img");
    let boot_name = new_name("boot");
    let extra_name = new_name("extra");
    let mch_name = new_name("src");

    let net = match create_network(&net_name).await {
        Ok(id) => id,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    let isolated = match create_network(&iso_name).await {
        Ok(id) => id,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    let img = match create_image_disk(&image, &img_name).await {
        Ok(id) => id,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    let boot = match copy_disk(&img, &boot_name).await {
        Ok(id) => id,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    let extra = match create_extra_disk(&extra_name).await {
        Ok(id) => id,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };

    let init_cmd = "mkdir -p /witness /data /run && mount -t tmpfs tmpfs /witness && echo ORIG >/witness/cow_marker; sleep 999999";
    let mch_json = match vx(
        &[
            "machine",
            "create",
            &boot,
            "--name",
            &mch_name,
            "--net",
            &format!("eth0={net}"),
            "--memory",
            "256M",
            "--wait",
            "--json",
            "--",
            "sh",
            "-c",
            init_cmd,
        ],
        MAKE_LIMIT,
    )
    .await
    {
        Ok(text) => text,
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    let source = id_of(&mch_json, "vx machine create")?;
    result.started = true;

    // Install sqlite3 and start the detached FIFO WAL daemon inside the Alpine guest.
    if let Err(trouble) = init_sqlite_daemon(&source).await {
        match trouble {
            Trouble::Broken(err) => return Err(err),
            other => {
                result.unclear.push(other.to_string());
                return Ok(());
            }
        }
    }

    // Baseline transaction 0 (mirrors `/proof`'s initial 0 write).
    let mut asked = vec![0u64];
    let mut committed = Vec::new();
    match commit_sqlite_tx(&source, 0).await {
        Ok(()) => committed.push(0),
        Err(Trouble::Broken(err)) => return Err(err),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    }
    tokio::time::sleep(SETTLE_DURATION).await;

    let last_capture_step = sequence.iter().rposition(|&op| op == Op::Capture);
    let mut next_tx = 1u64;
    let mut point_idx = 0usize;
    let mut captures: Vec<(usize, String, Vec<u64>)> = Vec::new();

    for (step, &op) in sequence.iter().enumerate() {
        let inject_here = !check_gc
            && Some(step) == last_capture_step
            && matches!(dm_fault, Some(DmFault::DropWrites | DmFault::ErrorWrites));

        let answer: Result<(), Trouble> = if inject_here {
            let mode = dm_fault.context("dm_fault checked above")?;
            let table = dm_table.context("dm_table discovered for dm_fault")?;
            let mut guard = DmFaultGuard::new(table.clone());
            let target_table = match mode {
                DmFault::DropWrites => table.drop_writes_table(),
                DmFault::ErrorWrites => table.error_writes_table(),
                DmFault::CorruptByte => table.healthy_table(),
            };
            apply_table(&target_table).await?;
            let cap_res = capture_point(&source, &mch_name, point_idx).await;
            point_idx += 1;
            if mode == DmFault::DropWrites {
                tokio::time::sleep(DROP_KILL_DELAY).await;
            }
            let recovered = xfstests_purge_and_remount(table, mode, &mut guard).await?;
            if !recovered {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step,
                    reason:
                        "virtax-storage/worker failed to recover within 30s after dm-flakey fault"
                            .to_owned(),
                });
                return Ok(());
            }
            match cap_res {
                Ok(point) => {
                    captures.push((step, point, committed.clone()));
                    Ok(())
                }
                Err(trouble) => Err(trouble),
            }
        } else {
            match op {
                Op::Write => {
                    let tx_id = next_tx;
                    next_tx += 1;
                    asked.push(tx_id);
                    commit_sqlite_tx(&source, tx_id)
                        .await
                        .map(|()| committed.push(tx_id))
                }
                Op::Capture => {
                    let cap_res = capture_point(&source, &mch_name, point_idx).await;
                    point_idx += 1;
                    match cap_res {
                        Ok(point) => {
                            captures.push((step, point, committed.clone()));
                            Ok(())
                        }
                        Err(trouble) => Err(trouble),
                    }
                }
                Op::Plug => vx(
                    &["machine", "plug", &source, "block", "extra", &extra],
                    OP_LIMIT,
                )
                .await
                .map(|_| ()),
                Op::Unplug => vx(&["machine", "unplug", &source, "extra"], OP_LIMIT)
                    .await
                    .map(|_| ()),
                Op::Hibernate => {
                    vx(&["machine", "hibernate", &source, "--wait"], OP_LIMIT).await?;
                    let woke = Instant::now();
                    vx(&["machine", "wake", &source, "--wait"], OP_LIMIT).await?;
                    if woke.elapsed() > Duration::from_secs(60) {
                        result.slow.push(step);
                    }
                    Ok(())
                }
                Op::Pause => {
                    tokio::time::sleep(PAUSE_DURATION).await;
                    Ok(())
                }
                Op::Crash => Err(Trouble::Broken(anyhow::anyhow!(
                    "crash is only an operation of replay --faults"
                ))),
            }
        };

        match answer {
            Ok(()) => {}
            Err(Trouble::Refused(said)) => result.refused.push(Refusal { step, op, said }),
            Err(Trouble::Stuck(reason)) => {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step,
                    reason,
                });
                return Ok(());
            }
            Err(Trouble::Lost(reason)) => {
                result.findings.push(Finding {
                    kind: Kind::SourceLost,
                    step,
                    reason,
                });
                return Ok(());
            }
            Err(Trouble::Unclear(reason)) => {
                result.unclear.push(reason);
                return Ok(());
            }
            Err(Trouble::Broken(err)) => return Err(err),
        }
    }

    // Optional snapshot-chain GC (`--check-gc`).
    if check_gc && captures.len() >= 2 {
        for (_, point, _) in &captures {
            let _ = vx(&["point", "wait", point], MAKE_LIMIT).await;
        }
        let (_, p1, _) = captures.remove(0);
        let gc_step = sequence.len();
        if let (Some(mode @ (DmFault::DropWrites | DmFault::ErrorWrites)), Some(table)) =
            (dm_fault, dm_table)
        {
            let mut guard = DmFaultGuard::new(table.clone());
            let target_table = match mode {
                DmFault::DropWrites => table.drop_writes_table(),
                DmFault::ErrorWrites => table.error_writes_table(),
                DmFault::CorruptByte => table.healthy_table(),
            };
            apply_table(&target_table).await?;
            let remove_res = vx(&["point", "remove", &p1], OP_LIMIT).await;
            if mode == DmFault::DropWrites {
                tokio::time::sleep(DROP_KILL_DELAY).await;
            }
            let recovered = xfstests_purge_and_remount(table, mode, &mut guard).await?;
            if !recovered {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step: gc_step,
                    reason:
                        "virtax-storage/worker failed to recover within 30s after GC dm-flakey fault"
                            .to_owned(),
                });
                return Ok(());
            }
            if let Err(Trouble::Refused(said)) = remove_res {
                result.refused.push(Refusal {
                    step: gc_step,
                    op: Op::Capture,
                    said,
                });
            }
        } else if let Err(trouble) = vx(&["point", "remove", &p1], OP_LIMIT).await {
            match trouble {
                Trouble::Broken(err) => return Err(err),
                Trouble::Refused(said) => result.refused.push(Refusal {
                    step: gc_step,
                    op: Op::Capture,
                    said,
                }),
                other => {
                    result.unclear.push(other.to_string());
                    return Ok(());
                }
            }
        }
    }

    // Optional offline byte-flip corruption.
    let mut flip_guard = if dm_fault == Some(DmFault::CorruptByte) && !captures.is_empty() {
        for (_, point, _) in &captures {
            let _ = vx(&["point", "wait", point], MAKE_LIMIT).await;
        }
        corrupt_one_pool_byte().await?
    } else {
        None
    };

    // Inspect each captured point by forking, killing sqlite3 with SIGKILL, dropping guest caches
    // WITHOUT `sync`, and running fresh SQLite WAL recovery.
    let verify_result: anyhow::Result<()> = async {
        for (step, point, mandatory) in &captures {
            verify_sqlite_point(point, *step, &isolated, mandatory, &asked, result).await?;
        }

        // Optional COW isolation test (`--check-cow`) on the last surviving captured point.
        if check_cow && let Some((step, point, mandatory)) = captures.last() {
            // Stop the source VM first so it cannot interfere with sibling forks.
            let _ = vx(&["machine", "stop", &source, "--force", "--wait"], OP_LIMIT).await;
            verify_cow_isolation(point, *step, &isolated, mandatory, &asked, result).await?;
        }
        Ok(())
    }
    .await;

    if let Some(mut guard) = flip_guard.take() {
        guard.restore_sync();
    }
    verify_result?;
    Ok(())
}

async fn verify_sqlite_point(
    point: &str,
    step: usize,
    isolated: &str,
    mandatory: &[u64],
    asked: &[u64],
    result: &mut Trial,
) -> anyhow::Result<()> {
    let prefix = new_name("fork");
    let options = ForkOptions {
        prefix: &prefix,
        network: isolated,
        boot: None,
    };
    let outcome = with_fork(point, options, async |started| match started {
        Started::Not(look) => Ok(Err(look)),
        Started::Runs(fork) => match inspect_sqlite_fork(&fork).await {
            Ok(report) => Ok(Ok(report)),
            Err(Trouble::Broken(err)) => Err(err),
            Err(trouble @ Trouble::Unclear(_)) => Ok(Err(Look::Unclear(trouble.to_string()))),
            Err(trouble) => Ok(Err(Look::Stuck(trouble.to_string()))),
        },
    })
    .await??;

    match outcome {
        Ok(report) => {
            result.points.push(PointSeen {
                step,
                state: "runs".to_owned(),
            });
            if let Some(finding) = judge_sqlite_fork(&report, mandatory, asked, step) {
                result.findings.push(finding);
            }
        }
        Err(look) => {
            let state = match &look {
                Look::Runs(_) => "runs",
                Look::Dead(_) => "dead",
                Look::Stuck(_) => "stuck",
                Look::Failed(_) => "failed",
                Look::Unclear(_) => "unclear",
            }
            .to_owned();
            result.points.push(PointSeen { step, state });
            match look {
                Look::Dead(reason) => result.findings.push(Finding {
                    kind: Kind::DeadPoint,
                    step,
                    reason,
                }),
                Look::Stuck(reason) => result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step,
                    reason,
                }),
                Look::Unclear(reason) => result.unclear.push(reason),
                Look::Failed(_) | Look::Runs(_) => {}
            }
        }
    }
    Ok(())
}

/// Starts Fork B and Fork A concurrently from `point`, mutates Fork A's disk (SQLite WAL checkpoint
/// and `sync`) and RAM (`/witness/cow_marker`), verifies Fork B is completely unaffected, then starts
/// a fresh Fork C from `point` and verifies it is also completely unaffected.
async fn verify_cow_isolation(
    point: &str,
    step: usize,
    isolated: &str,
    mandatory: &[u64],
    asked: &[u64],
    result: &mut Trial,
) -> anyhow::Result<()> {
    let prefix_b = new_name("cowb");
    let opts_b = ForkOptions {
        prefix: &prefix_b,
        network: isolated,
        boot: None,
    };
    let cow_b = with_fork(point, opts_b, async |started_b| match started_b {
        Started::Not(look) => Ok(Err(look)),
        Started::Runs(fork_b) => {
            // While Fork B is alive, start Fork A and aggressively mutate both disk and RAM.
            let prefix_a = new_name("cowa");
            let opts_a = ForkOptions {
                prefix: &prefix_a,
                network: isolated,
                boot: None,
            };
            let poisoned = with_fork(point, opts_a, async |started_a| match started_a {
                Started::Not(look) => Ok(Err(look)),
                Started::Runs(fork_a) => {
                    let poison_cmd = format!(
                        "pkill -9 sqlite3 || true; \
                         echo POISON_A >/witness/cow_marker; \
                         sqlite3 /data/ledger.db \"PRAGMA busy_timeout=5000; \
                         INSERT OR REPLACE INTO ledger VALUES ({POISON_TX_ID}, 'POISON', 'POISON'); \
                         PRAGMA wal_checkpoint(TRUNCATE);\"; \
                         sync"
                    );
                    match inside(&fork_a, &poison_cmd, EXEC_LIMIT).await {
                        Ok(said) if said.code == 0 => Ok(Ok(())),
                        Ok(said) => Ok(Err(Look::Unclear(format!(
                            "COW poison fork exited with {}: {}",
                            said.code,
                            said.output.trim()
                        )))),
                        Err(Trouble::Broken(err)) => Err(err),
                        Err(other) => Ok(Err(Look::Unclear(other.to_string()))),
                    }
                }
            })
            .await??;

            if let Err(look) = poisoned {
                return Ok(Err(look));
            }
            // Now inspect live Fork B after Fork A mutated and synced!
            match inspect_sqlite_fork(&fork_b).await {
                Ok(report) => Ok(Ok(report)),
                Err(Trouble::Broken(err)) => Err(err),
                Err(trouble @ Trouble::Unclear(_)) => Ok(Err(Look::Unclear(trouble.to_string()))),
                Err(trouble) => Ok(Err(Look::Stuck(trouble.to_string()))),
            }
        }
    })
    .await??;

    match cow_b {
        Ok(report) => {
            if let Some(finding) = judge_cow_isolation(&report, mandatory, asked, step, "fork-B") {
                result.findings.push(finding);
                return Ok(());
            }
        }
        Err(Look::Unclear(reason)) => {
            result.unclear.push(reason);
            return Ok(());
        }
        Err(Look::Dead(reason)) => {
            result.findings.push(Finding {
                kind: Kind::DeadPoint,
                step,
                reason,
            });
            return Ok(());
        }
        Err(Look::Stuck(reason)) => {
            result.findings.push(Finding {
                kind: Kind::Stuck,
                step,
                reason,
            });
            return Ok(());
        }
        Err(Look::Failed(_) | Look::Runs(_)) => return Ok(()),
    }

    // Finally, verify a brand-new Fork C started AFTER Fork A mutated & exited.
    let prefix_c = new_name("cowc");
    let opts_c = ForkOptions {
        prefix: &prefix_c,
        network: isolated,
        boot: None,
    };
    let cow_c = with_fork(point, opts_c, async |started_c| match started_c {
        Started::Not(look) => Ok(Err(look)),
        Started::Runs(fork_c) => match inspect_sqlite_fork(&fork_c).await {
            Ok(report) => Ok(Ok(report)),
            Err(Trouble::Broken(err)) => Err(err),
            Err(trouble @ Trouble::Unclear(_)) => Ok(Err(Look::Unclear(trouble.to_string()))),
            Err(trouble) => Ok(Err(Look::Stuck(trouble.to_string()))),
        },
    })
    .await??;

    match cow_c {
        Ok(report) => {
            if let Some(finding) = judge_cow_isolation(&report, mandatory, asked, step, "fork-C") {
                result.findings.push(finding);
            }
        }
        Err(Look::Unclear(reason)) => result.unclear.push(reason),
        Err(Look::Dead(reason)) => result.findings.push(Finding {
            kind: Kind::DeadPoint,
            step,
            reason,
        }),
        Err(Look::Stuck(reason)) => result.findings.push(Finding {
            kind: Kind::Stuck,
            step,
            reason,
        }),
        Err(Look::Failed(_) | Look::Runs(_)) => {}
    }
    Ok(())
}

async fn init_sqlite_daemon(machine: &str) -> Result<(), Trouble> {
    let install = inside(
        machine,
        "apk add --no-cache sqlite >/dev/null && sqlite3 --version",
        APK_LIMIT,
    )
    .await?;
    if install.code != 0 {
        return Err(Trouble::Unclear(format!(
            "apk add sqlite failed ({}): {}",
            install.code,
            install.output.trim()
        )));
    }

    let start_daemon = r#"
mkfifo /run/drill-wal.in /run/drill-wal.out
exec 3<>/run/drill-wal.in
exec 4<>/run/drill-wal.out
setsid sqlite3 /data/ledger.db <&3 >/run/drill-wal.log 2>/run/drill-wal.err &
cat <<'SQL' >/run/drill-wal.in
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA busy_timeout=5000;
CREATE TABLE IF NOT EXISTS ledger (tx_id INTEGER PRIMARY KEY, payload TEXT NOT NULL, sha256 TEXT NOT NULL);
.once /run/drill-wal.out
SELECT 'READY';
SQL
IFS= read -r ready </run/drill-wal.out
[ "$ready" = "READY" ]
"#;
    let started = inside(machine, start_daemon, EXEC_LIMIT).await?;
    if started.code != 0 {
        return Err(Trouble::Unclear(format!(
            "sqlite WAL daemon failed to initialize ({}): {}",
            started.code,
            started.output.trim()
        )));
    }
    Ok(())
}

async fn commit_sqlite_tx(machine: &str, tx_id: u64) -> Result<(), Trouble> {
    let payload = payload_for(tx_id);
    let sha = sha256_hex(payload.as_bytes());
    let expected_ack = format!("COMMITTED|{tx_id}|{sha}");
    let script = format!(
        "cat <<'SQL' >/run/drill-wal.in\n\
BEGIN IMMEDIATE;\n\
INSERT INTO ledger VALUES ({tx_id}, '{payload}', '{sha}');\n\
COMMIT;\n\
.once /run/drill-wal.out\n\
SELECT 'COMMITTED', {tx_id}, '{sha}';\n\
SQL\n\
IFS= read -r ack </run/drill-wal.out\n\
echo \"$ack\"\n\
[ \"$ack\" = \"{expected_ack}\" ]\n\
echo {tx_id} >/witness/ram_seq"
    );
    let said = inside(machine, &script, EXEC_LIMIT).await?;
    if said.code != 0 {
        return Err(Trouble::Refused(format!(
            "sqlite commit tx_id={tx_id} exited with {}: {}",
            said.code,
            said.output.trim()
        )));
    }
    Ok(())
}

/// Anti-false-pass fork inspection:
/// 1. `pkill -9 sqlite3` prevents `sqlite3_close()` auto-checkpointing from RAM.
/// 2. `echo 3 >/proc/sys/vm/drop_caches` WITHOUT `sync` forces reads from the virtual disk.
/// 3. Fresh `sqlite3` runs real WAL crash recovery, `PRAGMA integrity_check`, and dumps all rows.
async fn inspect_sqlite_fork(fork: &str) -> Result<SqliteForkReport, Trouble> {
    let script = r#"
pkill -9 sqlite3 || true
ram_seq=$(cat /witness/ram_seq 2>/dev/null || true)
cow_marker=$(cat /witness/cow_marker 2>/dev/null || true)
echo 3 >/proc/sys/vm/drop_caches
integrity=$(sqlite3 /data/ledger.db "PRAGMA busy_timeout=5000; PRAGMA integrity_check;" | tr '\n' ' ' | sed 's/[[:space:]]*$//')
printf 'INTEGRITY=%s\n' "$integrity"
printf 'RAM_SEQ=%s\n' "$ram_seq"
printf 'COW_MARKER=%s\n' "$cow_marker"
sqlite3 -separator '|' /data/ledger.db "PRAGMA busy_timeout=5000; SELECT tx_id, length(payload), sha256, payload FROM ledger ORDER BY tx_id;" | while IFS= read -r line; do
  printf 'ROW=%s\n' "$line"
done
"#;
    let said = inside(fork, script, EXEC_LIMIT).await?;
    if said.code != 0 {
        return Err(Trouble::Stuck(format!(
            "sqlite fork inspection exited with {}: {}",
            said.code,
            said.output.trim()
        )));
    }
    parse_sqlite_fork_output(&said.output)
        .map_err(|err| Trouble::Unclear(format!("sqlite fork output unparseable: {err}")))
}

async fn create_network(name: &str) -> Result<String, Trouble> {
    let text = vx(&["network", "create", "--name", name, "--json"], MAKE_LIMIT).await?;
    id_of(&text, "vx network create")
}

async fn create_image_disk(image: &str, name: &str) -> Result<String, Trouble> {
    let text = vx(
        &["disk", "from-image", image, "--name", name, "--json"],
        MAKE_LIMIT,
    )
    .await?;
    let id = id_of(&text, "vx disk from-image")?;
    vx(&["disk", "wait", &id], MAKE_LIMIT).await?;
    Ok(id)
}

async fn copy_disk(source: &str, name: &str) -> Result<String, Trouble> {
    let text = vx(
        &["disk", "copy", source, "--name", name, "--json"],
        MAKE_LIMIT,
    )
    .await?;
    let id = id_of(&text, "vx disk copy")?;
    vx(&["disk", "wait", &id], MAKE_LIMIT).await?;
    Ok(id)
}

async fn create_extra_disk(name: &str) -> Result<String, Trouble> {
    let text = vx(
        &["disk", "create", "64M", "--name", name, "--json"],
        MAKE_LIMIT,
    )
    .await?;
    let id = id_of(&text, "vx disk create")?;
    vx(&["disk", "wait", &id], MAKE_LIMIT).await?;
    Ok(id)
}

async fn capture_point(source: &str, prefix: &str, index: usize) -> Result<String, Trouble> {
    let name = format!("{prefix}-point-{index}");
    let text = vx(
        &["machine", "capture", source, "--name", &name, "--json"],
        OP_LIMIT,
    )
    .await?;
    id_of(&text, "vx machine capture")
}

async fn cleanup_prefix(prefix: &str) -> anyhow::Result<usize> {
    let mut leftover = 0usize;
    for (kind, field) in [
        ("machine", "machines"),
        ("point", "points"),
        ("disk", "disks"),
        ("network", "networks"),
    ] {
        let Ok(text) = vx(&[kind, "list", "--json"], OP_LIMIT).await else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(items) = value.get(field).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
            if !name.starts_with(prefix) {
                continue;
            }
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let removed = match kind {
                "machine" => {
                    let _ = vx(&["machine", "stop", id, "--force", "--wait"], OP_LIMIT).await;
                    vx(&["machine", "remove", id, "--disks", "all"], OP_LIMIT)
                        .await
                        .is_ok()
                }
                _ => vx(&[kind, "remove", id], OP_LIMIT).await.is_ok(),
            };
            if !removed && kind == "machine" {
                leftover += 1;
            }
        }
    }
    Ok(leftover)
}
