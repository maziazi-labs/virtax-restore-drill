# virtax restore drill

A `ready` virtax point says that its memory and disks are in the pool. It does not say that a machine can start from it.
`drill` runs every valid sequence of up to four operations (`write`, `capture`, `plug`, `unplug`, `hibernate`, `pause`) on
real virtax, starts a fork from every point, and records the sequences after which a `ready` point does not start.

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
exits successfully with its gates met. [docs/public/results.md](docs/public/results.md) has the details.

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
closed upstream; the changes are in 0.1.21 and 0.1.22, and 0.1.27 is the latest release. These runs are on
[virtax 0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262), which has neither change.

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

On a disposable x86-64 Linux server with KVM, `jq` and `sudo` without a password, one command builds `drill`, installs virtax
and shows a dead point:

```bash
scripts/demo.sh
```

`scripts/demo.sh` and `scripts/virtax-up.sh` change the server: they add an SSH key, a sysctl setting and two iptables rules,
and virtax has no uninstall. `.virtax/` holds the cluster's root keys and is ignored by git.

After `scripts/virtax-up.sh && source .virtax/env`:

```bash
drill hunt --disposable --shard 1/10
drill replay --disposable capture capture plug
drill summary results/
```

`drill` is `cargo run --release --`, or `target/release/drill` after `cargo build --release`. On GitHub, **Actions → hunt →
Run workflow** runs `sweep`, `replay`, `seeds` or `demo`; the report is in the run's artifacts. An earlier prototype search is
[run 51720140152](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/51720140152).

## Develop

`drill` is written in Rust: `cargo run -- --help`, `cargo test`, `test/run.sh`.

Ask the maintainer before starting `faults-probe`: **Actions → hunt → Run workflow** with `mode=faults-probe` runs
`scripts/lost-write.sh` on a fresh runner, five tries with `virtax-storage` killed and five without. A `ready` point that
lost a write decides whether fault mode is built; `docs/HANDOFF.md` records the command and rate if it does.

[docs/HANDOFF.md](docs/HANDOFF.md) describes what is built and its limits, and [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md)
has the workflow. [docs/public/results.md](docs/public/results.md) has the full numbers and the run links.

## License

[Apache License 2.0](LICENSE)
