# Progress

Results from 2026-12-23, all gates on one build. Host: 2 vCPU, no `/dev/kvm`, so QEMU emulated the CPU in software.

| Gate | Result |
|---|---|
| Unit tests (`cargo test --workspace`) | 51 passed |
| `tests/test_boot_bios.sh` | 12/12: ISO, SATA disk, virtio disk |
| `tests/test_boot_uefi.sh` | 19/19: ISO, NVMe disk, packages, update, rollback, automatic rollback |
| `tests/test_gui_software.sh` | 26/26: desktop, five settings pages, lock, three adapters, safe graphics, 512 MiB |
| `tests/test_install.sh` | 22/22: installed through the window (BIOS) and `osctl` (UEFI), restart into the disk, new password, file system check |
| VirtualBox 7.2.24 on GitHub Actions | Desktop, launcher and terminal with VMSVGA, VBoxVGA, VBoxSVGA and EFI; install, restart and unlock under BIOS and EFI (screenshots checked) |
| `builder/check.sh` (2026-12-24, same 2 vCPU host) | Passed: script and Python syntax, 51 unit tests (1 ignored), clippy correctness lints |
| `tests/test_gui_virgl.sh` | **Skipped** (exit 77): this QEMU has no virgl device |

| Target | Measured | Verdict |
|---|---|---|
| Resting memory under 150 MiB (software profile) | 106 MiB used with 1 GiB, 62 MiB with 512 MiB | Met in QEMU |
| Cold boot to desktop under 3.5 s on SSD | 3.8 to 4.5 s from kernel start, software emulation; firmware and boot menu not included | **Not proven**; needs real hardware |
| Re-theme under 50 ms | Palette about 4 ms on the host CPU, about 160 ms under emulation; wallpaper decoding and repaint not included | Not proven end to end |
| Text contrast at least 4.5:1 | Unit test over generated palettes | Met |

## Defects found by the gates and fixed
- The test driver always saw exit status 0. All earlier exit-code checks were rerun.
- The desktop user was not allowed to restart the shell, so Super+Ctrl+Alt+R did nothing.
- The first package install could not be rolled back.
- `head -n 1` waited for a second line; `head -c` was ignored and could read forever.
- `os-init` split each kernel log message into several records.
- VirtualBox machines had no sound and no USB 1.1: the kernel lacked the AC97 and OHCI drivers.
- After an installation the CD tray command was lost when the machine restarted at once; the restart now waits a second.
