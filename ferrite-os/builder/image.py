"""Rootless image assembly: cpio, FAT32, isohybrid ISO, GPT disk. No loop devices, no mounts."""
import os, stat, struct, sys, uuid, zlib
EPOCH = int(os.environ.get("SOURCE_DATE_EPOCH", "0"))

def cpio(root, out):
    with open(out, "wb") as f:
        ino = 0
        def ent(name, mode, data=b"", rdev=(0, 0)):
            nonlocal ino; ino += 1; n = name.encode() + b"\0"
            f.write(b"070701" + b"".join(b"%08X" % v for v in (ino, mode, 0, 0, 1, EPOCH, len(data), 0, 0, *rdev, len(n), 0)) + n)
            f.write(b"\0" * (-f.tell() % 4)); f.write(data); f.write(b"\0" * (-f.tell() % 4))
        ent("dev", 0o40755); ent("dev/console", 0o20600, rdev=(5, 1)); ent("dev/null", 0o20666, rdev=(1, 3))
        for d, ds, fs in os.walk(root):
            ds.sort(); rel = os.path.relpath(d, root)
            if rel not in (".", "dev"): ent(rel, 0o40755)
            for n in sorted(fs + [x for x in ds if os.path.islink(f"{d}/{x}")]):
                p = f"{d}/{n}"; r = os.path.normpath(f"{rel}/{n}")
                if os.path.islink(p): ent(r, 0o120777, os.readlink(p).encode())
                else: ent(r, 0o100755 if os.access(p, os.X_OK) else 0o100644, open(p, "rb").read())
        ent("TRAILER!!!", 0)

def fat32(files, size, label="ESP"):
    """files: {path: bytes}. Returns a FAT32 image. 8.3 names plus LFN entries where needed."""
    sec, spc, res = 512, 1, 32; total = size // sec; fatsz = (total * 4 // (spc * sec + 8)) + 8
    data0 = res + 2 * fatsz; ncl = (total - data0) // spc; assert ncl > 65525, "too small for FAT32"
    fat = [0x0FFFFFF8, 0x0FFFFFFF]; img = bytearray(size); cs = spc * sec
    def alloc(b):
        n = max(1, -(-len(b) // cs)); c = len(fat); assert c + n < ncl
        fat.extend(range(c + 1, c + n)); fat.append(0x0FFFFFFF)
        o = (data0 + (c - 2) * spc) * sec; img[o:o + len(b)] = b; return c
    tree = {}
    for p, b in files.items():
        t = tree; *ds, n = p.strip("/").split("/")
        for d in ds: t = t.setdefault(d, {})
        t[n] = b
    def short(n, used):
        base, _, ext = n.rpartition(".") if "." in n else (n, "", "")
        s = base.upper()[:8].ljust(8) + ext.upper()[:3].ljust(3)
        if n.upper() == n and len(base) <= 8 and len(ext) <= 3 or (len(base) <= 8 and len(ext) <= 3): lfn = n.upper() != n
        else: lfn = True; s = (base.upper()[:6] + "~1").ljust(8) + ext.upper()[:3].ljust(3)
        assert s not in used; used.add(s); return s.encode(), lfn
    def dirent(sn, attr, cl, sz): return sn + bytes([attr, 0, 0]) + struct.pack("<HHHHHHHI", 0, 0x5B97, 0x5B97, cl >> 16, 0, 0x5B97, cl & 0xFFFF, sz)
    def entries(t, me, parent):
        out = b"" if me is None else dirent(b".          ", 16, me, 0) + dirent(b"..         ", 16, parent, 0); used = set()
        for n, v in t.items():
            sn, lfn = short(n, used)
            if lfn:
                ck = 0
                for c in sn: ck = ((ck & 1) << 7) + (ck >> 1) + c & 255
                u = (n + "\0").encode("utf-16le"); u += b"\xff" * (-len(u) % 26); parts = [u[i:i + 26] for i in range(0, len(u), 26)]
                for i in range(len(parts), 0, -1):
                    q = parts[i - 1]; out += bytes([i | (64 if i == len(parts) else 0)]) + q[:10] + bytes([15, 0, ck]) + q[10:22] + b"\0\0" + q[22:]
            if isinstance(v, dict): out += dirent(sn, 16, *mk(v, 0 if me is None else me), 0)
            else: out += dirent(sn, 32, alloc(v), len(v))
        return out
    def mk(t, parent):
        # Directory needs its own cluster number for "." first: reserve one cluster (15 entries), enough for our trees.
        c = alloc(b"\0"); e = entries(t, c, parent); assert len(e) <= cs; o = (data0 + (c - 2) * spc) * sec; img[o:o + len(e)] = e; return (c,)
    root = alloc(b"\0"); assert root == 2; e = dirent(label.upper().ljust(11).encode(), 8, 0, 0) + entries(tree, None, 0); assert len(e) <= cs
    o = data0 * sec; img[o:o + len(e)] = e
    bs = bytearray(512); bs[0:3] = b"\xeb\x58\x90"; bs[3:11] = b"MSWIN4.1"
    struct.pack_into("<HBHBHHBHHHII", bs, 11, sec, spc, res, 2, 0, 0, 0xF8, 0, 63, 255, 0, total); struct.pack_into("<IHHIHH", bs, 36, fatsz, 0, 0, 2, 1, 6)
    bs[64] = 0x80; bs[66] = 0x29; struct.pack_into("<I", bs, 67, EPOCH & 0xFFFFFFFF); bs[71:82] = label.upper().ljust(11).encode(); bs[82:90] = b"FAT32   "; bs[510:512] = b"\x55\xaa"
    info = bytearray(512); info[0:4] = b"RRaA"; info[484:488] = b"rrAa"; struct.pack_into("<II", info, 488, ncl + 2 - len(fat), len(fat)); info[510:512] = b"\x55\xaa"
    for k in (0, 6): img[k * sec:(k + 1) * sec] = bs; img[(k + 1) * sec:(k + 2) * sec] = info
    fb = struct.pack(f"<{len(fat)}I", *fat)
    for k in (0, 1): o = (res + k * fatsz) * sec; img[o:o + len(fb)] = fb
    return bytes(img)

def iso(out, label, tree):
    """tree: {iso path: host file}. BIOS + UEFI El Torito, then an MBR so the same file boots from USB."""
    import pycdlib
    from io import BytesIO
    i = pycdlib.PyCdlib(); i.new(interchange_level=4, vol_ident=label, rock_ridge="1.09", joliet=None); seen = set()
    for p, host in tree.items():
        parts = p.strip("/").split("/")
        for k in range(1, len(parts)):
            d = "/" + "/".join(parts[:k])
            if d not in seen: i.add_directory(d.upper(), rr_name=parts[k - 1]); seen.add(d)
        i.add_file(host, "/" + "/".join(x.upper() for x in parts), rr_name=parts[-1])
    i.add_eltorito("/BOOT/LIMINE/LIMINE-BIOS-CD.BIN", "/BOOT.CAT", boot_load_size=4, platform_id=0, boot_info_table=True, rr_bootcatname="boot.cat")
    i.add_eltorito("/BOOT/LIMINE/LIMINE-UEFI-CD.BIN", efi=True, platform_id=0xEF)
    i.write(out); r = i.get_record(iso_path="/BOOT/LIMINE/LIMINE-UEFI-CD.BIN"); lba, n = r.extent_location(), r.get_data_length(); i.close()
    size = os.path.getsize(out); pad = -size % (1 << 20)
    with open(out, "r+b") as f:
        f.seek(0, 2); f.write(b"\0" * pad); tot = (size + pad) // 512
        e = lambda boot, t, s, c: bytes([boot, 0, 2, 0, t, 0xFE, 0xFF, 0xFF]) + struct.pack("<II", s, c)
        f.seek(446); f.write(e(0x80, 0x17, 64, tot - 64) + e(0, 0xEF, lba * 4, -(-n // 512)) + b"\0" * 32 + b"\x55\xaa")

def gpt(out, parts):
    """parts: [(name, type guid, host file or bytes size)]; 1 MiB aligned."""
    A = 2048; lba = A; ents = []; blobs = []
    for name, typ, src in parts:
        n = src if isinstance(src, int) else os.path.getsize(src); secs = -(-n // 512); g = uuid.uuid5(uuid.NAMESPACE_OID, f"{name}{EPOCH}")
        ents.append(uuid.UUID(typ).bytes_le + g.bytes_le + struct.pack("<QQQ", lba, lba + secs - 1, 0) + name.encode("utf-16le").ljust(72, b"\0")); blobs.append((lba, src)); lba = -(-(lba + secs) // A) * A
    total = lba + A; tab = b"".join(ents).ljust(128 * 128, b"\0"); dg = uuid.uuid5(uuid.NAMESPACE_OID, f"disk{EPOCH}").bytes_le
    def hdr(me, alt, t):
        h = struct.pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 0x10000, 92, 0, 0, me, alt, 34, total - 34, dg, t, 128, 128, zlib.crc32(tab)); return (h[:16] + struct.pack("<I", zlib.crc32(h)) + h[20:]).ljust(512, b"\0")
    with open(out, "wb") as f:
        f.truncate(total * 512); f.seek(446); f.write(bytes([0, 0, 2, 0, 0xEE, 0xFF, 0xFF, 0xFF]) + struct.pack("<II", 1, total - 1)); f.seek(510); f.write(b"\x55\xaa")
        f.write(hdr(1, total - 1, 2) + tab); f.seek((total - 33) * 512); f.write(tab + hdr(total - 1, 1, total - 33))
        for l, src in blobs:
            if isinstance(src, int): continue
            f.seek(l * 512)
            with open(src, "rb") as s:
                while b := s.read(1 << 20):
                    if b.count(0) == len(b): f.seek(len(b), 1)
                    else: f.write(b)

if __name__ == "__main__":
    c, a = sys.argv[1], sys.argv[2:]
    if c == "cpio": cpio(*a)
    elif c == "iso": iso(a[0], a[1], dict(x.split("=", 1) for x in a[2:]))
    elif c == "fat": open(a[0], "wb").write(fat32({k: open(v, "rb").read() for k, v in (x.split("=", 1) for x in a[2:])}, int(a[1]) << 20))
    elif c == "gpt": gpt(a[0], [(n, t, int(s) << 20 if s.isdigit() else s) for n, t, s in (x.split(",") for x in a[1:])])
