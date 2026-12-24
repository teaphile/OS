# Known issues

## Not built
- **GPU rendering (tiers 1 and 2).** No blur, VRR or GPU dmabuf rendering. The compositor always renders on the CPU.
- **Wi-Fi.** Adapters are listed but cannot join a network. No Bluetooth.
- **Dual boot.** The installer always uses a whole disk. It has no choice of language, time zone or user name; the user is called `user`.
- **AMD and NVIDIA display drivers** are not in the kernel. Those cards rely on the firmware framebuffer: fixed resolution, no brightness or multi-monitor control.
- **btrfs subvolume layout** (`@`, `@home`, `@snapshots`).
- **No web browser or other third-party applications** are included. X11 programs do not run (no Xwayland).

## Code quality
- **About 60 clippy style warnings** (`cargo clippy`), mostly `else if` written without `else` and boolean simplifications. `builder/check.sh` enforces only the correctness lints, so the style lints can be fixed in small steps.
- **Not rustfmt-clean.** The code is written in a compact style that rustfmt would expand across about 420 places. A one-time reformat is possible but is a large diff, so it is left to a deliberate decision.
- **CI runs host checks only.** The VM gates are run by hand, and only the VirtualBox workflow runs on its own.

## Not tested
- **Real hardware.** Everything ran in QEMU without KVM and in VirtualBox 7.2 on a GitHub runner.
- **virgl.** `tests/test_gui_virgl.sh` exits 77 (skipped). With virgl present it would fail, because it requires tier 1 or 2.
- **Laptop features** (suspend, lid, battery, backlight, touchpad gestures), sound, and boot from SATA/NVMe at real speed.
- **VMware**, and VirtualBox on Windows or macOS hosts. Sound in VirtualBox: the driver finds the card, but nobody has listened to it.

## Defects and risks
- **The boot menu's Recovery shell runs as root without a password** (`initramfs-init`, `recovery()`). Anyone at the console has root. See [THREAT_MODEL.md](THREAT_MODEL.md).
- **Packages and updates are not signed,** and the initramfs does not check the root image before mounting it.
- **Updates replace the root image only.** The kernel and initramfs on the ESP are not updated by `osctl update`.
- **No signatures** on packages or updates. Install only files you trust.
- **The live session and the prebuilt disk image use the password `live`**, and the desktop starts without a login, also after an installation. Super+Esc locks it.
- **A GPU driver that fails during start-up leaves no display**, because it has already removed the firmware framebuffer. Choose "safe graphics" in the boot menu. QEMU's `vmware-svga` does this.
- **`rsh` is not POSIX:** no `$(...)`, `grep` matches fixed text only, no `sed` or `awk`.
- **A drive that closes its own tray** starts the live CD again after an installation. The Install page then says that the system is already installed; take the disc out.
