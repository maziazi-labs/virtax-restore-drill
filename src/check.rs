//! Check one point of your own: does it start, and does your application work in it?
//! "Check" and "Commands" of `docs/HANDOFF.md` say how it must behave.

use std::env;
use std::fs::{File, OpenOptions, TryLockError};
use std::future::{Future, poll_fn};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde_json::Value;
use thiserror::Error;

use crate::cluster::{Look, Trouble};
use crate::virtax::{ForkOptions, Started, with_fork};
use crate::vx::{Said, inside, vx};

/// Default exclusive lock path preventing overlapping `drill check` runs from sweeping each other.
const DEFAULT_LOCK_PATH: &str = "/tmp/drill-check.lock";

/// Returned when another `drill check` or `--sweep-orphans` process already holds the lock.
#[derive(Debug, Error)]
#[error("another drill check is already running (lock held at {0})")]
pub struct LockHeld(pub PathBuf);

fn acquire_check_lock() -> anyhow::Result<File> {
    let path = env::var_os("DRILL_CHECK_LOCK")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_LOCK_PATH));
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("opening check lock {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(LockHeld(path).into()),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("locking {}", path.display()))
        }
    }
}

/// The limit of the command that `--check` names.
const CHECK_LIMIT: Duration = Duration::from_secs(30);
/// How long `vx` may keep failing to run that command before the result is `UNPROVEN`.
const COMMAND_RETRY: Duration = Duration::from_secs(40);
const OPERATION_LIMIT: Duration = Duration::from_secs(60);
const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// The prefix of everything that one `drill check` makes.
const PREFIX: &str = "drill-check-";

static NEXT: AtomicU64 = AtomicU64::new(0);

/// What `drill check` proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The fork runs and `--check` exits with 0.
    Proven,
    /// The point failed, the fork cannot start, or `--check` exits with another number.
    Failed,
    /// Anything else: a time limit without a reason, no capacity, no API, an `efi` point, 127, or no `--check`.
    Unproven,
}

impl Verdict {
    /// The word that `drill check` prints.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proven => "PROVEN",
            Self::Failed => "FAILED",
            Self::Unproven => "UNPROVEN",
        }
    }

    /// The exit code of "Commands" in `docs/HANDOFF.md`.
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Proven => 0,
            Self::Failed => 1,
            Self::Unproven => 3,
        }
    }
}

/// Checks a point: acquires the exclusive check lock, sweeps any orphaned `drill-check-*`
/// resources left by an earlier crashed run, waits for the point, starts a fork in a network of
/// its own, runs the command once, and removes everything (also after Ctrl-C).
pub async fn check(point: &str, command: Option<&str>) -> anyhow::Result<Verdict> {
    let _lock = acquire_check_lock()?;
    let Some(command) = command else {
        return Ok(Verdict::Unproven);
    };
    if is_efi_point(point).await? {
        return Ok(Verdict::Unproven);
    }
    // Crash-safe startup orphan sweep: because we hold the exclusive lock, any pre-existing
    // `drill-check-*` resources belong to a dead previous process (e.g. SIGKILL / host reboot).
    if let Err(error) = cleanup(PREFIX).await {
        if cleanup_was_broken(&error) {
            return Err(error);
        }
        eprintln!("drill: startup orphan sweep could not reach cluster: {error:#}");
    }
    let prefix = new_prefix();
    let outcome = {
        let work = async {
            let network = match create_network(&format!("{prefix}net")).await {
                Ok(network) => network,
                Err(Trouble::Broken(error)) => return Err(error),
                Err(_) => return Ok(Verdict::Unproven),
            };
            let fork_prefix = format!("{prefix}fork");
            let options = ForkOptions {
                prefix: &fork_prefix,
                network: &network,
                boot: None,
            };
            // `with_fork` returns the probe's result inside its own `anyhow::Result`.
            with_fork(point, options, async |started| match started {
                Started::Not(Look::Failed(_)) | Started::Not(Look::Dead(_)) => Ok(Verdict::Failed),
                Started::Not(_) => Ok(Verdict::Unproven),
                Started::Runs(fork) => run_check(&fork, command).await,
            })
            .await?
        };
        let mut work = pin!(work);
        let mut interrupt = pin!(tokio::signal::ctrl_c());
        poll_fn(|cx| {
            if let Poll::Ready(result) = work.as_mut().poll(cx) {
                return Poll::Ready(Some(result));
            }
            if interrupt.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    };
    let cleaned = cleanup(&prefix).await;
    if let Ok(leftovers) = &cleaned {
        for leftover in leftovers {
            eprintln!(
                "left behind {} {}: remove it with `{}`",
                leftover.kind, leftover.id, leftover.command
            );
        }
    }
    if let Err(error) = &cleaned {
        if cleanup_was_broken(error) {
            return Err(anyhow::anyhow!("{error:#}"));
        }
        // No API or no capacity while cleaning up does not make the tool broken, and must not hide the verdict.
        eprintln!("drill: could not clean up: {error:#}");
    }
    match outcome {
        Some(Err(error)) => Err(error),
        Some(Ok(verdict)) => Ok(verdict),
        None => Ok(Verdict::Unproven),
    }
}

/// A failure to clean up is broken only when the tool itself broke, not when the cluster gave no answer.
fn cleanup_was_broken(error: &anyhow::Error) -> bool {
    !matches!(
        error.downcast_ref::<Trouble>(),
        Some(Trouble::Refused(_) | Trouble::Stuck(_) | Trouble::Lost(_) | Trouble::Unclear(_))
    )
}

/// A name with the prefix, unlikely to clash with another run.
fn new_prefix() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let count = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{PREFIX}{}-{millis}-{count}-", std::process::id())
}

/// A point of an `efi` machine is marked `"shape": {"kind": "efi"}` in `vx point get --json`.
async fn is_efi_point(point: &str) -> anyhow::Result<bool> {
    let text = match vx(&["point", "get", point, "--json"], OPERATION_LIMIT).await {
        Ok(text) => text,
        Err(Trouble::Broken(error)) => return Err(error),
        Err(_) => return Ok(false),
    };
    let value: Value = serde_json::from_str(&text)?;
    Ok(value.pointer("/shape/kind").and_then(Value::as_str) == Some("efi"))
}

async fn create_network(name: &str) -> Result<String, Trouble> {
    let text = vx(
        &["network", "create", "--name", name, "--json"],
        OPERATION_LIMIT,
    )
    .await?;
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        Trouble::Broken(anyhow::Error::new(error).context(format!(
            "vx network create did not print JSON: {}",
            text.trim()
        )))
    })?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            Trouble::Broken(anyhow::anyhow!(
                "vx network create printed no id: {}",
                text.trim()
            ))
        })
}

/// Runs the command in the fork and gives the verdict of its exit code.
async fn run_check(fork: &str, command: &str) -> anyhow::Result<Verdict> {
    match run_command(fork, command).await {
        Ok(said) => Ok(match said.code {
            0 => Verdict::Proven,
            // The command is not found: the shell did not run the application.
            127 => Verdict::Unproven,
            _ => Verdict::Failed,
        }),
        Err(Trouble::Broken(error)) => Err(error),
        Err(_) => Ok(Verdict::Unproven),
    }
}

/// Runs the command once. While `vx` cannot run it yet, tries again every second for up to 40 seconds.
async fn run_command(fork: &str, command: &str) -> Result<Said, Trouble> {
    let deadline = Instant::now() + COMMAND_RETRY;
    loop {
        match inside(fork, command, CHECK_LIMIT).await {
            Ok(said) => return Ok(said),
            Err(Trouble::Refused(_)) if Instant::now() < deadline => {
                tokio::time::sleep(RETRY_PAUSE).await;
            }
            Err(trouble) => return Err(trouble),
        }
    }
}

/// Acquires the exclusive check lock and removes all orphaned `drill-check-*` machines, points,
/// disks, and networks left behind by earlier crashed runs.
pub async fn sweep_orphans() -> anyhow::Result<Vec<Leftover>> {
    let _lock = acquire_check_lock()?;
    cleanup(PREFIX).await
}

struct Named {
    id: String,
    name: String,
}

/// One orphaned resource that could not be removed automatically.
pub struct Leftover {
    pub kind: &'static str,
    pub id: String,
    pub command: String,
}

/// Removes everything whose name begins with `prefix`, in the order machines, points, disks, networks.
/// Answers what is still there after that, with the command that removes it.
async fn cleanup(prefix: &str) -> anyhow::Result<Vec<Leftover>> {
    for machine in list_named("machine", "machines")
        .await?
        .iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        let _ = vx(
            &["machine", "stop", &machine.id, "--force", "--wait"],
            OPERATION_LIMIT,
        )
        .await;
        let _ = vx(
            &["machine", "remove", &machine.id, "--disks", "all"],
            OPERATION_LIMIT,
        )
        .await;
    }
    for point in list_named("point", "points")
        .await?
        .iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        let _ = vx(&["point", "remove", &point.id], OPERATION_LIMIT).await;
    }
    for disk in list_named("disk", "disks")
        .await?
        .iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        let _ = vx(&["disk", "remove", &disk.id], OPERATION_LIMIT).await;
    }
    for network in list_named("network", "networks")
        .await?
        .iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        let _ = vx(&["network", "remove", &network.id], OPERATION_LIMIT).await;
    }
    leftovers(prefix).await
}

async fn leftovers(prefix: &str) -> anyhow::Result<Vec<Leftover>> {
    let mut left = Vec::new();
    for machine in list_named("machine", "machines")
        .await?
        .into_iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        left.push(Leftover {
            kind: "machine",
            command: format!("vx machine remove {} --disks all", machine.id),
            id: machine.id,
        });
    }
    for point in list_named("point", "points")
        .await?
        .into_iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        left.push(Leftover {
            kind: "point",
            command: format!("vx point remove {}", point.id),
            id: point.id,
        });
    }
    for disk in list_named("disk", "disks")
        .await?
        .into_iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        left.push(Leftover {
            kind: "disk",
            command: format!("vx disk remove {}", disk.id),
            id: disk.id,
        });
    }
    for network in list_named("network", "networks")
        .await?
        .into_iter()
        .filter(|item| item.name.starts_with(prefix))
    {
        left.push(Leftover {
            kind: "network",
            command: format!("vx network remove {}", network.id),
            id: network.id,
        });
    }
    Ok(left)
}

async fn list_named(kind: &str, field: &str) -> anyhow::Result<Vec<Named>> {
    let text = vx(&[kind, "list", "--json"], OPERATION_LIMIT).await?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("vx {kind} list did not print JSON"))?;
    let items = value
        .get(field)
        .and_then(Value::as_array)
        .with_context(|| format!("vx {kind} list printed no {field}"))?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some(Named {
                id: item.get("id")?.as_str()?.to_owned(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect())
}
