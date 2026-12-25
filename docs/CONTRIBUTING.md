# Contributing

## Workflow

1. Pick an issue whose dependencies are closed. Its write scope lists the files you may change, and its acceptance
   criteria say when it is done. [HANDOFF.md](HANDOFF.md) has the behavior that the issue refers to.
2. Create a branch from `main`: `feat/<issue>-<topic>` or `fix/<issue>-<topic>`.
3. Open a pull request with `Closes #<issue>` in the body.
4. Get `ci gate` green and pass the review. A maintainer squash-merges.

One pull request covers one issue. A change to `src/cluster.rs` is a contract change and gets its own pull request.

## Checks

You need Rust (`rust-toolchain.toml` names the version), `shellcheck`, `actionlint` and `jq`, and Node 24 for the prototype. Run
what CI runs:

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
npm --prefix spike ci && npm --prefix spike run check && npm --prefix spike test
test/run.sh
shellcheck -x -P SCRIPTDIR scripts/*.sh test/*.sh
actionlint
```

These run without a cluster. What needs real virtax runs on GitHub-hosted runners: `virtax.yml` on every pull request, and
`hunt.yml` by hand. Neither is a required check, because both depend on a race.

The crates are the ones that virtax itself builds on. A pull request that adds another needs a reason in its issue.

## Commits and releases

- Pull request titles follow [Conventional Commits](https://www.conventionalcommits.org):
  `<type>(<scope>): <lowercase description>`. The title becomes the commit on `main`.
- Scopes: `core`, `virtax`, `cli`, `scripts`, `demo`, `faults`, `check`, `ci`.
- Do not write an issue number in the title. `Closes #12` belongs in the body.
- Never edit a version, `docs/CHANGELOG.md`, `.release-please-manifest.json` or a tag by hand. release-please owns them.

| Merged since the last release | Next version while on 0.x |
| --- | --- |
| `feat`, or any breaking change (`!`) | minor: 0.1.0 to 0.2.0 |
| only `fix` or `perf` | patch: 0.1.0 to 0.1.1 |
| only `docs`, `test`, `ci`, `build`, `chore`, `refactor` | no release |

release-please keeps one Release PR open. Merge it when every issue in the current milestone is closed, so that one
milestone becomes one version. A bot opens that pull request, so its CI runs can wait for approval: approve them on the pull
request, then merge when `ci gate` is green.

When a milestone is dropped, the next release would take its number. To keep milestone and version equal, end the body of a
pull request in the next milestone with a line such as `Release-As: 0.6.0`.

**1.0.0 is a decision, not a side effect.** To release it, merge a pull request titled `chore: release 1.0.0` whose body
ends with this line, then merge the Release PR:

```text
Release-As: 1.0.0
```

## Files that stay out of git

`.gitignore` ignores every Markdown file except the ones it names. Plans, specs and drafts stay on your machine. New
documents go to `docs/public/`, not to the root. CI fails when a tracked file matches `.gitignore`.

## License

Contributions are under the [Apache License 2.0](../LICENSE).
