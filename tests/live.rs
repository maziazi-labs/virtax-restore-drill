//! Tests that need a real virtax cluster.
//! K5 and K6 in "Gates", and K7 with "Rules for a finding", of `docs/HANDOFF.md` say how they must behave.
//!
//! Run after `scripts/virtax-up.sh` and `source .virtax/env`:
//! `cargo test --locked --test live swapped_disk -- --ignored`
//! `cargo test --locked --test live check -- --ignored`

use std::io::Write;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::Context;
use serde_json::Value;

use drill::check::Verdict;
use drill::cluster::{Cluster, Look, Source, Trouble};
use drill::judge::{Kind, judge};
use drill::virtax::{ForkOptions, Started, connect, read_witness, with_fork};
use drill::vx::{inside, vx};

/// The same limit as `POINT_LIMIT` in `src/virtax.rs`.
const POINT_LIMIT: Duration = Duration::from_secs(120);
/// The same limit as `INSIDE_LIMIT` in `src/virtax.rs`: one command inside a machine.
const INSIDE_LIMIT: Duration = Duration::from_secs(20);
/// The prefix of everything that one `drill check` makes, the same as `PREFIX` in `src/check.rs`.
const CHECK_PREFIX: &str = "drill-check-";
/// How long `drill check`, the child of the call that Ctrl-C ends, may take to make its fork.
const FORK_APPEARS: Duration = Duration::from_secs(240);

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a tokio runtime")
        .block_on(future)
}

/// K7: a fork of a second point that gets the boot disk of the first one must be `wrong-data`.
#[test]
#[ignore = "needs a real virtax cluster"]
fn swapped_disk() {
    block_on(async {
        let cluster = connect().await.expect("connect");
        let result = swapped_disk_on(&cluster).await;
        cluster.close().await.expect("close");
        if let Err(error) = result {
            panic!("{error:?}");
        }
    });
}

async fn swapped_disk_on(cluster: &impl Cluster) -> anyhow::Result<()> {
    cluster.clean().await.context("clean")?;

    // write(1), capture P1, wait until P1 is ready, write(2), capture P2.
    let mut source = cluster.start().await.context("a source machine")?;
    source.write(1).await.context("write 1")?;
    let p1 = source.capture().await.context("capture P1")?;
    wait_ready(&p1).await.context("P1 became ready")?;

    source.write(2).await.context("write 2")?;
    let p2 = source.capture().await.context("capture P2")?;
    wait_ready(&p2).await.context("P2 became ready")?;

    // An ordinary fork of P1 must show that its disk does not have 2.
    match cluster.look(&p1).await.context("an ordinary fork of P1")? {
        Look::Runs(witness) => {
            anyhow::ensure!(
                !witness.disk.contains(&2),
                "the ordinary fork of P1 has 2 on its disk: {witness:?}"
            );
            anyhow::ensure!(
                witness.disk.contains(&1),
                "the ordinary fork of P1 has no 1 on its disk: {witness:?}"
            );
        }
        other => anyhow::bail!("the ordinary fork of P1 did not run: {other:?}"),
    }

    // A fork of P2 with `boot` set to the disk of P1.
    let p1_boot = boot_disk(&p1).await.context("the boot disk of P1")?;
    let network = isolated_network().await.context("the isolated network")?;
    let prefix = format!("drill-try-swapped-{}", std::process::id());
    let options = ForkOptions {
        prefix: &prefix,
        network: &network,
        boot: Some(&p1_boot),
    };
    let look = with_fork(&p2, options, async |started| match started {
        Started::Not(look) => Ok(look),
        Started::Runs(fork) => match read_witness(&fork).await {
            Ok(witness) => Ok(Look::Runs(witness)),
            Err(Trouble::Unclear(reason)) => Ok(Look::Unclear(reason)),
            Err(trouble @ Trouble::Broken(_)) => Err(anyhow::Error::new(trouble)),
            Err(trouble) => Ok(Look::Stuck(trouble.to_string())),
        },
    })
    .await
    .context("a fork of P2 with the boot disk of P1")?
    .context("reading the witness of the fork of P2 with the boot disk of P1")?;

    // The sequence is write, capture P1, write P2, capture P2: P2 is the capture at step 3.
    let finding = judge(&look, &[0, 1, 2], &[0, 1, 2], 3);
    let finding = finding.context(format!("judge gave no finding for look {look:?}"))?;
    // libtest hides the output of a passing test, so write the verdict to stderr directly:
    // the log of the `swapped-disk` job must show `wrong-data`.
    writeln!(
        std::io::stderr(),
        "swapped_disk: judge gave {} ({})",
        finding.kind.as_str(),
        finding.reason
    )
    .context("print the verdict")?;
    anyhow::ensure!(
        finding.kind == Kind::WrongData,
        "judge gave {} instead of wrong-data: {}",
        finding.kind.as_str(),
        finding.reason
    );
    Ok(())
}

/// Waits until a point is ready, with the same limit as `POINT_LIMIT` in `src/virtax.rs`.
async fn wait_ready(point: &str) -> Result<(), Trouble> {
    vx(&["point", "wait", point], POINT_LIMIT).await.map(|_| ())
}

/// The ID of the boot disk of a point, read the way `start_fork` in `src/virtax.rs` reads it.
async fn boot_disk(point: &str) -> anyhow::Result<String> {
    let text = vx(&["point", "get", point, "--json"], POINT_LIMIT)
        .await
        .context("vx point get")?;
    let value: Value = serde_json::from_str(&text).context("vx point get JSON")?;
    value
        .get("disks")
        .and_then(Value::as_array)
        .and_then(|disks| {
            disks.iter().find_map(|disk| {
                if disk.get("name").and_then(Value::as_str) == Some("boot") {
                    disk.get("disk").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                }
            })
        })
        .context("the point names no boot disk")
}

/// The isolated network that `connect` made for forks.
async fn isolated_network() -> anyhow::Result<String> {
    let text = vx(&["network", "list", "--json"], POINT_LIMIT)
        .await
        .context("vx network list")?;
    let value: Value = serde_json::from_str(&text).context("vx network list JSON")?;
    value
        .get("networks")
        .and_then(Value::as_array)
        .and_then(|networks| {
            networks.iter().find_map(|network| {
                let name = network.get("name").and_then(Value::as_str)?;
                if name.starts_with("drill-base-") && name.ends_with("-isolated") {
                    network.get("id").and_then(Value::as_str).map(str::to_owned)
                } else {
                    None
                }
            })
        })
        .context("the isolated network made by connect was not found")
}

// --- K5 and K6: `drill check` on real virtax ---

/// K5 and K6: `check` says PROVEN for a healthy point and FAILED for a #2058 point, the fork it makes
/// reaches nothing outside, and the IDs of machines, disks, networks and points are the same before and
/// after, also after a call that Ctrl-C ended.
#[test]
#[ignore = "needs a real virtax cluster"]
fn check() {
    block_on(async {
        let cluster = connect().await.expect("connect");
        let result = check_on(&cluster).await;
        cluster.close().await.expect("close");
        if let Err(error) = result {
            panic!("{error:?}");
        }
    });
}

async fn check_on(cluster: &impl Cluster) -> anyhow::Result<()> {
    cluster.clean().await.context("clean")?;

    // A source machine with /proof written, the way `scripts/smoke.sh` makes one, and a healthy point.
    let before_start = ids_of("machine", "machines")
        .await
        .context("the machines before the source")?;
    let mut source = cluster.start().await.context("a source machine")?;
    let source_id = source_machine(&before_start)
        .await
        .context("the source machine")?;
    let healthy = source.capture().await.context("capture a healthy point")?;
    wait_ready(&healthy)
        .await
        .context("the healthy point became ready")?;

    let dead = dead_point(&mut source, cluster)
        .await
        .context("a boxd-sh/virtax#2058 point")?;

    // As in `scripts/smoke.sh`: the source reaches the outside, so the fork's silence below means something.
    anyhow::ensure!(
        outside(&source_id)
            .await
            .context("the source reaches the outside")?,
        "the source cannot reach the outside, so the egress check below would mean nothing"
    );

    // K6: the IDs before the checks.
    let before = inventory().await.context("the IDs before the checks")?;

    // K5: a healthy point with `test -s /proof` is PROVEN.
    says(
        &healthy,
        "test -s /proof",
        Verdict::Proven,
        &format!("the healthy point {healthy} with `test -s /proof`"),
    )
    .await?;
    ids_stayed(&before, "after the healthy check").await?;

    // K5: a #2058 point is FAILED.
    says(
        &dead,
        "test -s /proof",
        Verdict::Failed,
        &format!("the #2058 point {dead} with `test -s /proof`"),
    )
    .await?;
    ids_stayed(&before, "after the #2058 check").await?;

    // The fork reaches nothing outside, as in `scripts/smoke.sh`: `wget` is there and fails in it. A
    // `wget` that reached the outside (0) or is missing (127) exits with another number, so the command
    // exits 0 only when the fork runs, `/proof` is there and the outside is out of reach.
    says(
        &healthy,
        "test -s /proof && { wget -q -T 5 -O /dev/null http://example.com; c=$?; [ $c -ne 0 ] && [ $c -ne 127 ]; }",
        Verdict::Proven,
        "the fork of the healthy point reaches nothing outside",
    )
    .await?;
    ids_stayed(&before, "after the egress check").await?;

    // K6: a call that Ctrl-C ended leaves the same IDs behind.
    interrupted_check(&healthy)
        .await
        .context("a check that Ctrl-C ended")?;
    say("check: the call that Ctrl-C ended said UNPROVEN")?;
    ids_stayed(&before, "after the check that Ctrl-C ended").await?;

    Ok(())
}

/// Runs `drill check` on a point with a command, says what it answered, and fails unless that is `expected`.
async fn says(point: &str, command: &str, expected: Verdict, what: &str) -> anyhow::Result<()> {
    let said = drill::check::check(point, Some(command))
        .await
        .with_context(|| format!("drill check {point} --check {command:?}"))?;
    say(&format!("check: {what}: {}", said.as_str()))?;
    anyhow::ensure!(
        said == expected,
        "{what}: check said {} instead of {}",
        said.as_str(),
        expected.as_str()
    );
    Ok(())
}

/// Whether a machine reaches an address outside, as in `scripts/smoke.sh`.
async fn outside(machine: &str) -> anyhow::Result<bool> {
    let said = inside(
        machine,
        "wget -q -T 5 -O /dev/null http://example.com",
        INSIDE_LIMIT,
    )
    .await
    .context("wget http://example.com")?;
    Ok(said.code == 0)
}

/// Makes a #2058 point the way `scripts/dead-point.sh at-once` does: capture a running machine twice, then
/// plug a disk into it at once. Answers the second point of the first try that gives the #2058 refusal;
/// three tries at most, then the test fails.
async fn dead_point(source: &mut impl Source, cluster: &impl Cluster) -> anyhow::Result<String> {
    for attempt in 1..=3 {
        let first = source.capture().await.context("capture the first point")?;
        let second = source.capture().await.context("capture the second point")?;
        source.plug().await.context("plug the extra disk")?;
        wait_ready(&first)
            .await
            .context("the first point became ready")?;
        wait_ready(&second)
            .await
            .context("the second point became ready")?;
        let look = cluster
            .look(&second)
            .await
            .context("look at the second point")?;
        source.unplug().await.context("unplug the extra disk")?;
        if let Look::Dead(reason) = &look
            && is_devices_mismatch(reason)
        {
            say(&format!(
                "check: #2058 came on try {attempt}, point {second}: {reason}"
            ))?;
            return Ok(second);
        }
        say(&format!(
            "check: try {attempt} gave no #2058 point: {look:?}"
        ))?;
        source.pause().await.context("wait before the next try")?;
    }
    anyhow::bail!("boxd-sh/virtax#2058 did not come in three tries")
}

/// Whether a reason is the #2058 refusal: `the state has N devices where the machine has M`, as
/// `scripts/dead-point.sh` reads it.
fn is_devices_mismatch(reason: &str) -> bool {
    reason.contains("devices where the machine has")
}

/// Runs `drill check` on a point and ends it with Ctrl-C as soon as its fork exists, as a person would.
/// `sleep 10` keeps the command inside the fork running, so a call that was not ended would say PROVEN;
/// UNPROVEN (exit 3) means that Ctrl-C ended it.
async fn interrupted_check(point: &str) -> anyhow::Result<()> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_drill"))
        .args(["check", point, "--check", "sleep 10 && test -s /proof"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start `drill check`")?;
    wait_for_fork(&mut child).await.context("its fork")?;
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .context("kill -INT")?;
    anyhow::ensure!(killed.success(), "kill -INT failed");
    let output =
        wait_child(child, Duration::from_secs(120)).context("`drill check` after Ctrl-C")?;
    let printed = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    anyhow::ensure!(
        output.status.code() == Some(3) && printed == "UNPROVEN",
        "`drill check` ended by Ctrl-C said {printed:?} with {:?}, not UNPROVEN with 3: {errors}",
        output.status.code()
    );
    Ok(())
}

/// Waits until `drill check` has made its fork: a machine whose name begins with the prefix of `check`.
async fn wait_for_fork(child: &mut Child) -> anyhow::Result<()> {
    let deadline = Instant::now() + FORK_APPEARS;
    loop {
        if let Some(status) = child.try_wait().context("the check that Ctrl-C ends")? {
            anyhow::bail!("`drill check` ended before it made its fork: {status}");
        }
        let machines = list("machine", "machines")
            .await
            .context("vx machine list")?;
        if machines
            .iter()
            .any(|(_, name)| name.starts_with(CHECK_PREFIX))
        {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "no machine of `drill check` appeared in {FORK_APPEARS:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Waits for a child to end, kills it after `limit`, and answers its output.
fn wait_child(mut child: Child, limit: Duration) -> anyhow::Result<Output> {
    let deadline = Instant::now() + limit;
    while child
        .try_wait()
        .context("wait for `drill check`")?
        .is_none()
    {
        if Instant::now() >= deadline {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child
        .wait_with_output()
        .context("the output of `drill check`")
}

/// K6: the IDs of machines, disks, networks and points are the same as `before`, and says so on stderr.
async fn ids_stayed(before: &[String], when: &str) -> anyhow::Result<()> {
    let after = inventory().await?;
    if after != before {
        let added: Vec<&String> = after.iter().filter(|id| !before.contains(id)).collect();
        let gone: Vec<&String> = before.iter().filter(|id| !after.contains(id)).collect();
        anyhow::bail!(
            "the IDs of machines, disks, networks and points changed {when}: added {added:?}, gone {gone:?}"
        );
    }
    say(&format!(
        "check: the IDs of machines, disks, networks and points are the same {when}"
    ))
}

/// The list commands of `vx`, with the field that holds their items.
const LISTS: [(&str, &str); 4] = [
    ("machine", "machines"),
    ("disk", "disks"),
    ("network", "networks"),
    ("point", "points"),
];

/// The IDs of every machine, disk, network and point in the cluster, sorted, for K6.
async fn inventory() -> anyhow::Result<Vec<String>> {
    let mut ids = Vec::new();
    for (kind, field) in LISTS {
        ids.extend(
            ids_of(kind, field)
                .await?
                .into_iter()
                .map(|id| format!("{kind} {id}")),
        );
    }
    ids.sort();
    Ok(ids)
}

/// The IDs of one list command.
async fn ids_of(kind: &str, field: &str) -> anyhow::Result<Vec<String>> {
    Ok(list(kind, field)
        .await?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

/// The only machine that was not there before: the source machine that `cluster.start()` made.
async fn source_machine(before: &[String]) -> anyhow::Result<String> {
    let after = ids_of("machine", "machines").await?;
    let added: Vec<&String> = after.iter().filter(|id| !before.contains(id)).collect();
    anyhow::ensure!(
        added.len() == 1,
        "expected one new machine, found {added:?}"
    );
    Ok(added[0].clone())
}

/// The ID and name of every item of a `vx ... list --json` call.
async fn list(kind: &str, field: &str) -> anyhow::Result<Vec<(String, String)>> {
    let text = vx(&[kind, "list", "--json"], POINT_LIMIT)
        .await
        .with_context(|| format!("vx {kind} list"))?;
    let value: Value =
        serde_json::from_str(&text).with_context(|| format!("vx {kind} list JSON"))?;
    let items = value
        .get(field)
        .and_then(Value::as_array)
        .with_context(|| format!("vx {kind} list printed no {field}"))?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some((
                item.get("id")?.as_str()?.to_owned(),
                item.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            ))
        })
        .collect())
}

/// libtest hides the output of a passing test, so the check job's log gets these lines written to stderr
/// directly, as `swapped_disk` writes its verdict.
fn say(line: &str) -> anyhow::Result<()> {
    writeln!(std::io::stderr(), "{line}").context("print the verdict")
}
