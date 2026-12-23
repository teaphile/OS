"""Assemble a cargo directory source. Sources are symlinked; only Cargo.toml is rewritten, to drop
dev-dependencies, workspace links and non-Linux target dependencies (which are not vendored)."""
import json, os, re, shutil, sys, tomllib
B = sys.argv[1]; V = f"{B}/vendor"
shutil.rmtree(V, ignore_errors=True); os.makedirs(V)
KEEP = re.compile(r'linux|unix|x86|not\(|any\(\)', re.I)

def dump(v):
    if isinstance(v, dict): return "{ " + ", ".join(f"{json.dumps(k)} = {dump(x)}" for k, x in v.items()) + " }"
    if isinstance(v, list): return "[" + ", ".join(map(dump, v)) + "]"
    return json.dumps(v, ensure_ascii=False) if not isinstance(v, bool) else str(v).lower()

def key(k): return k if re.fullmatch(r'[A-Za-z0-9_-]+', k) else json.dumps(k)
def write_table(f, path, t):
    # Scalars first, then [sub.tables]: some build scripts (zerocopy) parse Cargo.toml textually.
    if path: f.write(f"\n[{'.'.join(map(key, path))}]\n")
    for k, v in t.items():
        if not isinstance(v, dict) and not (isinstance(v, list) and v and isinstance(v[0], dict)): f.write(f"{key(k)} = {dump(v)}\n")
    for k, v in t.items():
        if isinstance(v, dict): write_table(f, path + (k,), v)
        elif isinstance(v, list) and v and isinstance(v[0], dict):
            for x in v: f.write(f"\n[[{'.'.join(map(key, path + (k,)))}]]\n" + "".join(f"{key(a)} = {dump(b)}\n" for a, b in x.items()))

def linux_ok(cfg):
    if 'windows' in cfg and 'not(' not in cfg: return False
    for bad in ('wasm', 'wasi', 'macos', 'apple', 'redox', 'hermit', 'uefi', 'loom', 'miri', 'freebsd', 'aarch64-linux', 'android"', 'cygwin', 'criterion'):
        if bad in cfg and 'linux' not in cfg and 'unix' not in cfg and 'not(' not in cfg: return False
    return bool(KEEP.search(cfg)) or cfg.startswith('cfg(')

def add(src):
    m = tomllib.load(open(f"{src}/Cargo.toml", "rb")); p = m["package"]
    out = f"{V}/{p['name']}-{p['version']}"
    if os.path.exists(out): return
    for t in ('dev-dependencies', 'dev_dependencies', 'workspace', 'profile', 'bench', 'test', 'example', 'badges', 'lints', 'patch'): m.pop(t, None)
    p.pop('workspace', None)
    if p.get('build') is None and os.path.exists(f"{src}/build.rs"): p['build'] = 'build.rs'
    def deps(d):
        for k, v in list(d.items()):
            if isinstance(v, dict): v.pop('path', None)
        return d
    for t in ('dependencies', 'build-dependencies'):
        if t in m: deps(m[t])
    if 'target' in m:
        m['target'] = {c: {t: deps(d) for t, d in tt.items() if 'dev' not in t} for c, tt in m['target'].items() if linux_ok(c)}
        m['target'] = {c: tt for c, tt in m['target'].items() if tt}
        # Features may name optional deps from the sections we dropped.
    names = set(m.get('dependencies', {})) | set(m.get('build-dependencies', {}))
    for tt in m.get('target', {}).values():
        for d in tt.values(): names |= set(d)
    feats = m.get('features', {}); implicit = {f for f in feats}
    for f, l in feats.items():
        def ok(x):
            if x.startswith('dep:'): return x[4:] in names
            if '/' in x: return x.split('/')[0].rstrip('?') in names
            return x in implicit or x in names
        feats[f] = [x for x in l if ok(x)]
    os.makedirs(out)
    for e in os.listdir(src):
        if e not in ('Cargo.toml', 'Cargo.toml.orig', 'Cargo.lock', '.cargo-checksum.json', '.git', '.cargo', 'target'):
            os.symlink(os.path.relpath(f"{src}/{e}", out), f"{out}/{e}")
    with open(f"{out}/Cargo.toml", "w") as f:
        write_table(f, (), m)
    ck = f"{src}/.cargo-checksum.json"
    pkg = json.load(open(ck)).get('package') if os.path.exists(ck) else None
    json.dump({"files": {}, "package": pkg}, open(f"{out}/.cargo-checksum.json", "w"))

C = f"{B}/cr"
for s in ["wayland-rs/wayland-client", "ab-glyph/glyph", "ab-glyph/rasterizer", "owned-ttf-parser", "strict-num", "arrayref", "constant_time_eq",
          "tiny-skia", "tiny-skia/path", "ttf-parser", "blake3", "vte", "jpeg-decoder", "ruzstd/ruzstd", "downcast-rs", "xkbcommon-rs",
          "drm-rs", "drm-rs/drm-ffi", "drm-rs/drm-ffi/drm-sys", "rustversion", "miniz_oxide/miniz_oxide", "bytemuck/derive", "shlex", "quick-xml", "cc", "cfg_aliases", "pkg-config", "version_check", "getrandom", "autocfg", "utils/cpufeatures", "linux-raw-sys", "linux-raw-sys-09", "approx", "rand", "rand/rand_core", "rand/rand_chacha"]:
    add(f"{C}/{s}")
# From AOSP take only the transitive closure (by name) of what we use, so unrelated manifests can't break resolution.
ROOTS = ["libc", "serde", "serde_json", "smithay", "wayland-client", "wayland-protocols", "wayland-protocols-wlr", "drm", "tiny-skia",
         "ab_glyph", "jpeg-decoder", "png", "blake3", "tar", "ruzstd", "vte"]
OPTIONAL_OFF = {"winit", "x11rb", "glow", "ash", "gbm", "criterion", "bindgen", "tokio", "schemars", "arbitrary", "borsh", "rayon", "quickcheck",
                "tracing-subscriber", "clap", "image", "jni", "android_logger", "protobuf", "async-std", "sqlx", "diesel", "rusqlite"}
idx = {}
for base in (f"{B}/aci/crates", f"{B}/aci/extra_versions/crates"):
    for d in sorted(os.listdir(base)):
        try: m = tomllib.load(open(f"{base}/{d}/Cargo.toml", "rb")); idx.setdefault(m["package"]["name"], []).append(f"{base}/{d}")
        except (FileNotFoundError, NotADirectoryError): pass
seen = set(); todo = list(ROOTS)
def names_of(m):
    for t in ("dependencies", "build-dependencies"):
        for k, v in m.get(t, {}).items(): yield v.get("package", k) if isinstance(v, dict) else k
    for tt in m.get("target", {}).values(): yield from names_of(tt)
while todo:
    n = todo.pop()
    if n in seen or n in OPTIONAL_OFF: continue
    seen.add(n)
    for src in idx.get(n, []): add(src)
    for d in os.listdir(V):
        m = tomllib.load(open(f"{V}/{d}/Cargo.toml", "rb"))
        if m["package"]["name"] == n: todo += names_of(m)
print(f"vendored {len(os.listdir(V))} crates")
# Report mandatory dependencies nobody provides, so a bump fails here with a list instead of one-by-one in cargo.
have = {}
for d in os.listdir(V):
    m = tomllib.load(open(f"{V}/{d}/Cargo.toml", "rb")); have.setdefault(m["package"]["name"], []).append(m["package"]["version"])
miss = {}
for d in os.listdir(V):
    m = tomllib.load(open(f"{V}/{d}/Cargo.toml", "rb"))
    for sec in [m] + list(m.get("target", {}).values()):
        for t in ("dependencies", "build-dependencies"):
            for k, v in sec.get(t, {}).items():
                n, opt = (v.get("package", k), v.get("optional")) if isinstance(v, dict) else (k, False)
                if n not in have and not opt: miss.setdefault(n, []).append(d)
for n, w in sorted(miss.items()): print("missing (mandatory):", n, "for", ", ".join(w))
