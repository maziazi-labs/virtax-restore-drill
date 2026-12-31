//! `drill check` against `examples/fake-vx`: every verdict and cleanup, also after failure and Ctrl-C.
//! "Check" and "Commands" of `docs/HANDOFF.md` say how it must behave.

#![cfg(unix)]

use std::env;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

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
            "drill-check-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).expect("a temporary directory");
        symlink(fake_vx(), dir.join("bin").join("vx")).expect("a vx link");
        Self { dir }
    }

    /// A bench whose `vx point get --json` marks every point as one of an `efi` machine.
    fn new_efi() -> Self {
        let bench = Self::new();
        let link = bench.bin().join("vx");
        fs::remove_file(&link).expect("remove the link");
        let real = fake_vx();
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = point ] && [ \"$2\" = get ]; then\n\
             \x20 case \" $* \" in\n\
             \x20   *\" --json \"*)\n\
             \x20     out=$(\"{}\" \"$@\") || exit $?\n\
             \x20     printf '%s\\n' \"$out\" | sed 's/\"ready\":/\"shape\":{{\"cpus\":1,\"memory\":0,\"kind\":\"efi\",\"devices\":[]}},\"ready\":/'\n\
             \x20     exit 0\n\
             \x20     ;;\n\
             \x20 esac\n\
             fi\n\
             exec \"{}\" \"$@\"\n",
            real.display(),
            real.display()
        );
        fs::write(&link, script).expect("the wrapper script");
        fs::set_permissions(&link, fs::Permissions::from_mode(0o755)).expect("executable wrapper");
        bench
    }

    fn bin(&self) -> PathBuf {
        self.dir.join("bin")
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state")
    }

    fn control(&self, name: &str, text: &str) {
        fs::create_dir_all(self.state()).expect("a state directory");
        fs::write(self.state().join(name), text).expect("a control file");
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.state().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn clear_calls(&self) {
        let _ = fs::remove_file(self.state().join("calls"));
    }

    fn state_value(&self) -> Value {
        let text = fs::read_to_string(self.state().join("state.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn vx_json(&self, args: &[&str]) -> Value {
        let output = Command::new(fake_vx())
            .args(args)
            .env("FAKE_VX_DIR", self.state())
            .output()
            .expect("the fake vx");
        assert!(
            output.status.success(),
            "vx {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("JSON from vx")
    }

    fn drill_command(&self, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.bin().display(),
            env::var("PATH").unwrap_or_default()
        );
        let mut command = Command::new(env!("CARGO_BIN_EXE_drill"));
        command
            .args(args)
            .current_dir(&self.dir)
            .env("PATH", path)
            .env("FAKE_VX_DIR", self.state())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.drill_command(args).output().expect("drill ran")
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Makes a capture of a small machine with `/proof` written, and answers the point ID.
fn make_point(bench: &Bench) -> String {
    let boot = bench.vx_json(&["disk", "create", "64M", "--name", "boot", "--json"]);
    let boot = boot["id"].as_str().expect("a disk id");
    let machine = bench.vx_json(&["machine", "create", boot, "--name", "source", "--json"]);
    let machine = machine["id"].as_str().expect("a machine id").to_owned();
    let wrote = Command::new(fake_vx())
        .args([
            "machine",
            "exec",
            "--no-terminal",
            &machine,
            "--",
            "sh",
            "-c",
            "echo 0 | dd of=/proof oflag=append conv=notrunc,fsync 2>/dev/null && echo 0 >>/witness/value",
        ])
        .env("FAKE_VX_DIR", bench.state())
        .output()
        .expect("the fake vx");
    assert!(wrote.status.success(), "write failed");
    let point = bench.vx_json(&["machine", "capture", &machine, "--name", "point", "--json"]);
    point["id"].as_str().expect("a point id").to_owned()
}

/// Every resource ID in the fake cluster, sorted, to compare before and after.
fn resource_ids(bench: &Bench) -> Vec<String> {
    let state = bench.state_value();
    let mut ids = Vec::new();
    for (field, key) in [
        ("machines", "machines"),
        ("disks", "disks"),
        ("networks", "networks"),
        ("points", "points"),
    ] {
        for item in state[field].as_array().into_iter().flatten() {
            ids.push(format!("{key}:{}", item["id"].as_str().unwrap_or_default()));
        }
    }
    ids.sort();
    ids
}

/// No machine, disk, network or point made by a check is left behind.
fn assert_nothing_stays(bench: &Bench) {
    let state = bench.state_value();
    for field in ["machines", "disks", "networks", "points"] {
        for item in state[field].as_array().into_iter().flatten() {
            let name = item["name"].as_str().unwrap_or_default();
            assert!(
                !name.starts_with("drill-check-"),
                "{field} left behind: {item}"
            );
        }
    }
}

fn leftovers(bench: &Bench) -> Vec<Value> {
    let state = bench.state_value();
    let mut left = Vec::new();
    for field in ["machines", "disks", "networks", "points"] {
        for item in state[field].as_array().into_iter().flatten() {
            if item["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("drill-check-"))
            {
                left.push(item.clone());
            }
        }
    }
    left
}

fn wait_until<F: Fn() -> bool>(limit: Duration, what: &str, ready: F) {
    let deadline = Instant::now() + limit;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_child(mut child: Child, limit: Duration) -> Output {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait().expect("the child") {
            Some(_) => return child.wait_with_output().expect("the child's output"),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let output = child.wait_with_output().expect("the child's output");
                panic!(
                    "drill did not end by itself\n--- stdout ---\n{}\n--- stderr ---\n{}",
                    stdout(&output),
                    said(&output)
                );
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

// --- Every verdict ---

#[test]
fn a_healthy_fork_and_a_successful_check_are_proven() {
    let bench = Bench::new();
    let point = make_point(&bench);
    let before = resource_ids(&bench);
    bench.clear_calls();
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "PROVEN\n");
    assert_eq!(resource_ids(&bench), before, "the source point stays");
    assert_nothing_stays(&bench);
    let calls = bench.calls();
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("network create ") && call.contains("drill-check-")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call.contains("--net eth0=net_") && call.contains("--egress eth0=none")),
        "the fork has a network of its own: {calls:?}"
    );
}

#[test]
fn a_failed_point_is_failed() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control(
        "point-failed",
        "its machine stopped before the point's state was kept",
    );
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "FAILED\n");
    assert_nothing_stays(&bench);
}

#[test]
fn a_dead_fork_is_failed() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control("stopped", "1");
    bench.control(
        "called-off",
        "its point pnt_1 failed: its machine stopped before the point's state was kept",
    );
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "FAILED\n");
    assert_nothing_stays(&bench);
}

#[test]
fn a_check_that_exits_with_another_number_is_failed() {
    let bench = Bench::new();
    let point = make_point(&bench);
    let output = bench.run(&["check", &point, "--check", "cat /nope"]);
    assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "FAILED\n");
    assert_nothing_stays(&bench);
}

#[test]
fn a_command_that_is_not_found_is_unproven() {
    let bench = Bench::new();
    let point = make_point(&bench);
    let output = bench.run(&["check", &point, "--check", "no-such-command"]);
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert_nothing_stays(&bench);
}

#[test]
fn no_check_command_is_unproven() {
    let bench = Bench::new();
    let point = make_point(&bench);
    let calls = bench.calls().len();
    let output = bench.run(&["check", &point]);
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert_eq!(
        bench.calls().len(),
        calls,
        "no cluster call without --check"
    );
    assert_nothing_stays(&bench);
}

#[test]
fn an_efi_point_is_unproven() {
    let bench = Bench::new_efi();
    let point = make_point(&bench);
    bench.clear_calls();
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert!(
        !bench
            .calls()
            .iter()
            .any(|call| call.starts_with("machine create ") && call.contains("--point")),
        "an efi point starts no fork: {:?}",
        bench.calls()
    );
    assert_nothing_stays(&bench);
}

#[test]
fn no_room_is_unproven() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control("stopped", "1");
    bench.control("waiting", "no worker has room for the fork");
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert_nothing_stays(&bench);
}

#[test]
fn a_time_limit_without_a_reason_is_unproven() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control("hang", "machine exec");
    let began = Instant::now();
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert!(
        began.elapsed() >= Duration::from_secs(30),
        "{:?}",
        began.elapsed()
    );
    assert_nothing_stays(&bench);
}

// --- Cleanup ---

#[test]
fn nothing_stays_after_ctrl_c() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control("hang", "machine exec");
    bench.clear_calls();
    let child = bench
        .drill_command(&["check", &point, "--check", "cat /proof"])
        .spawn()
        .expect("drill started");
    wait_until(Duration::from_secs(60), "the fork and its command", || {
        bench
            .calls()
            .iter()
            .any(|call| call.starts_with("machine exec "))
            && bench.state_value()["machines"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|machine| {
                    machine["name"]
                        .as_str()
                        .is_some_and(|name| name.starts_with("drill-check-"))
                })
    });
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill -INT");
    assert!(status.success(), "kill -INT failed");
    let output = wait_child(child, Duration::from_secs(30));
    assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "UNPROVEN\n");
    assert_nothing_stays(&bench);
}

#[test]
fn what_stays_is_printed_with_the_command_that_removes_it() {
    let bench = Bench::new();
    let point = make_point(&bench);
    bench.control("unremovable", "drill-check-");
    let output = bench.run(&["check", &point, "--check", "cat /proof"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", said(&output));
    assert_eq!(stdout(&output), "PROVEN\n");
    let left = leftovers(&bench);
    assert_eq!(left.len(), 1, "{left:?}");
    let id = left[0]["id"].as_str().expect("a leftover id");
    let printed = said(&output);
    assert!(printed.contains(id), "no ID printed: {printed}");
    assert!(
        printed.contains(&format!("vx machine remove {id} --disks all")),
        "no removal command printed: {printed}"
    );
}
