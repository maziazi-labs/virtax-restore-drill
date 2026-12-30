use std::process::{Command, Output, Stdio};

fn drill(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_drill"))
        .args(args)
        .output()
        .expect("drill was built")
}

#[test]
fn the_help_text_names_only_commands_that_are_built() {
    let output = drill(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let said = String::from_utf8(output.stdout).unwrap();
    for command in ["hunt", "replay", "summary"] {
        assert!(
            said.contains(command),
            "help does not name {command}:\n{said}"
        );
    }
    assert!(
        !said.contains("not built"),
        "help names an unbuilt command:\n{said}"
    );
    assert!(
        !said.contains("check"),
        "help names an unbuilt command:\n{said}"
    );
    let output = drill(&["replay", "--help"]);
    assert_eq!(output.status.code(), Some(0));
    let said = String::from_utf8(output.stdout).unwrap();
    assert!(
        said.contains("--disposable") && said.contains("--times"),
        "{said}"
    );
    assert!(
        !said.contains("--faults"),
        "help names an unbuilt flag:\n{said}"
    );
    assert!(
        !said.contains("not built"),
        "help names an unbuilt flag:\n{said}"
    );
}

#[test]
fn a_command_that_is_not_built_is_a_usage_error() {
    let output = drill(&["check"]);
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("unrecognized subcommand"), "{said}");
    assert!(!said.contains("not built yet"), "{said}");
}

#[test]
fn no_command_and_an_unknown_command_are_usage_errors() {
    assert_eq!(drill(&[]).status.code(), Some(2));
    assert_eq!(drill(&["hnut"]).status.code(), Some(2));
}

#[test]
fn the_version_is_the_one_that_is_released() {
    let output = drill(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    let said = String::from_utf8(output.stdout).unwrap();
    assert_eq!(said, format!("drill {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn a_panic_is_a_broken_tool_and_not_a_finding() {
    // `eprintln!` panics when nobody reads it any more.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = Command::new(env!("CARGO_BIN_EXE_drill"))
        .arg("hunt")
        .stderr(Stdio::from(writer))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(70));
}

#[cfg(unix)]
mod bench {
    use std::env;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    pub struct Bench {
        dir: PathBuf,
    }

    impl Bench {
        pub fn new() -> Self {
            let dir = env::temp_dir().join(format!(
                "drill-cli-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("bin")).expect("a temporary directory");
            symlink(fake_vx(), dir.join("bin").join("vx")).expect("a vx link");
            fs::create_dir_all(dir.join("work")).expect("a work directory");
            Self { dir }
        }

        pub fn bin(&self) -> PathBuf {
            self.dir.join("bin")
        }

        pub fn state(&self) -> PathBuf {
            self.dir.join("state")
        }

        pub fn work(&self) -> PathBuf {
            self.dir.join("work")
        }

        pub fn control(&self, name: &str, text: &str) {
            fs::create_dir_all(self.state()).expect("a state directory");
            fs::write(self.state().join(name), text).expect("a control file");
        }

        pub fn calls(&self) -> Vec<String> {
            fs::read_to_string(self.state().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub fn command(bench: &Bench, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            bench.bin().display(),
            env::var("PATH").unwrap_or_default()
        );
        let mut command = Command::new(env!("CARGO_BIN_EXE_drill"));
        command
            .args(args)
            .current_dir(bench.work())
            .env("PATH", path)
            .env("FAKE_VX_DIR", bench.state())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    pub fn run(bench: &Bench, args: &[&str]) -> Output {
        command(bench, args).output().expect("drill ran")
    }

    pub fn said(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }
}

#[cfg(unix)]
mod replay {
    use std::fs;
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::bench::{Bench, command, run, said};

    fn report(bench: &Bench) -> Vec<Value> {
        let text = fs::read_to_string(bench.work().join("results").join("replay.json"))
            .expect("results/replay.json");
        serde_json::from_str(&text).expect("a list of trials")
    }

    #[test]
    fn replay_exits_0_when_no_finding() {
        let bench = Bench::new();
        let output = run(&bench, &["replay", "--disposable", "write"]);
        let stderr = said(&output);
        assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
        assert!(output.stdout.is_empty(), "{:?}", output.stdout);
        // Every line on stderr has its time in seconds.
        for line in stderr.lines() {
            let (time, rest) = line
                .split_once('s')
                .unwrap_or_else(|| panic!("no time in line: {line:?}"));
            time.trim()
                .parse::<f64>()
                .unwrap_or_else(|_| panic!("no seconds in line: {line:?}"));
            assert!(!rest.trim().is_empty(), "no text in line: {line:?}");
        }
        assert!(stderr.contains("write 1"), "{stderr}");
        assert!(stderr.contains("read"), "{stderr}");
        let trials = report(&bench);
        assert_eq!(trials.len(), 1);
        assert_eq!(trials[0]["sequence"], serde_json::json!(["write"]));
        assert_eq!(trials[0]["outcome"], "passed");
        assert_eq!(trials[0]["findings"], serde_json::json!([]));
        assert_eq!(trials[0]["started"], true);
    }

    #[test]
    fn replay_exits_1_on_a_finding() {
        let bench = Bench::new();
        bench.control("stopped", "1");
        bench.control(
            "called-off",
            "its point pnt_1 failed: its machine stopped before the point's state was kept",
        );
        let output = run(&bench, &["replay", "--disposable", "capture"]);
        assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
        let trials = report(&bench);
        assert_eq!(trials.len(), 1);
        assert_eq!(trials[0]["outcome"], "failed");
        assert_eq!(trials[0]["findings"][0]["kind"], "dead-point");
        assert!(said(&output).contains("look "), "{}", said(&output));
    }

    #[test]
    fn replay_exits_3_when_no_finding_but_a_try_is_unclear() {
        let bench = Bench::new();
        bench.control("stopped", "1");
        bench.control("waiting", "no worker has room for the fork");
        let output = run(&bench, &["replay", "--disposable", "capture"]);
        assert_eq!(output.status.code(), Some(3), "stderr: {}", said(&output));
        let trials = report(&bench);
        assert_eq!(trials.len(), 1);
        assert_eq!(trials[0]["outcome"], "unclear");
        assert_eq!(trials[0]["findings"], serde_json::json!([]));
        assert!(
            trials[0]["unclear"]
                .as_array()
                .expect("unclear")
                .iter()
                .any(|reason| reason.as_str().unwrap_or_default().contains("room")),
            "{}",
            trials[0]
        );
    }

    #[test]
    fn replay_needs_disposable() {
        let bench = Bench::new();
        let output = run(&bench, &["replay", "write"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(said(&output).contains("--disposable"), "{}", said(&output));
        assert!(bench.calls().is_empty(), "{:?}", bench.calls());
        assert!(!bench.work().join("results").exists());
    }

    #[test]
    fn replay_with_an_unknown_operation_is_usage() {
        let bench = Bench::new();
        let output = run(&bench, &["replay", "--disposable", "write", "jump"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(
            said(&output).contains("unknown operation: jump"),
            "{}",
            said(&output)
        );
        assert!(bench.calls().is_empty(), "{:?}", bench.calls());
        assert!(!bench.work().join("results").exists());
    }

    #[test]
    fn replay_with_an_invalid_sequence_is_usage() {
        let bench = Bench::new();
        for args in [
            vec!["replay", "--disposable", "unplug"],
            vec!["replay", "--disposable", "plug", "plug"],
            vec!["replay", "--disposable"],
            vec!["replay", "--disposable", "--times", "0", "write"],
            vec!["replay", "--disposable", "--faults", "write"],
        ] {
            let output = run(&bench, &args);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {}", said(&output));
            assert!(bench.calls().is_empty(), "{args:?}: {:?}", bench.calls());
            assert!(!bench.work().join("results").exists(), "{args:?}");
        }
    }

    #[test]
    fn replay_exits_70_on_broken_and_never_1() {
        let bench = Bench::new();
        // `vx machine exec` dies by a signal while the source writes 0.
        bench.control("abort", "machine exec");
        let output = run(&bench, &["replay", "--disposable", "write"]);
        assert_eq!(output.status.code(), Some(70), "stderr: {}", said(&output));
        assert_ne!(output.status.code(), Some(1));
        assert!(said(&output).contains("drill:"), "{}", said(&output));
    }

    #[test]
    fn results_replay_json_is_written_after_every_try() {
        let bench = Bench::new();
        let child = command(&bench, &["replay", "--disposable", "--times", "2", "write"])
            .spawn()
            .expect("drill started");
        // While try 2 runs, the report already holds try 1.
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let path = bench.work().join("results").join("replay.json");
            if let Ok(text) = fs::read_to_string(&path)
                && let Ok(trials) = serde_json::from_str::<Vec<Value>>(&text)
                && trials.len() == 1
            {
                assert_eq!(trials[0]["outcome"], "passed");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "results/replay.json never held only try 1"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = child.wait_with_output().expect("drill finished");
        assert_eq!(output.status.code(), Some(0), "stderr: {}", said(&output));
        let trials = report(&bench);
        assert_eq!(trials.len(), 2);
        assert!(trials.iter().all(|trial| trial["outcome"] == "passed"));
    }

    #[test]
    fn a_finding_wins_over_a_try_that_could_not_be_judged() {
        let bench = Bench::new();
        // Try 1: the fork cannot run because the worker has no room, so the try is unclear.
        bench.control("stopped", "1");
        bench.control("waiting", "no worker has room for the fork");
        let child = command(
            &bench,
            &["replay", "--disposable", "--times", "2", "capture"],
        )
        .spawn()
        .expect("drill started");
        // Once try 1 is written, make the fork start called off for try 2, which has a finding.
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let path = bench.work().join("results").join("replay.json");
            if let Ok(text) = fs::read_to_string(&path)
                && let Ok(trials) = serde_json::from_str::<Vec<Value>>(&text)
                && trials.len() == 1
            {
                assert_eq!(trials[0]["outcome"], "unclear");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "results/replay.json never held only try 1"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::remove_file(bench.state().join("waiting")).expect("remove waiting");
        bench.control(
            "called-off",
            "its point pnt_1 failed: its machine stopped before the point's state was kept",
        );
        let output = child.wait_with_output().expect("drill finished");
        assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
        let trials = report(&bench);
        assert_eq!(trials.len(), 2);
        assert_eq!(trials[0]["outcome"], "unclear");
        assert_eq!(trials[0]["findings"], serde_json::json!([]));
        assert_eq!(trials[1]["outcome"], "failed");
        assert_eq!(trials[1]["findings"][0]["kind"], "dead-point");
    }
}

#[cfg(unix)]
mod hunt {
    use std::fs;
    use std::thread;
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::bench::{Bench, command, run, said};

    fn report(bench: &Bench, name: &str) -> Value {
        let text = fs::read_to_string(bench.work().join("results").join(name))
            .unwrap_or_else(|error| panic!("results/{name}: {error}"));
        serde_json::from_str(&text).expect("valid JSON")
    }

    fn names(bench: &Bench) -> Vec<String> {
        let dir = bench.work().join("results");
        if !dir.exists() {
            return Vec::new();
        }
        let mut names: Vec<String> = fs::read_dir(&dir)
            .expect("results")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn hunt_needs_disposable_and_valid_shards_before_anything() {
        for args in [
            vec!["hunt"],
            vec!["hunt", "--up-to", "1"],
            vec!["hunt", "--disposable", "--shard", "0/10"],
            vec!["hunt", "--disposable", "--shard", "11/10"],
            vec!["hunt", "--disposable", "--shard", "1/10", "--seed", "1"],
            vec!["hunt", "--disposable", "--shard", "1/0"],
            vec!["hunt", "--disposable", "--shard", "x/y"],
            vec!["hunt", "--disposable", "--seed", "0"],
        ] {
            let bench = Bench::new();
            let output = run(&bench, &args);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {}", said(&output));
            assert!(bench.calls().is_empty(), "{args:?}: {:?}", bench.calls());
            assert!(!bench.work().join("results").exists(), "{args:?}");
        }
    }

    #[test]
    fn hunt_exits_0_and_writes_a_sweep_report_with_a_summary() {
        let bench = Bench::new();
        // Shard 5 of 10 of the one-operation sequences is the single sequence `hibernate`.
        let output = run(
            &bench,
            &["hunt", "--disposable", "--up-to", "1", "--shard", "5/10"],
        );
        let stderr = said(&output);
        assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
        let stdout = String::from_utf8(output.stdout).expect("utf8");
        for outcome in ["failed", "passed", "refused", "unclear"] {
            assert!(stdout.contains(&format!("| `{outcome}` |")), "{stdout}");
        }
        assert!(stdout.contains("did not fail in one try"), "{stdout}");
        assert!(!stdout.to_lowercase().contains("safe"), "{stdout}");
        let report = report(&bench, "sweep-5.json");
        assert_eq!(report["about"]["mode"], "sweep");
        assert_eq!(report["about"]["run"], "5/10");
        assert_eq!(report["about"]["planned"], 1);
        assert_eq!(report["ended"], "done");
        assert_eq!(report["results"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            report["results"][0]["sequence"],
            serde_json::json!(["hibernate"])
        );
        assert_eq!(report["results"][0]["outcome"], "passed");
        assert_eq!(names(&bench), vec!["sweep-5.json".to_owned()]);
    }

    #[test]
    fn hunt_seed_writes_a_seed_report_and_exits_0_when_done() {
        let bench = Bench::new();
        // One second of searching: the first trial runs, then the seed's time is over and it ends in `done`.
        let output = run(
            &bench,
            &[
                "hunt",
                "--disposable",
                "--seed",
                "3",
                "--length",
                "1",
                "--seconds",
                "1",
                "--shrink-seconds",
                "0",
            ],
        );
        assert_eq!(output.status.code(), Some(0), "stderr: {}", said(&output));
        let report = report(&bench, "seed-3.json");
        assert_eq!(report["about"]["mode"], "seed");
        assert_eq!(report["about"]["run"], "3");
        assert_eq!(report["about"]["planned"], 0);
        assert_eq!(report["ended"], "done");
        assert_eq!(report["results"].as_array().map(Vec::len), Some(1));
        assert_eq!(report["results"][0]["outcome"], "passed");
        assert_eq!(names(&bench), vec!["seed-3.json".to_owned()]);
    }

    #[test]
    fn hunt_exits_1_when_the_search_stopped_before_the_end() {
        let bench = Bench::new();
        let output = run(
            &bench,
            &["hunt", "--disposable", "--up-to", "1", "--seconds", "0"],
        );
        assert_eq!(output.status.code(), Some(1), "stderr: {}", said(&output));
        let stdout = String::from_utf8(output.stdout).expect("utf8");
        assert!(stdout.contains("Ended: `time`"), "{stdout}");
        let report = report(&bench, "sweep-1.json");
        assert_eq!(report["ended"], "time");
        assert_eq!(report["results"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn the_report_is_valid_json_with_every_finished_trial_after_a_kill() {
        let bench = Bench::new();
        // A seed of length 1 always has a capture, so every trial is one capture and one fork.
        let mut child = command(
            &bench,
            &[
                "hunt",
                "--disposable",
                "--seed",
                "1",
                "--length",
                "1",
                "--seconds",
                "600",
                "--shrink-seconds",
                "0",
            ],
        )
        .spawn()
        .expect("drill started");
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let path = bench.work().join("results").join("seed-1.json");
            if let Ok(text) = fs::read_to_string(&path)
                && let Ok(report) = serde_json::from_str::<Value>(&text)
                && report["results"]
                    .as_array()
                    .is_some_and(|trials| !trials.is_empty())
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "results/seed-1.json never held a finished trial"
            );
            thread::sleep(Duration::from_millis(20));
        }
        child.kill().expect("the process was killed");
        let output = child.wait_with_output().expect("drill stopped");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let saved: Vec<usize> = stderr
            .lines()
            .filter_map(|line| line.split_once("report: "))
            .filter_map(|(_, rest)| rest.split_whitespace().next())
            .map(|count| count.parse::<usize>().expect("a saved trial count"))
            .collect();
        assert!(!saved.is_empty(), "no save was logged:\n{stderr}");
        let last_saved = *saved.last().expect("a save");
        let report = report(&bench, "seed-1.json");
        let trials = report["results"].as_array().expect("results");
        assert!(
            trials.len() == last_saved || trials.len() == last_saved + 1,
            "{} trials on disk, last save said {last_saved}",
            trials.len()
        );
        assert!(
            trials.iter().all(|trial| trial["outcome"] == "passed"),
            "{trials:?}"
        );
        assert_eq!(
            names(&bench),
            vec!["seed-1.json".to_owned()],
            "no temporary file left behind"
        );
    }
}
