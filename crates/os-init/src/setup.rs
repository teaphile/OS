//! One-shot system setup and teardown for PID 1.
use crate::klog;
use std::ffi::CString;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::{chown, OpenOptionsExt, PermissionsExt};
use std::path::Path;

fn c(s: &str) -> CString { CString::new(s).unwrap_or_default() }
fn mount(src: &str, dst: &str, fs: &str, flags: libc::c_ulong, data: &str) -> bool {
    let _ = fs::create_dir_all(dst);
    let ok = unsafe { libc::mount(c(src).as_ptr(), c(dst).as_ptr(), c(fs).as_ptr(), flags, c(data).as_ptr() as *const _) } == 0;
    if !ok { let e = std::io::Error::last_os_error(); if e.raw_os_error() != Some(libc::EBUSY) { klog(&format!("mount {dst}: {e}")) } }
    ok
}

pub struct Account { pub name: String, pub uid: u32, pub gid: u32, pub home: String, pub groups: Vec<u32> }
pub fn lookup_user(name: &str) -> Option<Account> {
    let pw = fs::read_to_string("/etc/passwd").ok()?;
    let l = pw.lines().find(|l| l.split(':').next() == Some(name))?; let f: Vec<&str> = l.split(':').collect();
    let gid = f.get(3)?.parse().ok()?;
    let mut groups = vec![gid];
    for g in fs::read_to_string("/etc/group").ok()?.lines() { let g: Vec<&str> = g.split(':').collect(); if g.len() == 4 && g[3].split(',').any(|m| m == name) { groups.extend(g[2].parse::<u32>().ok()) } }
    Some(Account { name: name.into(), uid: f.get(2)?.parse().ok()?, gid, home: f.get(5)?.to_string(), groups })
}
fn gid(name: &str) -> Option<u32> { fs::read_to_string("/etc/group").ok()?.lines().find_map(|l| { let mut f = l.split(':'); (f.next()? == name).then(|| f.nth(1)?.parse().ok())? }) }

/// Returns whether cgroup v2 is usable.
pub fn early() -> bool {
    let n = libc::MS_NOSUID | libc::MS_NODEV;
    mount("devpts", "/dev/pts", "devpts", libc::MS_NOSUID | libc::MS_NOEXEC, "gid=5,mode=620,ptmxmode=666");
    mount("tmpfs", "/dev/shm", "tmpfs", n, "mode=1777");
    mount("tmpfs", "/tmp", "tmpfs", n, "mode=1777,size=50%");
    let cg = mount("cgroup2", "/sys/fs/cgroup", "cgroup2", n | libc::MS_NOEXEC, "nsdelegate") && fs::write("/sys/fs/cgroup/cgroup.subtree_control", "+memory +cpu +pids").is_ok();
    if Path::new("/sys/firmware/efi/efivars").exists() { mount("efivarfs", "/sys/firmware/efi/efivars", "efivarfs", n | libc::MS_NOEXEC, ""); }
    let _ = fs::create_dir_all("/run/os");
    let host = fs::read_to_string("/etc/hostname").unwrap_or_default(); let host = host.trim();
    unsafe { libc::sethostname(host.as_ptr() as *const _, host.len()) };
    loopback();
    for (k, v) in [("vm/swappiness", "150"), ("vm/page-cluster", "0"), ("vm/vfs_cache_pressure", "60"), ("kernel/kptr_restrict", "1"), ("kernel/dmesg_restrict", "0"), ("kernel/yama/ptrace_scope", "1"),
                   ("kernel/printk", "3 4 1 3"), ("fs/protected_symlinks", "1"), ("fs/protected_hardlinks", "1"), ("net/ipv4/ping_group_range", "0 2147483647")] { let _ = fs::write(format!("/proc/sys/{k}"), v); }
    // Load the previous seed; never credited as entropy.
    if let Ok(s) = fs::read("/var/lib/random-seed") { let _ = fs::write("/dev/urandom", s); }
    match zram() { Ok(m) => klog(&m), Err(e) => klog(&format!("zram: {e}")) }
    devices();
    if let Ok(pw) = fs::read_to_string("/etc/passwd") {
        for f in pw.lines().map(|l| l.split(':').collect::<Vec<_>>()).filter(|f| f.len() > 5) {
            if let (Ok(u), Ok(g)) = (f[2].parse::<u32>(), f[3].parse::<u32>()) { if u >= 1000 && u < 60000 { let d = format!("/run/user/{u}"); let _ = fs::create_dir_all(&d); let _ = chown(&d, Some(u), Some(g)); let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o700)); } }
        }
    }
    cg
}

fn loopback() {
    unsafe {
        let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        let mut r: libc::ifreq = std::mem::zeroed(); r.ifr_name[0] = b'l' as _; r.ifr_name[1] = b'o' as _;
        r.ifr_ifru.ifru_flags = (libc::IFF_UP | libc::IFF_RUNNING) as i16; libc::ioctl(s, libc::SIOCSIFFLAGS as _, &r); libc::close(s);
    }
}

/// Without udev, /dev nodes are root-only. Hand GPU, input and audio nodes to their groups; hwctl repeats this on hotplug.
pub fn devices() {
    for (dir, g) in [("/dev/dri", "video"), ("/dev/input", "input"), ("/dev/snd", "audio")] {
        let Some(g) = gid(g) else { continue };
        for e in fs::read_dir(dir).into_iter().flatten().flatten() { let p = e.path(); if !p.is_dir() { let _ = chown(&p, None, Some(g)); let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o660)); } }
    }
    for p in ["/dev/tty0", "/dev/tty1"] { if let Some(g) = gid("video") { let _ = chown(p, None, Some(g)); let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o660)); } }
}

/// Compressed swap in RAM, half of physical memory. Writes the swap header itself, so no mkswap binary is needed.
fn zram() -> Result<String, String> {
    let e = |x: std::io::Error| x.to_string();
    let mem_kb: u64 = fs::read_to_string("/proc/meminfo").map_err(e)?.lines().find_map(|l| l.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse().ok()).ok_or("no MemTotal")?;
    let bytes = (mem_kb * 1024 / 2) & !4095;
    fs::write("/sys/block/zram0/comp_algorithm", "zstd").map_err(e)?;
    fs::write("/sys/block/zram0/disksize", bytes.to_string()).map_err(e)?;
    let mut hdr = vec![0u8; 4096];
    hdr[1024..1028].copy_from_slice(&1u32.to_le_bytes());
    hdr[1028..1032].copy_from_slice(&((bytes / 4096 - 1) as u32).to_le_bytes());
    hdr[4086..].copy_from_slice(b"SWAPSPACE2");
    let mut f = fs::OpenOptions::new().write(true).open("/dev/zram0").map_err(e)?;
    f.seek(SeekFrom::Start(0)).map_err(e)?; f.write_all(&hdr).map_err(e)?; f.sync_all().map_err(e)?; drop(f);
    const SWAP_FLAG_PREFER: i32 = 0x8000;
    if unsafe { libc::swapon(c("/dev/zram0").as_ptr(), SWAP_FLAG_PREFER | 100) } != 0 { return Err(e(std::io::Error::last_os_error())) }
    Ok(format!("zram: {} MiB zstd swap", bytes >> 20))
}

/// The desktop came up: this deployment is good, stop counting boot attempts.
pub fn boot_succeeded() {
    let p = "/run/state/deployments/pending";
    if Path::new(p).exists() { let _ = fs::remove_file(p); unsafe { libc::sync() }; klog("deployment confirmed good") }
}

/// After an installation, open the CD tray so that the next start uses the disk. The medium is still mounted, so the
/// ordinary eject call refuses; send the SCSI commands instead. Our own pages are locked in memory first.
fn eject() {
    use std::os::fd::AsRawFd;
    #[repr(C)] struct SgIo { id: i32, dir: i32, cmd_len: u8, mx_sb: u8, iov: u16, len: u32, data: usize, cmd: usize, sb: usize, timeout: u32, flags: u32, pack: i32, usr: usize, status: [u8; 4], host: u16, driver: u16, resid: i32, dur: u32, info: u32 }
    unsafe { libc::mlockall(libc::MCL_CURRENT) };
    for n in fs::read_dir("/sys/block").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("sr")) {
        let Ok(f) = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(format!("/dev/{n}")) else { klog(&format!("eject {n}: cannot open")); continue };
        for cdb in [[0x1eu8, 0, 0, 0, 0, 0], [0x1b, 0, 0, 0, 2, 0]] { // allow removal, open tray
            let mut sb = [0u8; 32]; let mut h: SgIo = unsafe { std::mem::zeroed() };
            h.id = 'S' as i32; h.dir = -1; h.cmd_len = 6; h.mx_sb = 32; h.cmd = cdb.as_ptr() as usize; h.sb = sb.as_mut_ptr() as usize; h.timeout = 5000;
            let r = unsafe { libc::ioctl(f.as_raw_fd(), 0x2285 as _, &mut h) };
            if r != 0 || h.info & 1 != 0 { klog(&format!("eject {n}: {} status {:?} host {} sense {:02x?}", std::io::Error::last_os_error(), h.status, h.host, &sb[..14])) }
        }
    }
}

pub fn finish(how: libc::c_int) -> ! {
    let mut seed = [0u8; 512];
    if unsafe { libc::getrandom(seed.as_mut_ptr() as *mut _, 512, 0) } == 512 && fs::write("/var/lib/random-seed", seed).is_ok() { let _ = fs::set_permissions("/var/lib/random-seed", fs::Permissions::from_mode(0o600)); }
    unsafe {
        libc::kill(-1, libc::SIGKILL); // stragglers outside any service
        std::thread::sleep(std::time::Duration::from_millis(50));
        while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
        libc::sync();
        libc::swapoff(c("/dev/zram0").as_ptr());
        // Innermost first; the state filesystem must end up read-only or cleanly unmounted.
        for m in ["/home", "/var", "/tmp"] { libc::umount2(c(m).as_ptr(), libc::MNT_DETACH); }
        libc::mount(std::ptr::null(), c("/").as_ptr(), std::ptr::null(), libc::MS_REMOUNT | libc::MS_RDONLY, std::ptr::null());
        if libc::mount(std::ptr::null(), c("/run/state").as_ptr(), std::ptr::null(), libc::MS_REMOUNT | libc::MS_RDONLY, std::ptr::null()) != 0 && Path::new("/run/state").exists() { klog("state filesystem still busy at shutdown"); }
        libc::sync();
        if Path::new("/run/installed").exists() { eject(); std::thread::sleep(std::time::Duration::from_secs(1)) /* let the tray move */ }
        klog(if how == libc::RB_POWER_OFF { "power off" } else { "restart" });
        libc::reboot(how);
    }
    loop { std::thread::sleep(std::time::Duration::from_secs(1)) }
}
