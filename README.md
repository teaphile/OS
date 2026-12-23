# Ferrite OS

A small Linux system with its own Rust init, compositor, desktop shell, package tool and settings app.

## Try it
```sh
qemu-system-x86_64 -enable-kvm -m 1024 -smp 2 -cdrom release/ferrite-0.1.0-x86_64.iso
```
The password is `live`. Tap Super for the launcher, Super+Return for a terminal, Super+A for the control panel.

To install, write the disk image to a drive. **This erases the drive.** Check its name first.
```sh
xz -dc release/ferrite-0.1.0-x86_64.img.xz | sudo dd of=/dev/sdX bs=4M conv=fsync status=progress
```

## Build
Nothing outside this directory is changed, and root is not needed.
```sh
./builder/bootstrap.sh          # toolchain, QEMU, sources, crates
./kernel/fetch_kernel.sh && ./kernel/build_kernel.sh
./builder/build_userspace.sh && ./builder/build_rootfs.sh
./builder/build_iso.sh release/ferrite-0.1.0-x86_64.iso
./builder/build_disk_img.sh
```

## Test
Run one at a time, after a build: `tests/test_boot_bios.sh`, `test_boot_uefi.sh`, `test_gui_software.sh`, `test_gui_virgl.sh`. Exit 77 means skipped. Logs and screenshots go to `build/test-logs/`.

See [docs/PROGRESS.md](docs/PROGRESS.md) for results and [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md) for what is missing.
