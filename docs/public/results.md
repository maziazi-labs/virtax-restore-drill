# Results

`drill` verifies virtax point durability and restore integrity across real single-node KVM clusters on GitHub-hosted `ubuntu-26.04` runners. Every number below links to the exact GitHub Actions run or job that produced it.

## 1. Cross-release regression matrix (`virtax 0.1.20` vs `virtax 0.1.30`)

`drill` first swept all 780 valid sequences of up to four operations on `virtax 0.1.20`, replayed every failing group 5 times on a fresh runner ([hunt 52242036938](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938)), and proved storage-crash lost writes on `0.1.20` ([faults-probe 52684470427](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52684470427)). All groups, healthy controls, and `--faults` sequences were then replayed 5 times on `virtax 0.1.30` (rules 16) in [hunt 53300341363](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) and [hunt 53300345203](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203) with zero leftovers across all 55 trials.

| Sequence | Mode | `0.1.20` | `0.1.30` | Upstream issue | `0.1.20` job | `0.1.30` job |
| --- | --- | --- | --- | --- | --- | --- |
| `capture capture plug` | `proof` | 5/5 `dead-point` | 0/5 (5 passed) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737494) |
| `plug capture capture unplug` | `proof` | 5/5 `dead-point` | 0/5 (5 refused: point marked `failed`) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737543) |
| `capture plug capture` | `proof` | 5/5 `stuck` | 0/5 (5 passed) | [#2058](https://github.com/boxd-sh/virtax/issues/2058) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737531) |
| `capture plug hibernate` | `proof` | 5/5 `stuck` | 0/5 (5 passed) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737474) |
| `pause plug unplug hibernate` | `proof` | 3/5 `source-lost` | 0/5 (5 passed) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737527) |
| `plug capture unplug hibernate` | `proof` | 4/4 `source-lost` (+1 `dead-point`) | 0/5 (5 refused: point marked `failed`) | [#2051](https://github.com/boxd-sh/virtax/issues/2051) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737535) |
| `plug pause capture` (control) | `proof` | passed in sweep | 0/5 (5 passed) | — | [sweep](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737617) |
| `capture capture pause plug` (control) | `proof` | passed in sweep | 0/5 (5 passed) | — | [sweep](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737620) |
| `crash capture` | `--faults` (`SIGKILL virtax-storage`) | 5/5 `lost-write` (`faults-probe`) | 0/5 (5 passed) | [#2017](https://github.com/boxd-sh/virtax/issues/2017) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52684470427/job/163046194220) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203/job/165064707665) |
| `crash capture capture` | `--faults` | — | 0/5 (5 passed) | [#2017](https://github.com/boxd-sh/virtax/issues/2017) | — | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203/job/165064707718) |
| `capture` (control) | `--faults` | 0/5 (`faults-probe` control) | 0/5 (5 passed) | — | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52684470427/job/163046194220) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203/job/165064707725) |

Note on `refused` rows on `0.1.30`: for `plug capture capture unplug` and `plug capture unplug hibernate`, `virtax 0.1.20` marked the point `ready` and then crashed at fork time (`dead-point`). On `virtax 0.1.30`, Virtax honestly marks the point `failed` with `"a disk of its machine was taken from the machine before the point was taken"` or `"its machine was hibernated before the point's state was kept"`, producing zero silent `dead-point` failures.

## 2. Kernel `dm-flakey` block faults, offline bit-rot, and snapshot-chain GC on `virtax 0.1.30`

When `DM_FLAKEY_POOL=1`, `scripts/virtax-up.sh` places `/var/lib/virtax/pool-mnt/pool.img` on a no-journal ext4 filesystem (`errors=continue,sync`) backed by Linux `dm-flakey`. After injecting a fault, `drill` executes the Linux `xfstests` `_flakey_drop_and_remount` recovery order: kill and stop both `virtax-storage` and `virtax-worker` while `drop_writes` is active, unmount `/var/lib/virtax/pool-mnt`, restore a healthy `dm-flakey` table, run `blockdev --flushbufs` + `drop_caches` + `e2fsck -fy`, remount, and restart both services before forking captured points.

Verified end-to-end preflight on `0.1.30` (rules 16): [preflight 53306615679](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306615679).

| Test case (`virtax 0.1.30`) | Workload | Result | Finding | Runs (2 independent runners) |
| --- | --- | --- | --- | --- |
| `--dm-fault error-writes write capture` | `proof` | **5/5 failed** (3/3 + 2/2) | `stuck`: `vx point wait` timed out after 120s (point never transitions to `ready` or `failed` after kernel `-EIO` + storage/worker recovery) | [job (3/3)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265554), [job (2/2)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380446) |
| `--dm-fault error-writes write write capture` | `sqlite` | **3/5 failed** (1/3 + 2/2; 2/3 refused) | `stuck`: same permanently wedged point after kernel `-EIO` | [job (1/3)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296476), [job (2/2)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53308104848/job/165089087093) |
| `--dm-fault drop-writes write capture` | `proof` | **5/5 failed** (3/3 + 2/2) | `dead-point`: point stays `ready` in Raft, fork fails with `a segment the cluster has sealed for it, at local@..., has no header in the pool: the checksum does not match` | [job (3/3)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265499), [job (2/2)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380429) |
| `--dm-fault drop-writes write write capture` | `sqlite` | **2/3 failed** (+1/3 refused) | `dead-point`: same `checksum does not match` sealed-segment mismatch | [job (2/3)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296403) |
| `--dm-fault corrupt-byte write capture` | `proof` & `sqlite` | Try 1 caught (2/2) | Virtax segment checksum catches single-byte `XOR 0xAA` flip in the last `SEEK_DATA` segment (`checksum does not match`), refusing to boot corrupted memory | [proof job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53308109501/job/165089101881), [sqlite job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53308109501/job/165089101919) |
| `--check-gc write capture write capture` | `proof` | **0/2 failed** (2/2 passed) | Removing `P1` leaves `P2` bootable and intact | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380400) |
| `--dm-fault drop-writes --check-gc write capture write capture` | `proof` | **0/5 failed** (3/3 + 2/2 passed) | Even a mid-GC `drop_writes` power cut while removing `P1` does not corrupt `P2` | [job (3/3)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265589), [job (2/2)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380409) |

### Interpreting the two `dm-flakey` findings on `0.1.30`

1. **`error-writes` (`-EIO`) is a clean POSIX fault bug:** the kernel honestly returns `-EIO` on pool writes during `capture`. After `virtax-storage` and `virtax-worker` recover on a healthy pool, the interrupted point remains neither `ready` nor `failed` past 120 seconds (`stuck`) across 5/5 `/proof` tries and 3/5 SQLite tries on two independent runners.
2. **`drop-writes` models a lying volatile write cache:** `dm-flakey drop_writes` drops writes even across `fdatasync()`, so a single-node pool cannot prevent lost disk writes if the hardware lies about `FLUSH`. What this test proves about `virtax 0.1.30` is twofold: (a) Virtax's segment header checksum reliably detects missing or bit-flipped segments (`corrupt-byte` confirms this too) rather than booting silently corrupted guest memory, and (b) `virtax-control` does not scrub or mark sealed points `failed` when their pool segment is unreadable after restart — they stay `ready` in Raft until fork time.

## 3. SQLite 3 WAL durability and copy-on-write (COW) isolation

`--workload sqlite` boots `docker.io/library/alpine:3.21` (`uid=0`), installs `sqlite`, runs a detached `setsid sqlite3 /data/ledger.db` daemon (`PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;`) over named FIFOs with `.once` output flushing, commits 4096-byte SHA-256-verified rows, and verifies every fork by killing `sqlite3` with `SIGKILL` (`pkill -9 sqlite3`, preventing `sqlite3_close()` auto-checkpoint), dropping guest page cache without `sync` (`echo 3 >/proc/sys/vm/drop_caches`), and running fresh SQLite WAL recovery + `PRAGMA integrity_check` + SHA-256 + RAM-vs-disk monotonicity checks.

`--check-cow` stops the source VM, forks Fork B and Fork A from the same point, aggressively mutates Fork A (`INSERT` poison row `999999` + `PRAGMA wal_checkpoint(TRUNCATE); sync` + overwrites `/witness/cow_marker` in tmpfs), and verifies both live Fork B and a fresh Fork C see zero disk or RAM bleed.

| Test case | `virtax 0.1.20` | `virtax 0.1.30` | `0.1.20` job | `0.1.30` job |
| --- | --- | --- | --- | --- |
| `--workload sqlite write write capture` | 0/3 failed (3/3 passed) | 0/3 failed (3/3 passed) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082/job/165111305658) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296449) |
| `--workload sqlite --check-cow write write capture` | 0/3 failed (3/3 passed) | 0/3 failed (3/3 passed) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082/job/165111305664) | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296409) |
| `--workload sqlite --check-gc write capture write capture` | — | 0/3 failed (3/3 passed) | — | [job](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296394) |

## 4. Exhaustive `virtax 0.1.20` sweep (780 sequences)

[hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) ran the ten shards of the sweep; shard 8 ran again in [hunt 52173097138](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138) after [#56](https://github.com/maziazi-labs/virtax-restore-drill/issues/56). The ten `sweep-K.json` reports add up to:

| Outcome | Sequences |
| --- | ---: |
| `passed` | 713 |
| `failed` | 58 |
| `refused` | 9 |
| `unclear` | 0 |

Total: 780. Never run: 0. Missing shards: none. `drill summary` on the ten reports exits 0 (`K1: met`, `K2 (sweep): met`).

## 5. Random 8-operation sequences (`virtax 0.1.20`)

[hunt 52262984750](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52262984750), [hunt 52263306178](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263306178), and [hunt 52263321364](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263321364) ran `drill hunt --disposable --seed N --length 8 --seconds 480` on `virtax 0.1.20` across seeds 5–16 (127 trials, 31 failures — all matching `#2058` and `#2051`).

| Run | Seeds | Trials | `passed` | `failed` | `refused` | Findings |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| [hunt 52262984750](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52262984750) | 5, 6, 7, 8 | 53 | 44 | 9 | 0 | 3 `dead-point`, 2 `source-lost`, 8 `stuck` |
| [hunt 52263306178](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263306178) | 9, 10, 11, 12 | 30 | 18 | 12 | 0 | 7 `dead-point`, 3 `source-lost`, 11 `stuck` |
| [hunt 52263321364](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52263321364) | 13, 14, 15, 16 | 44 | 30 | 10 | 4 | 2 `dead-point`, 3 `source-lost`, 8 `stuck` |
