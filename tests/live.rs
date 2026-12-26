//! Tests that need a real virtax cluster.
//! K7 in "Gates" and "Rules for a finding" of `docs/HANDOFF.md` say how they must behave.
//!
//! Run after `scripts/virtax-up.sh` and `source .virtax/env`:
//! `cargo test --locked --test live swapped_disk -- --ignored`

use std::io::Write;
use std::time::Duration;

use anyhow::Context;
use serde_json::Value;

use drill::cluster::{Cluster, Look, Source, Trouble};
use drill::judge::{Kind, judge};
use drill::virtax::{ForkOptions, Started, connect, read_witness, with_fork};
use drill::vx::vx;

/// The same limit as `POINT_LIMIT` in `src/virtax.rs`.
const POINT_LIMIT: Duration = Duration::from_secs(120);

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
