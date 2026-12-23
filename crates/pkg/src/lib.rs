//! Atomic package manager.
//!
//! * A package (`.pkg`) is a zstd-compressed tar whose first entry is `manifest.json`; every file carries a BLAKE3 hash.
//! * Contents unpack once into `store/<name>-<version>-<hash>` and never change afterwards.
//! * A *generation* is a directory of symlinks into the store. `current` points at one generation, and switching it is a
//!   single rename(2): an interrupted install leaves the old generation active, and rollback is another rename.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Component, Path, PathBuf};

pub const ROOT: &str = "/var/lib/pkg";
pub const REPOS: &[&str] = &["/usr/share/pkg/repo", "/var/lib/pkg/repo"];
pub type R<T> = Result<T, String>;
fn io<T>(what: impl std::fmt::Display, r: std::io::Result<T>) -> R<T> { r.map_err(|e| format!("{what}: {e}")) }

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Manifest { pub name: String, pub version: String, #[serde(default)] pub summary: String, #[serde(default)] pub depends: Vec<String>, #[serde(default)] pub files: BTreeMap<String, FileEntry> }
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FileEntry { pub blake3: String, pub mode: u32 }
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IndexEntry { pub name: String, pub version: String, pub summary: String, pub depends: Vec<String>, pub file: String, pub blake3: String, pub size: u64 }
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Generation { pub id: u32, pub created: u64, pub reason: String, /** name -> store directory */ pub packages: BTreeMap<String, String> }

pub use blake3::Hasher;
pub fn hash_hex(b: &[u8], n: usize) -> String { blake3::hash(b).to_hex()[..n].to_string() }
fn valid_name(n: &str) -> bool { !n.is_empty() && n.len() < 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c)) && !n.starts_with(['.', '-']) }
/// Relative, no `..`, no absolute parts: a hostile archive must not write outside its store directory.
fn safe_path(p: &Path) -> bool { p.components().all(|c| matches!(c, Component::Normal(_))) && p.components().next().is_some() }

/// Build a package from a directory tree. `meta` needs name and version; files are discovered.
pub fn build(src: &Path, mut m: Manifest, out: &Path) -> R<PathBuf> {
    if !valid_name(&m.name) || !valid_name(&m.version) { return Err("invalid name or version".into()) }
    let mut files = vec![]; collect(src, src, &mut files)?; files.sort(); m.files.clear();
    for f in &files { let p = src.join(f); let mode = io(&f.display(), fs::metadata(&p))?.permissions().mode() & 0o755; m.files.insert(f.to_string_lossy().into_owned(), FileEntry { blake3: blake3::hash(&io(f.display(), fs::read(&p))?).to_hex().to_string(), mode }); }
    let mut t = tar::Builder::new(vec![]); let mj = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
    let mut add = |n: &str, b: &[u8], mode| { let mut h = tar::Header::new_ustar(); h.set_size(b.len() as u64); h.set_mode(mode); h.set_mtime(0); io(n, t.append_data(&mut h, n, b)) };
    add("manifest.json", &mj, 0o644)?; for f in &files { let n = f.to_string_lossy(); add(&n, &io(&n, fs::read(src.join(f)))?, m.files[&*n].mode)? }
    let z = ruzstd::encoding::compress_to_vec(&io("tar", t.into_inner())?[..], ruzstd::encoding::CompressionLevel::Fastest);
    io("output", fs::create_dir_all(out))?; let p = out.join(format!("{}-{}.pkg", m.name, m.version)); io(p.display(), fs::write(&p, z))?; Ok(p)
}
fn collect(root: &Path, d: &Path, o: &mut Vec<PathBuf>) -> R<()> { for e in io(d.display(), fs::read_dir(d))?.flatten() { let p = e.path(); let t = io(p.display(), e.file_type())?; if t.is_dir() { collect(root, &p, o)? } else if t.is_file() { o.push(p.strip_prefix(root).map_err(|e| e.to_string())?.into()) } else { return Err(format!("{}: only regular files are packaged", p.display())) } } Ok(()) }

fn unpack(b: &[u8], mut f: impl FnMut(&Path, &mut dyn Read) -> R<()>) -> R<()> {
    let z = ruzstd::decoding::StreamingDecoder::new(b).map_err(|e| format!("not a package: {e}"))?; let mut a = tar::Archive::new(z);
    for e in io("archive", a.entries())? { let mut e = io("archive", e)?; let p = io("archive", e.path())?.into_owned(); if !safe_path(&p) || !e.header().entry_type().is_file() { return Err(format!("unsafe entry in package: {}", p.display())) } f(&p, &mut e)? } Ok(())
}
pub fn read_manifest(b: &[u8]) -> R<Manifest> { let mut m = None; let r = unpack(b, |p, r| { if m.is_none() { if p != Path::new("manifest.json") { return Err("package has no leading manifest".into()) } let mut s = String::new(); io("manifest", r.take(4 << 20).read_to_string(&mut s))?; m = Some(serde_json::from_str::<Manifest>(&s).map_err(|e| format!("manifest: {e}"))?); return Err("done".into()) } Ok(()) }); match m { Some(m) if valid_name(&m.name) && valid_name(&m.version) => Ok(m), Some(_) => Err("invalid package name".into()), None => Err(r.err().unwrap_or("empty package".into())) } }

pub fn write_index(dir: &Path) -> R<usize> {
    let mut v = vec![]; let mut names: Vec<_> = io(dir.display(), fs::read_dir(dir))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pkg")).collect(); names.sort();
    for p in names { let b = io(p.display(), fs::read(&p))?; let m = read_manifest(&b)?; v.push(IndexEntry { name: m.name, version: m.version, summary: m.summary, depends: m.depends, file: p.file_name().unwrap_or_default().to_string_lossy().into(), blake3: blake3::hash(&b).to_hex().to_string(), size: b.len() as u64 }) }
    io("index", fs::write(dir.join("index.json"), serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?))?; Ok(v.len())
}

fn vercmp(a: &str, b: &str) -> std::cmp::Ordering { let k = |s: &str| s.split(['.', '-', '+', '_']).map(|p| (p.parse::<u64>().unwrap_or(0), p.to_string())).collect::<Vec<_>>(); k(a).cmp(&k(b)) }

pub struct Db { pub root: PathBuf, pub repos: Vec<PathBuf> }
impl Db {
    pub fn system() -> Db { Db { root: ROOT.into(), repos: REPOS.iter().map(PathBuf::from).collect() } }
    fn gen_dir(&self, id: u32) -> PathBuf { self.root.join("gen").join(id.to_string()) }
    pub fn generations(&self) -> Vec<Generation> { let mut v: Vec<Generation> = fs::read_dir(self.root.join("gen")).into_iter().flatten().flatten().filter_map(|e| serde_json::from_slice(&fs::read(e.path().join("generation.json")).ok()?).ok()).collect(); v.sort_by_key(|g| g.id); v }
    pub fn current(&self) -> Generation { fs::read(self.root.join("current/generation.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
    pub fn available(&self) -> Vec<(PathBuf, IndexEntry)> { self.repos.iter().filter_map(|r| Some((r, serde_json::from_slice::<Vec<IndexEntry>>(&fs::read(r.join("index.json")).ok()?).ok()?))).flat_map(|(r, v)| v.into_iter().map(move |e| (r.clone(), e))).collect() }
    pub fn search(&self, q: &str) -> Vec<IndexEntry> { let q = q.to_lowercase(); let mut v: Vec<_> = self.available().into_iter().map(|x| x.1).filter(|e| e.name.to_lowercase().contains(&q) || e.summary.to_lowercase().contains(&q)).collect(); v.sort_by(|a, b| a.name.cmp(&b.name).then(vercmp(&b.version, &a.version))); v }
    pub fn manifest(&self, store: &str) -> R<Manifest> { serde_json::from_slice(&io(store, fs::read(self.root.join("store").join(store).join("manifest.json")))?).map_err(|e| format!("{store}: {e}")) }

    /// Exclusive lock for the whole transaction; released when dropped, including on crash.
    fn lock(&self) -> R<fs::File> { use std::os::fd::AsRawFd; io(self.root.display(), fs::create_dir_all(self.root.join("store")))?; let f = io("lock", fs::File::create(self.root.join("lock")))?; if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 { return Err("another package operation is running".into()) } Ok(f) }

    /// Verify and unpack into the store. Returns (package name, store entry).
    fn add_to_store(&self, b: &[u8]) -> R<(String, String, Manifest)> {
        let m = read_manifest(b)?; let id = format!("{}-{}-{}", m.name, m.version, &blake3::hash(b).to_hex()[..12]); let fin = self.root.join("store").join(&id);
        if fin.exists() { return Ok((m.name.clone(), id, m)) }
        let tmp = self.root.join("store").join(format!(".tmp-{}", std::process::id())); let _ = fs::remove_dir_all(&tmp); io("store", fs::create_dir_all(&tmp))?;
        let mut seen = 0; let r = unpack(b, |p, r| {
            let n = p.to_string_lossy(); let dst = tmp.join(p); if let Some(d) = dst.parent() { io(&n, fs::create_dir_all(d))? }
            let mut v = vec![]; io(&n, r.read_to_end(&mut v))?; let mut mode = 0o644;
            if n != "manifest.json" { let f = m.files.get(&*n).ok_or_else(|| format!("{n} is not listed in the manifest"))?; if blake3::hash(&v).to_hex().as_str() != f.blake3 { return Err(format!("{n}: hash mismatch, package is corrupt")) } mode = f.mode & 0o755; seen += 1 }
            let mut h = io(&n, fs::File::create(&dst))?; io(&n, h.write_all(&v))?; io(&n, fs::set_permissions(&dst, fs::Permissions::from_mode(mode)))?; io(&n, h.sync_all())
        }).and_then(|_| if seen == m.files.len() { Ok(()) } else { Err("package is missing files listed in its manifest".into()) });
        if let Err(e) = r.and_then(|_| io("store", fs::rename(&tmp, &fin))) { let _ = fs::remove_dir_all(&tmp); return Err(e) }
        Ok((m.name.clone(), id, m))
    }

    fn commit(&self, packages: BTreeMap<String, String>, reason: String) -> R<Generation> {
        // Record the clean system first, so that even the first install can be rolled back.
        if self.generations().is_empty() { let d = self.gen_dir(0); io("generation", fs::create_dir_all(&d))?; let g = Generation { id: 0, created: 0, reason: "clean system".into(), packages: BTreeMap::new() }; io("generation", fs::write(d.join("generation.json"), serde_json::to_vec_pretty(&g).map_err(|e| e.to_string())?))? }
        let id = self.generations().last().map_or(1, |g| g.id + 1); let g = Generation { id, created: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()), reason, packages };
        let d = self.gen_dir(id); let tmp = self.root.join("gen").join(format!(".tmp-{id}")); let _ = fs::remove_dir_all(&tmp); io("generation", fs::create_dir_all(&tmp))?; let mut owner: BTreeMap<String, String> = BTreeMap::new();
        for (name, store) in &g.packages { for f in self.manifest(store)?.files.keys() {
            if let Some(o) = owner.insert(f.clone(), name.clone()) { let _ = fs::remove_dir_all(&tmp); return Err(format!("{f} is provided by both {o} and {name}")) }
            let l = tmp.join(f); if let Some(p) = l.parent() { io(f, fs::create_dir_all(p))? } io(f, symlink(self.root.join("store").join(store).join(f), l))? } }
        io("generation", fs::write(tmp.join("generation.json"), serde_json::to_vec_pretty(&g).map_err(|e| e.to_string())?))?; let _ = fs::remove_dir_all(&d); io("generation", fs::rename(&tmp, &d))?; self.activate(id)?; Ok(g)
    }
    /// The atomic step.
    fn activate(&self, id: u32) -> R<()> { let t = self.root.join(".current.new"); let _ = fs::remove_file(&t); io("switch", symlink(format!("gen/{id}"), &t))?; unsafe { libc::sync() }; io("switch", fs::rename(&t, self.root.join("current")))?; if let Ok(d) = fs::File::open(&self.root) { let _ = d.sync_all(); } Ok(()) }

    /// Install by name (newest in the repositories) or by path, with dependencies.
    pub fn install(&self, what: &[String]) -> R<Generation> {
        let _l = self.lock()?; let mut pk = self.current().packages; let av = self.available(); let mut todo: Vec<(String, bool)> = what.iter().map(|s| (s.clone(), true)).collect(); let mut done = vec![];
        while let Some((w, asked)) = todo.pop() {
            if done.contains(&w) || (!asked && pk.contains_key(&w)) { continue } done.push(w.clone());
            let b = if w.contains('/') || w.ends_with(".pkg") { io(&w, fs::read(&w))? } else {
                let (r, e) = av.iter().filter(|x| x.1.name == w).max_by(|a, b| vercmp(&a.1.version, &b.1.version)).ok_or_else(|| format!("no package named {w}"))?; if !safe_path(Path::new(&e.file)) { return Err("bad index entry".into()) }
                let b = io(&e.file, fs::read(r.join(&e.file)))?; if blake3::hash(&b).to_hex().as_str() != e.blake3 { return Err(format!("{}: does not match the repository index", e.file)) } b };
            let (n, id, m) = self.add_to_store(&b)?; pk.insert(n, id); todo.extend(m.depends.into_iter().map(|d| (d, false)));
        }
        self.commit(pk, format!("install {}", what.join(" ")))
    }
    pub fn remove(&self, names: &[String]) -> R<Generation> {
        let _l = self.lock()?; let mut pk = self.current().packages; for n in names { pk.remove(n).ok_or_else(|| format!("{n} is not installed"))?; }
        for (n, s) in &pk { if let Some(d) = self.manifest(s)?.depends.iter().find(|d| names.contains(d)) { return Err(format!("{n} needs {d}")) } } self.commit(pk, format!("remove {}", names.join(" ")))
    }
    pub fn rollback(&self, to: Option<u32>) -> R<u32> { let _l = self.lock()?; let c = self.current().id; let g = self.generations(); let t = match to { Some(t) => g.iter().find(|x| x.id == t), None => g.iter().rev().find(|x| x.id < c) }.ok_or("no such generation")?.id; self.activate(t)?; Ok(t) }
    /// Drop all but the newest `keep` generations (never the current one) and store entries nothing refers to.
    pub fn gc(&self, keep: usize) -> R<usize> { let _l = self.lock()?; let c = self.current().id; let g = self.generations(); let cut = g.len().saturating_sub(keep); for x in &g[..cut] { if x.id != c { io("gc", fs::remove_dir_all(self.gen_dir(x.id)))? } }
        let used: Vec<String> = self.generations().into_iter().flat_map(|g| g.packages.into_values()).collect(); let mut n = 0; for e in io("store", fs::read_dir(self.root.join("store")))?.flatten() { if !used.contains(&e.file_name().to_string_lossy().into_owned()) { io("gc", fs::remove_dir_all(e.path()))?; n += 1 } } Ok(n) }
    pub fn verify(&self) -> R<Vec<String>> { let mut bad = vec![]; for (n, s) in self.current().packages { for (f, e) in self.manifest(&s)?.files { let ok = fs::read(self.root.join("store").join(&s).join(&f)).is_ok_and(|b| blake3::hash(&b).to_hex().as_str() == e.blake3); if !ok { bad.push(format!("{n}: {f}")) } } } Ok(bad) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("pkgtest-{}-{n}", std::process::id())); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); d }
    fn mk(d: &Path, name: &str, ver: &str, dep: &[&str], file: (&str, &str)) -> PathBuf { let s = d.join("src"); let _ = fs::remove_dir_all(&s); fs::create_dir_all(s.join("bin")).unwrap(); fs::write(s.join(file.0), file.1).unwrap(); build(&s, Manifest { name: name.into(), version: ver.into(), depends: dep.iter().map(|s| s.to_string()).collect(), ..Default::default() }, &d.join("repo")).unwrap() }
    #[test] fn lifecycle() {
        let d = tmp("life"); mk(&d, "lib", "1.0", &[], ("bin/lib", "L")); mk(&d, "app", "1.9", &["lib"], ("bin/app", "one")); mk(&d, "app", "1.10", &["lib"], ("bin/app", "two")); assert_eq!(write_index(&d.join("repo")).unwrap(), 3);
        let db = Db { root: d.join("db"), repos: vec![d.join("repo")] }; let g = db.install(&["app".into()]).unwrap(); assert_eq!(g.packages.len(), 2); assert_eq!(fs::read_to_string(db.root.join("current/bin/app")).unwrap(), "two", "1.10 is newer than 1.9");
        db.install(&[d.join("repo/app-1.9.pkg").to_string_lossy().into()]).unwrap(); assert_eq!(fs::read_to_string(db.root.join("current/bin/app")).unwrap(), "one"); assert_eq!(db.rollback(None).unwrap(), 1); assert_eq!(fs::read_to_string(db.root.join("current/bin/app")).unwrap(), "two");
        assert!(db.remove(&["lib".into()]).unwrap_err().contains("needs")); db.remove(&["app".into()]).unwrap(); assert!(!db.root.join("current/bin/app").exists()); assert!(db.verify().unwrap().is_empty()); assert!(db.gc(1).unwrap() > 0); assert!(db.root.join("current/bin/lib").exists()); fs::remove_dir_all(d).unwrap();
    }
    #[test] fn corruption_and_conflicts_leave_the_system_untouched() {
        let d = tmp("bad"); let p = mk(&d, "a", "1", &[], ("bin/x", "hello hello hello")); let q = mk(&d, "b", "1", &[], ("bin/x", "other")); write_index(&d.join("repo")).unwrap(); let db = Db { root: d.join("db"), repos: vec![d.join("repo")] }; db.install(&["a".into()]).unwrap();
        assert!(db.install(&[q.to_string_lossy().into()]).unwrap_err().contains("both")); assert_eq!(db.current().id, 1);
        let mut b = fs::read(&p).unwrap(); let n = b.len(); b[n / 2] ^= 0x55; fs::write(&p, &b).unwrap(); assert!(db.install(&["a".into()]).is_err()); assert_eq!(db.current().id, 1); assert!(fs::read_dir(db.root.join("store")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".tmp")));
        fs::write(db.root.join("store").join(&db.current().packages["a"]).join("bin/x"), "evil").unwrap(); assert_eq!(db.verify().unwrap().len(), 1); fs::remove_dir_all(d).unwrap();
    }
    #[test] fn path_traversal_is_rejected() { for p in ["../x", "/etc/passwd", "a/../../b", ""] { assert!(!safe_path(Path::new(p)), "{p}") } assert!(safe_path(Path::new("bin/x"))) }
    #[test]
    fn first_install_can_be_rolled_back() {
        let d = tmp("first"); let p = mk(&d, "one", "1", &[], ("bin/one", "x")); let db = Db { root: d.join("db"), repos: vec![] };
        db.install(&[p.to_string_lossy().into_owned()]).unwrap(); assert!(d.join("db/current/bin/one").exists());
        assert_eq!(db.rollback(None).unwrap(), 0); assert!(db.current().packages.is_empty() && !d.join("db/current/bin/one").exists()); fs::remove_dir_all(d).unwrap();
    }
}
