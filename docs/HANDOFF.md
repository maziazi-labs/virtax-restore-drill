# Handoff

What `drill` is, how it must behave, and in which order it is built. The [issues](https://github.com/maziazi-labs/virtax-restore-drill/issues)
split this document into sessions. When an issue and this document disagree, stop and ask.

Contents: [Start here](#start-here) · [What it does](#what-it-does) · [Terms](#terms) · [What is known](#what-is-known) ·
[Architecture](#architecture) · [Contracts](#contracts) · [Results](#results) · [Limits and cleanup](#limits-and-cleanup) ·
[Rules for a finding](#rules-for-a-finding) · [The sweep](#the-sweep) · [Shrinking](#shrinking) · [Commands](#commands) ·
[Fault mode](#fault-mode) · [Check](#check) · [Gates](#gates) · [When a gate fails](#when-a-gate-fails) ·
[Known limits](#known-limits) · [Milestones](#milestones)

## Start here

One issue is one session. A prompt that works:

```text
Work on issue #N of maziazi-labs/virtax-restore-drill.
Read the issue, docs/AGENTS.md and the sections of docs/HANDOFF.md that the issue names.
Stay inside the write scope. Run every acceptance command and show its output.
```

## What it does

[Virtax](https://github.com/boxd-sh/virtax) saves a running machine, memory and disks included, as a **point**.
[Its documentation](https://docs.virtax.dev/concepts/points) says: "A ready point can be used by any worker." On 0.1.20 that
is not always so: ordinary operations can leave a point that says `ready` and from which no machine starts.

`drill` runs **all 780 valid sequences of up to four operations** on real virtax, starts a fork from every point, records what
every sequence did, and shrinks one sequence of each kind of failure to a minimal one. A failing sequence can be run again on
the next release.

It is not a backup, it does not repair virtax, and it does not promise a new bug.

## Terms

| Term | Meaning |
| --- | --- |
| Source machine | The machine that is captured |
| Point | What a capture makes |
| Fork | A new machine that goes on from a point |
| Operation | `write`, `capture`, `plug`, `unplug`, `hibernate` or `pause` |
| `plug`, `unplug` | Attach or detach one extra disk. It starts detached |
| `hibernate` | Save the memory to the pool and stop, then wake again |
| `pause` | Wait 5 seconds. Not `vx machine pause` |
| Trial | One new source machine, one sequence, and a look at all its points |
| Witness | The numbers that the drill writes in the source machine and reads in the fork |
| Repeated | Failed in the same way at least 2 times in 5 |
| Shard | The part of the sweep that one runner does |

## What is known

The first search finished 137 trials on virtax 0.1.20 in
[run 51720140152](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/51720140152). Trials made while shrinking
are included, so they are not independent.

| Result | Trials |
| --- | --- |
| A `ready` point did not start | 8 |
| The source machine did not wake after `hibernate` | 15 |
| `hibernate` gave no answer in 60 s | 3 |
| A point was not done in 120 s | 1 |
| Nothing found | 110 |

- **Pattern A, `capture capture plug`:** 8 of 9 trials with it gave a dead point. This is
  [#2058](https://github.com/boxd-sh/virtax/issues/2058).
  [Its cause](https://github.com/boxd-sh/virtax/issues/2058#issuecomment-8054291476): a worker applies a device change before it
  takes a capture that is waiting. One capture is enough, and a second one makes it likelier. A pause before `plug` avoids it.
- **Pattern B, a save while the disk is attached, later `unplug hibernate`:** the save is a `capture` or a `hibernate`, and the
  shortest case that was run is `plug capture unplug hibernate`. All 15 trials in which this was carried out lost the source
  machine, with the error of [#2051](https://github.com/boxd-sh/virtax/issues/2051), and no other trial lost it. In a 16th trial
  with such a sequence a `hibernate` hung and `unplug` was refused. The 3 trials with `unplug hibernate` and no save before it did
  not lose the source machine; one of them hung later, on pattern C. The pattern was put into words after seeing the data, so it
  needs a new test.
- **Pattern C, `capture plug hibernate`:** 3 of 3 trials hung. The first search had no rule for this.
- **[#2008](https://github.com/boxd-sh/virtax/issues/2008):** a capture right after a machine starts can be refused.
- **Seed 3 hung for 24 minutes.** The first search stops `vx` with `SIGTERM` and waits for its exit. The likely cause is a `vx`
  that does not exit, so its time limit never applied.

## Architecture

```text
main.rs ─┬─ hunt.rs ─┬─ ops.rs       every valid sequence, or random ones
         │           ├─ shrink.rs    shrinking and confirming
         │           ├─ report.rs    JSON and a summary
         │           └─ trial.rs ─── judge.rs   the rules for a finding
         │                 │
         ├─ (replay) ──────┤
         │             cluster.rs    the contract
         │                 ├─ virtax.rs ── vx.rs       the vx process and its time limits
         │                 └─ tests/made_up            a made-up cluster
         ├─ summary.rs                 adds up the shards
         └─ check.rs ── virtax.rs    with the same function that starts a fork
```

- Rust, as in virtax itself, with the crates that virtax uses: `clap`, `anyhow`, `thiserror`, and later `tokio`, `futures-util`,
  `serde` and `serde_json`. One package with a library and the binary `drill`. The shell scripts prepare servers.
- `tokio` runs on one thread (`current_thread`), so no future needs `Send`. Forks start together with `futures_util::future::join_all`.
- Only `virtax.rs` and `vx.rs` know virtax. They call the `vx` command with `--json`, not the SDK: `vx` is what has shown #2058,
  and another path could change the timing.

One trial:

1. Remove what the last trial left.
2. Make the source machine and its extra disk. Making the disk during `plug` would add a delay that hides the race.
3. Write 0, then wait 5 seconds, because of #2008.
4. Do the operations one after another, with no check in between.
5. Read the witness of the source machine, unless the sequence stopped early.
6. Start a fork from every point at the same time and read its witness. Remove the forks and their disk copies.
7. Judge everything and write the report.

## Contracts

`src/cluster.rs` is in the repository. The other modules have these signatures. Once a file exists, the file counts. What goes into a
report derives `Serialize`, with field names as they are and enum values in kebab case: `"kind": "dead-point"`, `"outcome": "passed"`.

```rust
// vx.rs
/// `kill_on_drop(true)` and `tokio::time::timeout`: at the limit the child gets SIGKILL and nobody waits for its exit.
pub async fn vx(args: &[&str], limit: Duration) -> Result<String, Trouble>;
pub struct Said { pub code: i32, pub output: String }
/// Runs `( COMMAND ); echo "drill-exit:$?"` with `sh -c` in the machine. That marker gives the exit code of the command.
/// Without the marker it was vx that failed: an error, never an answer.
pub async fn inside(machine: &str, command: &str, limit: Duration) -> Result<Said, Trouble>;

// virtax.rs
pub struct Virtax { /* image and networks */ }      // implements Cluster
pub async fn connect() -> anyhow::Result<Virtax>;
pub enum Started { Runs(String), Not(Look) }        // the ID of the fork, or a Look that is not Runs
pub struct ForkOptions<'a> { pub prefix: &'a str, pub network: &'a str, pub boot: Option<&'a str> } // boot: another boot disk (K7), copied first
/// Copies the disks of the point, starts the fork, runs the probe, then removes the fork and the copies.
pub async fn with_fork<T>(point: &str, options: ForkOptions<'_>, probe: impl AsyncFnOnce(Started) -> T) -> anyhow::Result<T>;
pub async fn read_witness(machine: &str) -> Result<Witness, Trouble>;

// ops.rs
pub enum Op { Write, Capture, Plug, Unplug, Hibernate, Pause }          // "write", "capture", ... on the command line and in JSON
pub struct Rng(u32);                                                    // mulberry32, fixed numbers
pub fn valid(sequence: &[Op]) -> bool;                                  // not empty, and the rule for plug and unplug
pub fn all(up_to: usize) -> Vec<Vec<Op>>;                               // shortest first, Fisher-Yates per length with seed 1
pub fn shard(sequences: Vec<Vec<Op>>, k: usize, n: usize) -> Vec<Vec<Op>>; // i % n == k - 1
pub fn generate(random: &mut Rng, length: usize) -> Vec<Op>;            // always has a capture
pub fn shorter(sequence: &[Op]) -> Vec<Vec<Op>>;                        // valid, different, and one step shorter

// judge.rs
pub enum Kind { DeadPoint, WrongData, Stuck, SourceLost }               // "dead-point", ... in JSON
pub struct Finding { pub kind: Kind, pub step: usize, pub reason: String }
pub fn wrong_with(seen: &Witness, completed: &[u64], asked: &[u64]) -> Option<String>;
pub fn judge(look: &Look, completed: &[u64], asked: &[u64], step: usize) -> Option<Finding>;
pub fn signature(finding: &Finding) -> String;                          // kind and reason, without IDs and numbers

// trial.rs
pub enum Outcome { Failed, Passed, Refused, Unclear }
pub struct Refusal { pub step: usize, pub op: Op, pub said: String }
pub struct PointSeen { pub step: usize, pub state: String }             // runs, dead, stuck, failed or unclear
pub struct Trial {
    pub sequence: Vec<Op>, pub outcome: Outcome, pub findings: Vec<Finding>,
    pub refused: Vec<Refusal>, pub points: Vec<PointSeen>,
    pub unclear: Vec<String>,   // reasons, also when the source machine could not be made
    pub slow: Vec<usize>,       // steps whose wake took more than 60 seconds
    pub started: bool, pub leftover: usize, pub seconds: f64,
}
pub async fn trial(cluster: &impl Cluster, sequence: &[Op]) -> anyhow::Result<Trial>; // calls clean() first

// shrink.rs: `attempt` answers Failed only for the same signature
pub enum Minimal { Yes, No, Unknown }
pub struct Count { pub sequence: Vec<Op>, pub failed: usize, pub of: usize }
pub struct Confirmed { pub main: Count, pub minimal: Minimal, pub shorter: Vec<Count>, pub longer: Option<Count> }
pub async fn shrink(
    sequence: &[Op], attempt: impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>, needs_capture: bool, expired: impl Fn() -> bool,
) -> anyhow::Result<Vec<Vec<Op>>>; // the original first, the shortest last
pub async fn confirm(
    accepted: &[Vec<Op>], attempt: impl AsyncFnMut(&[Op]) -> anyhow::Result<Outcome>, needs_capture: bool, expired: impl Fn() -> bool,
) -> anyhow::Result<Confirmed>;

// hunt.rs
pub enum Ended { Done, Time, Errors, Leftovers, Sick }
pub struct Group { pub kind: Kind, pub reason: String, pub needs_capture: bool, pub sequences: Vec<Vec<Op>>, pub confirmed: Option<Confirmed> }
pub struct Repeat { pub count: Count, pub kind: Kind, pub reason: String }
pub enum Mode { Sweep, Seed }
pub struct About { pub mode: Mode, pub virtax: String, pub run: String, pub planned: usize } // planned: 0 for a seed
pub struct Report { pub about: About, pub ended: Ended, pub results: Vec<Trial>, pub repeats: Vec<Repeat>, pub groups: Vec<Group> }
pub struct Limits { pub search: Duration, pub shrink: Duration }
pub async fn hunt(
    cluster: &impl Cluster, about: About, sequences: impl Iterator<Item = Vec<Op>>, limits: Limits, save: impl FnMut(&Report) -> anyhow::Result<()>,
) -> anyhow::Result<Report>;
```

- **`step`** is the index of an operation, from 0. For a point it is the index of its `capture`. For the last witness of the
  source machine it is the length of the sequence.
- **`completed`** are the numbers whose write was done, for a point before its capture was asked for. **`asked`** are all numbers
  whose write was tried.
- **Reasons of `wrong-data`** name no numbers, so one kind of damage does not become several groups.
- **`attempt`** repeats `refused` and `unclear` at most twice. A finding with another signature is `unclear`, not `failed`.
- **`needs_capture`** is false for `source-lost`, and for `stuck` on an operation or on the last witness of the source machine.
- **`About`:** `virtax` comes from `VIRTAX_VERSION`, and `run` is the shard or the seed.

## Results

**A finding needs evidence.** A time limit or a failed read is not evidence until it is checked once more.

| Result of an operation | Meaning | Then |
| --- | --- | --- |
| Done | `vx` exits with 0 | Go on |
| `Refused` | Virtax says no, with a reason | Note it and go on |
| `Stuck` | No answer in time, and the API still answers | Finding `stuck`, stop the sequence |
| `Lost` | The machine does not come back | Finding `source-lost`, stop the sequence |
| `Unclear` | No capacity, or no answer from the API | Stop; the trial does not count |

After every time limit, call `vx node list` with a limit of 10 seconds. If that fails too, the result is `Unclear`.

**A wake that fails or takes more than 60 seconds** gets 60 more, with `vx machine get`. The same table is used when the last
witness of the source machine cannot be read.

| State of the machine | Result |
| --- | --- |
| Running | Done, noted as slow. For the last witness: `Stuck`, because it still cannot be read |
| Not running, with `room` or `capacity` in the reason | `Unclear` |
| Not running, with another reason | `Lost` |
| Not running, without a reason | `Stuck` |
| `vx machine get` keeps failing | `Unclear` |

The reason is `waiting`, or else why the start was called off. The phase of a machine is not a reason.

**Which error a message becomes.** `/\b(room|capacity)\b/` and lost connections are `Unclear`. Any other message of `vx` is
`Refused` during an operation, and `Unclear` while a machine is made or a point is looked at. After `vx point wait` fails, read
the state with `vx point get --json`: `failed` is a `Look` of `failed`, not `unclear`. An error that does not come from `vx` is
`Trouble::Broken`. It is passed on and ends in exit 70, as does a panic.

| Outcome of a trial | When |
| --- | --- |
| `failed` | At least one finding |
| `passed` | Every operation was done, every point started with the right data, and the source machine has the right data |
| `refused` | No finding, but an operation was refused or a point says `failed`. The planned sequence did not happen |
| `unclear` | No finding, and a part could not be judged. Wins over `refused` |

`refused` and `unclear` are tried at most twice more, and only the last result goes into the report. **They never count as a pass.**

## Limits and cleanup

`vx` has no time limit of its own. `vx.rs` starts it with `kill_on_drop(true)` and waits inside `tokio::time::timeout`. At the limit the
process gets `SIGKILL`, its pipes are closed, and the answer comes at once without waiting for the exit.

| Call | Limit |
| --- | --- |
| A command inside a machine | 20 s |
| An operation, and cleanup | 60 s |
| A point becomes `ready` or `failed` | 120 s |
| A fork runs | 120 s, or earlier by rule R1 |
| The witness can be read, counted from when the machine runs | 40 s, tried every second |

| Prefix | Holds | Removed |
| --- | --- | --- |
| `drill-base-` | Disk of the base image, and two networks | When the tool starts and ends |
| `drill-try-` | Machine, disks and points of one trial | Before every trial, and when the tool ends |
| `drill-check-RANDOM-` | Everything of one `drill check` | By that call |

Cleaning by prefix also catches a point whose ID came late. Something that is already gone counts as removed. When three machines
cannot be removed, the search stops.

**Health check.** After a finding of `stuck` or `source-lost`, and after a machine was left behind, run `write capture`. If it does
not pass, the search stops with `sick`. A machine that was already counted does not start another check.

## Rules for a finding

Every `write` **appends** a larger number, starting with 0 when the machine is made:

```sh
echo N >>/proof && sync /proof && echo N >>/witness/value    # /witness is a tmpfs, so it is only in memory
```

A refused `write` is tried up to three times, one second apart. A `write` that runs out of time is not repeated and is `Stuck`.
A last line without a line end is ignored. A number may appear twice.

Read a fork in this order: memory, then `echo 3 >/proc/sys/vm/drop_caches`, then disk. Without the second step a fork can read the
file from its own memory although its disk is damaged. If that step fails, the point is `unclear`.

| Rule | Broken when | Finding |
| --- | --- | --- |
| **R1. It runs** | The point is `ready`, but the start of the fork is called off, or the fork is not running after 40 s and the reason has not changed for 10 s. Compare reasons without IDs and numbers. Capacity is no reason | `dead-point` |
| **R2. Its data is right** | The witness can be read and breaks a condition below | `wrong-data` |
| **R3. There is an answer** | An operation is `Stuck`; a point is neither `ready` nor `failed` in 120 s; a fork does not run in 120 s and gives no reason; or a machine runs and its witness cannot be read in 40 s | `stuck` |
| **R4. The source survives** | The source machine is `Lost`, or its last witness breaks a condition below | `source-lost` |

Conditions for the data:

- Every completed number is in memory and on disk.
- Every number in memory is on disk too, because the disk is written first.
- There is no number that was never asked for. A number whose write failed may be there or not.
- A witness file is an empty list only when the command inside the machine ran and says that the file does not exist. A failure of
  `vx` means "not read yet" and is tried again for up to 40 s.

A point may hold newer writes than its request, because virtax answers before the capture is taken. A fork whose reason still
changes after 120 s is `unclear`.

## The sweep

A sequence is valid when `plug` comes only while the disk is detached and `unplug` only while it is attached. That leaves exactly
five choices at every step: 5 + 25 + 125 + 625 = **780 sequences**, of which 340 have no `plug`.

- Sequences are shuffled within each length with a fixed seed. Without that, every one of ten shards ends in one kind of operation,
  and one bad runner looks like a bug of that operation.
- Every sequence has its own record in the report. It is judged once, so write "did not fail in one try", never "safe".
- Every failure without `plug` is run 5 more times, by itself and before shrinking starts. Otherwise it can hide behind another
  failure with the same reason.
- A sequence that was not reached is reported.

`--seed N` runs random sequences of 8 operations for a while. No gate depends on it.

## Shrinking

1. Group findings by kind and reason, without IDs and numbers. The report lists every sequence of a group.
2. Take the shortest sequence, or the first one found. Remove pieces, from half its length down to one operation. Accept a candidate
   when the same failure comes at least once in two tries. Remember every accepted candidate.
3. Run the result 5 times. **When it fails less than 3 times, also run the accepted candidate before it 5 times** and report both.
   Otherwise `capture capture plug`, which nearly always fails, disappears behind `capture plug`, which seldom does.
4. Run every shorter version 5 times: without one operation, or without one pair of `plug` and `unplug`.

A candidate without `capture` is tried only when `needs_capture` is false.

- **`of`** counts only `failed` and `passed`.
- **`minimal`** is `yes` when the sequence failed at least 3 of 5, at least one shorter version was tried, and every shorter version
  failed 0 of 5. It is `no` when a shorter version failed, and `unknown` otherwise. For #2058 `no` can be right.
- **Time:** every group gets the time that is left divided by the groups that are left. It sets aside enough for
  5 × (1 + shorter versions) trials. The five runs of the main sequence come first.

A finding is published only after it was repeated on a new runner. A human compares it with the issues of virtax and decides about
a report.

## Commands

```text
drill hunt   --disposable [--up-to 4] [--shard K/N] [--seconds 3600] [--shrink-seconds 2400]
drill hunt   --disposable --seed N [--length 8] [--seconds 1680] [--shrink-seconds 2400]
drill replay --disposable [--times 1] [--faults] OPERATION...
drill check  POINT [--check "COMMAND"]
drill summary DIRECTORY
```

`drill` is `cargo run --release --`, or `target/release/drill` after `cargo build --release`. Reports go to `results/`:
`sweep-K.json`, `seed-N.json`, and `replay.json` as a list of `Trial`. `summary` adds up the ten reports of a sweep and exits with 0
only when K1 and the sweep half of K2 are met.

| Exit | `hunt` | `replay` | `check` |
| --- | --- | --- | --- |
| 0 | The search was done, whatever it found | No finding | `PROVEN` |
| 1 | Stopped before the end | A finding, also when another try could not be judged | `FAILED` |
| 2 | Usage | Usage | Usage |
| 3 | Not used | No finding, but a try was `refused` or `unclear` | `UNPROVEN` |
| 70 | The tool is broken | The tool is broken | The tool is broken |

| `ended` of a hunt | Meaning | Exit |
| --- | --- | --- |
| `done` | Every sequence was run, or the time of `--seed` is over | 0 |
| `time` | The time of a sweep ran out first | 1 |
| `errors` | The source machine could not be made three times in a row | 1 |
| `leftovers` | Three machines could not be removed | 1 |
| `sick` | `write capture` no longer passes | 1 |

`hunt` and `replay` make and delete many machines, so they refuse to run without `--disposable`. The API key comes from the
environment and is never printed.

## Fault mode

[#2017](https://github.com/boxd-sh/virtax/issues/2017) reports a `ready` point that lost writes when it was captured while
`virtax-storage` was down. That report used two workers and this project has one. So **a small script comes first**, and this mode is
built only when the script has really lost a write.

- **`crash`** is `sudo -n systemctl kill -s KILL virtax-storage`.
  [Systemd starts it again after 2 seconds](https://docs.virtax.dev/setup/worker-failure). Only `replay --faults` has it; `all` and
  `generate` never use it.
- **The writer** runs in the background of the source machine. It writes n into block n of `/blocks`, waits for `fsync`, and then
  notes n in memory. **n goes up only after its write was done.** Otherwise an honest failure looks like lost data.
- **R5, finding `lost-write`:** the memory of the fork says m, and one of the numbers 1 to m is not on its disk.
- A pass counts only when the writer lived. If nothing is lost and the numbers of the source stopped rising, the result is `Unclear`.
- The tool refuses to run when `VIRTAX_API` is not an address of this server, and waits for `virtax-storage` before every trial and
  before it looks at a point.

- **The small script first:** `scripts/lost-write.sh` (GitHub mode `faults-probe`) decides whether one worker can lose a
  write at all, before any code is built for this mode. It checks that `dd` with `conv=notrunc,fsync` works in
  `busybox:1.37`, then runs five tries with the kill and five without. The writer writes n into block n of `/blocks` with
  `printf '%s\n' "$n" | dd of=/blocks bs=4096 seek=$((n - 1)) conv=notrunc,fsync` — one 4 KiB block every 10 ms,
  about 100 blocks/s (400 KiB/s) — and notes n in `/witness/value` on tmpfs only after `fsync` succeeded. The kill
  comes 5 s after the writer starts, and the capture follows at once; a kill try counts only when the capture finished while
  `virtax-storage` was down. Each fork reads m from its memory, drops caches,
  and checks blocks 1 to m on its disk.
- **Decision:** if a fork's memory says m and a number from 1 to m is missing on its disk, put the command and the rate
  that worked above, then build `replay --faults` (K3). If no write is lost, say so in the README and close v0.5.0.
  Ask the maintainer before starting `faults-probe` on GitHub: it gets a runner of its own.

## Check

`drill check POINT` waits up to 120 s for the point, starts a fork in a network of its own with no way out, runs `--check` in it once
with `sh -c` for at most 30 s, and removes everything, also after Ctrl-C. If something stays, it prints the IDs and the command that
removes them. When `vx` cannot run the command yet, it tries again for up to 40 s.

| Verdict | When |
| --- | --- |
| `PROVEN` | The fork runs and `--check` exits with 0 |
| `FAILED` | The point says `failed`, virtax gives a reason why the fork cannot start, or `--check` exits with another number |
| `UNPROVEN` | Anything else: a time limit without a reason, no capacity, no API, an `efi` point, a command that is not found (127), or no `--check` |

A fork can reach the *host service* of virtax with the identity of the source machine. Do not use `check` on a point whose
application writes there.

## Gates

| Gate | Passes when |
| --- | --- |
| **K1. It finds** | At least 702 of the 780 sequences (90%) end in `passed` or `failed`, and a shard reports `capture capture plug` or `capture plug` as `dead-point`, at least 3 of 5 |
| **K2. It does not accuse** | `plug pause capture` and `capture capture pause plug` pass 3 of 3. Of the 340 sequences without `plug`, no failure repeats, and every one was judged 5 more times |
| **K3. Lost writes** | `crash capture` gives `lost-write` at least 1 of 5, and `capture` passes 5 of 5 |
| **K4. Demo** | On an empty server one command shows #2058 within 10 minutes |
| **K5. Verdicts** | `check` says `FAILED` for a #2058 point, and `PROVEN` for a healthy one with `--check "test -s /proof"` |
| **K6. Nothing stays** | The IDs of machines, disks, networks and points are the same before and after K5, and after a call that Ctrl-C ended |
| **K7. It notices damage** | A fork of a second point that gets the disk of the first one is `wrong-data` |

Commands for a downloaded `replay.json`:

```bash
# G1. #2058 in at least 3 of 5
jq -e 'length == 5 and (map(select(any(.findings[]; .kind == "dead-point" and (.reason | test("devices where the machine has"))))) | length >= 3)' replay.json
# G2. a healthy control: 3 of 3 passed
jq -e 'length == 3 and all(.[]; .outcome == "passed")' replay.json
# G3. every try gave a result
jq -e 'length == 5 and all(.[]; .outcome != null)' replay.json
# G4. K3: a write was lost in at least 1 of 5
jq -e 'length == 5 and (map(select(any(.findings[]; .kind == "lost-write"))) | length >= 1)' replay.json
# G5. K3 without the crash: 5 of 5 passed
jq -e 'length == 5 and all(.[]; .outcome == "passed")' replay.json
```

A green `replay` job is not a passed gate: exit 0 and 1 both make it green. Read `replay.json`.

## When a gate fails

| If | Then |
| --- | --- |
| G1 fails | Run `scripts/dead-point.sh at-once`. If that fails too, check whether the release or the runner changed before writing code |
| `tmpfs` is refused in a machine | Use `/dev/shm`. If there is none, R2 checks only the disk, and fault mode is dropped |
| `sync /proof` is not supported | Write with `dd`, `oflag=append conv=notrunc,fsync` |
| `drop_caches` is refused | R2 checks only memory, K7 does not apply, and the README says so |
| Virtax always refuses some sequences | Check the reasons one by one, then take them out of the total of K1 and report them as refused. 85 sequences have `hibernate capture` and may meet #2008 |
| K2 finds a repeated failure without `plug` | Repeat it 10 times with `vx` by hand. Seen at least once: a candidate for a virtax bug, and K2 is met. Never seen: check the tool first, and publish nothing |
| Virtax refuses the swapped disk of K7 | Change `/proof` on the copy of the disk with an ordinary machine. If that is refused too, the README says that `wrong-data` was shown only on a made-up cluster |
| K1 is not met by the end of 29 December | Publish the finished part of the sweep, and drop v0.5.0 and v0.6.0 |

## Known limits

The README must name these:

- One worker, so a fork may use a local copy. A point that is broken only in the pool can be missed.
- The extra disk is not read. Only the boot disk and memory are.
- Every sequence is judged once, so a rare failure can be missed.
- Four operations are the limit because of cost: five would add 3,125 sequences. Patterns A and B were known when it was chosen, and
  #2058 when the six operations were chosen.
- Not tested: `efi` machines, resize, live move, `vx machine pause`, changes of network cards, power loss.

## Milestones

One milestone is one release. Dates are in WIB (UTC+7). The deadline is 3 January 2027, 05:59 WIB.

| Milestone | Due | Contents | Priority |
| --- | --- | --- | --- |
| v0.1.0 | 26 Dec | Scaffold, answers from real virtax, sequences, rules, one trial on a made-up cluster | Core |
| v0.2.0 | 27 Dec | `replay` on real virtax, gates G1 to G3 | Core |
| v0.3.0 | 29 Dec | The sweep: K1, K2, K7 | Core |
| v0.4.0 | 29 Dec | Confirmed findings, the demo (K4), README with results | Core |
| v0.5.0 | 30 Dec | Fault mode (K3), only if the small script loses a write | Dropped second |
| v0.6.0 | 1 Jan, 13:00 | `drill check` (K5, K6) | Dropped first |
| v1.0.0 | 2 Jan, 12:00 | README, video, submission | Core |
