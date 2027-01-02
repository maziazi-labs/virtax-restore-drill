# virtax restore drill

A `ready` virtax point says that its memory and disks were recorded in the pool. It does **not** prove that a fork can boot from it, that committed writes survived a storage fault, or that sibling forks stay isolated.

`drill` is a property-based restore, fault-injection, and database-durability verifier built directly for real [virtax](https://github.com/boxd-sh/virtax) clusters:

1. **Exhaustive & seeded sequence hunting (`drill hunt`)** — tests all 780 valid sequences of up to 4 operations (`write`, `capture`, `plug`, `unplug`, `hibernate`, `pause`) plus seeded random 8-op searches, automatically shrinking every failure to a minimal reproducer.
2. **Kernel block-layer & storage crash fault injection (`drill replay --faults | --dm-fault`)** — injects `SIGKILL virtax-storage`, Linux `dm-flakey` (`drop-writes` / `error-writes` with full `xfstests` drop/unmount/purge/`e2fsck`/remount recovery), offline `SEEK_DATA` last-segment bit-flips (`corrupt-byte`), and snapshot-chain GC (`--check-gc`).
3. **Real SQLite 3 WAL durability & copy-on-write isolation (`--workload sqlite`, `--check-cow`)** — commits 4096-byte SHA-256-verified transactions over a detached FIFO SQLite WAL daemon (`PRAGMA synchronous=FULL`), kills `sqlite3` with `SIGKILL` on forks, purges guest caches without `sync`, runs real WAL recovery + `PRAGMA integrity_check`, and verifies zero disk/RAM bleed across Fork A / Fork B / Fork C.
4. **Cross-release regression diff & production point gate (`drill summary --vs`, `drill check`)** — diffs two virtax releases from raw JSON artifacts and verifies any single point in an isolated network with crash-safe flock orphan sweeping (`--sweep-orphans`).

## Highlights: `virtax 0.1.20` vs `virtax 0.1.30` (live KVM evidence)

Every count below comes from real nested-KVM GitHub Actions runners (`ubuntu-26.04`) and links to the exact CI job. Full details and logs are in [docs/public/results.md](docs/public/results.md).

| Sequence | Mode | `0.1.20` | `0.1.30` (rules 16) | Status / Finding | Evidence |
| --- | --- | --- | --- | --- | --- |
| `capture capture plug` | `proof` | [5/5 `dead-point`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872293) | [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737494) | **FIXED** ([#2058](https://github.com/boxd-sh/virtax/issues/2058)) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `plug capture capture unplug` | `proof` | [5/5 `dead-point`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872198) | [0/5 (5 refused)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737543) | **FIXED** (`0.1.30` marks point `failed`) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `capture plug capture` | `proof` | [5/5 `stuck`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872266) | [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737531) | **FIXED** ([#2058](https://github.com/boxd-sh/virtax/issues/2058)) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `capture plug hibernate` | `proof` | [5/5 `stuck`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872190) | [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737474) | **FIXED** ([#2051](https://github.com/boxd-sh/virtax/issues/2051)) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `pause plug unplug hibernate` | `proof` | [3/5 `source-lost`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872184) | [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737527) | **FIXED** ([#2051](https://github.com/boxd-sh/virtax/issues/2051)) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `plug capture unplug hibernate` | `proof` | [4/4 `source-lost`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938/job/161553872175) | [0/5 (5 refused)](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363/job/165064737535) | **FIXED** (`0.1.30` marks point `failed`) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52242036938) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300341363) |
| `crash capture` | `--faults` | [5/5 `lost-write`](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52684470427/job/163046194220) | [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203/job/165064707665) | **FIXED** ([#2017](https://github.com/boxd-sh/virtax/issues/2017)) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52684470427) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53300345203) |
| `write write capture` | `sqlite` | [0/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082/job/165111305658) | [0/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296449) | **PASS** (WAL + SHA-256 + `drop_caches`) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383) |
| `write write capture` | `sqlite,check-cow` | [0/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082/job/165111305664) | [0/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296409) | **PASS** (0 disk/RAM bleed across Fork A/B/C) | [0.1.20](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315195082) / [0.1.30](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383) |
| `write capture write capture` | `sqlite,check-gc` & `dm-fault=drop-writes,check-gc` | — | [0/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383/job/165111296394) / [0/5](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265589) | **PASS** (`P2` survives `P1` GC & power cut) | [sqlite GC](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315190383) / [dm-fault GC](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232) |
| `write capture` | `dm-fault=error-writes` | — | **5/5 `stuck`** ([3/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265554) + [2/2](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380446)) | **NEW on `0.1.30`** (kernel `-EIO` wedges point >120s) | [run 1](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335) / [run 2](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232) |
| `write capture` | `dm-fault=drop-writes` | — | **5/5 `dead-point`** ([3/3](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232/job/165111265499) + [2/2](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335/job/165084380429)) | **NEW on `0.1.30`** (Raft keeps point `ready`; checksum catches missing header at fork time) | [run 1](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53306620335) / [run 2](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53315199232) |

*Note: `0/N` means the sequence did not fail in `N` candidate tries. Exhaustive `0.1.20` sweep (`780` sequences: `713` passed, `58` failed, `9` refused, `0` unclear) is in [hunt 52131016262](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52131016262) + [shard 8 rerun 52173097138](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/52173097138).*

## New findings on `virtax 0.1.30`

1. **Kernel `-EIO` permanently wedges a point (`stuck`, 5/5 `/proof`, 3/5 SQLite across two runners):**
   With `dm-flakey error_writes` returning honest POSIX `-EIO` during `vx machine capture`, followed by storage/worker recovery on a healthy pool, the point never transitions to `ready` or `failed` within 120 seconds (`vx point wait` hangs).
2. **Segment checksum verification under silent write drops & offline bit-rot (`drop-writes` 5/5, `corrupt-byte` 2/2 try 1):**
   Under `dm-flakey drop_writes` (simulating a lying volatile write cache) or an offline single-byte `XOR 0xAA` flip in the last `SEEK_DATA` pool segment ([run 53308109501](https://github.com/maziazi-labs/virtax-restore-drill/actions/runs/53308109501)), Virtax's segment checksum catches the damage (`a segment the cluster has sealed for it, at local@..., has no header in the pool: the checksum does not match`) rather than booting silently corrupted guest memory. However, `virtax-control` never scrubs or marks those points `failed` after restart — they remain `ready` in Raft until a fork attempts to read them.

## Run it

On a disposable x86-64 Linux server with KVM (`/dev/kvm`), kernel ≥ 6.17, `jq`, Rust 1.99+, and passwordless `sudo`, one command builds `drill`, installs virtax, and runs the live demo:

```bash
# Reproduce #2058 on virtax 0.1.20 (default):
scripts/demo.sh

# Or verify virtax 0.1.30 (#2058 regression, SQLite WAL + COW, snapshot GC):
VIRTAX_VERSION=0.1.30 scripts/demo.sh
```

`scripts/demo.sh` and `scripts/virtax-up.sh` modify the host (SSH key, `rp_filter=2`, two `iptables` FORWARD rules, and virtax systemd services; virtax has no uninstall). `.virtax/` holds cluster root keys and is gitignored.

After `VIRTAX_VERSION=0.1.30 DM_FLAKEY_POOL=1 scripts/virtax-up.sh && source .virtax/env`:

```bash
# Exhaustive 4-op sweep or seeded 8-op hunt
drill hunt --disposable --shard 1/10
drill hunt --disposable --seed 5 --length 8

# Storage crash & kernel dm-flakey block-layer fault injection
drill replay --disposable --times 5 --faults crash capture
drill replay --disposable --times 3 --dm-fault error-writes write capture
drill replay --disposable --times 3 --dm-fault drop-writes --check-gc write capture write capture
drill replay --disposable --times 3 --dm-fault corrupt-byte write capture

# Real SQLite 3 WAL durability & Fork A/B/C COW isolation
drill replay --disposable --times 3 --workload sqlite --check-cow write write capture
drill replay --disposable --times 3 --workload sqlite --check-gc write capture write capture

# Cross-release regression diff & production point gate
drill summary results-0.1.30/ --vs results-0.1.20/
drill check pnt_... --check "sqlite3 /data/ledger.db 'PRAGMA integrity_check;'"
drill check --sweep-orphans
```

On GitHub, **Actions → hunt → Run workflow** supports `preflight`, `replay`, `dm-fault`, `verify`, `sweep`, `seeds`, `demo`, and `faults-probe` on real nested-KVM runners.

## Known limits

- Single-node single-worker cluster: multi-worker pool replication and live migration are not tested.
- `dm-flakey drop_writes` drops writes even across `fdatasync()` (a lying volatile disk cache); standard POSIX `-EIO` is tested separately by `--dm-fault error-writes`.
- The exhaustive sweep stops at 4 operations (780 sequences; 5 operations would add 3,125) and runs each sequence once, so rare races can be missed outside seeded hunts or `--times N` replays.
- Not tested: `efi` machines (rejected as `UNPROVEN` by `drill check`), resize, `vx machine pause`, and network-card hotplug.

## Built during the hackathon

This entire repository was built from scratch during the **Virtax Holiday Hackathon (21 December 2026 – 2 January 2027)** with zero prior code:

- **Rust CLI & verification engine (`src/`, 6 crates only, `unsafe_code = "forbid"`, `unwrap_used = "deny"`):** sequence generator & deterministic sharding (`ops.rs`), cluster & witness contract (`cluster.rs`, `virtax.rs`, `vx.rs`), rule judge R1–R5 (`judge.rs`), trial runner & automatic minimal shrinker (`trial.rs`, `hunt.rs`, `shrink.rs`), kernel `dm-flakey` + `xfstests` recovery + offline `SEEK_DATA` bit-flip + snapshot GC verifier (`dm_fault.rs`), SQLite 3 WAL durability & Fork A/B/C COW isolation oracle with zero-dependency FIPS 180-4 SHA-256 (`workload.rs`), cross-release Markdown diff & sweep gate summarizer (`summary.rs`), and flock-guarded `drill check` + `--sweep-orphans` (`check.rs`).
- **Automated nested-KVM harness & test suite (`scripts/`, `tests/`, `.github/workflows/`):** single-node installer with `dm-flakey` no-journal ext4 pool setup (`virtax-up.sh`), 1-command demo (`demo.sh`), fake-`vx` mock test suite (`cargo test`, `test/run.sh`), and reproducible GitHub Actions KVM verification matrices (`hunt.yml`, `virtax.yml`).

## Develop

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
test/run.sh
shellcheck -x -P SCRIPTDIR scripts/*.sh test/*.sh
actionlint
```

See [docs/HANDOFF.md](docs/HANDOFF.md), [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md), and [docs/public/results.md](docs/public/results.md).

## License

[Apache License 2.0](LICENSE)
