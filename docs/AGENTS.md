# AGENTS.md

Rules for AI coding agents in this repository. [HANDOFF.md](HANDOFF.md) says what is being built and how it must behave.
[CONTRIBUTING.md](CONTRIBUTING.md) has the workflow, the checks and the release rules; they apply to you too.

## Before you write code

- One issue is one session and one pull request. Read the issue, then the sections of HANDOFF.md that it names.
- The issue is the source of truth. Stay inside its write scope. If the issue, HANDOFF.md and reality disagree, say so
  and stop. Do not pick a side silently.
- Behavior that neither of them mentions follows `spike/`, while that folder exists.
- Check the version of a crate in `Cargo.lock` before you use its API. A new crate needs a reason in the issue.

## Rules that protect the result

1. **A finding needs evidence.** A time limit or a failed read is not a finding until it is checked again.
2. **A failure of `vx` is never data.** An empty witness counts only when the command inside the machine really ran.
3. **Only `passed` is a pass.** `refused` and `unclear` never count as one, in no table and no summary.
4. **A broken tool exits with 70,** never with 1. `Trouble::Broken` never becomes a result, and
   library code does not call `unwrap`.
5. **No hint about a known bug in the search.** All operations are equally likely and all sequences are run.
6. **No parallel trials in one cluster.** Load changes the timing that is being tested.
7. **No number without a run.** Every count in a document links to the run that it comes from.

## Tests

- `cargo test` runs without a cluster, on macOS too. Write the negative case first. Tests that need real virtax are in
  `tests/live.rs` and are marked `#[ignore]`.
- `cargo test --test NAME` does not build `examples/`. A test that uses `examples/fake-vx.rs` needs
  `cargo build --locked --example fake-vx` first. A plain `cargo test` builds it.
- Never weaken, skip or delete a test to make CI green.
- `scripts/virtax-up.sh`, `smoke.sh`, `dead-point.sh`, `judge.sh`, `lib.sh`, `test/run.sh` and `test/vx` work without the
  drill, so they are its independent check. Do not change them unless the issue names them.

## Real virtax

- Ask the maintainer before you start `hunt.yml`: every entry of `list` gets a runner of its own.
- `.virtax/` holds the root keys of a cluster. Never print, copy or commit it. This repository is public.
- Do not comment on issues of virtax, and do not report there. The maintainer decides.

## Commits and releases

- Use Conventional Commits for every commit and every pull request title.
- Never write an issue number such as (#12) in a PR title; put `Closes #12` in the PR body.
- Never edit version numbers in Cargo.toml, Cargo.lock, docs/CHANGELOG.md or
  .release-please-manifest.json, and never move git tags. release-please owns them.
- Keep feature (feat), bug-fix (fix) and refactor changes in separate PRs when possible.
- Never add the `ready-to-merge` label yourself. Only the reviewer does.

Write Rust. Do not add JavaScript; the prototype in `spike/` is TypeScript until it is removed.
Write code, comments, commits and tracked documents in English.
