//! The real virtax cluster, through the `vx` command.
//! "Limits and cleanup", "Rules for a finding" and the signatures of `docs/HANDOFF.md` say how it must behave.

use std::cell::RefCell;
use std::collections::HashSet;
use std::env;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde_json::Value;
use tokio::process::Command;

use crate::cluster::{Cluster, Look, Source, Trouble, Witness};
use crate::vx::{inside, vx};

/// The machine image when `IMAGE` is not set.
const DEFAULT_IMAGE: &str = "docker.io/library/busybox:1.37";

/// The prefixes of names that one run makes. `clean` removes only `drill-try-`.
const BASE_PREFIX: &str = "drill-base-";
const TRY_PREFIX: &str = "drill-try-";

/// Limits of "Limits and cleanup" in `docs/HANDOFF.md`.
const INSIDE_LIMIT: Duration = Duration::from_secs(20);
const OPERATION_LIMIT: Duration = Duration::from_secs(60);
const POINT_LIMIT: Duration = Duration::from_secs(120);
const FORK_LIMIT: Duration = Duration::from_secs(120);
const WITNESS_LIMIT: Duration = Duration::from_secs(40);

/// Making a machine and waiting for its disks. The scripts wait 120 seconds for the same calls.
const MAKE_LIMIT: Duration = Duration::from_secs(120);

/// A fork is dead when it is not running after this long and its reason has not changed for
/// [`REASON_STABLE`].
const FORK_WAIT: Duration = Duration::from_secs(40);
const REASON_STABLE: Duration = Duration::from_secs(10);

/// A wake that takes more than this is slow (`hibernate` answers true).
const SLOW_WAKE: Duration = Duration::from_secs(60);

/// How long the source machine is left alone after its first write, because of virtax#2008. In fault mode
/// the writer gets the same time before the sequence starts.
const SETTLE: Duration = Duration::from_secs(5);

/// How long `virtax-storage` may take to come back after the crash. The scripts wait 120 seconds for it.
const STORAGE_LIMIT: Duration = Duration::from_secs(120);

/// What `pause` waits. It is not `vx machine pause`.
const PAUSE: Duration = Duration::from_secs(5);

/// A refused write is tried this many times, one second apart.
const WRITE_TRIES: usize = 3;
const WRITE_PAUSE: Duration = Duration::from_secs(1);

/// The main process of a source machine: mount `/witness` as a tmpfs, so the witness there is only in
/// memory, and keep the machine alive. A mount made by `vx machine exec` does not last to the next exec
/// (`tests/samples/tmpfs.json`), so it is made in the machine's own world.
const SOURCE_COMMAND: &str = "mkdir -p /witness && mount -t tmpfs tmpfs /witness; sleep 999999";

/// The main process of a fault-mode source machine: as [`SOURCE_COMMAND`], and it starts the writer in the
/// background. The writer writes n into block n of `/blocks`, waits for `fsync`, and notes n in memory only
/// after the write was done; a failed write is repeated with the same n.
const FAULT_SOURCE_COMMAND: &str = "mkdir -p /witness && mount -t tmpfs tmpfs /witness; \
truncate -s 16M /blocks; ( n=1; while :; do until printf '%s\\n' \"$n\" | dd of=/blocks bs=4096 seek=$((n - 1)) conv=notrunc,fsync 2>/dev/null; do sleep 0.01; done; echo \"$n\" >>/witness/value; sleep 0.01; n=$((n + 1)); done ) >/dev/null 2>&1 & sleep 999999";

/// Reads the numbers that `/blocks` holds from 1 to the last number in `/witness/value`: block n holds the
/// number n. Answers one number per line.
const BLOCKS_COMMAND: &str = "if [ -e /blocks ]; then m=$(tail -n 1 /witness/value 2>/dev/null); n=1; \
while [ \"$n\" -le \"${m:-0}\" ]; do v=$(dd if=/blocks bs=4096 skip=$((n - 1)) count=1 2>/dev/null | tr -d '\\0\\n'); \
if [ \"$v\" = \"$n\" ]; then echo \"$n\"; fi; n=$((n + 1)); done; fi";

/// The real cluster: the base disk of the image and two networks, made by [`connect`].
pub struct Virtax {
    image: String,
    network: String,
    isolated: String,
    /// Fault mode: the source machine runs the writer, and every look reads `/blocks` and the crash exists.
    faults: bool,
    /// Machines that `clean` could not remove: a machine the storage server refuses costs a minute on every
    /// try, so it is left until it is gone from the list.
    unremoved: RefCell<HashSet<String>>,
}

/// One source machine, with the prefix of the names of its disks and points.
pub struct VirtaxSource {
    id: String,
    prefix: String,
    extra: String,
    points: usize,
    faults: bool,
}

/// What starting a fork showed: the ID of the fork that runs, or the `Look` that says why it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started {
    Runs(String),
    Not(Look),
}

/// How to start a fork.
#[derive(Debug, Clone, Copy)]
pub struct ForkOptions<'a> {
    /// The beginning of every name this fork makes.
    pub prefix: &'a str,
    /// The network of the fork, with no way out.
    pub network: &'a str,
    /// Another boot disk, copied first (K7).
    pub boot: Option<&'a str>,
}

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A name with the prefix, unlikely to clash with another run.
fn new_name(prefix: &str) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let count = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{}-{millis}-{count}", std::process::id())
}

/// Whether `VIRTAX_API` is an address of this server. Fault mode kills the storage service of this host, so
/// it refuses to run against another one. An unset or non-address value is not this server.
pub fn api_is_this_server() -> bool {
    let Ok(address) = env::var("VIRTAX_API") else {
        return false;
    };
    let Ok(ip) = address.parse::<IpAddr>() else {
        return false;
    };
    !ip.is_unspecified() && UdpSocket::bind(SocketAddr::new(ip, 0)).is_ok()
}

/// Connects to the cluster and makes the base disk and the two networks.
///
/// Anything named `drill-base-` that an earlier run left behind is removed first: base things live from the
/// start of the tool to its end. Fault mode first waits for `virtax-storage` to be active.
pub async fn connect() -> anyhow::Result<Virtax> {
    connect_with(false).await
}

/// Connects like [`connect`], in fault mode when `faults` is true.
pub async fn connect_with(faults: bool) -> anyhow::Result<Virtax> {
    if faults {
        wait_storage().await.map_err(waited)?;
    }
    remove_all(BASE_PREFIX).await?;
    let base = new_name(BASE_PREFIX);
    let made = async {
        let network = create_network(&format!("{base}-net")).await?;
        let isolated = create_network(&format!("{base}-isolated")).await?;
        let image = create_image_disk(&format!("{base}-image")).await?;
        Ok::<_, Trouble>((network, isolated, image))
    }
    .await;
    match made {
        Ok((network, isolated, image)) => Ok(Virtax {
            image,
            network,
            isolated,
            faults,
            unremoved: RefCell::new(HashSet::new()),
        }),
        Err(trouble) => {
            // Do not leave half a base behind.
            let _ = remove_all(BASE_PREFIX).await;
            Err(trouble.into())
        }
    }
}

async fn create_network(name: &str) -> Result<String, Trouble> {
    let text = vx(&["network", "create", "--name", name, "--json"], MAKE_LIMIT).await?;
    id_of(&text, "vx network create")
}

async fn create_image_disk(name: &str) -> Result<String, Trouble> {
    let image = env::var("IMAGE").unwrap_or_else(|_| DEFAULT_IMAGE.to_owned());
    let text = vx(
        &["disk", "from-image", &image, "--name", name, "--json"],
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

/// Reads the ID that a `vx ... --json` call printed.
fn id_of(text: &str, what: &str) -> Result<String, Trouble> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        Trouble::Broken(
            anyhow::Error::new(error)
                .context(format!("{what} did not print JSON: {}", text.trim())),
        )
    })?;
    value
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Trouble::Broken(anyhow::anyhow!("{what} printed no id: {}", text.trim())))
}

/// While a machine is made or a point is looked at, any other message of `vx` is `Unclear`, not
/// `Refused` ("Results" in `docs/HANDOFF.md`).
fn making<T>(result: Result<T, Trouble>) -> Result<T, Trouble> {
    result.map_err(|trouble| match trouble {
        Trouble::Refused(reason) => Trouble::Unclear(reason),
        other => other,
    })
}

/// Reads the reason of a machine: `waiting`, or else why the start was called off.
/// The phase of a machine is not a reason.
fn machine_reason(value: &Value) -> Option<String> {
    value
        .get("waiting")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("calledOff")
                .and_then(|called_off| called_off.get("why"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
}

/// Whether a reason names no room or no capacity. These never make a dead point.
fn has_room_or_capacity(reason: &str) -> bool {
    has_word(reason, "room") || has_word(reason, "capacity")
}

/// The same as the regular expression `\bword\b`: `word` with no letter, digit or `_` beside it.
fn has_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    text.match_indices(word).any(|(at, _)| {
        !at.checked_sub(1)
            .is_some_and(|before| is_word(bytes[before]))
            && !bytes
                .get(at + word.len())
                .is_some_and(|&after| is_word(after))
    })
}

/// A reason without IDs and numbers, so that two reasons that differ only in those compare equal.
fn without_ids_and_numbers(text: &str) -> String {
    let mut without_ids = String::with_capacity(text.len());
    let mut skip_until = 0;
    let bytes = text.as_bytes();
    for (at, ch) in text.char_indices() {
        if at < skip_until {
            continue;
        }
        if id_ends_at(bytes, at).is_some_and(|end| {
            skip_until = end;
            true
        }) {
            without_ids.push_str("ID");
        } else {
            without_ids.push(ch);
        }
    }
    let mut out = String::with_capacity(without_ids.len());
    let mut in_number = false;
    for ch in without_ids.chars() {
        if ch.is_ascii_digit() {
            if !in_number {
                out.push('N');
                in_number = true;
            }
        } else {
            in_number = false;
            out.push(ch);
        }
    }
    out
}

/// The byte after an ID that starts at `at`: `[a-z]{3}_[0-9A-Za-z]+` between word boundaries.
fn id_ends_at(bytes: &[u8], at: usize) -> Option<usize> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if at > 0 && word(bytes[at - 1]) {
        return None;
    }
    let prefix = bytes.get(at..at + 3)?;
    if !prefix.iter().all(u8::is_ascii_lowercase) || bytes.get(at + 3) != Some(&b'_') {
        return None;
    }
    let mut end = at + 4;
    while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
        end += 1;
    }
    if end == at + 4 || bytes.get(end).is_some_and(|byte| word(*byte)) {
        return None;
    }
    Some(end)
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn is_called_off(value: &Value) -> bool {
    value.get("calledOff").is_some_and(|off| !off.is_null())
}

// --- The cluster ---

impl Cluster for Virtax {
    type Source = VirtaxSource;

    /// Removes what trials left behind. Only names beginning with `drill-try-` are touched.
    async fn clean(&self) -> anyhow::Result<usize> {
        if self.faults {
            wait_storage().await.map_err(waited)?;
        }
        remove_all_remembering(TRY_PREFIX, Some(&self.unremoved)).await
    }

    /// Makes a source machine with its extra disk, writes 0, then waits 5 seconds because of virtax#2008.
    async fn start(&self) -> Result<Self::Source, Trouble> {
        if self.faults {
            wait_storage().await?;
        }
        let prefix = new_name(TRY_PREFIX);
        // The extra disk is made here, before the sequence: making it during `plug` would add a delay that
        // hides the race of #2058.
        let boot = making(copy_disk(&self.image, &format!("{prefix}-boot")).await)?;
        let extra = making(create_extra_disk(&format!("{prefix}-extra")).await)?;
        let command = if self.faults {
            FAULT_SOURCE_COMMAND
        } else {
            SOURCE_COMMAND
        };
        let text = making(
            vx(
                &[
                    "machine",
                    "create",
                    &boot,
                    "--name",
                    &prefix,
                    "--net",
                    &format!("eth0={}", self.network),
                    "--memory",
                    "256M",
                    "--wait",
                    "--json",
                    "--",
                    "sh",
                    "-c",
                    command,
                ],
                MAKE_LIMIT,
            )
            .await,
        )?;
        let machine = id_of(&text, "vx machine create")?;
        let mut source = VirtaxSource {
            id: machine,
            prefix,
            extra,
            points: 0,
            faults: self.faults,
        };
        if !self.faults {
            making(source.write(0).await)?;
        }
        tokio::time::sleep(SETTLE).await;
        Ok(source)
    }

    /// Looks at a point by starting a fork of it in the isolated network. In fault mode it first waits for
    /// `virtax-storage`, and reads the blocks of the fork instead of `/proof`.
    async fn look(&self, point: &str) -> anyhow::Result<Look> {
        if self.faults {
            match wait_storage().await {
                Ok(()) => {}
                Err(Trouble::Broken(error)) => return Err(error),
                Err(trouble) => return Ok(Look::Unclear(trouble.to_string())),
            }
        }
        let faults = self.faults;
        let prefix = new_name(TRY_PREFIX);
        let options = ForkOptions {
            prefix: &prefix,
            network: &self.isolated,
            boot: None,
        };
        with_fork(point, options, async |started| match started {
            Started::Not(look) => Ok(look),
            Started::Runs(fork) => {
                let read = if faults {
                    read_fault_witness(&fork).await
                } else {
                    read_witness(&fork).await
                };
                match read {
                    Ok(witness) => Ok(Look::Runs(witness)),
                    Err(Trouble::Broken(error)) => Err(error),
                    Err(trouble @ Trouble::Unclear(_)) => Ok(Look::Unclear(trouble.to_string())),
                    Err(trouble) => Ok(Look::Stuck(trouble.to_string())),
                }
            }
        })
        .await?
    }

    /// Removes everything this tool made: the trial things and the base disk and networks.
    async fn close(&self) -> anyhow::Result<()> {
        remove_all(TRY_PREFIX).await?;
        remove_all(BASE_PREFIX).await?;
        Ok(())
    }
}

impl Source for VirtaxSource {
    /// Appends a larger number to `/proof` and, once that is synced, to `/witness/value`.
    ///
    /// A refusal is tried up to three times, one second apart. A write that ran out of time is `Stuck` and is
    /// not repeated.
    async fn write(&mut self, value: u64) -> Result<(), Trouble> {
        let command = write_command(value);
        let mut tries = 0;
        loop {
            tries += 1;
            let trouble = match inside(&self.id, &command, INSIDE_LIMIT).await {
                Ok(said) if said.code == 0 => return Ok(()),
                Ok(said) => Trouble::Refused(format!("write {value} exited with {}", said.code)),
                Err(trouble) => trouble,
            };
            if tries >= WRITE_TRIES || !matches!(trouble, Trouble::Refused(_)) {
                return Err(trouble);
            }
            tokio::time::sleep(WRITE_PAUSE).await;
        }
    }

    async fn capture(&mut self) -> Result<String, Trouble> {
        let name = format!("{}-point-{}", self.prefix, self.points);
        self.points += 1;
        let text = vx(
            &["machine", "capture", &self.id, "--name", &name, "--json"],
            OPERATION_LIMIT,
        )
        .await?;
        id_of(&text, "vx machine capture")
    }

    async fn plug(&mut self) -> Result<(), Trouble> {
        vx(
            &["machine", "plug", &self.id, "block", "extra", &self.extra],
            OPERATION_LIMIT,
        )
        .await?;
        Ok(())
    }

    async fn unplug(&mut self) -> Result<(), Trouble> {
        vx(&["machine", "unplug", &self.id, "extra"], OPERATION_LIMIT).await?;
        Ok(())
    }

    /// Hibernates and wakes. Answers true when the wake took more than 60 seconds.
    ///
    /// A wake that fails or takes more than 60 seconds gets 60 more, with `vx machine get`: the table in
    /// "Results" of `docs/HANDOFF.md`, through [`wake_verdict`].
    async fn hibernate(&mut self) -> Result<bool, Trouble> {
        vx(
            &["machine", "hibernate", &self.id, "--wait"],
            OPERATION_LIMIT,
        )
        .await?;
        let began = Instant::now();
        match vx(&["machine", "wake", &self.id, "--wait"], OPERATION_LIMIT).await {
            Ok(_) => Ok(began.elapsed() > SLOW_WAKE),
            Err(Trouble::Broken(error)) => Err(Trouble::Broken(error)),
            Err(trouble) => wake_verdict(&self.id, &trouble).await,
        }
    }

    /// Waits 5 seconds. Not `vx machine pause`.
    async fn pause(&mut self) -> Result<(), Trouble> {
        tokio::time::sleep(PAUSE).await;
        Ok(())
    }

    /// Kills `virtax-storage`: `sudo -n systemctl kill -s KILL virtax-storage`. Only fault mode has it.
    async fn crash(&mut self) -> Result<(), Trouble> {
        if !self.faults {
            return Err(Trouble::Broken(anyhow::anyhow!(
                "crash is only an operation of replay --faults"
            )));
        }
        let output = systemctl(&["kill", "-s", "KILL", "virtax-storage"], OPERATION_LIMIT).await?;
        if output.status.success() {
            Ok(())
        } else {
            Err(Trouble::Unclear(format!(
                "virtax-storage could not be killed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    async fn read(&mut self) -> Result<Witness, Trouble> {
        if self.faults {
            wait_storage().await?;
            return source_witness_in(&self.id, true).await;
        }
        source_witness(&self.id).await
    }
}

/// Runs `sudo -n systemctl ARGS` with a limit and answers its output.
async fn systemctl(args: &[&str], limit: Duration) -> Result<std::process::Output, Trouble> {
    let mut command = Command::new("sudo");
    command
        .arg("-n")
        .arg("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command.spawn().map_err(|error| {
        Trouble::Broken(anyhow::Error::new(error).context("sudo cannot be started"))
    })?;
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(Trouble::Broken(
            anyhow::Error::new(error).context("sudo cannot be read"),
        )),
        Err(_) => Err(Trouble::Unclear(format!(
            "sudo -n systemctl {} did not answer in {limit:?}",
            args.join(" ")
        ))),
    }
}

/// Waits until `virtax-storage` is active again: before a trial and before a look at a point in fault mode.
async fn wait_storage() -> Result<(), Trouble> {
    let deadline = Instant::now() + STORAGE_LIMIT;
    loop {
        let output =
            systemctl(&["is-active", "--quiet", "virtax-storage"], OPERATION_LIMIT).await?;
        if output.status.success() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Trouble::Unclear(format!(
                "virtax-storage is not active after {STORAGE_LIMIT:?}"
            )));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// In a call that answers `anyhow::Result`, a failed wait for `virtax-storage` is the drill's `Broken`.
fn waited(trouble: Trouble) -> anyhow::Error {
    match trouble {
        Trouble::Broken(error) => error,
        other => anyhow::Error::new(other),
    }
}

/// Reads the witness of the source machine, and when that fails uses the table for a wake in "Results" of
/// `docs/HANDOFF.md` on `vx machine get`.
async fn source_witness(machine: &str) -> Result<Witness, Trouble> {
    source_witness_in(machine, false).await
}

/// Reads the witness of the source machine, reading `/blocks` instead of `/proof` in fault mode.
async fn source_witness_in(machine: &str, faults: bool) -> Result<Witness, Trouble> {
    let read = if faults {
        read_fault_witness(machine).await
    } else {
        read_witness(machine).await
    };
    match read {
        Ok(witness) => Ok(witness),
        // No capacity, no answer from the API, or dropping the caches failed: the trial does not count.
        Err(trouble @ Trouble::Unclear(_)) => Err(trouble),
        Err(Trouble::Broken(error)) => Err(Trouble::Broken(error)),
        Err(trouble) => match wake_verdict(machine, &trouble).await {
            // Running: `Stuck`, because it still cannot be read.
            Ok(_) => Err(Trouble::Stuck(format!(
                "the witness of {machine} could not be read: {trouble}"
            ))),
            Err(other) => Err(other),
        },
    }
}

/// What a failed wake or an unreadable witness of the source machine means: the table in "Results" of
/// `docs/HANDOFF.md`. `trouble` says why the first call failed.
///
/// The state is read with `vx machine get` with the same 60 second limit as an operation. A machine that
/// does not run is asked again until 60 seconds have passed, since it may still start: a machine that then
/// runs is `Ok(true)`. `vx machine get` that keeps failing for 60 seconds is `Unclear`.
async fn wake_verdict(machine: &str, trouble: &Trouble) -> Result<bool, Trouble> {
    let deadline = Instant::now() + OPERATION_LIMIT;
    loop {
        match vx(&["machine", "get", machine, "--json"], OPERATION_LIMIT).await {
            Ok(text) => {
                let value = parse_json(&text);
                if value.get("phase").and_then(Value::as_str) == Some("running") {
                    // For the wake: Done, noted as slow. For the last witness: `Stuck`, because it still
                    // cannot be read.
                    return Ok(true);
                }
                if Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                return match machine_reason(&value) {
                    Some(reason) if has_room_or_capacity(&reason) => Err(Trouble::Unclear(reason)),
                    Some(reason) => Err(Trouble::Lost(reason)),
                    None => Err(Trouble::Stuck(format!(
                        "the machine does not run and gives no reason: {trouble}"
                    ))),
                };
            }
            Err(Trouble::Broken(error)) => return Err(Trouble::Broken(error)),
            Err(other) => {
                if Instant::now() >= deadline {
                    return Err(Trouble::Unclear(format!(
                        "vx machine get kept failing for {OPERATION_LIMIT:?}: {trouble}; then {other}"
                    )));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// The write of one number: append to `/proof` on disk, fsync it, then append to `/witness/value`.
///
/// `sync /proof` is ignored by the machine's busybox (`tests/samples/sync-proof.json`), so the disk write
/// uses `dd` with `oflag=append conv=notrunc,fsync`, as "When a gate fails" in `docs/HANDOFF.md` says. The
/// number reaches `/witness` (a tmpfs, so only in memory) only after the fsync succeeded.
fn write_command(value: u64) -> String {
    format!(
        "echo {value} | dd of=/proof oflag=append conv=notrunc,fsync 2>/dev/null && echo {value} >>/witness/value"
    )
}

/// Reads the witness of a machine in the order of "Rules for a finding": memory, then drop the caches, then
/// disk. A failure of `vx` is not data: it is tried again every second for up to 40 seconds.
pub async fn read_witness(machine: &str) -> Result<Witness, Trouble> {
    read_witness_in(machine, false).await
}

/// Reads the fault-mode witness of a fork: memory, drop the caches, then the blocks that `/blocks` holds from
/// 1 to the last number in memory. A failure of `vx` is not data: it is tried again for up to 40 seconds.
async fn read_fault_witness(machine: &str) -> Result<Witness, Trouble> {
    read_witness_in(machine, true).await
}

async fn read_witness_in(machine: &str, faults: bool) -> Result<Witness, Trouble> {
    let deadline = Instant::now() + WITNESS_LIMIT;
    loop {
        match read_witness_once(machine, faults).await {
            Ok(witness) => return Ok(witness),
            // No capacity or no answer from the API: stop, the trial does not count.
            // If dropping the caches fails, the point is unclear ("Rules for a finding").
            Err(trouble @ Trouble::Unclear(_)) => return Err(trouble),
            Err(Trouble::Broken(error)) => return Err(Trouble::Broken(error)),
            Err(trouble) => {
                if Instant::now() >= deadline {
                    return Err(Trouble::Stuck(format!(
                        "the witness of {machine} could not be read in {WITNESS_LIMIT:?}: {trouble}"
                    )));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn read_witness_once(machine: &str, faults: bool) -> Result<Witness, Trouble> {
    let memory = read_file(machine, "/witness/value").await?;
    drop_caches(machine).await?;
    if faults {
        let said = inside(machine, BLOCKS_COMMAND, INSIDE_LIMIT).await?;
        if said.code != 0 {
            return Err(Trouble::Refused(format!(
                "reading /blocks exited with {}",
                said.code
            )));
        }
        return Ok(Witness {
            memory: numbers(&memory),
            disk: Vec::new(),
            blocks: numbers(&said.output),
        });
    }
    let disk = read_file(machine, "/proof").await?;
    Ok(Witness {
        memory: numbers(&memory),
        disk: numbers(&disk),
        blocks: Vec::new(),
    })
}

/// Reads a file of a machine. `[ -e FILE ]` tells a file that is not there from one that could not be read:
/// when it is not there, the empty output is an empty list.
async fn read_file(machine: &str, path: &str) -> Result<String, Trouble> {
    let command = format!("if [ -e {path} ]; then cat {path}; fi");
    let said = inside(machine, &command, INSIDE_LIMIT).await?;
    if said.code == 0 {
        Ok(said.output)
    } else {
        Err(Trouble::Refused(format!(
            "reading {path} exited with {}",
            said.code
        )))
    }
}

async fn drop_caches(machine: &str) -> Result<(), Trouble> {
    let said = inside(machine, "echo 3 >/proc/sys/vm/drop_caches", INSIDE_LIMIT).await?;
    if said.code == 0 {
        Ok(())
    } else {
        Err(Trouble::Unclear(format!(
            "dropping caches exited with {}",
            said.code
        )))
    }
}

/// The numbers in a witness file. A last line without a line end is ignored: it may be half written.
fn numbers(text: &str) -> Vec<u64> {
    let ended = text.rfind('\n').map_or("", |at| &text[..=at]);
    ended
        .lines()
        .filter_map(|line| line.trim().parse::<u64>().ok())
        .collect()
}

// --- Forks ---

/// Copies the disks of a point, starts the fork, runs the probe, then removes the fork and the copies.
///
/// The probe gets [`Started::Runs`] with the ID of the fork, or [`Started::Not`] with the `Look` that says
/// why no fork runs.
pub async fn with_fork<T>(
    point: &str,
    options: ForkOptions<'_>,
    probe: impl AsyncFnOnce(Started) -> T,
) -> anyhow::Result<T> {
    let mut copies: Vec<String> = Vec::new();
    let mut fork: Option<String> = None;
    let fork_name = format!("{}-fork", options.prefix);
    let made = async {
        match point_ready(point).await? {
            Err(look) => Ok(Started::Not(look)),
            Ok(()) => match start_fork(point, &options, &mut copies).await? {
                Err(look) => Ok(Started::Not(look)),
                Ok(id) => {
                    fork = Some(id.clone());
                    match wait_fork(&id).await? {
                        Ok(()) => Ok(Started::Runs(id)),
                        Err(look) => Ok(Started::Not(look)),
                    }
                }
            },
        }
    }
    .await;
    let started = match made {
        Ok(started) => started,
        Err(error) => {
            remove_fork(fork.as_deref(), &fork_name, &copies).await;
            return Err(error);
        }
    };
    let answer = probe(started).await;
    remove_fork(fork.as_deref(), &fork_name, &copies).await;
    Ok(answer)
}

/// Removes the fork and every disk copy that was made for it.
///
/// Also removes a machine named `fork_name`: `vx machine create` may have made the fork and then failed
/// before printing its ID.
async fn remove_fork(fork: Option<&str>, fork_name: &str, copies: &[String]) {
    if let Some(id) = fork {
        remove_machine(id).await;
    }
    if let Ok(machines) = list_named("machine", "machines").await {
        for machine in machines.iter().filter(|item| item.name == fork_name) {
            remove_machine(&machine.id).await;
        }
    }
    for copy in copies {
        let _ = vx(&["disk", "remove", copy], OPERATION_LIMIT).await;
    }
}

/// Waits for a point to be ready or failed, up to 120 seconds.
async fn point_ready(point: &str) -> anyhow::Result<Result<(), Look>> {
    match vx(&["point", "wait", point], POINT_LIMIT).await {
        Ok(_) => Ok(Ok(())),
        Err(Trouble::Broken(error)) => Err(error),
        Err(trouble) => {
            let text = match vx(&["point", "get", point, "--json"], OPERATION_LIMIT).await {
                Ok(text) => text,
                Err(Trouble::Broken(error)) => return Err(error),
                Err(other) => {
                    return Ok(Err(Look::Unclear(format!(
                        "the point could not be read: {other}"
                    ))));
                }
            };
            let value = parse_json(&text);
            if let Some(failed) = value.get("failed").and_then(Value::as_str) {
                return Ok(Err(Look::Failed(failed.to_owned())));
            }
            if value.get("ready").and_then(Value::as_bool) == Some(true) {
                return Ok(Ok(()));
            }
            Ok(Err(match trouble {
                Trouble::Unclear(_) => Look::Unclear(format!("the point is not ready: {trouble}")),
                _ => Look::Stuck(format!(
                    "the point is neither ready nor failed in {POINT_LIMIT:?}: {trouble}"
                )),
            }))
        }
    }
}

/// Copies the disks of a point and starts the fork. Answers the ID of the fork, or the `Look` that says
/// why no machine was made.
async fn start_fork(
    point: &str,
    options: &ForkOptions<'_>,
    copies: &mut Vec<String>,
) -> anyhow::Result<Result<String, Look>> {
    let text = match vx(&["point", "get", point, "--json"], OPERATION_LIMIT).await {
        Ok(text) => text,
        Err(Trouble::Broken(error)) => return Err(error),
        Err(trouble) => {
            return Ok(Err(Look::Unclear(format!(
                "no machine was made: the point could not be read: {trouble}"
            ))));
        }
    };
    let value = parse_json(&text);
    let mut disks: Vec<(String, String)> = value
        .get("disks")
        .and_then(Value::as_array)
        .map(|disks| {
            disks
                .iter()
                .filter_map(|disk| {
                    let name = disk.get("name")?.as_str()?.to_owned();
                    let disk = disk.get("disk")?.as_str()?.to_owned();
                    Some((name, disk))
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(boot) = options.boot {
        // Another boot disk (K7): it is copied first, in place of the boot disk of the point.
        disks.retain(|(name, _)| name != "boot");
        disks.insert(0, ("boot".to_owned(), boot.to_owned()));
    } else if let Some(at) = disks.iter().position(|(name, _)| name == "boot") {
        let boot = disks.remove(at);
        disks.insert(0, boot);
    }
    if !disks.iter().any(|(name, _)| name == "boot") {
        return Ok(Err(Look::Unclear(
            "no machine was made: the point names no boot disk".to_owned(),
        )));
    }

    let mut boot_copy = String::new();
    let mut blocks: Vec<(String, String)> = Vec::new();
    for (disk_name, disk) in &disks {
        let name = format!("{}-{}", options.prefix, disk_name);
        let copy = match copy_disk(disk, &name).await {
            Ok(copy) => copy,
            Err(Trouble::Broken(error)) => return Err(error),
            Err(trouble) => {
                return Ok(Err(Look::Unclear(format!(
                    "no machine was made: disk {disk_name} could not be copied: {trouble}"
                ))));
            }
        };
        copies.push(copy.clone());
        if disk_name == "boot" {
            boot_copy = copy;
        } else {
            blocks.push((disk_name.clone(), copy));
        }
    }

    let fork_name = format!("{}-fork", options.prefix);
    let mut args: Vec<String> = vec![
        "machine".to_owned(),
        "create".to_owned(),
        boot_copy.clone(),
        "--point".to_owned(),
        point.to_owned(),
        "--name".to_owned(),
        fork_name,
        "--label".to_owned(),
        "drill=fork".to_owned(),
        "--net".to_owned(),
        format!("eth0={}", options.network),
        "--egress".to_owned(),
        "eth0=none".to_owned(),
    ];
    for (name, copy) in &blocks {
        args.push("--block".to_owned());
        args.push(format!("{name}={copy}"));
    }
    args.push("--json".to_owned());
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let text = match vx(&words, MAKE_LIMIT).await {
        Ok(text) => text,
        Err(Trouble::Broken(error)) => return Err(error),
        Err(trouble) => {
            return Ok(Err(Look::Unclear(format!(
                "no machine was made: {trouble}"
            ))));
        }
    };
    match id_of(&text, "vx machine create") {
        Ok(id) => Ok(Ok(id)),
        Err(Trouble::Broken(error)) => Err(error),
        Err(trouble) => Ok(Err(Look::Unclear(format!(
            "no machine was made: {trouble}"
        )))),
    }
}

/// Waits for a fork to run, answering `Ok(())` when it does, or the `Look` that says why it does not.
async fn wait_fork(fork: &str) -> anyhow::Result<Result<(), Look>> {
    let began = Instant::now();
    let mut reason_words: Option<String> = None;
    let mut reason_since = Instant::now();
    loop {
        match vx(&["machine", "get", fork, "--json"], OPERATION_LIMIT).await {
            Ok(text) => {
                let value = parse_json(&text);
                if value.get("phase").and_then(Value::as_str) == Some("running") {
                    return Ok(Ok(()));
                }
                let reason = machine_reason(&value);
                if let Some(why) = &reason {
                    if has_room_or_capacity(why) {
                        return Ok(Err(Look::Unclear(why.clone())));
                    }
                    if is_called_off(&value) {
                        return Ok(Err(Look::Dead(why.clone())));
                    }
                    let words = without_ids_and_numbers(why);
                    if reason_words.as_deref() != Some(words.as_str()) {
                        reason_words = Some(words);
                        reason_since = Instant::now();
                    }
                    if began.elapsed() >= FORK_WAIT && reason_since.elapsed() >= REASON_STABLE {
                        return Ok(Err(Look::Dead(why.clone())));
                    }
                } else {
                    // A reason that went away is not a reason that stayed.
                    reason_words = None;
                    reason_since = Instant::now();
                }
                if began.elapsed() >= FORK_LIMIT {
                    return Ok(Err(match reason {
                        Some(why) => Look::Unclear(format!(
                            "the fork did not run in {FORK_LIMIT:?} and its reason is still changing: {why}"
                        )),
                        None => Look::Stuck(format!(
                            "the fork did not run in {FORK_LIMIT:?} and gave no reason"
                        )),
                    }));
                }
            }
            Err(Trouble::Broken(error)) => return Err(error),
            Err(trouble) => {
                if began.elapsed() >= FORK_LIMIT {
                    return Ok(Err(Look::Unclear(format!(
                        "vx machine get kept failing: {trouble}"
                    ))));
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

// --- Listing and removing ---

struct Named {
    id: String,
    name: String,
}

/// The `id` and `name` of every item of a list command.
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

/// Whether `vx` said that the object does not exist any more: `no such machine` and the like.
fn already_gone(trouble: &Trouble) -> bool {
    matches!(trouble, Trouble::Refused(reason) if reason.starts_with("no such "))
}

/// Removes everything whose name begins with `prefix`, in the order machines, points, disks, networks.
/// Answers how many machines could not be removed. Something that is already gone counts as removed.
async fn remove_all(prefix: &str) -> anyhow::Result<usize> {
    remove_all_remembering(prefix, None).await
}

/// The same as [`remove_all`], but with `unremoved`: a machine that could not be removed counts as a leftover
/// on every call and is not tried again until it is gone from the list.
async fn remove_all_remembering(
    prefix: &str,
    unremoved: Option<&RefCell<HashSet<String>>>,
) -> anyhow::Result<usize> {
    let mut left = 0;
    let machines = list_named("machine", "machines").await?;
    if let Some(known) = unremoved {
        let listed: HashSet<&str> = machines.iter().map(|machine| machine.id.as_str()).collect();
        known.borrow_mut().retain(|id| listed.contains(id.as_str()));
    }
    for machine in machines.iter().filter(|item| item.name.starts_with(prefix)) {
        if unremoved.is_some_and(|known| known.borrow().contains(&machine.id)) {
            left += 1;
            continue;
        }
        let _ = vx(
            &["machine", "stop", &machine.id, "--force", "--wait"],
            OPERATION_LIMIT,
        )
        .await;
        let removed = match vx(
            &["machine", "remove", &machine.id, "--disks", "all"],
            OPERATION_LIMIT,
        )
        .await
        {
            Ok(_) => true,
            Err(trouble) if already_gone(&trouble) => true,
            Err(_) => false,
        };
        if removed {
            if let Some(known) = unremoved {
                known.borrow_mut().remove(&machine.id);
            }
        } else {
            left += 1;
            if let Some(known) = unremoved {
                known.borrow_mut().insert(machine.id.clone());
            }
        }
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
    Ok(left)
}

async fn remove_machine(id: &str) {
    let _ = vx(
        &["machine", "stop", id, "--force", "--wait"],
        OPERATION_LIMIT,
    )
    .await;
    let _ = vx(
        &["machine", "remove", id, "--disks", "all"],
        OPERATION_LIMIT,
    )
    .await;
}
