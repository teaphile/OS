#!/usr/bin/env bash
# Gate: the whole desktop works with CPU rendering only, on three display adapters, within the memory budget.
source "$(dirname "$0")/../builder/env.sh"; cd "$ROOT"
PYTHONPATH="$ROOT/tests/lib:$PYTHONPATH" timeout 1500 python3 - <<'P'
from vm import *
S = f"{ROOT}/build/test-logs/shots"
def lit(v): return len({v.pixel(x, y) for x in range(20, v.w, 97) for y in range(20, v.h, 71)})
def desk(v): v.login(); until(v, "osctl status", r"shell-ready", 90); nap(v, 5)
def t():
    with VM("gui-std", iso(), mem=1024) as v:
        desk(v); v.shot(f"{S}/1-desktop.png"); check("desktop is drawn", lit(v) > 30, f"{lit(v)} distinct colours"); m = used_mib(v); check("resting memory under 150 MiB", m < 150, f"{m} MiB used")
        st = state(v); check("software tier", st["tier"] == 3, st["tier_reason"])
        v.key("meta_l"); nap(v, 3); v.shot(f"{S}/2-launcher.png"); v.type("ter"); nap(v, 2); v.shot(f"{S}/3-search.png"); v.key("ret"); nap(v, 4)
        w = state(v)["windows"]; check("launcher opens the terminal", len(w) == 1 and w[0]["app_id"] == "terminal")
        v.type("echo ok > typed\n"); check("keyboard reaches the terminal", until(v, "cat /home/user/typed", "ok") == "ok")
        v.type("sudo id\n"); nap(v, 2); v.type("live\n"); nap(v, 2); v.shot(f"{S}/4-terminal.png")
        v.key("meta_l", "shift", "ret"); nap(v, 4); check("fallback terminal", len(state(v)["windows"]) == 2)
        v.key("meta_l", "q"); nap(v, 2); check("Super+Q closes", len(state(v)["windows"]) == 1)
        v.key("meta_l", "a"); nap(v, 3); v.shot(f"{S}/5-panel.png"); v.key("esc"); nap(v, 1)
        for i, p in enumerate(("hardware", "display", "theme", "keybinds", "system")):
            v.ok(f"osctl comp '{{\"Spawn\":{{\"argv\":[\"settings-app\",\"{p}\"]}}}}'"); nap(v, 6 if p == "theme" else 4); v.key("meta_l", "f"); nap(v, 2); v.shot(f"{S}/6-settings-{p}.png")
            check(f"settings: {p}", any(w["app_id"] == "settings" for w in state(v)["windows"])); v.key("meta_l", "q"); nap(v, 1)
        a = v.ok("osctl theme"); o = v.ok("osctl theme /usr/share/wallpapers/verdigris.jpg"); us = int(re.search(r"\((\d+) us\)", o).group(1)); nap(v, 4); v.shot(f"{S}/7-retheme.png")
        check("new wallpaper gives a new palette", a.split("primary")[1] != o.split("primary")[1], f"generated in {us / 1000:.1f} ms")
        v.key("meta_l", "2"); nap(v, 2); check("workspace switch", state(v)["workspace"] == 1); v.key("meta_l", "1"); nap(v, 1)
        v.key("meta_l", "esc"); nap(v, 4); check("locks", state(v)["locked"]); v.shot(f"{S}/8-lock.png")
        v.type("nope\n"); nap(v, 4); check("wrong password stays locked", state(v)["locked"])
        v.ok("osctl restart shell"); nap(v, 5); check("still locked after the shell restarts", state(v)["locked"])
        v.type("live\n"); nap(v, 4); check("right password unlocks", not state(v)["locked"])
        pid = lambda: next(x["pid"] for x in json.loads(v.ok("osctl status --json"))["services"] if x["name"] == "shell"); p0 = pid(); n = len(state(v)["windows"]); v.key("meta_l", "ctrl", "alt", "r"); nap(v, 5); check("Super+Ctrl+Alt+R restarts only the shell", pid() not in (p0, None) and len(state(v)["windows"]) == n)
        me = json.loads(v.ok("osctl metrics"))["Metrics"]; print("  frames:", me); print(v.ok("ps | grep usr/lib/os"))
        check("no service failed", v.sh("osctl doctor")[0] == 0)
    for vga in ("virtio", "cirrus"):
        with VM(f"gui-{vga}", iso(), mem=1024, vga=vga) as v:
            desk(v); v.shot(f"{S}/9-{vga}.png"); check(f"desktop on {vga}", lit(v) > 30, state(v)["tier_reason"])
    # QEMU's VMware adapter lacks a feature the kernel driver requires, so it stands in for any GPU whose driver fails.
    for vga, uefi in (("vmware", False), ("std", False), ("std", True)):
        n = f"safe-{vga}-{'uefi' if uefi else 'bios'}"
        with VM(n, safe_iso(), mem=1024, vga=vga, uefi=uefi) as v:
            desk(v); v.shot(f"{S}/9-{n}.png"); check(f"safe graphics, {vga}, {'UEFI' if uefi else 'BIOS'}", lit(v) > 30, state(v)["tier_reason"])
    with VM("gui-lowmem", iso(), mem=512, cpus=1) as v:
        desk(v); m = used_mib(v); check("runs with 512 MiB and one core", m < 150, f"{m} MiB used")
main("gui_software", t)
P
