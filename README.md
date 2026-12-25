# virtax restore drill

A `ready` virtax point says that its memory and disks are in the pool. It does not say that a machine can start from it.
This repository starts by showing the difference on a released virtax, and is growing into `drill`: a command that runs
every valid sequence of up to four operations on real virtax and reports the ones after which a point does not restore.

**Status:** the checks and the search below run today. `drill` itself is a scaffold: `drill --help` lists what is planned,
and [the milestones](https://github.com/maziazi-labs/virtax-restore-drill/milestones) say when.

## What runs today

Every pull request installs virtax 0.1.20 on fresh GitHub-hosted runners and runs three checks:

| Check | What it shows |
|---|---|
| `smoke` | A running machine is captured, and a fork of it runs on a network of its own with no way out |
| `at-once` | [boxd-sh/virtax#2058](https://github.com/boxd-sh/virtax/issues/2058): two captures, then a disk plugged in. The second point is `ready` and no machine starts from it |
| `control` | The same with 5 s before the plug. Every point works |

`at-once` counts only virtax's own refusal, "the state has N devices where the machine has M". A machine that fails
for another reason makes the check fail instead of passing as a reproduction. A machine on the same point's disk alone
must run, so what is lost is the memory and not the disk.

The two arms describe a bug, so **a release that fixes #2058 turns `at-once` red**. The version is pinned for that reason.

## The search (a spike)

`spike/` answers one question before anything bigger is built: does a search that knows of no bug find #2058 by itself?

It makes a machine, does random operations on it (write, capture, plug, unplug, hibernate and wake, pause 5 s), all that
are possible being equally likely, and judges every point by one rule:

> A point that says it is ready gives back a running machine, with everything written before the point was asked for.

A point that says it failed breaks nothing. What does break the rule is run again and shrunk to the shortest sequence that
still does. On GitHub: **Actions → hunt → Run workflow**. On a server that `virtax-up.sh` has prepared:

```bash
node spike/hunt.ts search --seed 1 --seconds 480
node spike/hunt.ts replay capture capture plug
```

It does. In [one run of four seeds](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/51720140152) it finished
137 trials, and 8 of them had a `ready` point that did not start. One seed shrank its failure to `capture capture plug`, which is
#2058. The run is red because seed 3 hung until its time limit, which is a flaw of the spike.

Its tests run against made-up clusters with known bugs: `npm --prefix spike test`.

## Run it

On GitHub: **Actions → virtax → Run workflow**. The verdict is in the run's summary, and the raw results are its artifacts.

On a disposable x86-64 Linux server with KVM, kernel 6.17 or later, `jq`, and `sudo` without a password:

```bash
scripts/virtax-up.sh && source .virtax/env
scripts/smoke.sh
scripts/dead-point.sh at-once
scripts/dead-point.sh control
```

`virtax-up.sh` changes the server: it adds an SSH key, a sysctl setting and two iptables rules, and virtax has no uninstall.
`.virtax/` holds the cluster's root keys and is ignored by git.

## Develop

`drill` is written in Rust, like virtax itself. On macOS too, and without a cluster:

```bash
cargo run -- --help
cargo test
test/run.sh
```

[docs/HANDOFF.md](docs/HANDOFF.md) is the guide to what is being built, and [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) has the
workflow. One issue is one pull request, and one milestone is one release.

## Built during the hackathon

Everything here, from 25 December 2026. The capture sequence in `dead-point.sh` comes from the report in #2058.

## License

[Apache License 2.0](LICENSE)
