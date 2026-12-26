//! What a failed wake and an unreadable witness of the source machine mean, against `examples/fake-vx`.
//! The table for a wake in "Results" of `docs/HANDOFF.md`: one test for every row.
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
use drill::judge::Kind;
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
            "drill-virtax-wake-{}-{}",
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
    let output = await_child(spawn_child(test, bench), Duration::from_secs(240));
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

fn state() -> Value {
    let text = fs::read_to_string(state_dir().join("state.json")).expect("a state file");
    serde_json::from_str(&text).expect("state JSON")
}

fn source_id() -> String {
    state()["machines"][0]["id"]
        .as_str()
        .expect("a machine id")
        .to_owned()
}

fn machine_json() -> Value {
    let id = source_id();
    let output = Command::new("vx")
        .args(["machine", "get", &id, "--json"])
        .output()
        .expect("vx machine get");
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).expect("machine JSON")
}

/// Marks the source machine as one that never comes back from a wake.
fn die_on_wake() {
    fs::write(state_dir().join("dead-wake"), source_id()).expect("a dead-wake file");
}

/// Makes every `machine exec` hang, so reading the witness runs out of time.
fn unreadable() {
    fs::write(state_dir().join("hang"), "machine exec").expect("a hang file");
}

/// Stops the source machine, so a later `machine get` shows a stopped machine with no reason.
fn stop_source() {
    let id = source_id();
    let status = Command::new("vx")
        .args(["machine", "stop", &id, "--force", "--wait"])
        .status()
        .expect("vx machine stop");
    assert!(status.success());
}

fn waiting(reason: &str) {
    fs::write(state_dir().join("waiting"), reason).expect("a waiting file");
}

// --- The table for a wake: one test for every row ---

#[test]
fn a_wake_that_works_is_not_slow() {
    let bench = Bench::new();
    run_child("child_wake_works", &bench);
}

#[test]
fn a_wake_killed_by_a_signal_stays_broken() {
    let bench = Bench::new();
    run_child("child_wake_broken", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_broken() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    fs::write(state_dir().join("abort-wake"), "1").expect("an abort-wake file");
    match block_on(source.hibernate()) {
        Err(Trouble::Broken(error)) => {
            assert!(error.to_string().contains("killed by a signal"), "{error}");
        }
        other => panic!("expected Broken, got {other:?}"),
    }
    // A broken wake does not ask the machine for its state.
    let calls = fs::read_to_string(state_dir().join("calls")).unwrap_or_default();
    assert!(
        !calls.lines().any(|call| call.starts_with("machine get ")),
        "{calls}"
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_works() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    let slow = block_on(source.hibernate()).expect("hibernate");
    assert!(!slow, "a wake that answers in time is not slow");
    assert_eq!(machine_json()["phase"], "running");
}

#[test]
fn a_wake_that_takes_more_than_60_seconds_is_slow() {
    let bench = Bench::new();
    run_child("child_slow_wake", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_slow_wake() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    // The wake takes 61 s: over the 60 s limit of `hide()`. `machine get` then says running.
    fs::write(state_dir().join("slow-wake"), "61").expect("a slow-wake file");
    let began = Instant::now();
    let slow = block_on(source.hibernate()).expect("hibernate");
    assert!(slow, "a wake of more than 60 s is slow");
    assert!(began.elapsed() >= Duration::from_secs(60));
    assert_eq!(machine_json()["phase"], "running");
}

#[test]
fn a_failed_wake_without_room_is_unclear() {
    let bench = Bench::new();
    run_child("child_wake_no_room", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_no_room() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    fs::write(state_dir().join("refuse-wake"), "1").expect("a refuse-wake file");
    waiting("no worker has room for the machine");
    let began = Instant::now();
    match block_on(source.hibernate()) {
        Err(Trouble::Unclear(reason)) => assert!(reason.contains("room"), "{reason}"),
        other => panic!("expected Unclear for no room, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(60));
}

#[test]
fn a_failed_wake_with_another_reason_is_lost() {
    let bench = Bench::new();
    run_child("child_wake_lost", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_lost() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    die_on_wake();
    let began = Instant::now();
    match block_on(source.hibernate()) {
        Err(Trouble::Lost(reason)) => assert!(reason.contains("no such disk"), "{reason}"),
        other => panic!("expected Lost, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(60));
}

#[test]
fn a_failed_wake_without_a_reason_is_stuck() {
    let bench = Bench::new();
    run_child("child_wake_no_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_no_reason() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    fs::write(state_dir().join("refuse-wake"), "1").expect("a refuse-wake file");
    stop_source();
    let began = Instant::now();
    match block_on(source.hibernate()) {
        Err(Trouble::Stuck(_)) => {}
        other => panic!("expected Stuck for a stopped machine without a reason, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(60));
}

#[test]
fn a_failed_wake_whose_get_keeps_failing_is_unclear() {
    let bench = Bench::new();
    run_child("child_wake_get_fails", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_wake_get_fails() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    fs::write(state_dir().join("refuse-wake"), "1").expect("a refuse-wake file");
    fs::write(state_dir().join("hang"), "machine get").expect("a hang file");
    let began = Instant::now();
    match block_on(source.hibernate()) {
        Err(Trouble::Unclear(reason)) => assert!(reason.contains("machine get"), "{reason}"),
        other => panic!("expected Unclear when machine get keeps failing, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(60));
}

// --- The same table for the last witness of the source machine ---

#[test]
fn an_unreadable_witness_on_a_running_machine_is_stuck() {
    let bench = Bench::new();
    run_child("child_read_running", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_running() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    unreadable();
    let began = Instant::now();
    match block_on(source.read()) {
        Err(Trouble::Stuck(_)) => {}
        other => panic!("expected Stuck for a running machine that cannot be read, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(40));
    assert_eq!(machine_json()["phase"], "running");
}

#[test]
fn an_unreadable_witness_without_room_is_unclear() {
    let bench = Bench::new();
    run_child("child_read_no_room", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_no_room() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    unreadable();
    waiting("no worker has room for the machine");
    stop_source();
    match block_on(source.read()) {
        Err(Trouble::Unclear(reason)) => assert!(reason.contains("room"), "{reason}"),
        other => panic!("expected Unclear for no room, got {other:?}"),
    }
}

#[test]
fn an_unreadable_witness_with_another_reason_is_lost() {
    let bench = Bench::new();
    run_child("child_read_lost", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_lost() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    unreadable();
    stop_source();
    fs::write(
        state_dir().join("called-off"),
        "the machine stopped after its block device changed",
    )
    .expect("a called-off file");
    match block_on(source.read()) {
        Err(Trouble::Lost(reason)) => assert!(reason.contains("block device"), "{reason}"),
        other => panic!("expected Lost for a machine that does not come back, got {other:?}"),
    }
}

#[test]
fn an_unreadable_witness_without_a_reason_is_stuck() {
    let bench = Bench::new();
    run_child("child_read_no_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_no_reason() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    unreadable();
    stop_source();
    match block_on(source.read()) {
        Err(Trouble::Stuck(_)) => {}
        other => panic!("expected Stuck for a stopped machine without a reason, got {other:?}"),
    }
}

#[test]
fn an_unreadable_witness_whose_get_keeps_failing_is_unclear() {
    let bench = Bench::new();
    run_child("child_read_get_fails", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_get_fails() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    // Both `machine exec` and `machine get` hang.
    fs::write(state_dir().join("hang"), "machine ").expect("a hang file");
    match block_on(source.read()) {
        Err(Trouble::Unclear(reason)) => assert!(reason.contains("machine get"), "{reason}"),
        other => panic!("expected Unclear when machine get keeps failing, got {other:?}"),
    }
}

#[test]
fn a_failed_drop_of_caches_on_a_running_machine_is_unclear() {
    let bench = Bench::new();
    run_child("child_read_drop_caches_fails", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_read_drop_caches_fails() {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    fs::write(state_dir().join("drop-caches-fails"), "1").expect("a drop-caches-fails file");
    match block_on(source.read()) {
        Err(Trouble::Unclear(reason)) => assert!(reason.contains("dropping caches"), "{reason}"),
        other => panic!("expected Unclear when drop_caches fails, got {other:?}"),
    }
}

// --- A source machine that dies after `plug` gives `Lost` ---

#[test]
fn a_source_machine_that_dies_after_plug_is_lost() {
    let bench = Bench::new();
    run_child("child_lost_after_plug", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_lost_after_plug() {
    let cluster = block_on(connect()).expect("connect");
    fs::write(
        state_dir().join("die-on-plug"),
        "the machine stopped after its block device changed",
    )
    .expect("a die-on-plug file");
    let result = block_on(trial(&cluster, &[Op::Plug])).expect("trial");
    assert_eq!(result.outcome, Outcome::Failed);
    assert!(
        result
            .findings
            .iter()
            .any(|finding| finding.kind == Kind::SourceLost),
        "{:?}",
        result.findings
    );
}
