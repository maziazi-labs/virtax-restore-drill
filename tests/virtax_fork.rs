//! Starting a fork from a point and reading its witness, against `examples/fake-vx`.
//! "Rules for a finding", R1 to R3, and the signatures of `docs/HANDOFF.md` say how it must behave.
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

use drill::cluster::{Cluster, Look, Source, Trouble};
use drill::virtax::{ForkOptions, Started, connect, read_witness, with_fork};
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
            "drill-virtax-fork-{}-{}",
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
    let output = await_child(spawn_child(test, bench), Duration::from_secs(300));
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

fn calls() -> Vec<String> {
    fs::read_to_string(state_dir().join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn vx_json(args: &[&str]) -> Value {
    let output = Command::new("vx").args(args).output().expect("the fake vx");
    assert!(
        output.status.success(),
        "vx {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("JSON from vx")
}

fn control(name: &str, text: &str) {
    fs::write(state_dir().join(name), text).expect("a control file");
}

/// Makes a source machine, writes 1 and captures a point. Answers the point ID and the ID of the isolated
/// network that forks must use.
fn make_point(with_extra: bool) -> (String, String) {
    let cluster = block_on(connect()).expect("connect");
    let mut source = block_on(cluster.start()).expect("start");
    if with_extra {
        block_on(source.plug()).expect("plug");
    }
    block_on(source.write(1)).expect("write");
    let point = block_on(source.capture()).expect("capture");
    let isolated = state()["networks"]
        .as_array()
        .expect("networks")
        .iter()
        .find_map(|network| {
            let name = network["name"].as_str()?;
            if name.ends_with("-isolated") {
                network["id"].as_str().map(str::to_owned)
            } else {
                None
            }
        })
        .expect("the isolated network");
    (point, isolated)
}

/// Looks at one point with `with_fork` and reads the witness of the fork.
fn fork_look(point: &str, network: &str, prefix: &str) -> Look {
    let options = ForkOptions {
        prefix,
        network,
        boot: None,
    };
    block_on(with_fork(point, options, async |started| match started {
        Started::Runs(fork) => match read_witness(&fork).await {
            Ok(witness) => Look::Runs(witness),
            Err(Trouble::Unclear(reason)) => Look::Unclear(reason),
            Err(trouble) => Look::Stuck(trouble.to_string()),
        },
        Started::Not(look) => look,
    }))
    .expect("with_fork")
}

// --- vx fails twice in the machine and then works: no finding ---

#[test]
fn vx_fails_twice_in_the_machine_and_then_works() {
    let bench = Bench::new();
    run_child("child_fails_twice_then_works", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_fails_twice_then_works() {
    let (point, network) = make_point(false);
    let options = ForkOptions {
        prefix: "drill-try-fork",
        network: &network,
        boot: None,
    };
    let answer = block_on(with_fork(point.as_str(), options, async |started| {
        let Started::Runs(fork) = started else {
            panic!("the fork did not run: {started:?}");
        };
        // The next two calls inside the machine fail, then it works.
        control("refuse", "2");
        let began = Instant::now();
        let witness = read_witness(&fork).await;
        assert!(
            began.elapsed() >= Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        let execs = calls()
            .iter()
            .filter(|call| call.starts_with("machine exec ") && call.contains(&fork))
            .count();
        assert_eq!(execs, 5, "two failures and three that worked");
        witness
    }))
    .expect("with_fork");
    let witness = answer.expect("the witness is read after two failures");
    assert_eq!(witness.memory, [0, 1]);
    assert_eq!(witness.disk, [0, 1]);
    // The witness is what was written, so the judge finds nothing wrong.
    let look = Look::Runs(witness);
    assert!(drill::judge::judge(&look, &[0, 1], &[0, 1], 0).is_none());
}

// --- A missing file is an empty list, and a failed vx is not ---

#[test]
fn a_missing_file_is_an_empty_list() {
    let bench = Bench::new();
    run_child("child_missing_file", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_missing_file() {
    let boot = vx_json(&["disk", "create", "64M", "--name", "raw-boot", "--json"]);
    let boot = boot["id"].as_str().expect("a disk id");
    let machine = vx_json(&["machine", "create", boot, "--name", "raw", "--json"]);
    let machine = machine["id"].as_str().expect("a machine id");
    let witness = block_on(read_witness(machine)).expect("no witness files is an empty witness");
    assert_eq!(witness.memory, Vec::<u64>::new());
    assert_eq!(witness.disk, Vec::<u64>::new());
    let calls = calls();
    assert!(
        calls
            .iter()
            .any(|call| call.contains("if [ -e /witness/value ]")),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.contains("if [ -e /proof ]")),
        "{calls:?}"
    );
}

#[test]
fn a_failed_vx_is_not_an_empty_list() {
    let bench = Bench::new();
    run_child("child_failed_vx", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_failed_vx() {
    let boot = vx_json(&["disk", "create", "64M", "--name", "raw-boot", "--json"]);
    let boot = boot["id"].as_str().expect("a disk id");
    let machine = vx_json(&["machine", "create", boot, "--name", "raw", "--json"]);
    let machine = machine["id"].as_str().expect("a machine id");
    // More refusals than the 40 s of retries can use.
    control("refuse", "1000");
    let began = Instant::now();
    match block_on(read_witness(machine)) {
        Err(Trouble::Stuck(_)) => {}
        other => panic!("expected Stuck from a failed vx, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(40));
}

// --- Rules for a finding, R1: it runs ---

#[test]
fn the_same_reason_after_40_seconds_is_dead() {
    let bench = Bench::new();
    run_child("child_same_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_same_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control("waiting", "the fork waits for a worker");
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Dead(reason) => assert_eq!(reason, "the fork waits for a worker"),
        other => panic!("expected Dead for a stable reason, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(40));
    assert!(began.elapsed() < Duration::from_secs(80));
}

#[test]
fn a_reason_that_changes_only_in_ids_and_numbers_is_dead() {
    let bench = Bench::new();
    run_child("child_ids_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_ids_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control("changing-ids", "1");
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Dead(reason) => assert!(reason.contains("its point"), "{reason}"),
        other => panic!("expected Dead when only IDs and numbers change, got {other:?}"),
    }
}

#[test]
fn a_reason_that_keeps_changing_is_not_dead() {
    let bench = Bench::new();
    run_child("child_changing_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_changing_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control("changing-waiting", "1");
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Unclear(reason) => assert!(reason.contains("still changing"), "{reason}"),
        other => panic!("expected Unclear for a changing reason, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(120));
}

#[test]
fn a_reason_that_goes_away_and_comes_back_is_not_stable() {
    let bench = Bench::new();
    run_child("child_gap_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_gap_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control("gap-waiting", "1");
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Dead(reason) => assert_eq!(reason, "the fork waits for a worker"),
        other => panic!("expected Dead after the reason came back and stayed, got {other:?}"),
    }
    // The reason was last seen at about 45 s and must stay for 10 s more; without the reset it is 40 s.
    assert!(
        began.elapsed() >= Duration::from_secs(50),
        "{:?}",
        began.elapsed()
    );
}

#[test]
fn a_room_reason_is_unclear() {
    let bench = Bench::new();
    run_child("child_room_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_room_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control("waiting", "no worker has room for the fork");
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Unclear(reason) => assert!(reason.contains("room"), "{reason}"),
        other => panic!("expected Unclear for no room, got {other:?}"),
    }
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_called_off_start_is_dead_at_once() {
    let bench = Bench::new();
    run_child("child_called_off", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_called_off() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control(
        "called-off",
        "its point pnt_63e1da162cb301d57c55 failed: its machine stopped before the point's state was kept",
    );
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Dead(reason) => assert!(reason.contains("its point"), "{reason}"),
        other => panic!("expected Dead for a called-off start, got {other:?}"),
    }
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_called_off_start_with_too_little_memory_is_unclear() {
    let bench = Bench::new();
    run_child("child_called_off_too_little_memory", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_called_off_too_little_memory() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    control(
        "called-off",
        "the host has too little memory for it: it may take 0.5 GiB, and the host has 0.2 GiB available",
    );
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Unclear(reason) => assert!(reason.contains("too little memory"), "{reason}"),
        other => panic!("expected Unclear for host memory exhaustion, got {other:?}"),
    }
    assert!(began.elapsed() < Duration::from_secs(10));
}

// --- Rules for a finding, R3: there is an answer ---

#[test]
fn a_fork_that_does_not_run_without_a_reason_is_stuck() {
    let bench = Bench::new();
    run_child("child_no_reason", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_no_reason() {
    let (point, network) = make_point(false);
    control("stopped", "1");
    let began = Instant::now();
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Stuck(_) => {}
        other => panic!("expected Stuck for no reason in 120 s, got {other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_secs(120));
}

#[test]
fn a_failed_point_is_failed() {
    let bench = Bench::new();
    run_child("child_failed_point", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_failed_point() {
    let (point, network) = make_point(false);
    control(
        "point-failed",
        "its machine stopped before the point's state was kept",
    );
    match fork_look(&point, &network, "drill-try-fork") {
        Look::Failed(reason) => assert!(reason.contains("point's state"), "{reason}"),
        other => panic!("expected Failed for a failed point, got {other:?}"),
    }
    assert!(
        !calls()
            .iter()
            .any(|call| call.starts_with("machine create ") && call.contains("--point")),
        "no fork is made after a failed point: {:?}",
        calls()
    );
}

// --- Reading the witness ---

#[test]
fn the_witness_is_read_memory_then_drop_caches_then_disk() {
    let bench = Bench::new();
    run_child("child_witness_order", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_witness_order() {
    let (point, network) = make_point(false);
    let options = ForkOptions {
        prefix: "drill-try-fork",
        network: &network,
        boot: None,
    };
    let witness = block_on(with_fork(point.as_str(), options, async |started| {
        let Started::Runs(fork) = started else {
            panic!("the fork did not run: {started:?}");
        };
        read_witness(&fork).await
    }))
    .expect("with_fork")
    .expect("the witness");
    assert_eq!(witness.memory, [0, 1]);
    assert_eq!(witness.disk, [0, 1]);
    let execs: Vec<String> = calls()
        .into_iter()
        .filter(|call| call.starts_with("machine exec "))
        .collect();
    // The three calls of the fork: the writes of `start` came before them.
    let last_three: Vec<&String> = execs.iter().rev().take(3).collect();
    assert_eq!(last_three.len(), 3);
    assert!(
        last_three[2].contains("if [ -e /witness/value ]"),
        "{last_three:?}"
    );
    assert!(last_three[1].contains("drop_caches"), "{last_three:?}");
    assert!(last_three[0].contains("if [ -e /proof ]"), "{last_three:?}");
}

#[test]
fn the_fork_has_the_boot_disk_and_other_disks_as_blocks() {
    let bench = Bench::new();
    run_child("child_fork_disks", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_fork_disks() {
    let (point, network) = make_point(true);
    let point_value = vx_json(&["point", "get", &point, "--json"]);
    assert_eq!(
        point_value["disks"].as_array().expect("disks").len(),
        2,
        "the point has boot and extra: {point_value}"
    );
    let options = ForkOptions {
        prefix: "drill-try-fork",
        network: &network,
        boot: None,
    };
    let (name, disks, copies) = block_on(with_fork(point.as_str(), options, async |started| {
        let Started::Runs(fork) = started else {
            panic!("the fork did not run: {started:?}");
        };
        let state = state();
        let machine = state["machines"]
            .as_array()
            .expect("machines")
            .iter()
            .find(|machine| machine["id"].as_str() == Some(fork.as_str()))
            .expect("the fork in the state")
            .clone();
        let disks: Vec<(String, String)> = machine["disks"]
            .as_array()
            .expect("disks")
            .iter()
            .map(|disk| {
                (
                    disk["name"].as_str().unwrap_or_default().to_owned(),
                    disk["disk"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let copies: Vec<(String, String)> = state["disks"]
            .as_array()
            .expect("disks")
            .iter()
            .filter_map(|disk| {
                Some((
                    disk["name"].as_str()?.to_owned(),
                    disk["id"].as_str()?.to_owned(),
                ))
            })
            .collect();
        (
            machine["name"].as_str().unwrap_or_default().to_owned(),
            disks,
            copies,
        )
    }))
    .expect("with_fork");
    assert_eq!(name, "drill-try-fork-fork");
    let names: Vec<&str> = disks.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["boot", "extra"]);
    let copy = |name: &str| -> String {
        copies
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| panic!("no copy named {name}"))
    };
    let boot_id = copy("drill-try-fork-boot");
    let extra_id = copy("drill-try-fork-extra");
    assert_eq!(disks[0].1, boot_id);
    assert_eq!(disks[1].1, extra_id);
    let fork_create = calls()
        .into_iter()
        .find(|call| call.starts_with("machine create ") && call.contains("--point"))
        .expect("the create call");
    assert!(
        fork_create.contains(&format!("--point {point}")),
        "{fork_create}"
    );
    assert!(fork_create.contains("--label drill=fork"), "{fork_create}");
    assert!(
        fork_create.contains(&format!("--net eth0={network}")),
        "{fork_create}"
    );
    assert!(fork_create.contains("--egress eth0=none"), "{fork_create}");
    assert!(
        fork_create.contains(&format!("--block extra={extra_id}")),
        "{fork_create}"
    );
}

// --- Cleanup, also after an error ---

#[test]
fn the_fork_and_copies_are_gone_after_the_probe_answers_an_error() {
    let bench = Bench::new();
    run_child("child_cleanup_after_probe_error", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_cleanup_after_probe_error() {
    let (point, network) = make_point(true);
    let prefix = "drill-try-fork-err";
    let options = ForkOptions {
        prefix,
        network: &network,
        boot: None,
    };
    let answer: anyhow::Result<Result<(), &str>> = block_on(with_fork(
        point.as_str(),
        options,
        async |started| match started {
            Started::Runs(fork) => {
                assert!(fork.starts_with("mch_"), "{fork}");
                Err("the probe broke")
            }
            Started::Not(look) => panic!("the fork did not run: {look:?}"),
        },
    ));
    assert_eq!(
        answer
            .expect("with_fork returns the probe's error")
            .expect_err("the probe's error"),
        "the probe broke"
    );
    let fork_create = calls()
        .into_iter()
        .filter(|call| call.starts_with("machine create ") && call.contains("--point"))
        .count();
    assert_eq!(fork_create, 1, "the fork was made before the error");
    let state = state();
    for machine in state["machines"].as_array().expect("machines") {
        let name = machine["name"].as_str().unwrap_or_default();
        assert!(!name.starts_with(prefix), "machine left behind: {name}");
    }
    for disk in state["disks"].as_array().expect("disks") {
        let name = disk["name"].as_str().unwrap_or_default();
        assert!(!name.starts_with(prefix), "disk left behind: {name}");
    }
}

#[test]
fn the_fork_and_copies_are_gone_after_a_broken_wait() {
    let bench = Bench::new();
    run_child("child_cleanup_after_broken_wait", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_cleanup_after_broken_wait() {
    let (point, network) = make_point(true);
    let prefix = "drill-try-fork-broken";
    // The first `machine get` of `wait_fork` dies by a signal.
    control("abort", "machine get");
    let options = ForkOptions {
        prefix,
        network: &network,
        boot: None,
    };
    let answer = block_on(with_fork(point.as_str(), options, async |started| {
        panic!("the probe must not run after a broken wait: {started:?}")
    }));
    let error = answer.expect_err("a broken wait is an error");
    assert!(error.to_string().contains("killed by a signal"), "{error}");
    let state = state();
    for machine in state["machines"].as_array().expect("machines") {
        let name = machine["name"].as_str().unwrap_or_default();
        assert!(!name.starts_with(prefix), "machine left behind: {name}");
    }
    for disk in state["disks"].as_array().expect("disks") {
        let name = disk["name"].as_str().unwrap_or_default();
        assert!(!name.starts_with(prefix), "disk left behind: {name}");
    }
}

#[test]
fn the_fork_and_copies_are_gone_when_create_loses_its_id() {
    let bench = Bench::new();
    run_child("child_cleanup_after_lost_id", &bench);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_cleanup_after_lost_id() {
    let (point, network) = make_point(true);
    let prefix = "drill-try-fork-noid";
    // `vx machine create` makes the fork and then dies before printing its ID.
    control("lose-create-id", "1");
    let options = ForkOptions {
        prefix,
        network: &network,
        boot: None,
    };
    let answer = block_on(with_fork(point.as_str(), options, async |started| {
        panic!("the probe must not run when create loses its id: {started:?}")
    }));
    let error = answer.expect_err("a lost id is an error");
    assert!(error.to_string().contains("killed by a signal"), "{error}");
    assert!(
        calls()
            .iter()
            .any(|call| call.contains("--name drill-try-fork-noid-fork")),
        "{:?}",
        calls()
    );
    let state = state();
    let machines: Vec<String> = state["machines"]
        .as_array()
        .expect("machines")
        .iter()
        .filter_map(|machine| machine["name"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !machines.iter().any(|name| name.starts_with(prefix)),
        "machine left behind: {machines:?}"
    );
    for disk in state["disks"].as_array().expect("disks") {
        let name = disk["name"].as_str().unwrap_or_default();
        assert!(!name.starts_with(prefix), "disk left behind: {name}");
    }
}
