# Working with this repository

Ferrite is a small Linux system: an immutable squashfs root, a Rust init, a Wayland compositor, a desktop shell, a package tool and a settings app. Read [README.md](README.md) for what it is and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before you change a daemon, a socket or the boot path. Anything that changes behaviour also changes the records in [docs/](docs/): `PROGRESS.md` for measured results, `KNOWN_ISSUES.md` for what is missing or risky, `DECISIONS.md` for a new design choice.

## Constraints that are easy to break

- **Every OS program is a static musl binary.** Build with the repo's `.cargo/config.toml` (target `x86_64-unknown-linux-musl`, linker `rust-lld`). Do not add a glibc-only dependency to an OS binary.
- **Baseline x86-64-v1.** Never add a `target-cpu` flag or `-C target-feature`. The gates run on QEMU's `qemu64` CPU, and newer instructions make every program die there.
- **Offline and vendored.** `.cargo/config.toml` sets `offline = true` and reads `build/vendor`. Do not add a crate that is not in `builder/pins/crates.txt` and does not come from the AOSP mirror. Every new crate needs a pinned upstream ref and a SHA-256 in that file.
- **Pinned toolchain.** Rust 1.88.0 comes from `builder/pins/rust.txt`, checked against hashes. Do not use `rustup` or a newer compiler for the repo's gates.
- **Build outputs stay out of Git.** `build/` and `target/` are ignored. The one exception is `release/ferrite-0.1.0-x86_64.iso` and its `SHA256SUMS`, which are kept on purpose. Rebuild the ISO only when the user asks, because each copy adds about 24 MB to history.
- **Everything the build touches stays under `build/`.** No script may write outside the repository, need root, or call `apt`.
- **Network.** Build scripts reach only `github.com`, `codeload.github.com`, `api.github.com`, `registry.npmjs.org` and PyPI. Do not add a download from any other host without updating `builder/pins/` with a checksum.

## Commands

Set up once. On a 2-core sandbox it took roughly half an hour, mostly compiling C host tools:

```sh
./builder/bootstrap.sh
```

Host checks, no VM needed:

```sh
./builder/check.sh          # shell syntax, Python syntax, cargo test and clippy
```

Full gates, one at a time after a build (`tests/*.sh` run QEMU and need `build/`):

```sh
./kernel/fetch_kernel.sh && ./kernel/build_kernel.sh
./builder/build_userspace.sh && ./builder/build_rootfs.sh
./builder/build_iso.sh release/ferrite-0.1.0-x86_64.iso
tests/test_boot_bios.sh   tests/test_install.sh   tests/test_boot_uefi.sh   tests/test_gui_software.sh
```

Exit status 77 means "skipped". It is not a pass.

## Where things are

| Path | What it is |
|---|---|
| `crates/` | Every Rust program and library. `common-ipc` holds the socket paths and message types that all daemons share. |
| `crates/initramfs-init` | Runs before the root switch and chooses the deployment or the automatic rollback. |
| `crates/os-init` | PID 1. Starts the services in `rootfs-overlay/usr/lib/os/services/*.json`. |
| `crates/pkg` | Package store, generations and repository index. |
| `crates/os-ctl` | `osctl` and `sudo`. The installer lives here too. |
| `builder/` | Scripts that fetch, pin, build and assemble everything. |
| `kernel/` | Kernel fetch and build. The kernel has no modules, so a new driver needs a new kernel. |
| `tests/` | QEMU and VirtualBox gates. `tests/lib/vm.py` is the QEMU driver. |
| `rootfs-overlay/` | Files copied as they are into the image: `/etc`, service files, boot configuration. |

## Rules for changes

1. Keep the existing style. The code is written compactly on purpose; do not reformat whole files in a feature change.
2. Add a unit test next to any new pure logic (`#[test]`). At the last run `builder/check.sh` passed 51 unit tests with 1 ignored.
3. A change to the boot path, the installer, the updater or the desktop needs a gate run, not only `cargo test`. Say which gate you ran and what it showed.
4. Do not weaken a check to make it pass. A test that always returns success is a defect, and one was found and fixed before.
5. Security-relevant behaviour (peer checks, password checks, package hashes, root access) needs an entry in [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) when it changes.
6. Do not claim a result that was not measured. Put it in `PROGRESS.md` with the host it ran on, or in `KNOWN_ISSUES.md` as not proven.

## For AI agents

Read this file first. `CLAUDE.md` imports it. Prefer `rg` over a full tree search, and read the crate you are changing before you edit it. Do not run the full VM gates for a documentation-only change. Do not commit `build/`, `target/` or new ISO files without a request from the user.
