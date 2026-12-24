# Threat model

Ferrite is a research preview of a desktop system. It is **not** a security product: packages and updates are unsigned, the boot chain is not verified, and the live image has a known password. This page says what the system tries to protect, who it trusts, and where the protections stop. [KNOWN_ISSUES.md](KNOWN_ISSUES.md) lists the defects behind these limits.

## What we try to protect

1. **The user's files and sessions** from other local users and from unprivileged programs. Other accounts cannot read `/etc/shadow` (mode 600). The lock screen stays locked after a wrong password and after the shell restarts.
2. **The system image** from accidental damage. A failed update returns to the previous deployment, and package files are checked against BLAKE3 hashes.
3. **Privileged daemons** from being driven by the desktop beyond what they allow. Services talk over Unix sockets and identify each peer with `SO_PEERCRED` (`crates/common-ipc`). The desktop user can restart only the services that run as that user.

## What we do not protect

- **Against someone at the keyboard.** Anyone who can reach the console can choose **Recovery shell** in the boot menu, which runs `rsh` as root without a password (`crates/initramfs-init`, `recovery()`). Physical access is root access until this is changed.
- **Against a modified package, update or image.** Packages and `osctl update` images carry hashes, but nothing signs them. A hash shows that a file matches its manifest. It does not show who wrote the manifest.
- **Against a modified boot chain.** No Secure Boot, no measured boot, and the initramfs does not check the root image's signature or hash before it mounts it.
- **Against a hostile network.** `netd` takes a DHCPv4 lease for every wired link and installs the routes and DNS it receives. There is no firewall and no DNS validation. Ferrite opens no TCP listening port of its own; the Wayland and control sockets are Unix sockets in `/run`.
- **Against a hostile program the user starts.** The desktop is not a sandbox. Programs run as the user, and a running program can read everything that user can read.
- **Against a timing or cache side channel**, or against a fault in the CPU or kernel.

## Trust

| Component | Runs as | Trusted for |
|---|---|---|
| Limine, kernel and initramfs on the ESP or boot partition | none (boot) | Starting the right image. Not checked. |
| `initramfs-init` | root, before switch-root | Choosing the deployment; automatic rollback after three failed boots |
| `os-init` (PID 1) | root | Starting, restarting and limiting services from `/usr/lib/os/services/` and `/etc/os/services/` |
| `hwctl` | root | Hardware controls, the lock-screen password check (`shadow::verify_user`), the installer. After five failed checks it refuses further checks for 10 to 60 seconds. |
| `netd` | root | Wired link setup, DHCPv4, routes and DNS |
| `osctl` and `sudo` | root (`sudo` is setuid) | Updates, rollback and deployments, which only work on an installed system. `install` only runs from the live medium. `sudo` asks for the user's password and waits two seconds after a wrong one. |
| `compositor`, `shell`, `theme-engine` | user | The desktop. While the session is locked, the compositor handles only the volume, mute and brightness shortcuts. |
| `pkg` | the caller | Verifying and installing packages into a content store and switching a generation link atomically |
| Package repositories `/usr/share/pkg/repo`, `/var/lib/pkg/repo` | none | Nothing. Each package is checked against the hash in its repository index, and the index itself is not signed. |

Rust code is trusted to be memory-safe except for the `unsafe` blocks that call `libc`, `drm` and the kernel directly. Those blocks are where a review should start.

## Credentials

- The **prebuilt image** and the **live session** use the password `live` for the desktop user and for `sudo`. Anyone who has the image can log in.
- The **installer** asks for a password twice and stores a SHA-512-crypt hash (`$6$`) in `/etc/shadow`.
- The desktop **starts without a login prompt** on the live system and after installation. Super+Esc locks it. Anyone with physical access can use the session until it is locked.

## Updates and rollback

`osctl update` stages a new root image and marks it pending. The initramfs gives a new deployment three boots to report `shell` ready. If it does not, the previous deployment is used again. An update can therefore roll back a bad system, but it cannot protect against a malicious update: rollback does not check authorship.

The kernel, initramfs and Limine on the boot partition are **not** updated by `osctl update`, so a kernel fix needs a new ISO or image.

## Known gaps, in order of severity

1. **Recovery shell without a password** (above).
2. **Unsigned packages and updates.** Any file a user installs with `pkg` or `osctl update` runs with that user's rights, and a root update runs as root.
3. **Default passwords** on the live image and the prebuilt disk image.
4. **No boot-chain verification.** Changing the kernel, initramfs or root image on disk is not detected.
5. **Desktop with no login** after installation.
6. **No firewall** and no network hardening beyond the defaults of the kernel.

## What would change this

- Signing packages and updates with a key the installer pins, and checking the signature in `pkg` and `initramfs-init`.
- Requiring a password for the recovery shell, or disabling it on installed systems.
- A login screen at boot on installed systems, and a first-boot password change on the live image.
- Secure Boot signing of Limine, the kernel and the initramfs.

Until these exist, treat Ferrite as a system for learning and testing, and do not put private data on it.

## Reporting

Report a suspected vulnerability as described in [SECURITY.md](../SECURITY.md).
