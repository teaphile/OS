# Ferrite OS

A small Linux system with its own Rust init, compositor, desktop shell, package tool and settings app.

## Try it
Download [`release/ferrite-0.1.0-x86_64.iso`](release/ferrite-0.1.0-x86_64.iso) (24 MB) with the **Download raw file** button. It runs without installing anything, and changes are lost when it shuts down. The live password is `live`. To keep your changes, [install it](#install).

### VirtualBox
1. **New**: choose the ISO, type **Linux**, version **Other Linux (64-bit)**. Tick **Skip unattended installation** if it is offered.
2. Give it **2048 MB** of memory, **2 CPUs** and a **new virtual hard disk of 8 GB** (used only if you install).
3. Start it. The other default settings work; nothing in Settings has to be changed.

| Problem | Fix |
|---|---|
| "VT-x is disabled" / "AMD-V is disabled" | Switch on Intel VT-x or AMD SVM in the computer's BIOS setup |
| "This kernel requires an x86-64 CPU", or only 32-bit versions in the list | The same. Also choose a **64-bit** version for the machine |
| "FATAL: No bootable medium found" | Settings, Storage: put the ISO in the optical drive. Check that the download is 25 MB, not a small web page |
| Very slow, with a green turtle in the status bar | Windows is using Hyper-V. Switch off Memory integrity (Core isolation) and Hyper-V, then restart Windows |
| Black screen | Restart the VM and choose **Ferrite (safe graphics)** in the boot menu |

### QEMU
```sh
qemu-system-x86_64 -enable-kvm -m 1024 -smp 2 -cdrom release/ferrite-0.1.0-x86_64.iso
```

### Using it
Tap Super (the Windows key) or click the clock for the launcher. Super+Return opens a terminal, Super+A the control panel, Super+comma the settings.

## Install
1. Start the live system, tap Super and open **Install Ferrite**.
2. Choose the disk. **Everything on it is erased.** Type a password twice.
3. Press **Erase the disk and install**, then once more to confirm. It takes under a minute on a virtual disk.
4. Press **Restart now**. VirtualBox takes the disc out by itself; take out a real CD or USB stick yourself.

In a terminal: `osctl disks`, then `sudo osctl install /dev/sdX`. The disk needs at least 2 GB. There is no dual boot on one disk.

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
Run one at a time, after a build: `tests/test_boot_bios.sh`, `test_install.sh`, `test_boot_uefi.sh`, `test_gui_software.sh`, `test_gui_virgl.sh`. Exit 77 means skipped. Logs and screenshots go to `build/test-logs/`. GitHub Actions also starts and installs the ISO in real VirtualBox (`tests/vbox_ci.py`).

See [docs/PROGRESS.md](docs/PROGRESS.md) for results and [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md) for what is missing.
