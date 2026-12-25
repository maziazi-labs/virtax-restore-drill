# Security policy

## Report a vulnerability

Do not open a public issue. Use
[private vulnerability reporting](https://github.com/maziazi-labs/virtax-restore-drill/security/advisories/new)
and include the version, the steps to reproduce and the impact.

Only the latest release receives fixes. Report a vulnerability in virtax to virtax, not here.

## What counts

The drill makes, starts and deletes machines on a virtax cluster, so these matter most:

- a cluster key, address or host name that leaks into a log, a report or an artifact;
- a fork that can reach the outside, or that stays behind after a run: it carries the memory of the source machine;
- a run that removes something it did not make;
- a command that runs on the user's computer instead of inside a fork.

Run `scripts/virtax-up.sh` only on a disposable server. It changes the system, and virtax has no uninstall.
