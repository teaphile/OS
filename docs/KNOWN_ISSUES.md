# Known issues

## Not built
- **GPU rendering (tiers 1 and 2).** No blur, VRR or GPU dmabuf rendering. The compositor always renders on the CPU.
- **Wi-Fi.** Adapters are listed but cannot join a network. No Bluetooth.
- **Installer.** Write the disk image to a drive with another system. The data partition does not grow to fill the drive (`STATE_MB` sets its size at build time).
- **AMD and NVIDIA display drivers** are not in the kernel. Those cards rely on the firmware framebuffer: fixed resolution, no brightness or multi-monitor control.
- **btrfs subvolume layout** (`@`, `@home`, `@snapshots`).
- **No web browser or other third-party applications** are included. X11 programs do not run (no Xwayland).

## Not tested
- **Real hardware.** Everything ran in QEMU without KVM.
- **virgl.** `tests/test_gui_virgl.sh` exits 77 (skipped). With virgl present it would fail, because it requires tier 1 or 2.
- **Laptop features** (suspend, lid, battery, backlight, touchpad gestures), sound, and boot from SATA/NVMe at real speed.
- **VirtualBox and VMware themselves.** A VirtualBox-like PC (i440FX, IDE CD drive, E1000 network) works in QEMU, but their display adapters could not be tested.

## Defects and risks
- **Updates replace the root image only.** The kernel and initramfs on the ESP are not updated by `osctl update`.
- **No signatures** on packages or updates. Install only files you trust.
- **Default password is `live`** on both images, and the desktop starts without a login. Change it on an installed system: `sudo osctl passwd`.
- **A GPU driver that fails during start-up leaves no display**, because it has already removed the firmware framebuffer. Choose "safe graphics" in the boot menu. QEMU's `vmware-svga` does this.
- **`rsh` is not POSIX:** no `$(...)`, `grep` matches fixed text only, no `sed` or `awk`.
