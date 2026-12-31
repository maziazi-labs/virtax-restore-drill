//! A stand-in `vx` for the tests of the drill.
//!
//! It keeps a small cluster in the directory named by `FAKE_VX_DIR`: machines, disks, networks and points.
//! Inside a machine, `/proof` and `/witness/value` are lists of numbers.
//!
//! Files in `FAKE_VX_DIR` let a test steer it:
//! - `hang`: text that makes a call hang (or `*` for every call); while it hangs it ignores `SIGTERM`
//! - `refuse`: how many following calls to refuse with a conflict
//! - `gone`: a name for objects that are listed but already gone when something is asked of them
//! - `dead-wake`: the ID of a machine whose wake fails, with `calledOff` on the next `machine get`
//! - `slow-wake`: seconds and a count; that many `machine wake` calls take that long, the machine running
//! - `refuse-wake`: how many following `machine wake` calls to refuse with a conflict
//! - `waiting`: text that `machine get` shows as `waiting`
//! - `called-off`: text that `machine get` shows as `calledOff.why`
//! - `die-on-plug`: text that stops the machine, as `calledOff`, when the next disk is plugged
//! - `drop-caches-fails`: when present, `drop_caches` inside a machine exits 1
//! - `abort-wake`: when present, `machine wake` dies by a signal
//! - `abort`: text that makes a call die by a signal (or `*` for every call)
//! - `stopped`: when present, `machine get` shows the machine as stopped
//! - `changing-waiting`: when present, `machine get` shows a reason that changes every call
//! - `changing-ids`: when present, `machine get` shows a reason that changes only in IDs and numbers
//! - `point-failed`: when present, `point wait` fails and `point get` shows `failed` with this text
//! - `shape`: the shape kind that `point get` shows, `efi` or `oci`
//! - `gap-waiting`: when present, `machine get` shows a reason, then none, then the same reason again
//! - `lose-create-id`: when present, `machine create` makes the machine and then dies by a signal
//! - `unremovable`: text; a machine whose name contains it refuses `machine remove`
//! - `crashed`: when present, the next capture loses the last block of `/blocks` (fault mode)

use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    next: u64,
    #[serde(default)]
    machines: Vec<Machine>,
    #[serde(default)]
    disks: Vec<Disk>,
    #[serde(default)]
    networks: Vec<Network>,
    #[serde(default)]
    points: Vec<Point>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Machine {
    id: String,
    name: String,
    phase: String,
    wanted: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    waiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    called_off: Option<String>,
    #[serde(default)]
    disks: Vec<NamedRef>,
    #[serde(default)]
    proof: Vec<u64>,
    #[serde(default)]
    memory: Vec<u64>,
    #[serde(default)]
    proof_exists: bool,
    #[serde(default)]
    memory_exists: bool,
    /// The numbers that `/blocks` holds in fault mode. Empty in normal trials.
    #[serde(default)]
    blocks: Vec<u64>,
    /// Whether this machine runs the fault-mode writer.
    #[serde(default)]
    writer: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Disk {
    id: String,
    name: String,
    #[serde(default)]
    ready: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Network {
    id: String,
    name: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Point {
    id: String,
    name: String,
    of: String,
    #[serde(default)]
    ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    #[serde(default)]
    disks: Vec<NamedRef>,
    #[serde(default)]
    proof: Vec<u64>,
    #[serde(default)]
    memory: Vec<u64>,
    #[serde(default)]
    proof_exists: bool,
    #[serde(default)]
    memory_exists: bool,
    #[serde(default)]
    blocks: Vec<u64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct NamedRef {
    name: String,
    disk: String,
}

/// A failure of `vx`, with the class that `vx` gives it on the real cluster.
struct Failure {
    class: &'static str,
    reason: String,
    /// `vx machine exec` exits 125 for every failure, while it prints the class of the failure.
    inside: bool,
}

impl Failure {
    fn invalid(reason: impl Into<String>) -> Self {
        Self {
            class: "invalid",
            reason: reason.into(),
            inside: false,
        }
    }

    fn missing(reason: impl Into<String>) -> Self {
        Self {
            class: "missing",
            reason: reason.into(),
            inside: false,
        }
    }

    fn conflict(reason: impl Into<String>) -> Self {
        Self {
            class: "conflict",
            reason: reason.into(),
            inside: false,
        }
    }

    fn exit(&self) -> u8 {
        if self.inside {
            return 125;
        }
        match self.class {
            "invalid" => 2,
            "missing" => 3,
            "conflict" => 4,
            "exhausted" => 5,
            "forbidden" => 6,
            _ => 7,
        }
    }
}

/// The words of one call, split into positional words, `--flag value` options and what follows `--`.
struct Words {
    positional: Vec<String>,
    options: Vec<(String, String)>,
    rest: Vec<String>,
}

impl Words {
    fn value(&self, flag: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(name, _)| name == flag)
            .map(|(_, value)| value.as_str())
    }

    fn values(&self, flag: &str) -> Vec<&str> {
        self.options
            .iter()
            .filter(|(name, _)| name == flag)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    fn at(&self, index: usize) -> Option<&str> {
        self.positional.get(index).map(String::as_str)
    }
}

fn parse(args: &[String]) -> Words {
    const FLAGS: [&str; 5] = ["json", "wait", "no-terminal", "force", "input"];
    let mut positional = Vec::new();
    let mut options = Vec::new();
    let mut rest = Vec::new();
    let mut after = false;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if after {
            rest.push(word.clone());
            continue;
        }
        if word == "--" {
            after = true;
            continue;
        }
        if let Some(flag) = word.strip_prefix("--") {
            if FLAGS.contains(&flag) {
                options.push((flag.to_owned(), String::new()));
            } else {
                options.push((flag.to_owned(), words.next().cloned().unwrap_or_default()));
            }
        } else {
            positional.push(word.clone());
        }
    }
    Words {
        positional,
        options,
        rest,
    }
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

fn load(dir: &Path) -> State {
    fs::read_to_string(state_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(dir: &Path, state: &State) {
    if let Ok(text) = serde_json::to_string(state) {
        let _ = fs::write(state_path(dir), text);
    }
}

fn append_line(path: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

fn hang_pattern(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("hang")).ok()?;
    let text = text.trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

fn hangs(dir: &Path, line: &str) -> bool {
    match hang_pattern(dir) {
        Some(pattern) if pattern == "*" => true,
        Some(pattern) => line.contains(&pattern),
        None => false,
    }
}

/// Hangs forever, with `SIGTERM` ignored.
///
/// `SIG_IGN` stays across `exec`, so the process replaces itself once with a shell that sets
/// `trap '' TERM` and execs this program again. The ID does not change.
fn hang(dir: &Path) -> ! {
    let _ = fs::write(dir.join("pid"), std::process::id().to_string());
    if env::var_os("FAKE_VX_IGNORES_TERM").is_none() {
        let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("fake-vx"));
        let error = Command::new("/bin/sh")
            .arg("-c")
            .arg("trap '' TERM; FAKE_VX_IGNORES_TERM=1 exec \"$0\" \"$@\"")
            .arg(&exe)
            .args(env::args().skip(1))
            .exec();
        eprintln!("error: cannot ignore SIGTERM: {error}");
        std::process::exit(70);
    }
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

/// Takes one call off the `refuse` count, if there are any left.
fn refused(dir: &Path) -> bool {
    let path = dir.join("refuse");
    let Ok(text) = fs::read_to_string(&path) else {
        return false;
    };
    let count = text.trim().parse::<u32>().unwrap_or(0);
    if count == 0 {
        return false;
    }
    let _ = fs::write(&path, (count - 1).to_string());
    true
}

fn gone_name(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("gone")).ok()?;
    let name = text.trim();
    if name.is_empty() {
        Some("drill-try-gone".to_owned())
    } else {
        Some(name.to_owned())
    }
}

fn is_ghost(id: &str, dir: &Path) -> bool {
    gone_name(dir).is_some() && matches!(id, "mch_gone" | "dsk_gone" | "net_gone" | "pnt_gone")
}

/// Whether the call is the wake of a machine that never comes back, as after `plug`.
fn fails_wake(dir: &Path, words: &Words) -> bool {
    if words.at(1) != Some("wake") {
        return false;
    }
    let Some(id) = words.at(2) else { return false };
    fs::read_to_string(dir.join("dead-wake"))
        .map(|text| text.trim() == id)
        .unwrap_or(false)
}

/// How many following `machine wake` calls take `slow-wake` seconds instead of answering at once.
fn slow_wake(dir: &Path, words: &Words) -> Option<Duration> {
    if words.at(1) != Some("wake") {
        return None;
    }
    let text = fs::read_to_string(dir.join("slow-wake")).ok()?;
    let mut parts = text.split_whitespace();
    let seconds = parts.next()?.parse::<u64>().ok()?;
    let count = parts
        .next()
        .and_then(|left| left.parse::<u32>().ok())
        .unwrap_or(1);
    if count == 0 {
        return None;
    }
    let _ = fs::write(dir.join("slow-wake"), format!("{seconds} {}", count - 1));
    Some(Duration::from_secs(seconds))
}

/// Takes one call off the `refuse-wake` count: only `machine wake` is refused, everything else works.
fn refused_wake(dir: &Path, words: &Words) -> bool {
    if words.at(1) != Some("wake") {
        return false;
    }
    let path = dir.join("refuse-wake");
    let Ok(text) = fs::read_to_string(&path) else {
        return false;
    };
    let count = text.trim().parse::<u32>().unwrap_or(0);
    if count == 0 {
        return false;
    }
    let _ = fs::write(&path, (count - 1).to_string());
    true
}

fn main() -> ExitCode {
    let dir = match env::var_os("FAKE_VX_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => {
            eprintln!("error: FAKE_VX_DIR is not set");
            return ExitCode::from(70);
        }
    };
    let _ = fs::create_dir_all(&dir);
    let args: Vec<String> = env::args().skip(1).collect();
    let line = args.join(" ");
    if env::var_os("FAKE_VX_IGNORES_TERM").is_none() {
        append_line(&dir.join("calls"), &line);
    }
    if hangs(&dir, &line) {
        hang(&dir);
    }
    if let Some(pattern) = control(&dir, "abort")
        && (pattern == "*" || line.contains(&pattern))
    {
        // Killed by a signal, so `vx` itself broke and not the cluster.
        std::process::abort();
    }
    let json = args
        .iter()
        .take_while(|word| word.as_str() != "--")
        .any(|word| word == "--json");
    if refused(&dir) {
        let failure = Failure::conflict("the cluster is busy with another change");
        return print_failure(&failure, json);
    }
    let words = parse(&args);
    let mut state = load(&dir);
    if let Some(seconds) = slow_wake(&dir, &words) {
        if let Some(machine) = state
            .machines
            .iter_mut()
            .find(|machine| machine.id == words.at(2).unwrap_or(""))
        {
            machine.phase = "running".to_owned();
            machine.wanted = "running".to_owned();
            machine.waiting = None;
            machine.called_off = None;
        }
        save(&dir, &state);
        thread::sleep(seconds);
    }
    if words.at(1) == Some("wake") && control(&dir, "abort-wake").is_some() {
        // Killed by a signal, so `vx` itself broke and not the cluster.
        std::process::abort();
    }
    if refused_wake(&dir, &words) {
        return print_failure(
            &Failure::conflict("the wake was refused: the worker is still busy"),
            json,
        );
    }
    if fails_wake(&dir, &words) {
        // The machine is gone: the wake is refused, and `vx machine get` says why it was called off.
        if let Some(machine) = state
            .machines
            .iter_mut()
            .find(|machine| machine.id == words.at(2).unwrap_or(""))
        {
            machine.phase = "stopped".to_owned();
            machine.called_off = Some(
                "the machine was lost while its block devices changed: the state has no such disk"
                    .to_owned(),
            );
            save(&dir, &state);
        }
        return print_failure(
            &Failure::conflict("the machine cannot be woken: its state is gone"),
            json,
        );
    }
    let outcome = run(&mut state, &dir, &words, json);
    match outcome {
        Ok(code) => {
            save(&dir, &state);
            ExitCode::from(code)
        }
        Err(failure) => print_failure(&failure, json),
    }
}

fn print_failure(failure: &Failure, json: bool) -> ExitCode {
    if json {
        eprintln!(
            "{}",
            json!({ "failure": failure.class, "reason": failure.reason })
        );
    } else {
        eprintln!("error: {}", failure.reason);
    }
    ExitCode::from(failure.exit())
}

fn run(state: &mut State, dir: &Path, words: &Words, json: bool) -> Result<u8, Failure> {
    let group = words.at(0).unwrap_or("");
    let action = words.at(1).unwrap_or("");
    match (group, action) {
        ("node", "list") => {
            if json {
                println!("{}", json!({ "nodes": [] }));
            } else {
                println!("worker-0");
            }
            Ok(0)
        }

        ("network", "create") => {
            let name = words.value("name").unwrap_or("");
            let id = fresh(state, "net");
            state.networks.push(Network {
                id: id.clone(),
                name: name.to_owned(),
            });
            print_id(&id, json);
            Ok(0)
        }
        ("network", "list") => {
            let mut items: Vec<Value> = state
                .networks
                .iter()
                .map(|network| json!({ "id": network.id, "name": network.name }))
                .collect();
            if let Some(name) = gone_name(dir) {
                items.push(json!({ "id": "net_gone", "name": name }));
            }
            println!("{}", json!({ "networks": items }));
            Ok(0)
        }
        ("network", "remove") => {
            let id = words.at(2).unwrap_or("");
            if is_ghost(id, dir) {
                return Err(Failure::missing("no such network"));
            }
            let before = state.networks.len();
            state.networks.retain(|network| network.id != id);
            if state.networks.len() == before {
                return Err(Failure::missing("no such network"));
            }
            Ok(0)
        }

        ("disk", "from-image" | "copy" | "create") => {
            let name = words.value("name").unwrap_or("");
            if action == "copy" {
                let source = words.at(2).unwrap_or("");
                if is_ghost(source, dir) || !state.disks.iter().any(|disk| disk.id == source) {
                    return Err(Failure::missing("no such disk"));
                }
            }
            let id = fresh(state, "dsk");
            state.disks.push(Disk {
                id: id.clone(),
                name: name.to_owned(),
                ready: true,
            });
            print_id(&id, json);
            Ok(0)
        }
        ("disk", "wait") => {
            let id = words.at(2).unwrap_or("");
            if is_ghost(id, dir) || !state.disks.iter().any(|disk| disk.id == id) {
                return Err(Failure::missing("no such disk"));
            }
            Ok(0)
        }
        ("disk", "list") => {
            let mut items: Vec<Value> = state
                .disks
                .iter()
                .map(|disk| json!({ "id": disk.id, "name": disk.name, "ready": disk.ready }))
                .collect();
            if let Some(name) = gone_name(dir) {
                items.push(json!({ "id": "dsk_gone", "name": name, "ready": true }));
            }
            println!("{}", json!({ "disks": items }));
            Ok(0)
        }
        ("disk", "remove") => {
            let id = words.at(2).unwrap_or("");
            if is_ghost(id, dir) {
                return Err(Failure::missing("no such disk"));
            }
            let before = state.disks.len();
            state.disks.retain(|disk| disk.id != id);
            if state.disks.len() == before {
                return Err(Failure::missing("no such disk"));
            }
            Ok(0)
        }

        ("machine", "create") => {
            let boot = words.at(2).unwrap_or("");
            if is_ghost(boot, dir) || !state.disks.iter().any(|disk| disk.id == boot) {
                return Err(Failure::missing("no such disk"));
            }
            let name = words.value("name").unwrap_or("").to_owned();
            let blocks: Vec<NamedRef> = words
                .values("block")
                .into_iter()
                .filter_map(|block| {
                    let (name, disk) = block.split_once('=')?;
                    Some(NamedRef {
                        name: name.to_owned(),
                        disk: disk.to_owned(),
                    })
                })
                .collect();
            let (proof, memory, proof_exists, memory_exists, blocks_held, other_disks) =
                match words.value("point") {
                    Some(point_id) => {
                        let found = state
                            .points
                            .iter()
                            .find(|found| found.id == point_id)
                            .cloned()
                            .ok_or_else(|| Failure::missing("no such point"))?;
                        // A disk named by `--block` replaces the disk of the point with that name.
                        let other: Vec<NamedRef> = found
                            .disks
                            .iter()
                            .filter(|disk| {
                                disk.name != "boot"
                                    && !blocks.iter().any(|block| block.name == disk.name)
                            })
                            .cloned()
                            .collect();
                        (
                            found.proof,
                            found.memory,
                            found.proof_exists,
                            found.memory_exists,
                            found.blocks,
                            other,
                        )
                    }
                    None => (Vec::new(), Vec::new(), false, false, Vec::new(), Vec::new()),
                };
            // The fault-mode source machine runs the writer, which has noted 1 to 4 so far.
            let writer = words.rest.join(" ").contains("of=/blocks");
            let (memory, memory_exists, blocks_held) = if writer {
                (vec![1, 2, 3, 4], true, vec![1, 2, 3, 4])
            } else {
                (memory, memory_exists, blocks_held)
            };
            let mut disks = vec![NamedRef {
                name: "boot".to_owned(),
                disk: boot.to_owned(),
            }];
            disks.extend(other_disks);
            disks.extend(blocks);
            let machine = Machine {
                id: fresh(state, "mch"),
                name,
                phase: "running".to_owned(),
                wanted: "running".to_owned(),
                waiting: None,
                called_off: None,
                disks,
                proof,
                memory,
                proof_exists,
                memory_exists,
                blocks: blocks_held,
                writer,
            };
            let answer = json!({
                "id": machine.id,
                "name": machine.name,
                "phase": machine.phase,
                "wanted": machine.wanted,
            });
            state.machines.push(machine);
            if control(dir, "lose-create-id").is_some() {
                // The machine exists, but `vx` dies before it prints the ID.
                save(dir, state);
                std::process::abort();
            }
            println!("{answer}");
            Ok(0)
        }
        ("machine", "get") => {
            let id = words.at(2).unwrap_or("");
            let machine = shown_machine(state, dir, id)?;
            println!("{machine}");
            Ok(0)
        }
        ("machine", "list") => {
            let mut items: Vec<Value> = state
                .machines
                .iter()
                .map(|machine| {
                    json!({ "id": machine.id, "name": machine.name, "phase": machine.phase })
                })
                .collect();
            if let Some(name) = gone_name(dir) {
                items.push(json!({ "id": "mch_gone", "name": name, "phase": "running" }));
            }
            println!("{}", json!({ "machines": items }));
            Ok(0)
        }
        ("machine", "stop") => {
            let id = words.at(2).unwrap_or("");
            let machine = find_machine(state, dir, id)?;
            machine.phase = "stopped".to_owned();
            machine.wanted = "stopped".to_owned();
            Ok(0)
        }
        ("machine", "remove") => {
            let id = words.at(2).unwrap_or("");
            let machine = find_machine(state, dir, id)?.clone();
            if let Some(text) = control(dir, "unremovable")
                && machine.name.contains(&text)
            {
                return Err(Failure::conflict(
                    "the machine's disks are not let go yet: disk layer lyr_x is not whole in the pool",
                ));
            }
            if words.value("disks") == Some("all") {
                let attached: Vec<String> =
                    machine.disks.iter().map(|disk| disk.disk.clone()).collect();
                state.disks.retain(|disk| !attached.contains(&disk.id));
            }
            state.machines.retain(|found| found.id != id);
            Ok(0)
        }
        ("machine", "capture") => {
            let id = words.at(2).unwrap_or("");
            let machine = find_machine(state, dir, id)?.clone();
            let name = words.value("name").unwrap_or("").to_owned();
            let capture = fresh(state, "pnt");
            let mut blocks_held = machine.blocks.clone();
            // A capture during the storage outage loses the last block that the writer noted in memory.
            if control(dir, "crashed").is_some() {
                blocks_held.pop();
                let _ = fs::remove_file(dir.join("crashed"));
            }
            state.points.push(Point {
                id: capture.clone(),
                name,
                of: machine.id.clone(),
                ready: true,
                failed: None,
                disks: machine.disks.clone(),
                proof: machine.proof.clone(),
                memory: machine.memory.clone(),
                proof_exists: machine.proof_exists,
                memory_exists: machine.memory_exists,
                blocks: blocks_held,
            });
            // The writer goes on: it notes the next number after the capture.
            if machine.writer
                && let Some(source) = state
                    .machines
                    .iter_mut()
                    .find(|found| found.id == machine.id)
            {
                let next = source.memory.last().copied().unwrap_or(0) + 1;
                source.blocks.push(next);
                source.memory.push(next);
                source.memory_exists = true;
            }
            print_id(&capture, json);
            Ok(0)
        }
        ("machine", "plug") => {
            let id = words.at(2).unwrap_or("");
            let device_name = words.at(4).unwrap_or("");
            let disk = words.at(5).unwrap_or("");
            if !state.disks.iter().any(|found| found.id == disk) {
                return Err(Failure::missing("no such disk"));
            }
            let machine = find_machine(state, dir, id)?;
            machine.disks.push(NamedRef {
                name: device_name.to_owned(),
                disk: disk.to_owned(),
            });
            if let Some(why) = control(dir, "die-on-plug") {
                machine.phase = "stopped".to_owned();
                machine.wanted = "stopped".to_owned();
                machine.called_off = Some(why);
            }
            Ok(0)
        }
        ("machine", "unplug") => {
            let id = words.at(2).unwrap_or("");
            let device_name = words.at(3).unwrap_or("");
            let machine = find_machine(state, dir, id)?;
            let before = machine.disks.len();
            machine.disks.retain(|disk| disk.name != device_name);
            if machine.disks.len() == before {
                return Err(Failure::missing(
                    "the machine has no block or net of this name",
                ));
            }
            Ok(0)
        }
        ("machine", "hibernate") => {
            let id = words.at(2).unwrap_or("");
            let machine = find_machine(state, dir, id)?;
            machine.phase = "hibernated".to_owned();
            machine.wanted = "hibernated".to_owned();
            Ok(0)
        }
        ("machine", "wake") => {
            let id = words.at(2).unwrap_or("");
            let machine = find_machine(state, dir, id)?;
            machine.phase = "running".to_owned();
            machine.wanted = "running".to_owned();
            Ok(0)
        }
        ("machine", "exec") => exec(state, dir, words),

        ("point", "wait") => {
            let id = words.at(2).unwrap_or("");
            let point = find_point(state, dir, id)?;
            if let Some(failed) = control(dir, "point-failed") {
                return Err(Failure::conflict(failed));
            }
            if let Some(failed) = &point.failed {
                return Err(Failure::conflict(failed.clone()));
            }
            Ok(0)
        }
        ("point", "get") => {
            let id = words.at(2).unwrap_or("");
            let point = find_point(state, dir, id)?;
            let mut answer = json!({
                "id": point.id,
                "name": point.name,
                "of": point.of,
                "ready": point.ready,
                "disks": point.disks.iter().map(|disk| json!({ "name": disk.name, "disk": disk.disk })).collect::<Vec<_>>(),
            });
            if let Some(kind) = control(dir, "shape") {
                answer["shape"] = json!({ "kind": kind });
            }
            if let Some(failed) = control(dir, "point-failed") {
                answer["failed"] = json!(failed);
            } else if let Some(failed) = &point.failed {
                answer["failed"] = json!(failed);
            }
            println!("{answer}");
            Ok(0)
        }
        ("point", "list") => {
            let mut items: Vec<Value> = state
                .points
                .iter()
                .map(|point| json!({ "id": point.id, "name": point.name }))
                .collect();
            if let Some(name) = gone_name(dir) {
                items.push(json!({ "id": "pnt_gone", "name": name }));
            }
            println!("{}", json!({ "points": items }));
            Ok(0)
        }
        ("point", "remove") => {
            let id = words.at(2).unwrap_or("");
            if is_ghost(id, dir) {
                return Err(Failure::missing("no such point"));
            }
            let before = state.points.len();
            state.points.retain(|point| point.id != id);
            if state.points.len() == before {
                return Err(Failure::missing("no such point"));
            }
            Ok(0)
        }

        _ => Err(Failure::invalid(format!(
            "unknown command: {}",
            words.positional.join(" ")
        ))),
    }
}

fn fresh(state: &mut State, prefix: &str) -> String {
    state.next += 1;
    format!("{prefix}_{}", state.next)
}

fn print_id(id: &str, json: bool) {
    if json {
        println!("{}", json!({ "id": id }));
    } else {
        println!("{id}");
    }
}

fn find_machine<'a>(
    state: &'a mut State,
    dir: &Path,
    id: &str,
) -> Result<&'a mut Machine, Failure> {
    if is_ghost(id, dir) {
        return Err(Failure::missing("no such machine"));
    }
    state
        .machines
        .iter_mut()
        .find(|machine| machine.id == id)
        .ok_or_else(|| Failure::missing("no such machine"))
}

fn find_point<'a>(state: &'a mut State, dir: &Path, id: &str) -> Result<&'a mut Point, Failure> {
    if is_ghost(id, dir) {
        return Err(Failure::missing("no such point"));
    }
    state
        .points
        .iter_mut()
        .find(|point| point.id == id)
        .ok_or_else(|| Failure::missing("no such point"))
}

/// The text of a control file, when it exists and is not empty.
fn control(dir: &Path, name: &str) -> Option<String> {
    let text = fs::read_to_string(dir.join(name)).ok()?;
    let text = text.trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

/// The JSON of one machine, as `vx machine get --json` prints it.
fn shown_machine(state: &State, dir: &Path, id: &str) -> Result<Value, Failure> {
    if is_ghost(id, dir) {
        return Err(Failure::missing("no such machine"));
    }
    let machine = state
        .machines
        .iter()
        .find(|machine| machine.id == id)
        .ok_or_else(|| Failure::missing("no such machine"))?;
    let phase = match control(dir, "stopped") {
        Some(_) => "stopped".to_owned(),
        None => machine.phase.clone(),
    };
    let mut answer = json!({
        "id": machine.id,
        "name": machine.name,
        "phase": phase,
        "wanted": machine.wanted,
    });
    let waiting = if control(dir, "changing-waiting").is_some() {
        Some(next_of(dir, "changing-waiting-count", &["alpha", "beta"]).unwrap_or_default())
    } else if control(dir, "changing-ids").is_some() {
        let n = next_of(dir, "changing-ids-count", &["1", "2", "3"]).unwrap_or_default();
        Some(format!(
            "its point pnt_{n}0 failed: machine mch_{n}0 is gone"
        ))
    } else if control(dir, "gap-waiting").is_some() {
        // The same reason for 10 calls, then none for 35 calls, then the same reason again.
        let n = next_count(dir, "gap-waiting-count");
        if !(10..45).contains(&n) {
            Some("the fork waits for a worker".to_owned())
        } else {
            None
        }
    } else {
        control(dir, "waiting").or_else(|| machine.waiting.clone())
    };
    if let Some(waiting) = waiting {
        answer["waiting"] = json!(waiting);
    }
    if let Some(why) = control(dir, "called-off").or_else(|| machine.called_off.clone()) {
        answer["calledOff"] = json!({ "doing": "start", "why": why });
    }
    Ok(answer)
}

/// The next number of a counter kept in a file, and the number before it.
fn next_count(dir: &Path, name: &str) -> usize {
    let path = dir.join(name);
    let count = fs::read_to_string(&path)
        .ok()
        .and_then(|text| text.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let _ = fs::write(&path, (count + 1).to_string());
    count
}

/// The next word of a cycle kept in a counter file.
fn next_of(dir: &Path, name: &str, cycle: &[&str]) -> Option<String> {
    let count = next_count(dir, name);
    cycle
        .get(count % cycle.len())
        .map(|word| (*word).to_owned())
}

fn exec(state: &mut State, dir: &Path, words: &Words) -> Result<u8, Failure> {
    let id = words.at(2).unwrap_or("");
    if is_ghost(id, dir) {
        let mut failure = Failure::missing("no such machine");
        failure.inside = true;
        return Err(failure);
    }
    let Some(machine) = state.machines.iter_mut().find(|machine| machine.id == id) else {
        let mut failure = Failure::missing("no such machine");
        failure.inside = true;
        return Err(failure);
    };
    if machine.phase != "running" {
        let mut failure = Failure::conflict(format!("the machine is {}", machine.phase));
        failure.inside = true;
        return Err(failure);
    }
    let script = if words.rest.first().map(String::as_str) == Some("sh")
        && words.rest.get(1).map(String::as_str) == Some("-c")
    {
        words.rest.get(2).cloned().unwrap_or_default()
    } else {
        words.rest.join(" ")
    };
    let command = script
        .strip_prefix("( ")
        .and_then(|rest| rest.strip_suffix(" ); echo \"drill-exit:$?\""))
        .unwrap_or(&script)
        .to_owned();
    let (code, output) = speak(dir, machine, &command);
    print!("{output}");
    println!("drill-exit:{code}");
    Ok(u8::try_from(code.rem_euclid(256)).unwrap_or(255))
}

/// Runs the small shell programs the drill sends into a machine.
fn speak(dir: &Path, machine: &mut Machine, command: &str) -> (i32, String) {
    let mut output = String::new();
    let mut code = 0;
    for part in command.split("&&") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (part_code, part_output) = speak_part(dir, machine, part);
        output.push_str(&part_output);
        code = part_code;
        if code != 0 {
            break;
        }
    }
    (code, output)
}

fn speak_part(dir: &Path, machine: &mut Machine, part: &str) -> (i32, String) {
    // The blocks command of fault mode: answers the numbers that `/blocks` holds from 1 to the last number
    // in memory.
    if part.contains("dd if=/blocks") {
        let m = if machine.memory_exists {
            machine.memory.last().copied().unwrap_or(0)
        } else {
            0
        };
        let mut output = String::new();
        for number in &machine.blocks {
            if (1..=m).contains(number) {
                output.push_str(&format!("{number}\n"));
            }
        }
        return (0, output);
    }
    // `if [ -e PATH ]; then CAT; fi`
    if let Some(rest) = part.strip_prefix("if [ -e ") {
        let Some((path, then)) = rest.split_once(" ]; then ") else {
            return (2, String::new());
        };
        let path = path.trim();
        let body = then
            .trim_end_matches("fi")
            .trim()
            .trim_end_matches(';')
            .trim();
        if exists(machine, path) {
            return speak_part(dir, machine, body);
        }
        return (0, String::new());
    }
    if part.contains("drop_caches") {
        if control(dir, "drop-caches-fails").is_some() {
            return (1, String::new());
        }
        return (0, String::new());
    }
    if part.starts_with("mkdir") || part.starts_with("sync") {
        return (0, String::new());
    }
    if let Some(number) = appended_to(part, "/proof") {
        machine.proof.push(number);
        machine.proof_exists = true;
        return (0, String::new());
    }
    if let Some(number) = appended_to(part, "/witness/value") {
        machine.memory.push(number);
        machine.memory_exists = true;
        return (0, String::new());
    }
    if let Some(path) = part.strip_prefix("cat ").map(str::trim) {
        let path = path.trim_matches('"');
        if !exists(machine, path) {
            return (1, String::new());
        }
        let list: &[u64] = match path {
            "/proof" => &machine.proof,
            "/witness/value" => &machine.memory,
            _ => return (1, String::new()),
        };
        let mut output = String::new();
        for number in list {
            output.push_str(&format!("{number}\n"));
        }
        return (0, output);
    }
    // Anything else is not a command the drill should send to a fake.
    (127, String::new())
}

fn exists(machine: &Machine, path: &str) -> bool {
    match path {
        "/proof" => machine.proof_exists,
        "/witness/value" => machine.memory_exists,
        _ => false,
    }
}

/// The number that a part of the shell command appends to `path`, if it appends one.
///
/// `echo N >>PATH` and `echo N | dd of=PATH ...` both count.
fn appended_to(part: &str, path: &str) -> Option<u64> {
    if let Some(at) = part.find(">>") {
        let target = part[at + 2..].split_whitespace().next()?;
        if target == path {
            return part[..at].trim().strip_prefix("echo ")?.trim().parse().ok();
        }
    }
    if let Some(at) = part.find("| dd")
        && part[at + 4..].contains(&format!("of={path}"))
    {
        return part[..at].trim().strip_prefix("echo ")?.trim().parse().ok();
    }
    None
}
