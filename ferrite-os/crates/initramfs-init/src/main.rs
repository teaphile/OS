//! Early userspace: find the root image, build the overlay, hand over to os-init. Static, no dependencies beyond libc.
//!
//! Cmdline: root=live | root=LABEL=<l> | root=/dev/x   deployment=<id>   recovery   quiet
use std::ffi::CString;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ISO_LABEL: &str = "OS_LIVE";
const MAX_TRIES: u32 = 3;
type R<T> = Result<T, String>;

fn c(s: &str) -> CString { CString::new(s).unwrap_or_default() }
fn log(m: &str) {
    if let Ok(mut k) = fs::OpenOptions::new().write(true).open("/dev/kmsg") { let _ = k.write_all(format!("<5>initramfs: {m}\n").as_bytes()); }
}
fn mount(src: &str, dst: &str, fs: &str, flags: libc::c_ulong, data: &str) -> R<()> {
    let _ = fs::create_dir_all(dst);
    let r = unsafe { libc::mount(c(src).as_ptr(), c(dst).as_ptr(), c(fs).as_ptr(), flags, c(data).as_ptr() as *const _) };
    if r == 0 { Ok(()) } else { Err(format!("mount {src} on {dst} ({fs}): {}", std::io::Error::last_os_error())) }
}

/// Filesystem type and label, read straight from the superblock.
fn identify(dev: &Path) -> Option<(&'static str, String)> {
    let mut f = fs::File::open(dev).ok()?;
    let mut rd = |off: u64, n: usize| { let mut b = vec![0; n]; f.seek(SeekFrom::Start(off)).ok()?; f.read_exact(&mut b).ok()?; Some(b) };
    let txt = |b: &[u8]| String::from_utf8_lossy(b).trim_matches(|c: char| c == '\0' || c == ' ').to_string();
    if let Some(b) = rd(1024, 0x90) { if b[0x38..0x3a] == [0x53, 0xEF] { return Some(("ext4", txt(&b[0x78..0x88]))) } }
    if let Some(b) = rd(0x8000, 72) { if &b[1..6] == b"CD001" { return Some(("iso9660", txt(&b[40..72]))) } }
    if let Some(b) = rd(0x10040, 8) { if &b == b"_BHRfS_M" { return Some(("btrfs", txt(&rd(0x1012b, 256)?))) } }
    None
}

fn find_root(want: &str) -> R<(PathBuf, &'static str)> {
    let t = Instant::now();
    loop {
        if let Ok(rd) = fs::read_dir("/sys/class/block") {
            // Partitions sort after their disk, and an isohybrid stick exposes the same label on both: prefer the disk.
            let mut names: Vec<_> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with("loop") && !n.starts_with("zram")).collect();
            names.sort();
            for n in names {
                let dev = Path::new("/dev").join(&n);
                if let Some(d) = want.strip_prefix("/dev/") { if d == n { if let Some((fs, _)) = identify(&dev) { return Ok((dev, fs)) } } continue }
                if let Some((fs, label)) = identify(&dev) { if label == want { return Ok((dev, fs)) } }
            }
        }
        if t.elapsed() > Duration::from_secs(20) { return Err(format!("no filesystem labelled '{want}' appeared within 20 s")) }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Attach a file to a free loop device, read-only.
fn loop_attach(img: &Path) -> R<String> {
    #[repr(C)] struct LoopInfo64 { dev: u64, ino: u64, rdev: u64, offset: u64, sizelimit: u64, number: u32, enc: u32, enc_key: u32, flags: u32, file: [u8; 64], crypt: [u8; 64], key: [u8; 32], init: [u64; 2] }
    #[repr(C)] struct LoopConfig { fd: u32, block_size: u32, info: LoopInfo64, reserved: [u64; 8] }
    const LOOP_CONFIGURE: i32 = 0x4C0A; const LOOP_CTL_GET_FREE: i32 = 0x4C82;
    let e = |w: &str| format!("{w}: {}", std::io::Error::last_os_error());
    let f = fs::File::open(img).map_err(|x| format!("{}: {x}", img.display()))?;
    let ctl = fs::OpenOptions::new().read(true).write(true).open("/dev/loop-control").map_err(|x| x.to_string())?;
    let n = unsafe { libc::ioctl(ctl.as_raw_fd(), LOOP_CTL_GET_FREE) };
    if n < 0 { return Err(e("no free loop device")) }
    let dev = format!("/dev/loop{n}");
    let l = fs::File::open(&dev).map_err(|x| x.to_string())?;
    let mut cfg: LoopConfig = unsafe { std::mem::zeroed() };
    cfg.fd = f.as_raw_fd() as u32; cfg.block_size = 4096;
    cfg.info.flags = 1 /* RO */ | 4 /* AUTOCLEAR */;
    if unsafe { libc::ioctl(l.as_raw_fd(), LOOP_CONFIGURE, &cfg) } != 0 { return Err(e("LOOP_CONFIGURE")) }
    std::mem::forget(l); // keep it alive until the mount below holds a reference
    Ok(dev)
}

/// Pick the deployment to boot. A freshly staged one gets MAX_TRIES attempts to reach the desktop, then we fall back.
fn choose_deployment(state: &Path, forced: Option<&str>) -> R<String> {
    let d = state.join("deployments");
    let read = |n: &str| fs::read_link(d.join(n)).ok().map(|p| p.to_string_lossy().into_owned());
    let exists = |id: &str| d.join(id).join("root.squashfs").exists();
    let forced = forced.map(|f| if f == "previous" { read("previous").unwrap_or_default() } else { f.to_string() });
    if let Some(f) = &forced { if exists(f) { return Ok(f.clone()) } log(&format!("requested deployment {f} not found")) }
    let cur = read("current").ok_or("no current deployment")?;
    let pending = d.join("pending");
    if let Ok(p) = fs::read_to_string(&pending) {
        let tries: u32 = p.trim().parse().unwrap_or(0) + 1;
        if tries > MAX_TRIES || !exists(&cur) {
            if let Some(prev) = read("previous").filter(|p| exists(p)) {
                log(&format!("deployment {cur} failed {MAX_TRIES} boots, rolling back to {prev}"));
                let tmp = d.join(".swap"); let _ = fs::remove_file(&tmp);
                std::os::unix::fs::symlink(&prev, &tmp).and_then(|_| fs::rename(&tmp, d.join("current"))).map_err(|e| e.to_string())?;
                let _ = fs::write(d.join("auto-rollback"), &cur); let _ = fs::remove_file(&pending);
                unsafe { libc::sync() };
                return Ok(prev);
            }
        }
        let _ = fs::write(&pending, tries.to_string()); unsafe { libc::sync() };
    }
    if exists(&cur) { Ok(cur) } else { Err(format!("deployment {cur} has no root image")) }
}

fn build_root(cmd: &[String]) -> R<()> {
    let get = |k: &str| cmd.iter().find_map(|a| a.strip_prefix(k));
    let root = get("root=").unwrap_or("live");
    let want = if root == "live" { ISO_LABEL } else { root.strip_prefix("LABEL=").unwrap_or(root) };
    let (dev, fstype) = find_root(want)?;
    log(&format!("root on {} ({fstype})", dev.display()));
    let dev = dev.to_string_lossy();
    let ro = libc::MS_RDONLY;
    if fstype == "iso9660" {
        mount(&dev, "/run/media", fstype, ro, "")?;
        let l = loop_attach(Path::new("/run/media/live/root.squashfs"))?;
        mount(&l, "/run/base", "squashfs", ro, "")?;
        mount("tmpfs", "/run/rw", "tmpfs", 0, "size=60%,mode=755")?;
        for d in ["upper", "work"] { fs::create_dir_all(format!("/run/rw/{d}")).map_err(|e| e.to_string())? }
        return mount("overlay", "/new", "overlay", 0, "lowerdir=/run/base,upperdir=/run/rw/upper,workdir=/run/rw/work");
    }
    mount(&dev, "/run/state", fstype, libc::MS_NOATIME, "")?;
    let id = choose_deployment(Path::new("/run/state"), get("deployment="))?;
    log(&format!("booting deployment {id}"));
    let dep = format!("/run/state/deployments/{id}");
    let l = loop_attach(Path::new(&format!("{dep}/root.squashfs")))?;
    mount(&l, "/run/base", "squashfs", ro, "")?;
    // System edits (/etc, /usr) belong to the deployment and roll back with it; /home and /var are shared.
    for d in ["upper", "work"] { fs::create_dir_all(format!("{dep}/{d}")).map_err(|e| e.to_string())? }
    mount("overlay", "/new", "overlay", libc::MS_NOATIME, &format!("lowerdir=/run/base,upperdir={dep}/upper,workdir={dep}/work"))?;
    for d in ["home", "var"] {
        let shared = format!("/run/state/{d}");
        if !Path::new(&shared).exists() { copy_tree(Path::new(&format!("/run/base/{d}")), Path::new(&shared))? }
        mount(&shared, &format!("/new/{d}"), "", libc::MS_BIND, "")?;
    }
    let _ = fs::write("/run/deployment", &id);
    Ok(())
}

/// First-boot seeding of shared directories, preserving mode and owner.
fn copy_tree(src: &Path, dst: &Path) -> R<()> {
    use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
    let e = |x: std::io::Error| format!("seeding {}: {x}", dst.display());
    let m = fs::symlink_metadata(src).map_err(e)?;
    if m.is_symlink() { return std::os::unix::fs::symlink(fs::read_link(src).map_err(e)?, dst).map_err(e) }
    if m.is_dir() { fs::create_dir_all(dst).map_err(e)?; for x in fs::read_dir(src).map_err(e)?.flatten() { copy_tree(&x.path(), &dst.join(x.file_name()))? } }
    else { fs::copy(src, dst).map_err(e)?; }
    chown(dst, Some(m.uid()), Some(m.gid())).map_err(e)?;
    fs::set_permissions(dst, fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(e)
}

/// Free the initramfs: its pages would otherwise stay resident forever.
fn wipe(dir: &str, dev: u64) {
    use std::os::unix::fs::MetadataExt;
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path(); let Ok(m) = fs::symlink_metadata(&p) else { continue };
        if m.dev() != dev { continue }
        if m.is_dir() { wipe(&p.to_string_lossy(), dev); let _ = fs::remove_dir(&p); } else { let _ = fs::remove_file(&p); }
    }
}

fn switch_root() -> R<()> {
    use std::os::unix::fs::MetadataExt;
    for m in ["dev", "proc", "sys", "run"] { mount(&format!("/{m}"), &format!("/new/{m}"), "", libc::MS_MOVE, "")? }
    let init = ["/usr/lib/os/os-init", "/sbin/init", "/bin/sh"].into_iter().find(|p| Path::new(&format!("/new{p}")).exists()).ok_or("no init in root image")?;
    let rootdev = fs::metadata("/").map_err(|e| e.to_string())?.dev();
    std::env::set_current_dir("/new").map_err(|e| e.to_string())?;
    wipe("/", rootdev);
    unsafe {
        if libc::mount(c(".").as_ptr(), c("/").as_ptr(), std::ptr::null(), libc::MS_MOVE, std::ptr::null()) != 0 { return Err("move root failed".into()) }
        if libc::chroot(c(".").as_ptr()) != 0 { return Err("chroot failed".into()) }
        libc::chdir(c("/").as_ptr());
    }
    Err(format!("exec {init}: {}", std::process::Command::new(init).env("PATH", "/usr/bin").exec()))
}

fn recovery(why: &str) -> ! {
    log(&format!("RECOVERY: {why}"));
    println!("\n\x1b[1;33m*** Recovery shell ***\x1b[0m\n{why}\nFix the problem, then `reboot -f`. `exit` retries the boot.\n");
    let _ = std::process::Command::new("/bin/rsh").arg0("sh").status();
    let _ = std::process::Command::new("/init").exec();
    loop { std::thread::sleep(Duration::from_secs(60)) }
}

fn main() {
    for (s, d, f, o) in [("devtmpfs", "/dev", "devtmpfs", "mode=755"), ("proc", "/proc", "proc", ""), ("sysfs", "/sys", "sysfs", ""), ("tmpfs", "/run", "tmpfs", "mode=755")] {
        if let Err(e) = mount(s, d, f, libc::MS_NOSUID, o) { if !e.contains("busy") { eprintln!("{e}") } }
    }
    let cmd: Vec<String> = fs::read_to_string("/proc/cmdline").unwrap_or_default().split_whitespace().map(String::from).collect();
    if cmd.iter().any(|a| a == "recovery") { recovery("requested on the kernel command line") }
    if let Err(e) = build_root(&cmd).and_then(|_| switch_root()) { recovery(&e) }
}
