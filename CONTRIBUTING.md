# Contributing

Thank you for helping. Ferrite is built from pinned, checksummed sources and is tested in virtual machines, so most of what makes a change safe is in the build and the gates rather than in review alone.

## Before you start

1. Read [AGENTS.md](AGENTS.md). It lists the constraints that are easy to break: static musl binaries, the x86-64-v1 baseline, offline vendored crates, and the rule that build output stays out of Git.
2. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the process layout and [docs/DECISIONS.md](docs/DECISIONS.md) for why things are the way they are. If your change reverses a decision, say so in the pull request and update that file.
3. Open an issue first for anything larger than a bug fix, so the design can be discussed before the code is written.

## Making a change

```sh
./builder/bootstrap.sh          # once: pinned toolchain and host tools, under build/
./builder/check.sh              # host checks: shell and Python syntax, cargo test, clippy
```

A change that touches the boot path, the installer, the updater, the desktop, or a daemon's socket needs a gate run as well. The gates are listed in [AGENTS.md](AGENTS.md#commands). Say in the pull request which gates you ran, on what host, and what they showed. A result you did not measure does not go into `docs/PROGRESS.md`.

Keep changes focused. Do not reformat a file you are not otherwise changing, and do not commit `build/`, `target/`, or a new ISO unless the change is the ISO release itself.

## Commit and pull request

- Write the commit message in the imperative mood, with the first line under about 72 characters.
- The pull request should say what changed, why, what was tested, and what is still not covered. Link the `KNOWN_ISSUES.md` entry when a change closes one.
- Security-relevant changes also update [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Reporting security problems

Do not use a public issue or pull request. See [SECURITY.md](SECURITY.md).

## License

Ferrite is licensed under the GNU General Public License, version 3 or later (see [LICENSE](LICENSE)). By contributing you agree that your contribution is released under the same license. Code copied from another project must keep its licence and attribution, and must be listed in the README or a NOTICE file.
