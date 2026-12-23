# Ferrite OS

A small Linux system with its own Rust init, compositor, desktop shell, package tool and settings app.

## Try it
Download [`release/ferrite-0.1.0-x86_64.iso`](release/ferrite-0.1.0-x86_64.iso) (24 MB) with the **Download raw file** button. It runs without installing anything, and changes are lost when it shuts down. The password is `live`.

### VirtualBox
1. **New**: choose the ISO, type **Linux**, version **Other Linux (64-bit)**. Skip unattended installation if it is offered.
2. Give it **2048 MB** of memory and **2 CPUs**. No hard disk is needed.
3. In **Settings**, set:
   - Display: graphics controller **VBoxSVGA**, video memory at least **64 MB**, 3D acceleration off
   - System: pointing device **USB Tablet**
   - USB: **USB 3.0 (xHCI)**
   - Audio: controller **Intel HD Audio**
4. Start it.

If the screen stays black, restart the VM and choose **Ferrite (safe graphics)** in the boot menu. Ferrite has been tested in QEMU, not in VirtualBox itself.

### QEMU
```sh
qemu-system-x86_64 -enable-kvm -m 1024 -smp 2 -cdrom release/ferrite-0.1.0-x86_64.iso
```

### Using it
Tap Super (the Windows key) or click the clock for the launcher. Super+Return opens a terminal, Super+A the control panel, Super+comma the settings.

## Install
`./builder/build_disk_img.sh` makes a disk image in `build/out/`. Writing it to a drive **erases that drive**, so check the name first.
```sh
sudo dd if=build/out/ferrite-0.1.0-x86_64.img of=/dev/sdX bs=4M conv=fsync status=progress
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
