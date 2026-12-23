#!/usr/bin/env bash
# Gate: install from the live ISO. Through the Settings window under BIOS (same machine restarts into the disk with the CD ejected), and through osctl under UEFI.
source "$(dirname "$0")/../builder/env.sh"; cd "$ROOT"
PYTHONPATH="$ROOT/tests/lib:$PYTHONPATH" timeout 1700 python3 - <<'P'
from vm import *
S = f"{ROOT}/build/test-logs/install"
def up(v): v.login(); until(v, "osctl status", r"shell-ready", 120); nap(v, 5)
def blank(n, gb):
    p = f"{ROOT}/build/out/test-{n}.img"; subprocess.run(["rm", "-f", p]); subprocess.run(["truncate", "-s", f"{gb}G", p], check=True); return p
def installed(v, tag, pw):
    check(f"{tag}: runs from the disk", "root.squashfs" in v.ok("ls /run/state/deployments/current/") and v.sh("test -e /run/deployment")[0] == 0, v.ok("cat /run/deployment"))
    v.key("meta_l", "esc"); nap(v, 5); v.type("live\n"); nap(v, 5); check(f"{tag}: the default password no longer works", state(v)["locked"])
    v.type(pw + "\n"); nap(v, 5); check(f"{tag}: the chosen password unlocks", not state(v)["locked"])
    check(f"{tag}: shadow file is private", "-rw-------" in v.ok("ls -l /etc/shadow")); check(f"{tag}: no failed services", v.sh("osctl doctor")[0] == 0)
    v.ok("echo kept > /home/user/mark; sync")
def t():
    d = blank("install-bios", 8)
    a = ["-drive", f"file={iso()[1]},format=raw,media=cdrom,if=none,id=c0", "-device", "ide-cd,drive=c0,id=cd0,bus=ide.2"] + drive(d, "ide-hd") + ["-boot", "order=dc", "-action", "reboot=reset"]
    with VM("install-bios", a, mem=1024) as v:
        up(v); check("the live medium is not offered", "/dev/sr" not in v.ok("osctl disks"), v.ok("osctl disks")); check("too short a password is refused", v.sh("echo abc | osctl install /dev/sda --password-stdin")[0] != 0)
        v.key("meta_l"); nap(v, 3); v.type("install"); nap(v, 2); v.shot(f"{S}/1-launcher.png"); v.key("ret"); nap(v, 5); v.key("meta_l", "f"); nap(v, 2); v.shot(f"{S}/2-page.png")
        v.type("Penguin7\n"); nap(v, 1); v.type("Penguin8\n"); nap(v, 2); v.shot(f"{S}/3-mismatch.png"); check("different passwords do not start it", '"running":true' not in v.ok("osctl hw '\"InstallStatus\"'"))
        v.key("backspace"); v.type("7\n"); nap(v, 1); v.shot(f"{S}/4-confirm.png"); v.type("\n"); nap(v, 6); v.shot(f"{S}/5-progress.png")
        o = until(v, "osctl hw '\"InstallStatus\"'", r'"done":\s*true|"error":\s*"', 300); check("installed through the window", '"error":null' in o.replace(" ", ""), o[-200:]); nap(v, 2); v.shot(f"{S}/6-done.png")
        v.pos = len(v.buf); v.ser.sendall(b"osctl reboot\n"); cd = lambda: next(b for b in v.qmp("query-block") if b.get("qdev", "").endswith("cd0")); end = time.time() + 30
        while not cd().get("tray_open") and time.time() < end: v.pump(0.05)
        # QEMU shuts the tray again on reset with the disc still inside; VirtualBox takes the disc out. Do what VirtualBox does.
        check("the CD tray opens before the restart", cd().get("tray_open")); v.qmp("blockdev-remove-medium", id="cd0"); up(v); installed(v, "BIOS", "Penguin7"); v.shot(f"{S}/7-installed.png")
    d2 = blank("install-uefi", 4)
    with VM("install-uefi", iso() + drive(d2, "nvme"), uefi=True, mem=1024) as v:
        up(v); v.ok("echo Penguin7 | osctl install /dev/nvme0n1 --password-stdin", 400); check("installed with osctl", True)
        check("a second install over it works", v.sh("echo Penguin9 | osctl install /dev/nvme0n1 --password-stdin", 400)[0] == 0)
    with VM("install-uefi-boot", drive(d2, "nvme"), uefi=True, mem=1024) as v: up(v); installed(v, "UEFI", "Penguin9"); check("installing over a running system is refused", v.sh("echo Penguin9 | osctl install /dev/nvme0n1 --password-stdin")[0] != 0)
    with VM("install-with-cd", iso() + drive(d2, "nvme"), uefi=True, mem=1024) as v: up(v); check("the live CD still starts live next to an installed disk", v.sh("test -e /run/deployment")[0] == 1); check("and says that the disk has an installed system", '"installed":true' in v.ok("osctl disks --json")); v.ok("osctl comp '{\"Spawn\":{\"argv\":[\"settings-app\",\"install\"]}}'"); nap(v, 6); v.shot(f"{S}/8-already.png")
    for n, p in (("bios", d), ("uefi", d2)):
        r = subprocess.run(["python3", "-c", IMG, p], capture_output=True, text=True); s = int(r.stdout); e = f"{ROOT}/build/out/part.ext4"
        subprocess.run(["dd", f"if={p}", f"of={e}", "bs=1M", f"skip={s // 2048}", "conv=sparse", "status=none"], check=True); check(f"{n}: file system check", subprocess.run([f"{ROOT}/build/host/bin/e2fsck", "-fy", e], capture_output=True).returncode in (0, 1)); os.unlink(e)
IMG = "import struct,sys; f=open(sys.argv[1],'rb'); f.seek(1024+256+32); print(struct.unpack('<Q',f.read(8))[0])"
main("install", t)
P
