//! Installs the running live system on a disk: GPT, BIOS boot partition, FAT32 ESP, ext4 state partition, one deployment.
//! Only ever writes to the disk it was given, after checking that nothing on it is in use.
use common_ipc::*;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
type R<T> = Result<T, String>;
const MIB: u64 = 1 << 20;
const ESP_MIB: u64 = 260;
pub const MIN_BYTES: u64 = 2000 * MIB;
const MEDIA: &str = "/run/media";
const TARGET: &str = "/run/install";

fn e<T, E: std::fmt::Display>(w: &str, r: Result<T, E>) -> R<T> { r.map_err(|x| format!("{w}: {x}")) }
fn rd(p: PathBuf) -> String { fs::read_to_string(p).unwrap_or_default().trim().to_string() }
fn say(pct: u32, s: &str) { println!("{pct}% {s}"); let _ = std::io::stdout().flush(); }

/// Every disk, with the reason it cannot be used, if any.
pub fn disks() -> Vec<InstallTarget> {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut v = vec![];
    for x in fs::read_dir("/sys/block").into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().into_owned();
        if ["loop", "ram", "zram", "sr", "fd", "dm-", "md"].iter().any(|p| n.starts_with(p)) || n.contains("boot") || n.contains("rpmb") { continue }
        let d = x.path(); let size = rd(d.join("size")).parse::<u64>().unwrap_or(0) * 512;
        if size == 0 { continue }
        let used = mounts.lines().any(|l| l.split(' ').next().and_then(|s| s.strip_prefix("/dev/")).is_some_and(|m| m == n || d.join(m).exists()));
        let why = if used { Some("in use by this session") } else if rd(d.join("ro")) == "1" { Some("read-only") } else if size < MIN_BYTES { Some("too small, 2 GB is needed") } else { None };
        let model = [d.join("device/vendor"), d.join("device/model")].map(rd).into_iter().filter(|s| !s.is_empty() && s != "ATA" && !s.starts_with("0x")).collect::<Vec<_>>().join(" ");
        v.push(InstallTarget { dev: format!("/dev/{n}"), model: if model.is_empty() { "Virtual disk".into() } else { model }, bytes: size, removable: rd(d.join("removable")) == "1", blocked: why.map(String::from), installed: installed(&d) });
    }
    v.sort_by(|a, b| a.dev.cmp(&b.dev)); v
}

/// Does the third partition hold a state file system made by this installer? Needs root; says no otherwise.
fn installed(d: &Path) -> bool {
    fs::read_dir(d).into_iter().flatten().flatten().filter(|p| rd(p.path().join("partition")) == "3").any(|p| { let mut b = [0u8; 2048];
        File::open(Path::new("/dev").join(p.file_name())).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b[1024 + 56..1024 + 58] == [0x53, 0xef] && b[1024 + 120..].starts_with(b"OS_") })
}
pub fn crc32(b: &[u8]) -> u32 { !b.iter().fold(!0u32, |mut c, x| { c ^= *x as u32; for _ in 0..8 { c = if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 } } c }) }
fn uuid() -> [u8; 16] { let mut b = [0u8; 16]; unsafe { libc::getrandom(b.as_mut_ptr() as *mut _, 16, 0) }; b[7] = b[7] & 0x0f | 0x40; b[8] = b[8] & 0x3f | 0x80; b }
/// GUID text to its on-disk mixed-endian form.
fn guid(s: &str) -> [u8; 16] { let h: Vec<u8> = s.bytes().filter(|c| *c != b'-').collect(); let mut b = [0u8; 16]; for i in 0..16 { b[i] = u8::from_str_radix(std::str::from_utf8(&h[i * 2..i * 2 + 2]).unwrap_or("0"), 16).unwrap_or(0) } b[..4].reverse(); b[4..6].reverse(); b[6..8].reverse(); b }
/// (first, last) sector of each partition: BIOS boot, ESP, state.
pub fn layout(sectors: u64) -> [(u64, u64); 3] { let a = 2048; let esp = a * 2; let st = esp + ESP_MIB * a; [(a, a * 2 - 1), (esp, st - 1), (st, (sectors - a) / a * a - 1)] }
/// Protective MBR plus primary table, and the backup table with its byte offset.
pub fn gpt(sectors: u64) -> (Vec<u8>, Vec<u8>, u64) {
    let types = ["21686148-6449-6E6F-744E-656564454649", "C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "0FC63DAF-8483-4772-8E79-3D69D8477DE4"];
    let mut tab = vec![0u8; 128 * 128];
    for (i, ((a, z), (t, n))) in layout(sectors).into_iter().zip(types.iter().zip(["biosboot", "ESP", "state"])).enumerate() {
        let p = &mut tab[i * 128..(i + 1) * 128]; p[..16].copy_from_slice(&guid(t)); p[16..32].copy_from_slice(&uuid()); p[32..40].copy_from_slice(&a.to_le_bytes()); p[40..48].copy_from_slice(&z.to_le_bytes());
        for (j, c) in n.encode_utf16().enumerate() { p[56 + j * 2..58 + j * 2].copy_from_slice(&c.to_le_bytes()) }
    }
    let id = uuid();
    let head = |me: u64, alt: u64, t: u64| { let mut h = vec![0u8; 512]; h[..8].copy_from_slice(b"EFI PART"); h[8..12].copy_from_slice(&0x10000u32.to_le_bytes()); h[12] = 92;
        for (o, v) in [(24, me), (32, alt), (40, 34), (48, sectors - 34), (72, t)] { h[o..o + 8].copy_from_slice(&v.to_le_bytes()) }
        h[56..72].copy_from_slice(&id); h[80] = 128; h[84] = 128; h[88..92].copy_from_slice(&crc32(&tab).to_le_bytes()); let c = crc32(&h[..92]); h[16..20].copy_from_slice(&c.to_le_bytes()); h };
    let mut a = vec![0u8; 512]; a[446..458].copy_from_slice(&[0, 0, 2, 0, 0xee, 0xff, 0xff, 0xff, 1, 0, 0, 0]); a[458..462].copy_from_slice(&((sectors - 1).min(0xffff_ffff) as u32).to_le_bytes()); a[510] = 0x55; a[511] = 0xaa;
    a.extend(head(1, sectors - 1, 2)); a.extend(&tab); let mut b = tab.clone(); b.extend(head(sectors - 1, 1, sectors - 33)); (a, b, (sectors - 33) * 512)
}
/// The non-zero sectors of an empty FAT32 volume, as (sector, data), and how many leading sectors must be zeroed first.
pub fn fat32(sectors: u32, hidden: u32, serial: u32) -> (u32, Vec<(u32, Vec<u8>)>) {
    let res = 32u32; let fatsz = (sectors as u64 * 4).div_ceil(512 + 8) as u32 + 1; let clusters = sectors - res - 2 * fatsz;
    let mut bs = vec![0u8; 512]; bs[..11].copy_from_slice(b"\xeb\x58\x90MSWIN4.1"); bs[11..13].copy_from_slice(&512u16.to_le_bytes()); bs[13] = 1; bs[14..16].copy_from_slice(&(res as u16).to_le_bytes()); bs[16] = 2; bs[21] = 0xf8; bs[24] = 63; bs[26] = 255;
    bs[28..32].copy_from_slice(&hidden.to_le_bytes()); bs[32..36].copy_from_slice(&sectors.to_le_bytes()); bs[36..40].copy_from_slice(&fatsz.to_le_bytes()); bs[44] = 2; bs[48] = 1; bs[50] = 6; bs[64] = 0x80; bs[66] = 0x29; bs[67..71].copy_from_slice(&serial.to_le_bytes()); bs[71..90].copy_from_slice(b"ESP        FAT32   "); bs[510] = 0x55; bs[511] = 0xaa;
    let mut inf = vec![0u8; 512]; inf[..4].copy_from_slice(b"RRaA"); inf[484..488].copy_from_slice(b"rrAa"); inf[488..492].copy_from_slice(&(clusters - 1).to_le_bytes()); inf[492..496].copy_from_slice(&3u32.to_le_bytes()); inf[510] = 0x55; inf[511] = 0xaa;
    let mut f = vec![0u8; 512]; for (i, v) in [0x0fff_fff8u32, 0x0fff_ffff, 0x0fff_ffff].iter().enumerate() { f[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes()) }
    let mut root = vec![0u8; 512]; root[..11].copy_from_slice(b"ESP        "); root[11] = 8;
    (res + 2 * fatsz + 1, vec![(0, bs.clone()), (1, inf.clone()), (6, bs), (7, inf), (res, f.clone()), (res + fatsz, f), (res + 2 * fatsz, root)])
}

fn mount(src: &str, dst: &str, ty: &str, fl: libc::c_ulong) -> R<()> {
    e(dst, fs::create_dir_all(dst))?; let c = |s: &str| std::ffi::CString::new(s).map_err(|x| x.to_string());
    if unsafe { libc::mount(c(src)?.as_ptr(), c(dst)?.as_ptr(), c(ty)?.as_ptr(), fl, std::ptr::null()) } != 0 { return Err(format!("mount {src}: {}", std::io::Error::last_os_error())) } Ok(())
}
fn umount(p: &str) -> R<()> { let c = std::ffi::CString::new(p).map_err(|x| x.to_string())?; if unsafe { libc::umount(c.as_ptr()) } != 0 { return Err(format!("unmount {p}: {}", std::io::Error::last_os_error())) } Ok(()) }
fn run(p: &str, a: &[&str]) -> R<()> { let o = e(p, std::process::Command::new(p).args(a).output())?; if o.status.success() { Ok(()) } else { Err(format!("{p}: {}", String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("failed"))) } }
fn hash(p: &Path, from: u32, to: u32, what: &str) -> R<String> {
    let mut f = e("read", File::open(p))?; let n = e("read", f.metadata())?.len().max(1); let mut h = pkg::Hasher::new(); let mut b = vec![0u8; 1 << 20]; let (mut k, mut last) = (0, from);
    loop { let r = e("read", f.read(&mut b))?; if r == 0 { break } h.update(&b[..r]); k += r as u64; let p = from + ((to - from) as u64 * k / n) as u32; if p > last { last = p; say(p, what) } } Ok(h.finalize().to_hex()[..].to_string())
}
/// Undo mounts whatever happens.
struct Clean; impl Drop for Clean { fn drop(&mut self) { for p in ["esp", "state"] { let _ = umount(&format!("{TARGET}/{p}")); } } }

pub fn install(dev: &str, password: &str) -> R<()> {
    if unsafe { libc::getuid() } != 0 { return Err("installing needs root: sudo osctl install DISK".into()) }
    if Path::new("/run/deployment").exists() || !Path::new(MEDIA).join("live/root.squashfs").exists() { return Err("start the computer from the live medium to install".into()) }
    if password.chars().count() < 4 { return Err("the password needs at least 4 characters".into()) }
    let t = disks().into_iter().find(|d| d.dev == dev).ok_or(format!("{dev} is not a disk; see osctl disks"))?;
    if let Some(w) = t.blocked { return Err(format!("{dev} cannot be used: {w}")) }
    say(1, "Preparing the disk");
    let mut d = e(dev, OpenOptions::new().read(true).write(true).custom_flags(libc::O_EXCL).open(dev))?;
    let sectors = t.bytes / 512; let (a, b, off) = gpt(sectors); let zero = vec![0u8; MIB as usize];
    for o in [0, t.bytes - MIB] { e(dev, d.seek(SeekFrom::Start(o)).and_then(|_| d.write_all(&zero)))? }
    e(dev, d.write_all(&[]).and_then(|_| d.seek(SeekFrom::Start(0))).and_then(|_| d.write_all(&a)).and_then(|_| d.seek(SeekFrom::Start(off))).and_then(|_| d.write_all(&b)).and_then(|_| d.sync_all()))?;
    const BLKRRPART: libc::c_int = 0x125f; let mut ok = false;
    for _ in 0..20 { if unsafe { libc::ioctl(d.as_raw_fd(), BLKRRPART as _) } == 0 { ok = true; break } std::thread::sleep(std::time::Duration::from_millis(100)) } if !ok { return Err(format!("{dev}: the kernel did not accept the new partitions: {}", std::io::Error::last_os_error())) }
    drop(d);
    let part = |n: u32| -> R<String> { let base = Path::new("/sys/block").join(&dev[5..]); for _ in 0..50 { for x in fs::read_dir(&base).into_iter().flatten().flatten() { if rd(x.path().join("partition")) == n.to_string() { let p = format!("/dev/{}", x.file_name().to_string_lossy()); if Path::new(&p).exists() { return Ok(p) } } } std::thread::sleep(std::time::Duration::from_millis(100)) } Err(format!("partition {n} did not appear")) };
    let (esp, state) = (part(2)?, part(3)?); let _c = Clean;

    say(5, "Creating the boot partition");
    let l = layout(sectors)[1]; let n = (l.1 - l.0 + 1) as u32; let (z, secs) = fat32(n, l.0 as u32, u32::from_le_bytes(uuid()[..4].try_into().unwrap_or_default()));
    { let mut f = e(&esp, OpenOptions::new().write(true).open(&esp))?; let mut left = z as usize * 512; while left > 0 { let k = left.min(zero.len()); e(&esp, f.write_all(&zero[..k]))?; left -= k } for (s, b) in secs { e(&esp, f.seek(SeekFrom::Start(s as u64 * 512)).and_then(|_| f.write_all(&b)))? } e(&esp, f.sync_all())? }
    let id = uuid(); let label = format!("OS_{:02X}{:02X}{:02X}{:02X}", id[0], id[1], id[2], id[3]);
    let ed = format!("{TARGET}/esp"); mount(&esp, &ed, "vfat", 0)?;
    for f in ["boot/vmlinuz", "boot/initrd.img", "boot/limine/limine-bios.sys", "EFI/BOOT/BOOTX64.EFI", "EFI/BOOT/BOOTIA32.EFI"] { let to = Path::new(&ed).join(f); if let Some(p) = to.parent() { e(f, fs::create_dir_all(p))? } e(f, fs::copy(Path::new(MEDIA).join(f), &to))?; }
    // Keep debugging options that this session was started with (the test images rely on it).
    let cmd = fs::read_to_string("/proc/cmdline").unwrap_or_default(); let extra: Vec<&str> = cmd.split_whitespace().filter(|a| a.starts_with("os.debug") || a.starts_with("console=")).collect();
    let conf = e("limine-disk.conf", fs::read_to_string("/usr/share/os/limine-disk.conf"))?.replace("@LABEL@", &label).replace("@EXTRA@", &extra.join(" "));
    e("limine.conf", fs::write(format!("{ed}/boot/limine/limine.conf"), conf))?; umount(&ed)?;

    say(10, "Creating the system partition");
    run("/usr/lib/os/mke2fs", &["-q", "-F", "-t", "ext4", "-L", &label, "-O", "64bit,metadata_csum,extent,has_journal,dir_index,filetype,sparse_super,large_file,huge_file,flex_bg,extra_isize", "-I", "256", &state])?;
    let sd = format!("{TARGET}/state"); mount(&state, &sd, "ext4", libc::MS_NOATIME)?;
    let src = Path::new(MEDIA).join("live/root.squashfs"); let want = hash(&src, 15, 35, "Checking the installation medium")?;
    let ver = os_release("VERSION_ID").unwrap_or("0".into()); let dep = format!("{ver}-{}", &want[..8]); let dd = Path::new(&sd).join("deployments").join(&dep); let etc = dd.join("upper/etc");
    e("deployment", fs::create_dir_all(&etc))?; for p in [dd.join("upper"), etc.clone()] { e("deployment", fs::set_permissions(p, fs::Permissions::from_mode(0o755)))? }
    { let mut i = e("read", File::open(&src))?; let mut o = e("write", File::create(dd.join("root.squashfs")))?; let n = e("read", i.metadata())?.len().max(1); let mut b = vec![0u8; 1 << 20]; let (mut k, mut last) = (0u64, 35);
      loop { let r = e("read", i.read(&mut b))?; if r == 0 { break } e("write", o.write_all(&b[..r]))?; k += r as u64; let p = 35 + (40 * k / n) as u32; if p > last { last = p; say(p, "Copying the system") } } e("write", o.sync_all())? }
    e("password", crate::set_password(Path::new("/etc/shadow"), &etc.join("shadow"), "user", password))?;
    e("deployment", std::os::unix::fs::symlink(&dep, Path::new(&sd).join("deployments/current")))?; umount(&sd)?;

    say(80, "Installing the boot loader");
    run("/usr/lib/os/limine", &["bios-install", dev, "1"])?; unsafe { libc::sync() };

    // Unmounting dropped the cached copies, so this reads what is really on the disk.
    mount(&state, &sd, "ext4", libc::MS_RDONLY)?; let got = hash(&Path::new(&sd).join("deployments/current/root.squashfs"), 82, 98, "Checking the installed copy")?; umount(&sd)?;
    if got != want { return Err("the installed copy does not match the medium; the disk may be faulty".into()) }
    let _ = fs::write("/run/installed", dev); say(100, "Finished"); Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tables() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(guid("C12A7328-F81F-11D2-BA4B-00A0C93EC93B"), [0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b]);
        for s in [MIN_BYTES / 512, 16_777_216, 16_777_217, 8_000_000_000] {
            let l = layout(s); assert!(l[0].1 < l[1].0 && l[1].1 < l[2].0 && l[2].1 < s - 34 && l.iter().all(|p| p.0 % 2048 == 0 && p.1 > p.0));
            let (a, b, o) = gpt(s); assert_eq!((a.len(), b.len()), (34 * 512, 33 * 512)); assert_eq!(o + b.len() as u64, s * 512);
            for h in [&a[512..1024], &b[32 * 512..]] { let mut x = h[..92].to_vec(); let c = x[16..20].to_vec(); x[16..20].fill(0); assert_eq!(crc32(&x).to_le_bytes().to_vec(), c); }
        }
    }
    #[test]
    fn fat_is_fat32() {
        let n = (ESP_MIB * 2048) as u32; let (z, s) = fat32(n, 4096, 7); let fatsz = u32::from_le_bytes(s[0].1[36..40].try_into().unwrap());
        let clusters = n - 32 - 2 * fatsz; assert!(clusters > 65_525 && clusters + 2 <= fatsz * 128); assert_eq!(z, 32 + 2 * fatsz + 1); assert!(s.iter().all(|x| x.1.len() == 512));
    }
}
