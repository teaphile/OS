#!/usr/bin/env bash
# Gate: UEFI (OVMF) boots the ISO and an NVMe disk; then persistence, packages, update, rollback and automatic rollback.
source "$(dirname "$0")/../builder/env.sh"; cd "$ROOT"
PYTHONPATH="$ROOT/tests/lib:$PYTHONPATH" timeout 1700 python3 - <<'P'
from vm import *
PROMPT = r"#\x1b\[0m \x1b\[K"
def up(v): v.login(); until(v, "osctl status", r"shell-ready", 90)
def off(v):
    v.ser.sendall(b"sync; osctl poweroff\n"); end = time.time() + 40
    while v.p.poll() is None and time.time() < end: v.pump()
    return v.p.poll() is not None
def cur(v): return open_id(v.ok("cat /run/deployment"))
def open_id(s): return s.strip().splitlines()[-1]
def t():
    with VM("uefi-iso", iso(), uefi=True, mem=1024) as v:
        up(v); check("live ISO under UEFI", v.sh("test -d /sys/firmware/efi")[0] == 0, f"shell-ready {marks(v)['shell-ready']} ms")
    d = drive(disk("uefi"), "nvme")
    with VM("uefi-nvme-1", d, uefi=True, mem=1024) as v:
        up(v); first = cur(v); check("installed system on NVMe under UEFI", v.sh("test -d /sys/firmware/efi")[0] == 0, first)
        check("home belongs to the user", " 1000 " in v.ok("ls -la /home | grep user"))
        v.ok("echo keep > /home/user/mark; echo tuned > /etc/mark")
        v.ok("pkg install sysinfo"); o = v.ok("/var/lib/pkg/current/bin/hello"); check("pkg install pulls in the dependency", "Hello from" in o)
        v.ok("pkg rollback"); check("pkg rollback removes both again", v.sh("test -e /var/lib/pkg/current/bin/hello")[0] == 1); check("pkg verify", v.sh("pkg verify")[0] == 0)
        v.ok("cp /run/state/deployments/current/root.squashfs /run/next; head -c 4096 /dev/zero >> /run/next"); v.ok("osctl update /run/next", 90); check("update staged, unconfirmed", "unconfirmed" in v.ok("osctl deployments"))
        check("clean power off", off(v))
    with VM("uefi-nvme-2", d, uefi=True, mem=1024) as v:
        up(v); second = cur(v); check("updated system boots", second != first, second); nap(v, 2)
        check("update confirmed on reaching the desktop", "unconfirmed" not in v.ok("osctl deployments"))
        check("home survives the update", v.ok("cat /home/user/mark") == "keep"); check("/etc edits are carried over", v.ok("cat /etc/mark") == "tuned")
        v.ok("osctl rollback"); check("clean power off after rollback", off(v))
    with VM("uefi-nvme-3", d, uefi=True, mem=1024) as v:
        up(v); check("manual rollback boots the first version", cur(v) == first)
        # Stage a version whose shell can never start.
        v.ok("cp /run/state/deployments/current/root.squashfs /run/bad; head -c 8192 /dev/zero >> /run/bad"); v.ok("osctl update /run/bad", 90)
        v.ok("mkdir -p /run/state/deployments/current/upper/etc/os/services; echo '{\"name\":\"shell\",\"exec\":[\"/usr/bin/false\"],\"user\":\"user\",\"after\":[\"compositor\"],\"ready\":\"notify\"}' > /run/state/deployments/current/upper/etc/os/services/shell.json; sync"); off(v)
    for i in range(1, 4):
        with VM(f"uefi-bad-{i}", d, uefi=True, mem=1024) as v:
            v.wait(PROMPT, 240, bad="Kernel panic"); nap(v, 3); check(f"broken version, attempt {i}, stays unconfirmed", cur(v) not in (first, second) and "unconfirmed" in v.ok("osctl deployments")); off(v)
    with VM("uefi-nvme-4", d, uefi=True, mem=1024) as v:
        up(v); check("automatic rollback to the last good version", cur(v) == first, v.ok("osctl deployments").splitlines()[-1]); check("home still intact", v.ok("cat /home/user/mark") == "keep")
main("boot_uefi", t)
P
