#!/usr/bin/env bash
# Gate: legacy BIOS (SeaBIOS) boots the live ISO and an installed disk to the desktop on a baseline x86-64 CPU.
source "$(dirname "$0")/../builder/env.sh"; cd "$ROOT"
PYTHONPATH="$ROOT/tests/lib:$PYTHONPATH" timeout 900 python3 - <<'P'
from vm import *
def common(v, who):
    v.login(); until(v, "osctl status", r"shell-ready", 90); m = marks(v)
    check(f"{who}: desktop up", True, f"shell-ready {m['shell-ready']} ms after kernel start" + ("" if os.access("/dev/kvm", os.W_OK) else ", software emulation, not representative"))
    check(f"{who}: BIOS firmware", v.sh("test -d /sys/firmware/efi")[0] == 1)
    c, o = v.sh("osctl doctor"); check(f"{who}: osctl doctor", c == 0, " | ".join(l for l in o.splitlines() if "FAIL" in l)); print(o)
def t():
    with VM("bios-iso", iso(), mem=1024) as v:
        common(v, "live ISO"); check("live ISO: /home/user belongs to the user", " 1000 " in v.ok("ls -la /home | grep user"))
    img = disk("bios")
    for dev in ("ide-hd", "virtio-blk-pci"):
        with VM(f"bios-{dev}", drive(img, dev), mem=1024) as v:
            common(v, dev); check(f"{dev}: root on the installed deployment", "deployment" in v.ok("osctl status"))
main("boot_bios", t)
P
