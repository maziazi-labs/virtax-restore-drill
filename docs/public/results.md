# Results

`drill` ran every valid sequence of up to four operations on virtax 0.1.20, then ran the main sequence of every group again on a new runner.

## The sweep

[hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) ran the ten shards of the sweep; shard 8 ran again in [hunt 52173097138](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138) after [#56](https://github.com/maziazi-labs/virtax-restore-drill/issues/56). The ten `sweep-K.json` reports add up to:

| Outcome | Sequences |
| --- | ---: |
| `passed` | 713 |
| `failed` | 58 |
| `refused` | 9 |
| `unclear` | 0 |

Total: 780. Never run: 0. Missing shards: none.

Both runs show `failure` on GitHub: every hunt ended with `leftovers` — `clean()` could not remove three machines — and exits with 1. In the first run shard 8's report stopped at 43 of its 78 trials, and its `summary` job failed with 35 sequences in no report; the rerun took shard 8 to all 78 trials, and its `summary` job failed because that run carried shard 8 alone. `drill summary` on the ten reports above exits 0: K1: met, K2 (sweep): met.

## Confirmed on a new runner

A finding from one runner may come from that runner; it counts after it came back on another one. The main sequence of every group — the shortest sequence of the group, or the first one found — was run 5 times on a new GitHub-hosted runner in [hunt 52242036938](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) with `-f mode=replay -f times=5`. Pattern B (`plug capture unplug hibernate`) was run with them; pattern C (`capture plug hibernate`) is the main sequence of the `stuck` group.

`failed` and `judged` are from each job's `replay.json`; `judged` counts the tries that failed with the group's kind or passed. `minimal` is the sweep's verdict on that sequence: `yes` when it failed at least 3 of 5 and every shorter sequence failed 0 of 5, `no` when a shorter sequence failed, and `unknown` when the sweep did not shrink it.

| Sequence | Kind | Failed | Judged | Minimal | Run | virtax issue |
| --- | --- | ---: | ---: | --- | --- | --- |
| `plug capture capture unplug` | `dead-point` | 5 | 5 | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `capture capture plug` | `dead-point` | 5 | 5 | yes | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `pause plug unplug hibernate` | `source-lost` | 3 | 5 | no | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |
| `capture plug capture` | `stuck` | 5 | 5 | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) |
| `capture plug hibernate` | `stuck` | 5 | 5 | no | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |
| `plug capture unplug hibernate` | `source-lost` | 4 | 4 | unknown | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) |

The virtax issue is the one that names the same cause: [#2058](https://github.com/boxd-sh/virtax/issues/2058) is a point taken with devices other than its machine's, and [#2051](https://github.com/boxd-sh/virtax/issues/2051) is a hibernation with a change of devices still under way. Both issues are closed upstream, fixed in 0.1.21 and 0.1.22; the runs here are on 0.1.20, which has neither fix.

### What did not repeat

Every group's finding came back on the new runner: each main sequence failed in the same way at least 3 of 5 tries. Two things did not repeat:

- 2 of the 5 tries of `pause plug unplug hibernate` passed.
- 1 of the 5 tries of `plug capture unplug hibernate` (pattern B) failed as `dead-point` at step 1, `the state has 5 devices where the machine has 6`; the other 4 failed as `source-lost` at step 3, which is the kind the row counts.

## A newer release

Releases after 0.1.20 are out: 0.1.21 to 0.1.27. [0.1.27](https://github.com/boxd-sh/virtax/releases/tag/v0.1.27), published on 30
December 2026, is the latest, and the installer and `vx` assets that `scripts/virtax-up.sh` names are present for it.

The release notes name these changes for the two causes above:

- [0.1.21](https://github.com/boxd-sh/virtax/releases/tag/v0.1.21): a capture waits for a change of devices under way and is
  taken with the devices it names ([#2058](https://github.com/boxd-sh/virtax/issues/2058)).
- [0.1.21](https://github.com/boxd-sh/virtax/releases/tag/v0.1.21): a hibernation waits for a change of devices still under way
  ([#2051](https://github.com/boxd-sh/virtax/issues/2051)).
- [0.1.22](https://github.com/boxd-sh/virtax/releases/tag/v0.1.22): a machine wakes from a state kept with other devices than
  its machine has, with stand-ins ([#2051](https://github.com/boxd-sh/virtax/issues/2051)).

No replay has been run on 0.1.27 yet: a run on GitHub needs the maintainer's approval first. The comparison has no candidate
counts and no candidate run link, so those measurements are left unverified. When approved, `hunt.yml` repeats every sequence
below 5 times on both versions with the same `list` and `-f version=0.1.20` or `-f version=0.1.27`, and the comparison cites
both run URLs. A sequence whose candidate count is zero will be described as "did not fail in 5 tries", never "fixed".

| Sequence | Kind | 0.1.20 failed | 0.1.20 judged | 0.1.27 failed | 0.1.27 judged | Run on 0.1.20 | Run on 0.1.27 |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| `plug capture capture unplug` | `dead-point` | 5 | 5 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | not run |
| `capture capture plug` | `dead-point` | 5 | 5 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | not run |
| `pause plug unplug hibernate` | `source-lost` | 3 | 5 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | not run |
| `capture plug capture` | `stuck` | 5 | 5 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | not run |
| `capture plug hibernate` | `stuck` | 5 | 5 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | not run |
| `plug capture unplug hibernate` | `source-lost` | 4 | 4 | not run | not run | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | not run |

## Random sequences

[hunt 52262984750](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52262984750), [hunt 52263306178](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263306178) and [hunt 52263321364](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263321364) ran `-f mode=seeds` after the maintainer's OK. Each job ran `drill hunt --disposable --seed N --length 8 --seconds 480` on virtax 0.1.20, which searches random sequences of eight operations. Seeds 1 to 4 were used by the earlier prototype in [hunt 51720140152](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/51720140152), so the seeds below were not used before.

`Trials` counts the entries of `results` in the four `seed-N.json` reports of a run; `Findings` counts every entry of their `findings`, and one trial can hold more than one.

| Run | Seeds | Trials | `passed` | `failed` | `refused` | Findings |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| [hunt 52262984750](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52262984750) | 5, 6, 7, 8 | 53 | 44 | 9 | 0 | 3 `dead-point`, 2 `source-lost`, 8 `stuck` |
| [hunt 52263306178](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263306178) | 9, 10, 11, 12 | 30 | 18 | 12 | 0 | 7 `dead-point`, 3 `source-lost`, 11 `stuck` |
| [hunt 52263321364](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263321364) | 13, 14, 15, 16 | 44 | 30 | 10 | 4 | 2 `dead-point`, 3 `source-lost`, 8 `stuck` |

Every finding has the kind and reason of a group that the sweep and its replay on a new runner already showed: `dead-point` and `source-lost` carry the device-count error of [#2058](https://github.com/boxd-sh/virtax/issues/2058) and [#2051](https://github.com/boxd-sh/virtax/issues/2051), and `stuck` is `vx point wait` or `vx machine hibernate` not answering in time. No new finding appeared, so no finding needed a repeat on a new runner.

Seed 6 and seed 16 ended `leftovers` — `clean()` could not remove three machines — so their jobs fail and the two runs that carry them show `failure` on GitHub. The reports of seed 6 and seed 16 stop after 14 and 9 trials. Seeds 5, 7, 8 and 9 to 15 ended `done`.
