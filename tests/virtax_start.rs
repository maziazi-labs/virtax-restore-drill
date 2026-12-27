//! The first half of the real cluster: `connect`, `clean`, `start`, `close` and the operations of a source
//! machine, run against `examples/fake-vx` on `PATH`.
//! "Limits and cleanup" and "Rules for a finding" of `docs/HANDOFF.md` say how it must behave.
//!
//! `PATH` cannot be changed safely inside a test process, so each test starts the same test binary again,
//! with a temporary directory first on `PATH` that holds a `vx` link to `examples/fake-vx`.

#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use drill::cluster::{Cluster, Source, Trouble};
use drill::ops::Op;
use drill::trial::{Outcome, trial};
use drill::virtax::connect;
use serde_json::Value;

fn fake_vx() -> PathBuf {
    let exe = env::current_exe().expect("this test binary");
    let fake = exe
        .parent()
        .expect("deps")
        .parent()
        .expect("debug")
        .join("examples")
        .join("fake-vx");
    assert!(
        fake.exists(),
        "run `cargo build --locked --example fake-vx` first: {}",
        fake.display()
    );
    fake
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Bench {
    dir: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!(
            "drill-virtax-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).expect("a temporary directory");
        symlink(fake_vx(), dir.join("bin").join("vx")).expect("a vx link");
        Self { dir }
    }

    fn bin(&self) -> PathBuf {
        self.dir.join("bin")
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state")
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime")
        .block_on(future)
}

fn spawn_child(test: &str, bench: &Bench) -> Child {
    let path = format!(
        "{}:{}",
        bench.bin().display(),
        env::var("PATH").unwrap_or_default()
    );
    Command::new(env::current_exe().expect("this test binary"))
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env("PATH", path)
        .env("FAKE_VX_DIR", bench.state())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("a child test process")
}

/// Waits for a child test to end by itself, and fails if it has to be killed.
fn await_child(mut child: Child, limit: Duration) -> Output {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait().expect("the child test process") {
            Some(_) => return child.wait_with_output().expect("the child's output"),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let output = child.wait_with_output().expect("the child's output");
                panic!(
                    "the test did not end by itself\n--- stdout ---\n{}\n--- stderr ---\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn run_child(test: &str, bench: &Bench) {
    let output = await_child(spawn_child(test, bench), Duration::from_secs(120));
    assert!(
        output.status.success(),
        "{test} failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn state_dir() -> PathBuf {
    PathBuf::from(env::var_os("FAKE_VX_DIR").expect("FAKE_VX_DIR is set by the parent test"))
}

/// Runs a `vx` command of the fake cluster directly, and answers its JSON output.
fn vx_json(args: &[&str]) -> Value {
    let output = Command::new("vx").args(args).output().expect("the fake vx");
    assert!(
        output.status.success(),
        "vx {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON from vx")
}

fn id_of(value: &Value) -> String {
    value["id"].as_str().expect("an id").to_owned()
}

fn calls() -> Vec<String> {
    fs::read_to_string(state_dir().join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn count_calls(beginning: &str) -> usize {
    calls()
        .iter()
        .filter(|call| call.starts_with(beginning))
        .count()
}

fn state() -> Value {
    let text = fs::read_to_string(state_dir().join("state.json")).expect("a state file");
    serde_json::from_str(&text).expect("state JSON")
}

fn names(items: &Value) -> Vec<String> {
    items
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|item| item["name"].as_str().map(str::to_owned))
        .collect()
}

fn disk_names() -> Vec<String> {
    names(&vx_json(&["disk", "list", "--json"])["disks"])
}

fn network_names() -> Vec<String> {
    names(&vx_json(&["network", "list", "--json"])["networks"])
}

fn machine_names() -> Vec<String> {
    names(&vx_json(&["machine", "list", "--json"])["machines"])
}

fn point_names() -> Vec<String> {
    names(&vx_json(&["point", "list", "--json"])["points"])
}

fn first_machine() -> Value {
    state()["machines"][0].clone()
}

fn list_of(machine: &Value, field: &str) -> Vec<u64> {
    machine[field]
        .as_array()
        .expect("a list of numbers")
        .iter()
        .map(|number| number.as_u64().expect("a number"))
        .collect()
}

/// Whether a process with this id still runs. A zombie is dead: it was killed and only waits to be reaped.
fn alive(pid: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let output = Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&output.stdout);
        let state = state.trim();
        let running = !state.is_empty() && !state.starts_with('Z');
        if !running || Instant::now() >= deadline {
            return running;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- Acceptance: two trials in a row work, and the disk of drill-base- is still there after clean ---

#[test]
fn two_trials_in_a_row_work_and_the_base_disk_is_still_there_after_clean() {
    let bench = Bench::new();
    run_child("child_two_trials", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_two_trials() {
    let cluster = block_on(connect()).expect("connect");
    let first = block_on(trial(&cluster, &[Op::Write])).expect("the first trial");
    assert_eq!(first.outcome, Outcome::Passed);
    assert!(first.findings.is_empty());
    let second = block_on(trial(&cluster, &[Op::Write])).expect("the second trial");
    assert_eq!(second.outcome, Outcome::Passed);
    assert!(second.findings.is_empty());

    let leftover = block_on(cluster.clean()).expect("clean");
    assert_eq!(leftover, 0);
    let disks = disk_names();
    assert!(
        disks.iter().any(|name| name.starts_with("drill-base-")),
        "the base disk was removed: {disks:?}"
    );
    assert!(
        !disks.iter().any(|name| name.starts_with("drill-try-")),
        "{disks:?}"
    );
    assert_eq!(network_names().len(), 2);
    assert!(machine_names().is_empty());
    assert!(point_names().is_empty());

    block_on(cluster.close()).expect("close");
    assert!(disk_names().is_empty(), "{:?}", disk_names());
    assert!(network_names().is_empty(), "{:?}", network_names());
}

// --- Acceptance: things named drill-check- or anything else are not touched ---

#[test]
fn things_named_drill_check_or_anything_else_are_not_touched() {
    let bench = Bench::new();
    run_child("child_prefixes", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_prefixes() {
    // Things that are not ours.
    for name in ["drill-check-abc", "drill-check-xyz", "probe-123"] {
        vx_json(&["network", "create", "--name", name, "--json"]);
        vx_json(&["disk", "create", "64M", "--name", name, "--json"]);
    }
    let boot = id_of(&vx_json(&[
        "disk",
        "create",
        "64M",
        "--name",
        "drill-check-boot",
        "--json",
    ]));
    let machine = id_of(&vx_json(&[
        "machine",
        "create",
        &boot,
        "--name",
        "drill-check-machine",
        "--json",
    ]));
    vx_json(&[
        "machine",
        "capture",
        &machine,
        "--name",
        "drill-check-point",
        "--json",
    ]);

    // Things of a trial, left behind.
    vx_json(&["network", "create", "--name", "drill-try-left", "--json"]);
    let try_boot = id_of(&vx_json(&[
        "disk",
        "create",
        "64M",
        "--name",
        "drill-try-left-boot",
        "--json",
    ]));
    let try_machine = id_of(&vx_json(&[
        "machine",
        "create",
        &try_boot,
        "--name",
        "drill-try-left",
        "--json",
    ]));
    vx_json(&[
        "machine",
        "capture",
        &try_machine,
        "--name",
        "drill-try-left-point",
        "--json",
    ]);

    // An old base from an earlier run.
    vx_json(&[
        "disk",
        "create",
        "64M",
        "--name",
        "drill-base-old-image",
        "--json",
    ]);

    let cluster = block_on(connect()).expect("connect");
    let leftover = block_on(cluster.clean()).expect("clean");
    assert_eq!(leftover, 0);

    for name in [
        "drill-check-abc",
        "drill-check-xyz",
        "probe-123",
        "drill-check-boot",
    ] {
        assert!(
            disk_names().iter().any(|found| found == name),
            "{name} is gone from the disks"
        );
    }
    assert!(
        machine_names()
            .iter()
            .any(|name| name == "drill-check-machine")
    );
    assert!(point_names().iter().any(|name| name == "drill-check-point"));
    assert!(network_names().iter().any(|name| name == "drill-check-abc"));
    assert!(network_names().iter().any(|name| name == "probe-123"));
    assert!(
        !disk_names()
            .iter()
            .any(|name| name.starts_with("drill-try-")),
        "{:?}",
        disk_names()
    );
    assert!(
        !machine_names()
            .iter()
            .any(|name| name.starts_with("drill-try-")),
        "{:?}",
        machine_names()
    );
    assert!(
        !point_names()
            .iter()
            .any(|name| name.starts_with("drill-try-")),
        "{:?}",
        point_names()
    );
    assert!(
        !network_names()
            .iter()
            .any(|name| name.starts_with("drill-try-")),
        "{:?}",
        network_names()
    );

    block_on(cluster.close()).expect("close");
    // close removes only drill-base- and drill-try-.
    assert!(
        !disk_names()
            .iter()
            .any(|name| name.starts_with("drill-base-")),
        "{:?}",
        disk_names()
    );
    assert!(
        !network_names()
            .iter()
            .any(|name| name.starts_with("drill-base-")),
        "{:?}",
        network_names()
    );
    for name in ["drill-check-abc", "drill-check-xyz", "probe-123"] {
        assert!(disk_names().iter().any(|found| found == name));
        assert!(network_names().iter().any(|found| found == name));
    }
    assert!(
        machine_names()
            .iter()
            .any(|name| name == "drill-check-machine")
    );
    assert!(point_names().iter().any(|name| name == "drill-check-point"));
}

// --- Acceptance: something that is already gone counts as removed ---

#[test]
fn something_that_is_already_gone_counts_as_removed() {
    let bench = Bench::new();
    run_child("child_already_gone", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_already_gone() {
    // A real trial thing to remove, and a ghost that is listed but already gone when removed.
    let boot = id_of(&vx_json(&[
        "disk",
        "create",
        "64M",
        "--name",
        "drill-try-old-boot",
        "--json",
    ]));
    let machine = id_of(&vx_json(&[
        "machine",
        "create",
        &boot,
        "--name",
        "drill-try-old",
        "--json",
    ]));
    vx_json(&[
        "machine",
        "capture",
        &machine,
        "--name",
        "drill-try-old-point",
        "--json",
    ]);
    fs::write(state_dir().join("gone"), "drill-try-gone").expect("a gone file");

    let cluster = block_on(connect()).expect("connect");
    let leftover = block_on(cluster.clean()).expect("clean");
    assert_eq!(
        leftover, 0,
        "a machine that is already gone counts as removed"
    );

    let not_ghost = |name: &String| !name.starts_with("drill-try-") || name == "drill-try-gone";
    assert!(disk_names().iter().all(not_ghost), "{:?}", disk_names());
    assert!(
        machine_names().iter().all(not_ghost),
        "{:?}",
        machine_names()
    );
    assert!(point_names().iter().all(not_ghost), "{:?}", point_names());
    assert!(
        network_names().iter().all(not_ghost),
        "{:?}",
        network_names()
    );

    // The ghost was asked for, and its missing answer was not a leftover.
    let calls = calls();
    for expected in [
        "machine remove mch_gone --disks all",
        "point remove pnt_gone",
        "disk remove dsk_gone",
        "network remove net_gone",
    ] {
        assert!(
            calls.iter().any(|call| call == expected),
            "no call {expected:?} in {calls:?}"
        );
    }

    block_on(cluster.close()).expect("close");
}

// --- Acceptance: a machine that cannot be removed is not tried again on every clean ---

#[test]
fn a_machine_that_cannot_be_removed_is_not_tried_again_on_every_clean() {
    let bench = Bench::new();
    run_child("child_unremovable", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_unremovable() {
    let cluster = block_on(connect()).expect("connect");
    let _source = block_on(cluster.start()).expect("a source machine");
    fs::write(state_dir().join("unremovable"), "drill-try-").expect("an unremovable file");

    let first = block_on(cluster.clean()).expect("clean");
    assert_eq!(first, 1, "the machine that cannot be removed is a leftover");
    let removes = count_calls("machine remove");
    let stops = count_calls("machine stop");
    assert_eq!(removes, 1, "the first clean tried to remove it once");

    let second = block_on(cluster.clean()).expect("clean");
    assert_eq!(second, 1, "it is still a leftover");
    assert_eq!(
        count_calls("machine remove"),
        removes,
        "the second clean did not try to remove it again"
    );
    assert_eq!(
        count_calls("machine stop"),
        stops,
        "the second clean did not stop it again"
    );

    // Once it is gone from the list, it is not a leftover any more.
    fs::remove_file(state_dir().join("unremovable")).expect("remove the control");
    let id = vx_json(&["machine", "list", "--json"])["machines"][0]["id"]
        .as_str()
        .expect("the machine id")
        .to_owned();
    let output = Command::new("vx")
        .args(["machine", "remove", &id, "--disks", "all"])
        .output()
        .expect("the fake vx");
    assert!(output.status.success());
    assert_eq!(block_on(cluster.clean()).expect("clean"), 0);

    block_on(cluster.close()).expect("close");
}

// --- Acceptance: a refused write is tried three times, one that ran out of time once ---

#[test]
fn a_refused_write_is_tried_three_times() {
    let bench = Bench::new();
    run_child("child_refused_write", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_refused_write() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    assert_eq!(list_of(&first_machine(), "proof"), [0]);
    assert_eq!(list_of(&first_machine(), "memory"), [0]);

    // Two refusals, then it works: three tries, one second apart.
    fs::write(state_dir().join("refuse"), "2").expect("a refuse file");
    let before = count_calls("machine exec ");
    let began = Instant::now();
    block_on(source.write(1)).expect("the third try works");
    let took = began.elapsed();
    assert!(took >= Duration::from_secs(2), "{took:?}");
    assert_eq!(
        count_calls("machine exec ") - before,
        3,
        "two refusals and one that worked"
    );
    assert_eq!(list_of(&first_machine(), "proof"), [0, 1]);
    assert_eq!(list_of(&first_machine(), "memory"), [0, 1]);

    // A refusal that never stops is given up after three tries.
    fs::write(state_dir().join("refuse"), "10").expect("a refuse file");
    let before = count_calls("machine exec ");
    let began = Instant::now();
    match block_on(source.write(2)) {
        Err(Trouble::Refused(_)) => {}
        other => panic!("expected Refused, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(2));
    assert_eq!(
        count_calls("machine exec ") - before,
        3,
        "three tries and no more"
    );
    assert_eq!(list_of(&first_machine(), "proof"), [0, 1]);
    assert_eq!(list_of(&first_machine(), "memory"), [0, 1]);
}

#[test]
fn a_write_that_runs_out_of_time_is_tried_once() {
    let bench = Bench::new();
    run_child("child_write_timeout", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_write_timeout() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    // The fake hangs on any call whose text has `/proof` in it, and ignores SIGTERM.
    fs::write(state_dir().join("hang"), "/proof").expect("a hang file");
    let before = count_calls("machine exec ");
    let began = Instant::now();
    match block_on(source.write(1)) {
        Err(Trouble::Stuck(_)) => {}
        other => panic!("expected Stuck, got {other:?}"),
    }
    let took = began.elapsed();
    assert!(took >= Duration::from_secs(20), "{took:?}");
    assert!(took < Duration::from_secs(30), "{took:?}");
    assert_eq!(
        count_calls("machine exec ") - before,
        1,
        "a write that ran out of time is not repeated"
    );
    let pid = fs::read_to_string(state_dir().join("pid")).expect("the pid of vx");
    assert!(!alive(pid.trim()), "vx still runs: pid {}", pid.trim());
    assert_eq!(list_of(&first_machine(), "proof"), [0]);
    assert_eq!(list_of(&first_machine(), "memory"), [0]);
}

// --- The operations of a source machine ---

#[test]
fn the_operations_reach_the_machine() {
    let bench = Bench::new();
    run_child("child_operations", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_operations() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    assert_eq!(list_of(&first_machine(), "proof"), [0], "start writes 0");
    assert_eq!(list_of(&first_machine(), "memory"), [0], "start writes 0");

    let point = block_on(source.capture()).expect("capture");
    assert!(point.starts_with("pnt_"), "{point}");
    block_on(source.plug()).expect("plug");
    block_on(source.unplug()).expect("unplug");
    let slow = block_on(source.hibernate()).expect("hibernate");
    assert!(!slow);

    let before = calls().len();
    let began = Instant::now();
    block_on(source.pause()).expect("pause");
    assert!(began.elapsed() >= Duration::from_secs(5));
    assert_eq!(calls().len(), before, "pause is not vx machine pause");

    let calls = calls();
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("machine capture ")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("machine plug ") && call.contains("block extra")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.starts_with("machine unplug ")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("machine hibernate ")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.starts_with("machine wake ")),
        "{calls:?}"
    );
    assert_eq!(first_machine()["phase"], "running");
}

// --- A trial that captures, so a fork is started and its witness read ---

#[test]
fn a_trial_with_a_capture_works() {
    let bench = Bench::new();
    run_child("child_trial_with_capture", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_trial_with_capture() {
    let cluster = block_on(connect()).expect("connect");
    let result = block_on(trial(&cluster, &[Op::Write, Op::Capture])).expect("trial");
    assert_eq!(result.outcome, Outcome::Passed);
    assert!(result.findings.is_empty(), "{:?}", result.findings);
    assert_eq!(result.points.len(), 1);
    assert_eq!(result.points[0].state, "runs");
    // The fork and its disk copies are gone after the look.
    assert_eq!(machine_names().len(), 1, "{:?}", machine_names());
    assert_eq!(block_on(cluster.clean()).expect("clean"), 0);
    block_on(cluster.close()).expect("close");
}
