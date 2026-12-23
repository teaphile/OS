"""Headless QEMU driver: serial log, root debug shell over ttyS0, QMP input and screenshots. Every wait has a deadline."""
import json, os, re, socket, struct, subprocess, sys, tempfile, time, zlib
ROOT = os.path.realpath(f"{os.path.dirname(__file__)}/../.."); QEMU = f"{ROOT}/build/host/bin/qemu"; FW = f"{ROOT}/build/qemu/share/qemu"

class Fail(Exception): pass
class VM:
    def __init__(s, name, args, mem=2048, uefi=False, machine="q35", vga="std", cpus=2, net=True, res=(1280, 800), cpu="qemu64"):
        s.dir = tempfile.mkdtemp(prefix="vm-"); s.logdir = f"{ROOT}/build/test-logs"; os.makedirs(s.logdir, exist_ok=True)
        s.name = name; s.buf = ""; s.t0 = time.time(); s.pos = 0; s.log = open(f"{s.logdir}/{name}.serial.log", "w")
        # qemu64 without extras is close to an early x86-64-v1 CPU: anything built with newer instructions dies here.
        a = [QEMU, "-name", name, "-machine", machine, "-cpu", cpu, "-smp", str(cpus), "-m", str(mem), "-display", "none", "-no-reboot", "-serial", f"unix:{s.dir}/ser,server=on,wait=off", "-qmp", f"unix:{s.dir}/qmp,server=on,wait=off"]
        if os.access("/dev/kvm", os.W_OK): a += ["-enable-kvm"]
        else: a += ["-accel", "tcg,thread=multi,tb-size=512"]
        if uefi:
            subprocess.run(["cp", f"{FW}/edk2-i386-vars.fd", f"{s.dir}/vars.fd"], check=True); os.chmod(f"{s.dir}/vars.fd", 0o644)
            a += ["-drive", f"if=pflash,format=raw,readonly=on,file={FW}/edk2-x86_64-code.fd", "-drive", f"if=pflash,format=raw,file={s.dir}/vars.fd"]
        if vga == "std": a += ["-device", f"VGA,edid=on,xres={res[0]},yres={res[1]}"]
        elif vga == "virtio": a += ["-device", f"virtio-vga,edid=on,xres={res[0]},yres={res[1]}"]
        elif vga: a += ["-vga", vga]
        else: a += ["-vga", "none"]
        a += ["-device", "qemu-xhci", "-device", "usb-tablet", "-device", "usb-kbd"]
        if net: a += ["-netdev", "user,id=n0", "-device", "virtio-net-pci,netdev=n0"]
        s.p = subprocess.Popen(a + args, stdout=open(f"{s.logdir}/{name}.qemu.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)
        s.ser = s._conn("ser"); s.q = s._conn("qmp"); s.qf = s.q.makefile("r"); s.qf.readline(); s.qmp("qmp_capabilities")
    def _conn(s, n):
        for _ in range(100):
            try: c = socket.socket(socket.AF_UNIX); c.connect(f"{s.dir}/{n}"); return c
            except OSError: time.sleep(0.1)
            if s.p.poll() is not None: raise Fail(f"qemu died: {open(f'{s.logdir}/{s.name}.qemu.log').read()[-800:]}")
        raise Fail(f"no {n} socket")
    def qmp(s, cmd, **a):
        s.q.settimeout(30); s.q.sendall(json.dumps({"execute": cmd, "arguments": a}).encode() + b"\n")
        while True:
            r = json.loads(s.qf.readline())
            if "return" in r: return r["return"]
            if "error" in r: raise Fail(f"qmp {cmd}: {r['error']['desc']}")
    def pump(s, t=0.2):
        s.ser.settimeout(t)
        try: d = s.ser.recv(65536).decode("utf-8", "replace")
        except (TimeoutError, socket.timeout): return True
        if not d: return False
        s.buf += d; s.log.write(d); s.log.flush(); return True
    def wait(s, rx, timeout=120, bad=r"Kernel panic|Recovery shell \*\*\*|is crash-looping|invalid opcode"):
        end = time.time() + timeout
        while True:
            m = re.search(rx, s.buf[s.pos:]); b = bad and re.search(bad, s.buf[s.pos:])
            if m: s.pos += m.end(); return m
            if b: raise Fail(f"guest reported '{b.group(0)}' while waiting for /{rx}/:\n{s.buf[-1500:]}")
            if time.time() > end: raise Fail(f"timeout ({timeout}s) waiting for /{rx}/; last output:\n{s.buf[-1500:]}")
            if not s.pump() and s.p.poll() is not None: raise Fail(f"qemu exited while waiting for /{rx}/:\n{s.buf[-1500:]}")
    def login(s, timeout=240):
        """Wait for the root debug shell (needs os.debug_shell on the kernel command line)."""
        s.wait(r"#\x1b\[0m \x1b\[K", timeout)
    def sh(s, cmd, timeout=60):
        """Run a command in the guest's root shell; returns (status, output)."""
        s.n = getattr(s, "n", 0) + 1; tag = f"@{s.n}@"
        s.ser.sendall(f"{cmd}; echo {tag[:-1]}'@'$?'@'\n".encode())
        st = s.pos; m = s.wait(re.escape(tag) + r"(\d+)@", timeout, bad=r"Kernel panic")
        out = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", s.buf[st:s.pos]); out = out.rsplit("'@'$?'@'", 1)[-1]
        return int(m.group(1)), out.rsplit(tag, 1)[0].replace("\r", "").strip()
    def ok(s, cmd, timeout=60):
        c, o = s.sh(cmd, timeout)
        if c: raise Fail(f"`{cmd}` exited {c}: {o[-600:]}")
        return o
    def key(s, *names, hold=60):
        s.qmp("send-key", keys=[{"type": "qcode", "data": n} for n in names], **{"hold-time": hold}); time.sleep(0.15)
    MAP = {" ": "spc", "-": "minus", ".": "dot", "/": "slash", "=": "equal", ",": "comma", ";": "semicolon", "\n": "ret", "*": ("shift", "8"), "+": ("shift", "equal"), "(": ("shift", "9"), ")": ("shift", "0"), "|": ("shift", "backslash"), "_": ("shift", "minus"), ">": ("shift", "dot"), "'": "apostrophe"}
    def type(s, t):
        for c in t:
            k = s.MAP.get(c) or (("shift", c.lower()) if c.isupper() else c); s.key(*([k] if isinstance(k, str) else k), hold=30)
    def mouse(s, x, y, w=1280, h=800):
        s.qmp("input-send-event", events=[{"type": "abs", "data": {"axis": a, "value": int(v * 32767 / d)}} for a, v, d in (("x", x, w), ("y", y, h))]); time.sleep(0.05)
    def btn(s, down, b="left"): s.qmp("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": b}}]); time.sleep(0.05)
    def click(s, x, y, b="left", **k): s.mouse(x, y, **k); time.sleep(0.1); s.btn(True, b); s.btn(False, b)
    def shot(s, path):
        os.makedirs(os.path.dirname(path) or ".", exist_ok=True); ppm = f"{s.dir}/shot.ppm"; s.qmp("screendump", filename=ppm)
        # QEMU here has no libpng, so convert the PPM ourselves.
        d = open(ppm, "rb").read(); _, w, h, _ = d.split(None, 4)[:4]; w, h = int(w), int(h); px = d[-w * h * 3:]; s.w, s.h, s.px = w, h, px
        ch = lambda t, b: struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
        raw = b"".join(b"\0" + px[y * w * 3:(y + 1) * w * 3] for y in range(h))
        open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + ch(b"IDAT", zlib.compress(raw, 6)) + ch(b"IEND", b""))
        return path
    def pixel(s, x, y): o = (y * s.w + x) * 3; return tuple(s.px[o:o + 3])
    def close(s):
        try: s.qmp("quit")
        except Exception: pass
        try: s.p.wait(5)
        except Exception: s.p.kill()
        s.log.close(); subprocess.run(["rm", "-rf", s.dir])
    def __enter__(s): return s
    def __exit__(s, *a): s.close()

def nap(v, sec):
    """Let the guest run while draining its serial port."""
    end = time.time() + sec
    while time.time() < end: v.pump(0.2)
def until(v, cmd, rx, timeout=40):
    """Poll a guest command until its output matches."""
    end = time.time() + timeout; o = ""
    while time.time() < end:
        o = v.sh(cmd)[1]
        if re.search(rx, o): return o
        nap(v, 1)
    raise Fail(f"`{cmd}` never matched /{rx}/: {o[-600:]}")
def state(v): return json.loads(v.ok("osctl windows"))["State"]
def marks(v): return {m["name"]: m["ms"] for m in json.loads(v.ok("osctl status --json"))["boot"]}
def used_mib(v): return int(re.search(r"Mem \(MiB\):\s+\d+\s+(\d+)", v.ok("free -m")).group(1))
def _image(script, out, extra=""):
    """Test images carry a root shell on the serial port; release images do not."""
    out = f"{ROOT}/build/out/{out}"; src = f"{ROOT}/build/out/root.squashfs"
    if not os.path.exists(src): raise Fail("no build/out/root.squashfs: run ./builder/build_userspace.sh and ./builder/build_rootfs.sh first")
    if not os.path.exists(out) or os.path.getmtime(out) < os.path.getmtime(src):
        r = subprocess.run([f"{ROOT}/builder/{script}", out], env={**os.environ, "EXTRA_CMDLINE": f"os.debug_shell console=ttyS0 {extra}".strip()}, capture_output=True, text=True, timeout=600)
        if r.returncode: raise Fail(f"{script}: {(r.stdout + r.stderr)[-800:]}")
    return out
def iso(): return ["-cdrom", _image("build_iso.sh", "test.iso")]
def safe_iso():
    """Same kernel options as the "safe graphics" menu entry: no native GPU drivers, firmware framebuffer only."""
    return ["-cdrom", _image("build_iso.sh", "test-safe.iso", "os.tier=3 nomodeset i915.modeset=0")]
def disk(name="run"):
    """A fresh writable copy of the installed-system image."""
    src = _image("build_disk_img.sh", "test.img"); dst = f"{ROOT}/build/out/test-{name}.img"
    subprocess.run(["cp", "--sparse=always", src, dst], check=True); return dst
def drive(path, dev="virtio-blk-pci"): return ["-drive", f"file={path},format=raw,if=none,id=d0,cache=unsafe", "-device", f"{dev},drive=d0" + (",serial=ferrite" if dev in ("nvme", "ide-hd") else "")]

RESULTS = []
def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond), str(detail))); print(f"  {'PASS' if cond else 'FAIL'}  {name}{f'  [{detail}]' if detail != '' else ''}", flush=True)
    return cond
def finish(suite):
    bad = [r for r in RESULTS if not r[1]]; print(f"{suite}: {len(RESULTS) - len(bad)}/{len(RESULTS)} checks passed"); json.dump(RESULTS, open(f"{ROOT}/build/test-logs/{suite}.json", "w"), indent=1); sys.exit(bool(bad))
def main(suite, f):
    try: f()
    except Fail as e: check("completed", False, e)
    finish(suite)
