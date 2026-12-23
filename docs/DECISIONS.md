# Decisions

1. **Name.** The directive's project name was left as a placeholder, so "Ferrite" was chosen. It is set in `rootfs-overlay/etc/os-release` and a few file names.
2. **Software rendering first.** No Mesa build was possible with the reachable sources, so only tier 3 exists. It is the tier every machine can use.
3. **Own renderer and Wayland client toolkit** (`crates/ui`) instead of tiny-skia/pixman and wgpu, which could not be fetched as a complete dependency set.
4. **Own evdev input** instead of libinput, for the same reason.
5. **Everything built into the kernel**, no modules: smaller, faster, and no module loading in the initramfs. Cost: a new driver needs a new kernel.
6. **Immutable root with deployments** instead of btrfs snapshots: rollback works on ext4 and is decided before userspace starts. The kernel mounts btrfs; there is no `@`/`@home` layout.
7. **JSON lines for IPC:** easy to inspect with a shell, fast enough at desktop message rates.
8. **Vendored crates come from GitHub**, mostly GrapheneOS's AOSP mirror, because crates.io was unreachable. Refs and SHA-256 values are in `builder/pins/crates.txt`; the hashes were recorded at first download, not checked against crates.io.
9. **Rust 1.88.0 from npm `@rustbin`.** rustc, cargo and the gnu std matched an independent hash list. The musl std, rustfmt and clippy were checked only against npm's own integrity value.
10. **Baseline x86-64-v1.** No `target-cpu` flag anywhere; gates run on QEMU's `qemu64` CPU.
11. **The installer is part of `osctl`** and runs as root under `hwctl`; the window only sends the disk and password. It writes GPT and FAT32 itself and uses static `mke2fs` and `limine`. Each installation gets its own file system label, so two Ferrite disks in one computer do not mix. The copy is read back from the disk and compared before it reports success.
