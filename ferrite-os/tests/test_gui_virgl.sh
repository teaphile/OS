#!/usr/bin/env bash
# Gate: hardware rendering through virgl. Exit 77 = skipped, because this QEMU has no virtio-gpu-gl device. A skip is not a pass.
source "$(dirname "$0")/../builder/env.sh"; cd "$ROOT"
PYTHONPATH="$ROOT/tests/lib:$PYTHONPATH" timeout 600 python3 - <<'P'
from vm import *
def t():
    with VM("gui-virgl", iso() + ["-device", "virtio-vga-gl", "-display", "egl-headless"], mem=1024, vga=None) as v:
        v.login(); until(v, "osctl status", r"shell-ready", 90); s = state(v); check("a GPU tier is in use", s["tier"] in (1, 2), f"tier {s['tier']}: {s['tier_reason']}")
if "virtio-vga-gl" not in subprocess.run([QEMU, "-device", "help"], capture_output=True, text=True).stdout:
    print("SKIP: this QEMU build has no virtio-vga-gl device, so hardware rendering was not tested"); sys.exit(77)
main("gui_virgl", t)
P
