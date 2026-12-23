# Architecture

Ferrite is an immutable system image (squashfs) with a writable overlay, a small Rust init, and a Wayland desktop. Every OS program is a static musl binary; a small glibc runtime is included only so that ordinary dynamically linked programs can run.

## Boot
Limine (BIOS or UEFI) → Linux 6.18.70, all drivers built in → `initramfs-init` → `os-init` (PID 1) → services.

- **Live ISO:** `live/root.squashfs` on the medium, changes in tmpfs.
- **Installed disk:** GPT with BIOS boot partition, ESP, and an ext4 partition labelled `OS_STATE` (prebuilt image) or `OS_` plus eight random digits (installer) that holds `deployments/<id>/{root.squashfs,upper}`, shared `home` and `var`, and the `current` and `previous` links.
- **Menu:** normal, safe graphics (firmware framebuffer only), previous deployment (disk only), recovery shell.

## Processes
| Program | Runs as | Job |
|---|---|---|
| `os-init` | root | Services from `/usr/lib/os/services/*.json`; `/etc/os/services` overrides them |
| `hwctl` | root | Battery, backlight, volume, lid, power button, password check |
| `netd` | root | Wired DHCP |
| `theme-engine` | user | Wallpaper to OKLCH palette to colour tokens |
| `compositor` | user | smithay protocols, DRM dumb buffers, CPU rendering, tiling, input |
| `shell` | user | Bar, launcher, panel, notifications, OSD, lock screen |

They talk over Unix sockets, one JSON value per line, with types in `crates/common-ipc`. Peers are identified by socket credentials. The desktop user may restart only services that run as that user. The compositor and shell restart independently; a locked session stays locked while the shell restarts.

## Updates and rollback
`osctl update root.squashfs` stages a deployment and marks it pending. When `shell` reports ready the mark is removed. After three boots that never get there, the initramfs switches back to the previous deployment. `/etc` edits are carried to the new deployment; `/home` and `/var` are shared.

`pkg` installs into a content-addressed store and switches a generation link atomically. Generation 0 is the clean system. BLAKE3 hashes detect damage; **packages and updates are not signed**.
