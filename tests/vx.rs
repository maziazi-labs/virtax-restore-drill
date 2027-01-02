//! Calls of `vx` with time limits that hold, run against a fake `vx` in a temporary directory.
//! "Limits and cleanup" and "Results" of `docs/HANDOFF.md` say how it must behave.
//!
//! `PATH` cannot be changed safely inside a test process, so each test starts the same test binary
//! again, with a temporary directory first on `PATH` and one `child_...` test to run there.

#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use drill::cluster::Trouble;
use drill::vx::{Said, inside, vx};

/// A stand-in `vx`. Its behavior comes from the plan file named by `FAKE_VX_PLAN`, which the test writes
/// before each call: shell assignments such as `EXIT='7'` and `ERR='/path/to/stderr'`.
const FAKE_VX: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_VX_LOG"
. "$FAKE_VX_PLAN"
case "$1 $2" in
"node list")
    if [ -n "${API_HANG:-}" ]; then
        printf '%s' "$$" > "$FAKE_VX_PID"
        trap '' TERM
        kill -TERM $$
        exec sleep 60
    fi
    if [ -n "${API_ERR:-}" ]; then cat "$API_ERR" >&2; fi
    if [ -n "${API_OUT:-}" ]; then cat "$API_OUT"; fi
    exit "${API_EXIT:-0}"
    ;;
esac
if [ -n "${HANG:-}" ]; then
    printf '%s' "$$" > "$FAKE_VX_PID"
    trap '' TERM
    kill -TERM $$
    exec sleep 60
fi
if [ -n "${ERR:-}" ]; then cat "$ERR" >&2; fi
if [ -n "${OUT:-}" ]; then cat "$OUT"; fi
exit "${EXIT:-0}"
"#;

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A temporary directory with a fake `vx` in it.
struct Bench {
    dir: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!(
            "drill-vx-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary directory");
        write_script(&dir);
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Writes a file in the bench and answers its path.
    fn file(&self, name: &str, content: &str) -> String {
        write_file(&self.dir.join(name), content)
    }

    fn plan(&self, settings: &[(&str, &str)]) {
        write_plan(&self.path("plan"), settings);
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn write_script(dir: &Path) {
    let script = dir.join("vx");
    fs::write(&script, FAKE_VX).expect("a fake vx");
    let mut permissions = fs::metadata(&script).expect("the fake vx").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).expect("an executable fake vx");
}

fn write_file(path: &Path, content: &str) -> String {
    fs::write(path, content).expect("a file in the bench");
    path.to_str().expect("a UTF-8 path").to_owned()
}

fn write_plan(path: &Path, settings: &[(&str, &str)]) {
    let text: String = settings
        .iter()
        .map(|(name, value)| format!("{name}='{}'\n", value.replace('\'', "'\\''")))
        .collect();
    fs::write(path, text).expect("a plan");
}

fn read_calls(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime")
        .block_on(future)
}

/// Starts the same test binary with `dir` first on `PATH`, to run one `child_...` test.
fn spawn_child(
    test: &str,
    bench: &Bench,
    dir: &Path,
    plan: &[(&str, &str)],
    env: &[(&str, &str)],
) -> Child {
    bench.plan(plan);
    let path = format!("{}:{}", dir.display(), env::var("PATH").unwrap_or_default());
    let mut command = Command::new(env::current_exe().expect("this test binary"));
    command
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env("PATH", path)
        .env("FAKE_VX_DIR", &bench.dir)
        .env("FAKE_VX_LOG", bench.path("calls"))
        .env("FAKE_VX_PLAN", bench.path("plan"))
        .env("FAKE_VX_PID", bench.path("pid"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in env {
        command.env(name, value);
    }
    command.spawn().expect("a child test process")
}

/// Waits for a child test to end by itself, and fails if it needs to be killed.
fn await_child(mut child: Child, limit: Duration) -> Output {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait().expect("the child test process") {
            Some(_) => return child.wait_with_output().expect("the child's output"),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let output = child.wait_with_output().expect("the child's output");
                panic!(
                    "the calling program did not end by itself\n--- stdout ---\n{}\n--- stderr ---\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn run_child(test: &str, bench: &Bench, plan: &[(&str, &str)], env: &[(&str, &str)]) -> Output {
    let output = await_child(
        spawn_child(test, bench, &bench.dir, plan, env),
        Duration::from_secs(30),
    );
    assert!(
        output.status.success(),
        "{test} failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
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

fn path_of(name: &str) -> PathBuf {
    env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("{name} is set by the parent test"))
}

fn bench_file(name: &str, content: &str) -> String {
    write_file(&path_of("FAKE_VX_DIR").join(name), content)
}

fn child_plan(settings: &[(&str, &str)]) {
    write_plan(&path_of("FAKE_VX_PLAN"), settings);
}

fn child_calls() -> Vec<String> {
    read_calls(&path_of("FAKE_VX_LOG"))
}

fn child_pid() -> String {
    fs::read_to_string(path_of("FAKE_VX_PID"))
        .expect("the pid of vx")
        .trim()
        .to_owned()
}

/// One run of a sample file in `tests/samples/`.
struct Run {
    description: String,
    exit: i32,
    stdout: String,
    stderr: String,
}

fn samples(file: &str) -> Vec<Run> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/samples")
        .join(file);
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let document: serde_json::Value = serde_json::from_str(&text).expect("a sample document");
    document["runs"]
        .as_array()
        .expect("runs")
        .iter()
        .map(|run| Run {
            description: run["description"].as_str().unwrap_or_default().to_owned(),
            exit: i32::try_from(run["exit"].as_i64().expect("an exit code"))
                .expect("a small exit code"),
            stdout: run["stdout"].as_str().unwrap_or_default().to_owned(),
            stderr: run["stderr"].as_str().unwrap_or_default().to_owned(),
        })
        .collect()
}

// --- Acceptance: a process that ignores SIGTERM is killed, Stuck comes on time, the program ends ---

#[test]
fn a_process_that_ignores_sigterm_is_killed_and_stuck_comes_on_time() {
    let bench = Bench::new();
    let out = bench.file("api-out", "{\"nodes\":[]}\n");
    run_child(
        "child_ignores_sigterm",
        &bench,
        &[("HANG", "1"), ("API_OUT", &out)],
        &[],
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_ignores_sigterm() {
    let limit = Duration::from_secs(2);
    let began = Instant::now();
    let answer = block_on(vx(&["machine", "get", "mch_test", "--json"], limit));
    let took = began.elapsed();
    let reason = match answer {
        Err(Trouble::Stuck(reason)) => reason,
        other => panic!("expected Stuck, got {other:?}"),
    };
    assert_eq!(reason, "vx machine get did not answer in 2s");
    assert!(took >= limit, "Stuck came before the limit: {took:?}");
    assert!(
        took < limit + Duration::from_secs(5),
        "Stuck came late: {took:?}"
    );
    assert_eq!(
        child_calls(),
        ["machine get mch_test --json", "node list --json"]
    );
    let pid = child_pid();
    assert!(!alive(&pid), "vx still runs: pid {pid}");
}

#[test]
fn a_command_inside_that_hangs_is_killed_at_its_limit() {
    let bench = Bench::new();
    let out = bench.file("api-out", "{\"nodes\":[]}\n");
    run_child(
        "child_inside_hangs",
        &bench,
        &[("HANG", "1"), ("API_OUT", &out)],
        &[],
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_inside_hangs() {
    let limit = Duration::from_secs(2);
    let began = Instant::now();
    let answer = block_on(inside("mch_test", "sleep 999", limit));
    let took = began.elapsed();
    match answer {
        Err(Trouble::Stuck(reason)) => {
            assert_eq!(reason, "vx machine exec did not answer in 2s")
        }
        other => panic!("expected Stuck, got {other:?}"),
    }
    assert!(took >= limit, "Stuck came before the limit: {took:?}");
    assert!(
        took < limit + Duration::from_secs(5),
        "Stuck came late: {took:?}"
    );
    let pid = child_pid();
    assert!(!alive(&pid), "vx still runs: pid {pid}");
}

// --- Acceptance: a time limit without an API gives Unclear ---

#[test]
fn a_time_limit_without_an_api_gives_unclear() {
    let bench = Bench::new();
    let run = &samples("api-unreachable.json")[0];
    let err = bench.file("stderr", &run.stderr);
    let exit = run.exit.to_string();
    run_child(
        "child_time_limit_without_api",
        &bench,
        &[("HANG", "1"), ("API_ERR", &err), ("API_EXIT", &exit)],
        &[],
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_time_limit_without_api() {
    let limit = Duration::from_secs(2);
    let began = Instant::now();
    let answer = block_on(vx(&["machine", "get", "mch_test", "--json"], limit));
    let took = began.elapsed();
    match answer {
        Err(Trouble::Unclear(reason)) => assert!(
            reason.contains("vx node list did not answer in 10s"),
            "{reason}"
        ),
        other => panic!("expected Unclear, got {other:?}"),
    }
    assert!(took >= limit, "came before the limit: {took:?}");
    assert!(took < limit + Duration::from_secs(5), "came late: {took:?}");
    assert_eq!(
        child_calls(),
        ["machine get mch_test --json", "node list --json"]
    );
    let pid = child_pid();
    assert!(!alive(&pid), "vx still runs: pid {pid}");
}

#[test]
fn a_time_limit_when_node_list_does_not_answer_is_unclear() {
    let bench = Bench::new();
    run_child(
        "child_node_list_hangs",
        &bench,
        &[("HANG", "1"), ("API_HANG", "1")],
        &[],
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_node_list_hangs() {
    let limit = Duration::from_secs(2);
    let began = Instant::now();
    let answer = block_on(vx(&["machine", "get", "mch_test", "--json"], limit));
    let took = began.elapsed();
    match answer {
        Err(Trouble::Unclear(reason)) => assert!(
            reason.contains("vx node list did not answer in 10s"),
            "{reason}"
        ),
        other => panic!("expected Unclear, got {other:?}"),
    }
    assert!(
        took >= limit + Duration::from_secs(10),
        "node list got less than 10 s: {took:?}"
    );
    assert!(
        took < limit + Duration::from_secs(15),
        "took too long: {took:?}"
    );
    let pid = child_pid();
    assert!(!alive(&pid), "vx still runs: pid {pid}");
}

// --- Messages of vx, matched against the real ones in tests/samples/ ---

fn one_call(bench: &Bench, plan: &[(&str, &str)], expect: &str, reason: &str) {
    run_child(
        "child_one_call",
        bench,
        plan,
        &[("EXPECT_KIND", expect), ("EXPECT_REASON", reason)],
    );
}

#[test]
fn the_messages_of_an_unreachable_api_are_unclear() {
    let runs = samples("api-unreachable.json");
    let reasons = [
        "unreachable.invalid cannot be looked up in DNS",
        "unreachable.invalid cannot be looked up in DNS",
        "no control node of the API answers: ADDRESS is the address of one control node, through which no other can be reached; the API's name in DNS answers with every control node",
        "no control node of the API answers: ADDRESS is the address of one control node, through which no other can be reached; the API's name in DNS answers with every control node",
    ];
    assert_eq!(runs.len(), reasons.len());
    for (run, reason) in runs.iter().zip(reasons) {
        let bench = Bench::new();
        let err = bench.file("stderr", &run.stderr);
        let exit = run.exit.to_string();
        one_call(&bench, &[("ERR", &err), ("EXIT", &exit)], "unclear", reason);
    }
}

#[test]
fn a_message_that_names_no_room_is_unclear() {
    for run in samples("machine-too-large.json") {
        let bench = Bench::new();
        let err = bench.file("stderr", &run.stderr);
        let exit = run.exit.to_string();
        one_call(
            &bench,
            &[("ERR", &err), ("EXIT", &exit)],
            "unclear",
            "no worker has room for the machine",
        );
    }
}

#[test]
fn any_other_message_of_vx_is_refused() {
    let bench = Bench::new();
    let err = bench.file(
        "stderr",
        "error: another worker has not let the disk go yet\n",
    );
    one_call(
        &bench,
        &[("ERR", &err), ("EXIT", "4")],
        "refused",
        "another worker has not let the disk go yet",
    );

    let bench = Bench::new();
    let err = bench.file(
        "stderr",
        "{\"failure\":\"conflict\",\"reason\":\"another worker has not let the disk go yet\"}\n",
    );
    one_call(
        &bench,
        &[("ERR", &err), ("EXIT", "4")],
        "refused",
        "another worker has not let the disk go yet",
    );
}

#[test]
fn a_missing_vx_is_a_broken_tool() {
    let bench = Bench::new();
    let empty = bench.path("empty");
    fs::create_dir_all(&empty).expect("an empty directory");
    let output = await_child(
        spawn_child("child_missing_vx", &bench, &empty, &[], &[]),
        Duration::from_secs(30),
    );
    assert!(
        output.status.success(),
        "--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "runs inside a child process whose PATH has no vx"]
fn child_missing_vx() {
    match block_on(vx(&["node", "list", "--json"], Duration::from_secs(5))) {
        Err(Trouble::Broken(error)) => {
            let said = format!("{error:#}");
            assert!(said.contains("vx node list"), "{said}");
            assert!(said.contains("cannot be started"), "{said}");
        }
        other => panic!("expected Broken, got {other:?}"),
    }
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_one_call() {
    let expect = env::var("EXPECT_KIND").expect("EXPECT_KIND");
    let reason = env::var("EXPECT_REASON").expect("EXPECT_REASON");
    let answer = block_on(vx(
        &["machine", "get", "mch_test", "--json"],
        Duration::from_secs(5),
    ));
    let got = match answer {
        Err(Trouble::Refused(said)) => ("refused", said),
        Err(Trouble::Stuck(said)) => ("stuck", said),
        Err(Trouble::Lost(said)) => ("lost", said),
        Err(Trouble::Unclear(said)) => ("unclear", said),
        Err(Trouble::Broken(error)) => ("broken", format!("{error:#}")),
        Ok(out) => panic!("expected {expect}, got the answer {out:?}"),
    };
    assert_eq!(got.0, expect, "got {:?}", got);
    assert_eq!(got.1, reason, "got {:?}", got);
    assert_eq!(
        child_calls(),
        ["machine get mch_test --json"],
        "node list is asked only after a time limit"
    );
}

// --- A successful call ---

#[test]
fn a_successful_vx_answers_only_its_standard_output() {
    let bench = Bench::new();
    run_child("child_success", &bench, &[], &[]);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_success() {
    for (file, at) in [("capture-after-wake.json", 0usize), ("sync-proof.json", 0)] {
        let run = &samples(file)[at];
        let out = bench_file("out", &run.stdout);
        let err = bench_file("err", &run.stderr);
        let exit = run.exit.to_string();
        child_plan(&[("OUT", &out), ("ERR", &err), ("EXIT", &exit)]);
        let answer = block_on(vx(
            &["machine", "hibernate", "mch_test", "--wait"],
            Duration::from_secs(5),
        ));
        match answer {
            Ok(out) => assert_eq!(out, run.stdout, "{}", run.description),
            Err(trouble) => panic!("expected the output, got {trouble:?}"),
        }
    }
    assert!(
        child_calls()
            .iter()
            .all(|call| call == "machine hibernate mch_test --wait"),
        "{:?}",
        child_calls()
    );
}

// --- Acceptance: inside answers the exit code of the command, and is an error when the marker is missing ---

#[test]
fn inside_answers_the_exit_code_and_the_output_of_the_command() {
    let bench = Bench::new();
    run_child("child_inside", &bench, &[], &[]);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_inside() {
    let limit = Duration::from_secs(5);
    let cases = [
        (
            "hello\ndrill-exit:3\n",
            "3",
            Said {
                code: 3,
                output: "hello\n".into(),
            },
        ),
        (
            "0drill-exit:0\n",
            "0",
            Said {
                code: 0,
                output: "0".into(),
            },
        ),
        (
            "drill-exit:0\n",
            "0",
            Said {
                code: 0,
                output: String::new(),
            },
        ),
        (
            "line\nline\ndrill-exit:7\n",
            "7",
            Said {
                code: 7,
                output: "line\nline\n".into(),
            },
        ),
    ];
    for (out, exit, expected) in cases {
        let out = bench_file("out", out);
        child_plan(&[("OUT", &out), ("EXIT", exit)]);
        let answer = block_on(inside("mch_test", "cat /proof", limit));
        match answer {
            Ok(said) => assert_eq!(said, expected),
            Err(trouble) => panic!("expected {expected:?}, got {trouble:?}"),
        }
    }

    // Progress on stderr is not part of the output.
    let out = bench_file("out", "ok\ndrill-exit:0\n");
    let err = bench_file("err", "│ Waking machine mch_test\n");
    child_plan(&[("OUT", &out), ("ERR", &err), ("EXIT", "0")]);
    match block_on(inside("mch_test", "cat /proof", limit)) {
        Ok(said) => assert_eq!(
            said,
            Said {
                code: 0,
                output: "ok\n".into()
            }
        ),
        Err(trouble) => panic!("expected an answer, got {trouble:?}"),
    }

    let first = &child_calls()[0];
    assert_eq!(
        first,
        r#"machine exec --no-terminal mch_test -- sh -c ( cat /proof ); echo "drill-exit:$?""#
    );
}

#[test]
fn inside_without_the_marker_is_an_error_and_never_an_answer() {
    let bench = Bench::new();
    run_child("child_inside_missing_marker", &bench, &[], &[]);
}

#[test]
#[ignore = "runs inside a child process whose PATH starts with the fake vx"]
fn child_inside_missing_marker() {
    let limit = Duration::from_secs(5);

    // vx exited 0, yet no marker: vx did not run the command.
    for output in ["hello\n", "", "hello\ndrill-exit:nope\n"] {
        let out = bench_file("out", output);
        child_plan(&[("OUT", &out), ("EXIT", "0")]);
        match block_on(inside("mch_test", "cat /proof", limit)) {
            Err(Trouble::Unclear(reason)) => {
                assert!(reason.contains("drill-exit:"), "{reason}")
            }
            other => panic!("expected Unclear for {output:?}, got {other:?}"),
        }
    }

    // vx failed: its own message is used, and a message with no room is Unclear.
    let run = &samples("machine-too-large.json")[0];
    let err = bench_file("err", &run.stderr);
    let exit = run.exit.to_string();
    child_plan(&[("ERR", &err), ("EXIT", &exit)]);
    match block_on(inside("mch_test", "cat /proof", limit)) {
        Err(Trouble::Unclear(reason)) => {
            assert_eq!(reason, "no worker has room for the machine")
        }
        other => panic!("expected Unclear, got {other:?}"),
    }

    // `vx machine exec` exits 125 when vx itself fails, with its message on stderr.
    let err = bench_file("err", "error: another worker has not let the disk go yet\n");
    child_plan(&[("ERR", &err), ("EXIT", "125")]);
    match block_on(inside("mch_test", "cat /proof", limit)) {
        Err(Trouble::Refused(reason)) => {
            assert_eq!(reason, "another worker has not let the disk go yet")
        }
        other => panic!("expected Refused, got {other:?}"),
    }

    // Virtax 0.1.24+ memory exhaustion messages must be Unclear, never Refused.
    for message in [
        "error: the host has too little memory for it: it may take 1 GiB, and the host has 0.5 GiB available\n",
        "error: worker-0 Lacks Memory for this start\n",
    ] {
        let err = bench_file("err", message);
        child_plan(&[("ERR", &err), ("EXIT", "1")]);
        match block_on(vx(&["machine", "start", "mch_test"], limit)) {
            Err(Trouble::Unclear(reason)) => {
                assert!(
                    reason.to_ascii_lowercase().contains("memory"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected Unclear for {message:?}, got {other:?}"),
        }
    }
}
