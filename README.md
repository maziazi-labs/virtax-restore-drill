# virtax restore drill

A `ready` virtax point says that its memory and disks are in the pool. It does not say that a machine can start from it.
`drill` runs every valid sequence of up to four operations (`write`, `capture`, `plug`, `unplug`, `hibernate`, `pause`) on
real virtax, starts a fork from every point, and records the sequences after which a `ready` point does not start.

## Built during the hackathon

Everything here was built during the hackathon, from the first commit on 25 December 2026: `drill`, the shell scripts,
the workflows and the runs in this README. The optional milestones were decided on evidence:

- **v0.5.0, fault mode:** the job log of
  [hunt 52677979281](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52677979281) shows a write lost in 5 of
  5 tries with `virtax-storage` killed, and 0 of 5 without the kill. Fault mode is tracked in
  [#25](https://github.com/maziazi-labs/virtax-restore-drill/issues/25) and is not in this build yet.
- **v0.6.0, the point check:** tracked in [#26](https://github.com/maziazi-labs/virtax-restore-drill/issues/26) and not in
  this build yet.

## What the sweep found

[hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) ran the ten shards on
[virtax 0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262); after
[#56](https://github.com/maziazi-labs/virtax-restore-drill/issues/56), [shard 8](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138) ran again in
[hunt 52173097138](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138). The ten `sweep-K.json`
reports add up to:

| Outcome | Sequences |
| --- | ---: |
| `passed` | [713](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) |
| `failed` | [58](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) |
| `refused` | [9](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) |
| `unclear` | [0](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) |
| total | [780](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) |

Every sequence was judged once, so `passed` means it did not fail in one try. `refused` and `unclear` never count as a pass.
Both runs are red on GitHub because cleanup could not remove some machines; the ten reports are complete, and `drill summary`
on them exits successfully with its gates met (checked locally from the two runs' artifacts; see [Run it](#run-it)).
[docs/public/results.md](docs/public/results.md) has the details.

## Confirmed findings

A finding counts after it comes back on another runner.
[hunt 52242036938](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) replayed the main
sequence of every group, and pattern B (`plug capture unplug hibernate`), five times on another GitHub-hosted runner; all six
groups came back, each failing the same way in at least three of five tries:

| Sequence | Kind | Failed | Judged | Minimal | Run | virtax issue |
| --- | --- | ---: | ---: | --- | --- | --- |
| `plug capture capture unplug` | `dead-point` | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `capture capture plug` | `dead-point` | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | yes | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `pause plug unplug hibernate` | `source-lost` | [3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | no | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |
| `capture plug capture` | `stuck` | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `capture plug hibernate` | `stuck` | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | [5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | no | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |
| `plug capture unplug hibernate` | `source-lost` | [4](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | [4](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |

`Minimal` is the sweep's verdict: `yes` when it failed at least three of five tries, at least one shorter sequence was tried,
and every shorter sequence failed zero of five; `no` when a shorter sequence failed; `unknown` otherwise.

The two causes are known virtax issues:
[#2058](https://github.com/boxd-sh/virtax/issues/2058) is a point taken with devices other than its machine's, and
[#2051](https://github.com/boxd-sh/virtax/issues/2051) is a hibernation with a change of devices still under way. Both are
closed upstream and fixed in later releases; these runs are on
[virtax 0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262), which has neither fix.

Two things did not repeat: [two of five](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184)
tries of `pause plug unplug hibernate` passed, and [one of five](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175)
tries of `plug capture unplug hibernate` failed as `dead-point` at its first step; the other
[four](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) failed as `source-lost`.

## Known limits

- One worker: a fork may use the worker's local copy of the data, so a point that is broken only in the pool can be missed.
- The extra disk is not read. Only the boot disk and memory are checked.
- Every sequence is judged once, so a rare failure can be missed.
- The sweep stops at four operations because of cost: a fifth would add three thousand one hundred twenty-five sequences.
  Patterns A and B were known when that limit was chosen, and
  [#2058](https://github.com/boxd-sh/virtax/issues/2058) when six operations were chosen.
- Not tested: `efi` machines, resize, live move, `vx machine pause`, changes of network cards, and power loss.

## Run it

On a disposable x86-64 Linux server with KVM, kernel 6.17 or later, `jq` and `sudo` without a password, one command
builds `drill`, installs virtax and shows a dead point:

```bash
scripts/demo.sh
```

[hunt 52241216195](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52241216195) ran it on an empty
GitHub runner and exited 0. `scripts/demo.sh` and `scripts/virtax-up.sh` change the server: they add an SSH key, a sysctl
setting and two iptables rules, and virtax has no uninstall. `.virtax/` holds the cluster's root keys and is ignored by
git.

After `scripts/virtax-up.sh && source .virtax/env`:

```bash
drill hunt --disposable --shard 1/10
drill replay --disposable --times 5 capture capture plug
drill summary results/
```

`drill hunt --disposable --shard 1/10` writes `results/sweep-1.json`; the ten shards write `sweep-1.json` to
`sweep-10.json`, which `drill summary results/` adds up. `drill replay` writes `results/replay.json`; `--times 5` runs the
sequence five times.

| Command | Run on an empty GitHub runner |
| --- | --- |
| `scripts/demo.sh` | [hunt 52241216195](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52241216195), job `demo`: exit 0 |
| `scripts/virtax-up.sh` | install step of [sweep (1) in hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262/job/161197935434): success |
| `drill hunt --disposable --shard 1/10` | [sweep (1) of hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262/job/161197935434): 78 trials, report complete, job red at cleanup |
| `drill replay --disposable --times 5 capture capture plug` | [replay (capture capture plug) of hunt 52242036938](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293): job green, `drill exited with 1` (a finding, as expected) |

No single GitHub run held all ten sweep reports, so no run shows `drill summary results/` exiting 0: the
[summary job of hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262/job/161231644438)
ran while shard 8 was incomplete (35 sequences in no report) and exited 1, and the summary job of
[hunt 52173097138](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138) failed because that run
carried shard 8 alone. The exit 0 result, `K1: met` and `K2 (sweep): met`, was checked locally on the ten artifacts
downloaded from those two runs.

`drill` is `cargo run --release --`, or `target/release/drill` after `cargo build --release`. On GitHub,
**Actions → hunt → Run workflow** runs a `sweep`, `replay`, `seeds`, `demo` or `faults-probe`. Reports are in the run's
artifacts, except `faults-probe` ([hunt 52677979281](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52677979281)),
which uploaded none yet: its counts (5 of 5 with the kill, 0 of 5 without) are in the job log, and
[#65](https://github.com/maziazi-labs/virtax-restore-drill/issues/65) tracks the missing artifact. Those five modes ran
on empty runners in
[sweep 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262),
[replay 52242036938](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938),
[seeds 52262984750](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52262984750) (red at cleanup),
[seeds 52263306178](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263306178) (green),
[seeds 52263321364](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263321364) (red at cleanup),
[demo 52241216195](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52241216195) and
[faults-probe 52677979281](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52677979281). An earlier
prototype search is [run 51720140152](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/51720140152).
`faults-probe` gets a runner of its own; ask the maintainer before starting it. `docs/HANDOFF.md` records the lost-write
command and rate if fault mode is built.

## Develop

`drill` is written in Rust. `cargo run -- --help` lists the commands; `cargo test` and `test/run.sh` run the tests without
a cluster, and [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) lists the checks that the
[ci gate](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52676672773) runs.

[docs/HANDOFF.md](docs/HANDOFF.md) describes what is built and its limits, and [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md)
has the workflow. [docs/public/results.md](docs/public/results.md) has the full numbers and the run links.

## License

[Apache License 2.0](LICENSE)
