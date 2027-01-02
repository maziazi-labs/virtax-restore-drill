//! Kernel block-layer fault injection (`dm-flakey`) and snapshot-chain GC replay.
//! Uses `sudo -n dmsetup` / `systemctl` / `e2fsck` directly (zero `unsafe`, zero new crates)
//! and calls `vx` / `with_fork` directly so `src/cluster.rs` stays frozen.

use std::fmt;
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::ValueEnum;
use serde_json::Value;
use tokio::process::Command;

use crate::cluster::{Cluster, Look, Source, Trouble};
use crate::judge::{Finding, Kind, judge, wrong_with};
use crate::ops::Op;
use crate::trial::{Outcome, PointSeen, Refusal, Trial};
use crate::virtax::{ForkOptions, Started, connect, read_witness, with_fork};
use crate::vx::vx;

const DM_DEVICE: &str = "virtax-pool";
const DM_DEV_PATH: &str = "/dev/mapper/virtax-pool";
const POOL_MOUNT: &str = "/var/lib/virtax/pool-mnt";
const POOL_IMG: &str = "/var/lib/virtax/pool-mnt/pool.img";
const CMD_LIMIT: Duration = Duration::from_secs(60);
const RECOVER_LIMIT: Duration = Duration::from_secs(30);
const DROP_KILL_DELAY: Duration = Duration::from_millis(300);

/// Kernel block-layer or offline layer fault mode for `drill replay --dm-fault`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DmFault {
    /// Drop writes on the backing pool device, then SIGKILL `virtax-storage` and purge host cache.
    DropWrites,
    /// Return kernel `-EIO` on pool writes during the target operation, then purge and remount.
    ErrorWrites,
    /// Offline bit-flip inside the pool data region with host page-cache purge before forking.
    CorruptByte,
}

impl DmFault {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DropWrites => "drop-writes",
            Self::ErrorWrites => "error-writes",
            Self::CorruptByte => "corrupt-byte",
        }
    }
}

impl fmt::Display for DmFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parsed geometry of `dmsetup table virtax-pool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmTable {
    pub sectors: u64,
    pub backing_dev: String,
}

impl DmTable {
    /// Parses `0 <sectors> flakey <dev> <offset> ...` from `dmsetup table`.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .context("dmsetup table output is empty")?;
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || parts[2] != "flakey" {
            anyhow::bail!("unexpected dmsetup flakey table: {line}");
        }
        let sectors = parts[1]
            .parse::<u64>()
            .with_context(|| format!("invalid sector count in dmsetup table: {line}"))?;
        if sectors == 0 {
            anyhow::bail!("dmsetup table sector count must be non-zero: {line}");
        }
        Ok(Self {
            sectors,
            backing_dev: parts[3].to_owned(),
        })
    }

    /// Healthy `dm-flakey` table (`up=1, down=0`: never enters the down interval).
    pub fn healthy_table(&self) -> String {
        format!("0 {} flakey {} 0 1 0", self.sectors, self.backing_dev)
    }

    /// Silent write-drop table (`up=0, down=1, num_features=1, drop_writes`).
    pub fn drop_writes_table(&self) -> String {
        format!(
            "0 {} flakey {} 0 0 1 1 drop_writes",
            self.sectors, self.backing_dev
        )
    }

    /// Kernel `-EIO` write-error table (`up=0, down=1, num_features=1, error_writes`).
    pub fn error_writes_table(&self) -> String {
        format!(
            "0 {} flakey {} 0 0 1 1 error_writes",
            self.sectors, self.backing_dev
        )
    }
}

/// Ensures the `dm-flakey` device is restored to a healthy table on drop even if a panic or error occurs.
pub struct DmFaultGuard {
    table: DmTable,
    armed: bool,
}

impl DmFaultGuard {
    pub fn new(table: DmTable) -> Self {
        Self { table, armed: true }
    }

    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DmFaultGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let healthy = self.table.healthy_table();
        let _ = StdCommand::new("sudo")
            .args(["-n", "dmsetup", "reload", DM_DEVICE, "--table", &healthy])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = StdCommand::new("sudo")
            .args([
                "-n",
                "dmsetup",
                "suspend",
                "--nolockfs",
                "--noflush",
                DM_DEVICE,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = StdCommand::new("sudo")
            .args(["-n", "dmsetup", "resume", DM_DEVICE])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Runs `sudo -n ARGS` with a timeout.
async fn sudo(args: &[&str], limit: Duration) -> anyhow::Result<std::process::Output> {
    let mut command = Command::new("sudo");
    command
        .arg("-n")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .with_context(|| format!("sudo -n {} cannot be started", args.join(" ")))?;
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            Err(error).with_context(|| format!("sudo -n {} cannot be read", args.join(" ")))
        }
        Err(_) => anyhow::bail!("sudo -n {} timed out after {limit:?}", args.join(" ")),
    }
}

async fn sudo_ok(args: &[&str]) -> anyhow::Result<String> {
    let output = sudo(args, CMD_LIMIT).await?;
    if !output.status.success() {
        anyhow::bail!(
            "sudo -n {} failed ({:?}): {}",
            args.join(" "),
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reads the live `dm-flakey` geometry for `virtax-pool`.
pub async fn discover_dm_table() -> anyhow::Result<DmTable> {
    let text = sudo_ok(&["dmsetup", "table", DM_DEVICE]).await?;
    DmTable::parse(&text)
}

/// Transitions `virtax-pool` to a new `dm-flakey` table with `--nolockfs --noflush`.
pub async fn apply_table(table_str: &str) -> anyhow::Result<()> {
    sudo_ok(&["dmsetup", "reload", DM_DEVICE, "--table", table_str]).await?;
    sudo_ok(&["dmsetup", "suspend", "--nolockfs", "--noflush", DM_DEVICE]).await?;
    sudo_ok(&["dmsetup", "resume", DM_DEVICE]).await?;
    Ok(())
}

/// Standard Linux `xfstests` `_flakey_drop_and_remount` recovery order:
/// 1. Ensure `drop_writes` is active before `umount` so dirty host buffers & clean superblock are dropped.
/// 2. Kill/stop BOTH `virtax-storage` and `virtax-worker` (on a single-node host both hold open fds on the
///    pool mount, matching a real host power cut) and `umount /var/lib/virtax/pool-mnt` while `drop_writes`
///    is still active.
/// 3. Only AFTER `umount`, restore `dm-flakey` to healthy, flush host block buffers & page caches,
///    run `e2fsck -fy` (exit 0|1|2 accepted), remount no-journal ext4, and restart both services.
pub async fn xfstests_purge_and_remount(
    table: &DmTable,
    mode: DmFault,
    guard: &mut DmFaultGuard,
) -> anyhow::Result<bool> {
    if mode == DmFault::ErrorWrites {
        apply_table(&table.drop_writes_table()).await?;
    }
    let _ = sudo(
        &[
            "systemctl",
            "kill",
            "-s",
            "KILL",
            "virtax-storage",
            "virtax-worker",
        ],
        CMD_LIMIT,
    )
    .await;
    let _ = sudo(
        &["systemctl", "stop", "virtax-storage", "virtax-worker"],
        CMD_LIMIT,
    )
    .await;
    let _ = sudo(&["fuser", "-km", POOL_MOUNT], CMD_LIMIT).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    sudo_ok(&["umount", POOL_MOUNT]).await?;

    apply_table(&table.healthy_table()).await?;
    guard.disarm();

    sudo_ok(&["blockdev", "--flushbufs", DM_DEV_PATH]).await?;
    sudo_ok(&["sh", "-c", "echo 3 >/proc/sys/vm/drop_caches"]).await?;

    let fsck = sudo(&["e2fsck", "-fy", DM_DEV_PATH], CMD_LIMIT).await?;
    let code = fsck.status.code().unwrap_or(255);
    if code >= 4 {
        anyhow::bail!(
            "e2fsck -fy {DM_DEV_PATH} failed with exit {code}: {}",
            String::from_utf8_lossy(&fsck.stderr).trim()
        );
    }

    sudo_ok(&[
        "mount",
        "-o",
        "errors=continue,sync",
        DM_DEV_PATH,
        POOL_MOUNT,
    ])
    .await?;
    let _ = sudo(
        &[
            "systemctl",
            "reset-failed",
            "virtax-storage",
            "virtax-worker",
        ],
        CMD_LIMIT,
    )
    .await;
    sudo_ok(&["systemctl", "start", "virtax-storage", "virtax-worker"]).await?;

    wait_cluster_healthy().await
}

async fn wait_cluster_healthy() -> anyhow::Result<bool> {
    let deadline = Instant::now() + RECOVER_LIMIT;
    loop {
        let storage_ok = sudo(
            &["systemctl", "is-active", "--quiet", "virtax-storage"],
            Duration::from_secs(5),
        )
        .await
        .map(|out| out.status.success())
        .unwrap_or(false);
        let worker_ok = sudo(
            &["systemctl", "is-active", "--quiet", "virtax-worker"],
            Duration::from_secs(5),
        )
        .await
        .map(|out| out.status.success())
        .unwrap_or(false);
        if storage_ok
            && worker_ok
            && vx(&["point", "list", "--json"], Duration::from_secs(10))
                .await
                .is_ok()
        {
            // Give the worker a short beat to finish re-registering room with control.
            tokio::time::sleep(Duration::from_secs(2)).await;
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Restores an offline bit-flipped byte in `POOL_IMG` on drop.
pub(crate) struct ByteFlipGuard {
    offset: u64,
    original: u8,
    restored: bool,
}

impl ByteFlipGuard {
    pub(crate) fn restore_sync(&mut self) {
        if self.restored {
            return;
        }
        let hex = format!("\\x{:02x}", self.original);
        let script = format!(
            "systemctl stop virtax-storage virtax-worker || true; \
             printf '{hex}' | dd of={POOL_IMG} bs=1 seek={} count=1 conv=notrunc 2>/dev/null; \
             echo 3 >/proc/sys/vm/drop_caches; \
             systemctl reset-failed virtax-storage virtax-worker || true; \
             systemctl start virtax-storage virtax-worker || true",
            self.offset
        );
        let _ = StdCommand::new("sudo")
            .args(["-n", "sh", "-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        self.restored = true;
    }
}

impl Drop for ByteFlipGuard {
    fn drop(&mut self) {
        self.restore_sync();
    }
}

/// Offline layer bit-flip: stops `virtax-storage` and `virtax-worker`, locates the last allocated
/// data region in the sparse `POOL_IMG` (the most recently sealed point segment) via `SEEK_DATA`/
/// `SEEK_HOLE`, flips a non-zero byte with `0xAA`, drops host page caches, and restarts both services.
pub(crate) async fn corrupt_one_pool_byte() -> anyhow::Result<Option<ByteFlipGuard>> {
    let _ = sudo(
        &["systemctl", "stop", "virtax-storage", "virtax-worker"],
        CMD_LIMIT,
    )
    .await;
    let find_script = format!(
        "python3 -c '
import errno, os
with open(\"{POOL_IMG}\", \"r+b\") as f:
    fd = f.fileno()
    size = os.fstat(fd).st_size
    regions = []
    pos = 1 << 20
    while pos < size:
        try:
            data = os.lseek(fd, pos, os.SEEK_DATA)
        except OSError as e:
            if e.errno == errno.ENXIO:
                break
            raise
        hole = os.lseek(fd, data, os.SEEK_HOLE)
        if hole > data:
            regions.append((data, hole))
        pos = hole
    for start, end in reversed(regions):
        cur = min(end, start + (1 << 20))
        f.seek(start)
        chunk = f.read(cur - start)
        for i, b in enumerate(chunk):
            if b != 0:
                target = start + i
                f.seek(target)
                f.write(bytes([b ^ 0xAA]))
                f.flush()
                os.fsync(fd)
                print(f\"{{target}} {{b}}\")
                raise SystemExit(0)
'"
    );
    let out = sudo_ok(&["sh", "-c", &find_script]).await?;
    let trimmed = out.trim();
    sudo_ok(&["sh", "-c", "echo 3 >/proc/sys/vm/drop_caches"]).await?;
    let _ = sudo(
        &[
            "systemctl",
            "reset-failed",
            "virtax-storage",
            "virtax-worker",
        ],
        CMD_LIMIT,
    )
    .await;
    sudo_ok(&["systemctl", "start", "virtax-storage", "virtax-worker"]).await?;
    let _ = wait_cluster_healthy().await?;
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut parts = trimmed.split_whitespace();
    let offset = parts
        .next()
        .context("missing offset from corrupt_one_pool_byte")?
        .parse::<u64>()?;
    let original = parts
        .next()
        .context("missing original byte from corrupt_one_pool_byte")?
        .parse::<u8>()?;
    Ok(Some(ByteFlipGuard {
        offset,
        original,
        restored: false,
    }))
}

/// Validates that `--check-gc` sequences have at least two `capture` operations.
pub fn validate_gc_sequence(sequence: &[Op]) -> Result<(), String> {
    let captures = sequence.iter().filter(|&&op| op == Op::Capture).count();
    if captures < 2 {
        return Err(format!(
            "--check-gc requires at least 2 capture operations, got {captures}"
        ));
    }
    Ok(())
}

/// Runs one replay trial with `--dm-fault` and/or `--check-gc` on the `/proof` workload,
/// returning a standard [`Trial`] record while keeping `src/cluster.rs` untouched.
pub async fn run_dm_or_gc_trial(
    sequence: &[Op],
    dm_fault: Option<DmFault>,
    check_gc: bool,
) -> anyhow::Result<Trial> {
    let began = Instant::now();
    let dm_table = match dm_fault {
        Some(DmFault::DropWrites | DmFault::ErrorWrites) => Some(discover_dm_table().await?),
        Some(DmFault::CorruptByte) | None => None,
    };

    let cluster = connect().await?;
    let leftover = cluster.clean().await?;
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
        workload: Some("proof".to_owned()),
        check_gc,
        check_cow: false,
    };

    let run = execute_dm_or_gc(
        &cluster,
        sequence,
        dm_fault,
        dm_table.as_ref(),
        check_gc,
        &mut result,
    )
    .await;
    let _ = cluster.close().await;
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

async fn execute_dm_or_gc(
    cluster: &crate::virtax::Virtax,
    sequence: &[Op],
    dm_fault: Option<DmFault>,
    dm_table: Option<&DmTable>,
    check_gc: bool,
    result: &mut Trial,
) -> anyhow::Result<()> {
    let mut source = match cluster.start().await {
        Ok(source) => source,
        Err(Trouble::Broken(error)) => return Err(error),
        Err(other) => {
            result.unclear.push(other.to_string());
            return Ok(());
        }
    };
    result.started = true;

    let last_capture_step = sequence.iter().rposition(|&op| op == Op::Capture);
    let mut next = 1u64;
    let mut completed = vec![0];
    let mut asked = vec![0];
    let mut captures: Vec<(usize, String, Vec<u64>)> = Vec::new();

    for (step, &op) in sequence.iter().enumerate() {
        // When not in `--check-gc` mode, arm `drop-writes` / `error-writes` around the final `capture`.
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
            let capture_res = source.capture().await;
            if mode == DmFault::DropWrites {
                tokio::time::sleep(DROP_KILL_DELAY).await;
            }
            let recovered = xfstests_purge_and_remount(table, mode, &mut guard).await?;
            if !recovered {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step,
                    reason: "virtax-storage failed to recover within 30s after dm-flakey fault"
                        .to_owned(),
                });
                return Ok(());
            }
            match capture_res {
                Ok(point) => {
                    captures.push((step, point, completed.clone()));
                    Ok(())
                }
                Err(trouble) => Err(trouble),
            }
        } else {
            match op {
                Op::Write => {
                    asked.push(next);
                    let value = next;
                    next += 1;
                    source.write(value).await.map(|()| completed.push(value))
                }
                Op::Capture => match source.capture().await {
                    Ok(point) => {
                        captures.push((step, point, completed.clone()));
                        Ok(())
                    }
                    Err(trouble) => Err(trouble),
                },
                Op::Plug => source.plug().await,
                Op::Unplug => source.unplug().await,
                Op::Hibernate => source.hibernate().await.map(|slow| {
                    if slow {
                        result.slow.push(step);
                    }
                }),
                Op::Pause => source.pause().await,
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
            Err(Trouble::Broken(error)) => return Err(error),
        }
    }

    // Snapshot-chain GC: wait for captured points to become ready, then remove P1 (optionally under
    // dm-flakey) and verify that the remaining point(s) (P2) still boot with intact data.
    if check_gc && captures.len() >= 2 {
        for (_, point, _) in &captures {
            let _ = vx(&["point", "wait", point], Duration::from_secs(120)).await;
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
            let remove_res = vx(&["point", "remove", &p1], CMD_LIMIT).await;
            if mode == DmFault::DropWrites {
                tokio::time::sleep(DROP_KILL_DELAY).await;
            }
            let recovered = xfstests_purge_and_remount(table, mode, &mut guard).await?;
            if !recovered {
                result.findings.push(Finding {
                    kind: Kind::Stuck,
                    step: gc_step,
                    reason: "virtax-storage/worker failed to recover within 30s after GC dm-flakey fault"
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
        } else if let Err(trouble) = vx(&["point", "remove", &p1], CMD_LIMIT).await {
            match trouble {
                Trouble::Broken(error) => return Err(error),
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

    // Offline byte-flip corruption before forking.
    let mut flip_guard = if dm_fault == Some(DmFault::CorruptByte) && !captures.is_empty() {
        // Wait for points to become ready before flipping a pool byte.
        for (_, point, _) in &captures {
            let _ = vx(&["point", "wait", point], Duration::from_secs(120)).await;
        }
        corrupt_one_pool_byte().await?
    } else {
        None
    };

    // Only check the live source VM when we did NOT power-cycle `virtax-worker` (i.e. pure `--check-gc`).
    // Any `--dm-fault` stops/kills `virtax-worker` to simulate a host power cut or offline corruption,
    // which intentionally terminates the live source VM; durability is judged on the captured points.
    if dm_fault.is_none() {
        match source.read().await {
            Ok(witness) => {
                if let Some(reason) = wrong_with(&witness, &completed, &asked) {
                    result.findings.push(Finding {
                        kind: Kind::SourceLost,
                        step: sequence.len(),
                        reason,
                    });
                }
            }
            Err(Trouble::Broken(error)) => return Err(error),
            Err(Trouble::Stuck(reason)) => result.findings.push(Finding {
                kind: Kind::Stuck,
                step: sequence.len(),
                reason,
            }),
            Err(Trouble::Lost(reason)) => result.findings.push(Finding {
                kind: Kind::SourceLost,
                step: sequence.len(),
                reason,
            }),
            Err(other) => result.unclear.push(other.to_string()),
        }
    }

    // Look at remaining captured points using an isolated fork.
    let isolated = create_isolated_network().await?;
    let look_result: anyhow::Result<()> = async {
        for (step, point, done) in captures {
            let prefix = format!("drill-try-dm-{}-{step}", std::process::id());
            let options = ForkOptions {
                prefix: &prefix,
                network: &isolated,
                boot: None,
            };
            let look = with_fork(&point, options, async |started| match started {
                Started::Not(look) => Ok(look),
                Started::Runs(fork) => match read_witness(&fork).await {
                    Ok(witness) => Ok(Look::Runs(witness)),
                    Err(Trouble::Broken(error)) => Err(error),
                    Err(trouble @ Trouble::Unclear(_)) => Ok(Look::Unclear(trouble.to_string())),
                    Err(trouble) => Ok(Look::Stuck(trouble.to_string())),
                },
            })
            .await??;

            let state = match &look {
                Look::Runs(_) => "runs",
                Look::Dead(_) => "dead",
                Look::Stuck(_) => "stuck",
                Look::Failed(_) => "failed",
                Look::Unclear(_) => "unclear",
            }
            .to_owned();
            result.points.push(PointSeen { step, state });
            if let Look::Unclear(reason) = &look {
                result.unclear.push(reason.clone());
            }
            if let Some(finding) = judge(&look, &done, &asked, step) {
                result.findings.push(finding);
            }
        }
        Ok(())
    }
    .await;
    let _ = vx(&["network", "remove", &isolated], CMD_LIMIT).await;
    if let Some(mut guard) = flip_guard.take() {
        guard.restore_sync();
    }
    look_result?;
    Ok(())
}

async fn create_isolated_network() -> anyhow::Result<String> {
    let name = format!("drill-try-dm-iso-{}", std::process::id());
    let text = vx(&["network", "create", "--name", &name, "--json"], CMD_LIMIT).await?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("vx network create did not print JSON: {}", text.trim()))?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .with_context(|| format!("vx network create printed no id: {}", text.trim()))
}
