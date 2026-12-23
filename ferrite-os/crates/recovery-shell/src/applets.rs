//! Essential tools. Small, predictable subsets of their GNU namesakes.
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const NAMES: &[&str] = &["ls", "cat", "echo", "cp", "mv", "rm", "mkdir", "rmdir", "ln", "touch", "chmod", "chown", "pwd", "head", "tail", "wc", "grep", "sort", "uniq", "find", "du", "df", "ps",
    "kill", "free", "uptime", "uname", "dmesg", "mount", "umount", "sleep", "env", "date", "id", "clear", "true", "false", "sync", "lsblk", "reboot", "poweroff", "hexdump", "readlink", "basename", "dirname", "tee", "seq", "test", "which", "stat", "swapon"];
type R = io::Result<i32>;

pub fn run(n: &str, a: &[String]) -> i32 {
    let r = match n {
        "ls" => ls(a), "cat" => each_file(a, |f| { io::copy(f, &mut io::stdout().lock())?; Ok(()) }), "cp" => cp(a), "mv" => mv(a), "rm" => rm(a), "find" => find(a), "ps" => ps(), "df" => df(a), "du" => du(a), "grep" => grep(a), "mount" => mount(a),
        "echo" => { let (nl, a) = if a.first().is_some_and(|x| x == "-n") { ("", &a[1..]) } else { ("\n", a) }; print!("{}{nl}", a.join(" ")); Ok(0) }
        "mkdir" => paths(a, |p| if a.iter().any(|x| x == "-p") { fs::create_dir_all(p) } else { fs::create_dir(p) }),
        "rmdir" => paths(a, |p| fs::remove_dir(p)),
        "touch" => paths(a, |p| { let f = fs::OpenOptions::new().create(true).append(true).open(p)?; f.set_modified(std::time::SystemTime::now()) }),
        "ln" => { let p = pos(a); if p.len() != 2 { return usage("ln [-s] TARGET LINK") } let d = into_dir(p[1], p[0]); if a.iter().any(|x| x == "-s" || x == "-sf") { if a.iter().any(|x| x.contains('f')) { let _ = fs::remove_file(&d); } std::os::unix::fs::symlink(p[0], d) } else { fs::hard_link(p[0], d) }.map(|_| 0) }
        "chmod" => { let Some(m) = a.first().and_then(|m| u32::from_str_radix(m, 8).ok()) else { return usage("chmod OCTAL FILE...") }; paths(&a[1..], |p| fs::set_permissions(p, fs::Permissions::from_mode(m))) }
        "chown" => { let Some((u, g)) = a.first().map(|s| s.split_once(':').unwrap_or((s, ""))) else { return usage("chown UID[:GID] FILE...") }; let (u, g) = (u.parse().ok(), g.parse().ok()); paths(&a[1..], |p| std::os::unix::fs::chown(p, u, g)) }
        "pwd" => std::env::current_dir().map(|p| { println!("{}", p.display()); 0 }),
        "head" | "tail" => head_tail(n == "head", a),
        "wc" => { let (mut l, mut w, mut c) = (0, 0, 0); let r = each_file(a, |f| { let mut v = vec![]; f.read_to_end(&mut v)?; l += v.iter().filter(|b| **b == b'\n').count(); w += String::from_utf8_lossy(&v).split_whitespace().count(); c += v.len(); Ok(()) });
            if a.iter().any(|x| x == "-l") { println!("{l}") } else { println!("{l:7} {w:7} {c:7}") } r }
        "sort" | "uniq" => { let mut v = vec![]; let r = each_file(a, |f| { for l in io::BufReader::new(f).lines() { v.push(l?) } Ok(()) }); let has = |k| a.iter().any(|x| x.starts_with('-') && x.contains(k));
            if n == "sort" { if has('n') { v.sort_by(|x, y| num(x).total_cmp(&num(y))) } else { v.sort() } if has('r') { v.reverse() } if has('u') { v.dedup() } } else { v.dedup() } let mut o = io::stdout().lock(); for l in v { writeln!(o, "{l}").ok(); } r }
        "kill" => { let (s, a) = match a.first().and_then(|x| x.strip_prefix('-')).and_then(|x| x.parse().ok()) { Some(s) => (s, &a[1..]), None => (libc::SIGTERM, a) }; let mut e = 0; for p in a { let ok = p.parse::<i32>().is_ok_and(|p| unsafe { libc::kill(p, s) } == 0); if !ok { eprintln!("kill: {p}: failed"); e = 1 } } Ok(e) }
        "free" => { let m = meminfo(); let g = |k: &str| m.iter().find(|x| x.0 == k).map_or(0, |x| x.1) / 1024; println!("{:>12}{:>8}{:>8}{:>8}{:>8}", "", "total", "used", "avail", "cache"); println!("{:<12}{:>8}{:>8}{:>8}{:>8}", "Mem (MiB):", g("MemTotal"), g("MemTotal") - g("MemAvailable"), g("MemAvailable"), g("Cached")); println!("{:<12}{:>8}{:>8}", "Swap (MiB):", g("SwapTotal"), g("SwapTotal") - g("SwapFree")); Ok(0) }
        "uptime" => { let u = fs::read_to_string("/proc/uptime").unwrap_or_default(); let s = num(&u) as u64; println!("up {}:{:02}:{:02}, load {}", s / 3600, s / 60 % 60, s % 60, fs::read_to_string("/proc/loadavg").unwrap_or_default().trim()); Ok(0) }
        "uname" => { let mut u: libc::utsname = unsafe { std::mem::zeroed() }; unsafe { libc::uname(&mut u) }; let s = |x: &[libc::c_char]| x.iter().take_while(|c| **c != 0).map(|c| *c as u8 as char).collect::<String>(); if a.is_empty() { println!("{}", s(&u.sysname)) } else if a[0] == "-r" { println!("{}", s(&u.release)) } else { println!("{} {} {} {} {}", s(&u.sysname), s(&u.nodename), s(&u.release), s(&u.version), s(&u.machine)) } Ok(0) }
        "dmesg" => { let mut b = vec![0u8; 1 << 20]; let k = unsafe { libc::klogctl(3, b.as_mut_ptr() as *mut _, b.len() as i32) }; if k < 0 { Err(io::Error::last_os_error()) } else { io::stdout().write_all(&b[..k as usize]).map(|_| 0) } }
        "umount" => paths(a, |p| { let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes())?; if unsafe { libc::umount2(c.as_ptr(), if a.iter().any(|x| x == "-l") { libc::MNT_DETACH } else { 0 }) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) } }),
        "sleep" => { std::thread::sleep(std::time::Duration::from_secs_f64(a.first().map_or(0., |s| num(s)).max(0.))); Ok(0) }
        "env" => { for (k, v) in std::env::vars() { println!("{k}={v}") } Ok(0) }
        "date" => { let t = now(); let (y, m, d, wd) = civil(t.div_euclid(86400)); println!("{} {y}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][wd], t / 3600 % 24, t / 60 % 60, t % 60); Ok(0) }
        "id" => { println!("uid={} gid={}", unsafe { libc::getuid() }, unsafe { libc::getgid() }); Ok(0) }
        "clear" => { print!("\x1b[2J\x1b[H"); Ok(0) }
        "true" => Ok(0), "false" => Ok(1), "sync" => { unsafe { libc::sync() }; Ok(0) }
        "lsblk" => { println!("{:<14}{:>10}  MODEL", "NAME", "SIZE"); let mut v: Vec<_> = fs::read_dir("/sys/class/block").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); v.sort(); for n in v { let r = |f: &str| fs::read_to_string(format!("/sys/class/block/{n}/{f}")).unwrap_or_default(); let s = num(&r("size")) * 512.; if s > 0. { println!("{n:<14}{:>10}  {}", human(s as u64), r("device/model").trim()) } } Ok(0) }
        "reboot" | "poweroff" => { let how = if n == "reboot" { libc::RB_AUTOBOOT } else { libc::RB_POWER_OFF };
            if a.iter().any(|x| x == "-f") || unsafe { libc::getppid() } <= 1 { unsafe { libc::sync(); libc::reboot(how); } Err(io::Error::last_os_error()) }
            else { use common_ipc::*; match request::<_, InitResp>(paths::INIT, &if n == "reboot" { InitReq::Reboot } else { InitReq::Poweroff }) { Ok(InitResp::Ok) => Ok(0), Ok(InitResp::Err { .. }) => { match request::<_, HwResp>(paths::HW, &HwReq::Power { action: if n == "reboot" { PowerAction::Reboot } else { PowerAction::Poweroff } }) { Ok(HwResp::Ok) => Ok(0), o => Err(io::Error::other(format!("{o:?}"))) } } Ok(_) => Ok(1), Err(e) => Err(io::Error::other(format!("{e} (use -f to force)"))) } } }
        "hexdump" => { let mut off = 0; each_file(a, |f| { let mut b = [0u8; 16]; loop { let k = f.read(&mut b)?; if k == 0 { return Ok(()) } println!("{off:08x}  {:<48} |{}|", b[..k].iter().map(|x| format!("{x:02x} ")).collect::<String>(), b[..k].iter().map(|c| if (32..127).contains(c) { *c as char } else { '.' }).collect::<String>()); off += k; } }) }
        "readlink" => { let p = pos(a); if p.is_empty() { return usage("readlink [-f] FILE") } if a[0] == "-f" { fs::canonicalize(p[0]) } else { fs::read_link(p[0]) }.map(|x| { println!("{}", x.display()); 0 }) }
        "basename" => { println!("{}", a.first().map_or("", |s| s.trim_end_matches('/').rsplit('/').next().unwrap_or(""))); Ok(0) }
        "dirname" => { println!("{}", a.first().and_then(|s| Path::new(s).parent()).map_or(".".into(), |p| if p.as_os_str().is_empty() { ".".into() } else { p.display().to_string() })); Ok(0) }
        "tee" => { let mut v = vec![]; let mut r = Ok(0); if let Err(e) = io::stdin().read_to_end(&mut v) { r = Err(e) } for p in pos(a) { if let Err(e) = fs::write(p, &v) { r = Err(e) } } let _ = io::stdout().write_all(&v); r }
        "seq" => { let v: Vec<i64> = a.iter().filter_map(|x| x.parse().ok()).collect(); let (s, e) = if v.len() > 1 { (v[0], v[1]) } else { (1, *v.first().unwrap_or(&0)) }; for i in s..=e { println!("{i}") } Ok(0) }
        "test" => Ok(!match a.iter().map(String::as_str).collect::<Vec<_>>()[..] { ["-e", p] => Path::new(p).exists(), ["-f", p] => Path::new(p).is_file(), ["-d", p] => Path::new(p).is_dir(), ["-n", s] => !s.is_empty(), ["-z", s] => s.is_empty(), [x, "=", y] => x == y, [x, "!=", y] => x != y, [s] => !s.is_empty(), _ => false } as i32),
        "which" => { let mut e = 1; for p in std::env::var("PATH").unwrap_or_default().split(':') { let f = format!("{p}/{}", a.first().map_or("", |s| s)); if Path::new(&f).is_file() { println!("{f}"); e = 0; break } } Ok(e) }
        "stat" => paths(a, |p| { let m = fs::symlink_metadata(p)?; println!("{}  {:o}  {}:{}  {} bytes  ino {}  links {}", p.display(), m.mode(), m.uid(), m.gid(), m.size(), m.ino(), m.nlink()); Ok(()) }),
        "swapon" => fs::read_to_string("/proc/swaps").map(|s| { print!("{s}"); 0 }),
        _ => Ok(127),
    };
    match r { Ok(c) => c, Err(e) => { eprintln!("{n}: {e}"); 1 } }
}
fn usage(s: &str) -> i32 { eprintln!("usage: {s}"); 2 }
fn pos(a: &[String]) -> Vec<&String> { a.iter().filter(|x| !x.starts_with('-') || *x == "-").collect() }
fn num(s: &str) -> f64 { let s = s.trim(); let e = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(s.len()); s[..e].parse().unwrap_or(0.) }
pub fn human(b: u64) -> String { let (mut v, mut u) = (b as f64, 0); while v >= 1024. && u < 4 { v /= 1024.; u += 1 } if u == 0 { format!("{b}") } else { format!("{v:.1}{}", ["", "K", "M", "G", "T"][u]) } }
fn now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }
/// Days since epoch -> (year, month, day, weekday with 0 = Thursday). Howard Hinnant's algorithm.
fn civil(z: i64) -> (i64, i64, i64, usize) { let w = z.rem_euclid(7) as usize; let z = z + 719468; let e = z.div_euclid(146097); let d = z.rem_euclid(146097); let y = (d - d / 1460 + d / 36524 - d / 146096) / 365; let dy = d - (365 * y + y / 4 - y / 100); let m = (5 * dy + 2) / 153; let mo = if m < 10 { m + 3 } else { m - 9 }; (y + e * 400 + (mo <= 2) as i64, mo, dy - (153 * m + 2) / 5 + 1, w) }
fn meminfo() -> Vec<(String, u64)> { fs::read_to_string("/proc/meminfo").unwrap_or_default().lines().filter_map(|l| { let (k, v) = l.split_once(':')?; Some((k.into(), num(v) as u64)) }).collect() }
fn paths(a: &[String], f: impl Fn(&Path) -> io::Result<()>) -> R { let mut e = 0; for p in pos(a) { if let Err(x) = f(Path::new(p)) { eprintln!("{p}: {x}"); e = 1 } } Ok(e) }
fn each_file(a: &[String], mut f: impl FnMut(&mut dyn Read) -> io::Result<()>) -> R {
    let p = pos(a); if p.is_empty() { f(&mut io::stdin().lock())?; return Ok(0) }
    let mut e = 0; for n in p { match if n == "-" { f(&mut io::stdin().lock()) } else { fs::File::open(n).and_then(|mut h| f(&mut h)) } { Ok(_) => {} Err(x) => { eprintln!("{n}: {x}"); e = 1 } } } Ok(e)
}
fn into_dir(dst: &str, src: &str) -> PathBuf { let d = PathBuf::from(dst); if d.is_dir() { d.join(Path::new(src).file_name().unwrap_or_default()) } else { d } }
fn copy_rec(s: &Path, d: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(s)?;
    if m.is_symlink() { let _ = fs::remove_file(d); return std::os::unix::fs::symlink(fs::read_link(s)?, d) }
    if m.is_dir() { fs::create_dir_all(d)?; for e in fs::read_dir(s)? { let e = e?; copy_rec(&e.path(), &d.join(e.file_name()))? } return fs::set_permissions(d, m.permissions()) }
    fs::copy(s, d).map(|_| ())
}
fn cp(a: &[String]) -> R { let p = pos(a); if p.len() < 2 { return Ok(usage("cp [-r] SRC... DST")) } let (d, s) = (p[p.len() - 1], &p[..p.len() - 1]); let r = a.iter().any(|x| x.starts_with('-') && x.contains(['r', 'a', 'R'])); let mut e = 0;
    for x in s { let q = into_dir(d, x); let o = if Path::new(x).is_dir() && !r { Err(io::Error::other("is a directory (use -r)")) } else { copy_rec(Path::new(x), &q) }; if let Err(z) = o { eprintln!("cp: {x}: {z}"); e = 1 } } Ok(e) }
fn mv(a: &[String]) -> R { let p = pos(a); if p.len() < 2 { return Ok(usage("mv SRC... DST")) } for s in &p[..p.len() - 1] { let d = into_dir(p[p.len() - 1], s); if let Err(e) = fs::rename(s, &d) { if e.raw_os_error() != Some(libc::EXDEV) { return Err(e) } copy_rec(Path::new(s), &d)?; if Path::new(s).is_dir() { fs::remove_dir_all(s)? } else { fs::remove_file(s)? } } } Ok(0) }
fn rm(a: &[String]) -> R { let o: String = a.iter().filter(|x| x.starts_with('-')).cloned().collect(); let mut e = 0; for p in pos(a) { let q = Path::new(p); if fs::canonicalize(q).is_ok_and(|c| c == Path::new("/")) { eprintln!("rm: refusing to remove /"); e = 1; continue }
    let r = match fs::symlink_metadata(q) { Ok(m) if m.is_dir() => if o.contains('r') { fs::remove_dir_all(q) } else { Err(io::Error::other("is a directory (use -r)")) }, Ok(_) => fs::remove_file(q), Err(_) if o.contains('f') => Ok(()), Err(x) => Err(x) }; if let Err(x) = r { eprintln!("rm: {p}: {x}"); e = 1 } } Ok(e) }
fn ls(a: &[String]) -> R {
    let o: String = a.iter().filter(|x| x.starts_with('-')).cloned().collect(); let mut p: Vec<String> = pos(a).into_iter().cloned().collect(); if p.is_empty() { p.push(".".into()) }
    let color = unsafe { libc::isatty(1) } == 1; let many = p.len() > 1; let mut e = 0;
    for d in p {
        let path = Path::new(&d); let m = match fs::symlink_metadata(path) { Ok(m) => m, Err(x) => { eprintln!("ls: {d}: {x}"); e = 1; continue } };
        let mut v: Vec<(String, PathBuf)> = if m.is_dir() || path.is_dir() { fs::read_dir(path)?.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).filter(|e| o.contains('a') || !e.0.starts_with('.')).collect() } else { vec![(d.clone(), path.into())] }; v.sort();
        if many && path.is_dir() { println!("{d}:") }
        let paint = |n: &str, m: &fs::Metadata| if !color { n.to_string() } else if m.is_dir() { format!("\x1b[1;34m{n}\x1b[0m") } else if m.is_symlink() { format!("\x1b[36m{n}\x1b[0m") } else if m.mode() & 0o111 != 0 { format!("\x1b[32m{n}\x1b[0m") } else { n.into() };
        if o.contains('l') { for (n, q) in v { let Ok(m) = fs::symlink_metadata(&q) else { continue }; let k = if m.is_dir() { 'd' } else if m.is_symlink() { 'l' } else { match m.mode() & libc::S_IFMT { libc::S_IFCHR => 'c', libc::S_IFBLK => 'b', libc::S_IFSOCK => 's', libc::S_IFIFO => 'p', _ => '-' } };
            let b: String = (0..9).rev().map(|i| if m.mode() >> i & 1 == 1 { ['x', 'w', 'r'][i % 3] } else { '-' }).collect(); let (y, mo, da, _) = civil(m.mtime().div_euclid(86400)); let l = if m.is_symlink() { format!(" -> {}", fs::read_link(&q).unwrap_or_default().display()) } else { String::new() }; println!("{k}{b} {:>4} {:>4} {:>8} {y}-{mo:02}-{da:02} {}{l}", m.uid(), m.gid(), human(m.size()), paint(&n, &m)) } }
        else if color { let w = v.iter().map(|x| x.0.chars().count()).max().unwrap_or(0) + 2; let mut ws: libc::winsize = unsafe { std::mem::zeroed() }; unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) }; let c = ((ws.ws_col.max(80)) as usize / w).max(1); for r in v.chunks(c) { for (n, q) in r { if let Ok(m) = fs::symlink_metadata(q) { print!("{}{}", paint(n, &m), " ".repeat(w - n.chars().count())) } } println!() } }
        else { for (n, _) in v { println!("{n}") } }
    }
    Ok(e)
}
fn head_tail(head: bool, a: &[String]) -> R {
    let (mut n, mut bytes, mut f, mut i) = (10usize, false, vec![], 0);
    while i < a.len() {
        if a[i] == "-n" || a[i] == "-c" { let Some(k) = a.get(i + 1).and_then(|x| x.parse().ok()) else { return Ok(usage("head|tail [-n LINES | -c BYTES] [FILE...]")) }; n = k; bytes = a[i] == "-c"; i += 2 }
        else if let Some(k) = a[i].strip_prefix('-').and_then(|k| k.parse().ok()) { n = k; i += 1 }
        else if a[i].len() > 1 && a[i].starts_with('-') { return Ok(usage("head|tail [-n LINES | -c BYTES] [FILE...]")) }
        else { f.push(a[i].clone()); i += 1 }
    }
    each_file(&f, |r| pick(r, &mut io::stdout().lock(), head, bytes, n))
}
/// `head` stops as soon as it has enough, so it is safe on terminals and endless devices.
fn pick(r: &mut dyn Read, out: &mut dyn Write, head: bool, bytes: bool, n: usize) -> io::Result<()> {
    match (head, bytes) {
        (true, true) => { io::copy(&mut r.take(n as u64), out)?; }
        (true, false) => { let mut b = io::BufReader::new(r); let mut l = vec![]; for _ in 0..n { l.clear(); if b.read_until(b'\n', &mut l)? == 0 { break } out.write_all(&l)? } }
        (false, true) => { let mut b = [0u8; 8192]; let mut q = std::collections::VecDeque::new(); loop { let k = r.read(&mut b)?; if k == 0 { break } q.extend(&b[..k]); let x = q.len().saturating_sub(n); q.drain(..x); } out.write_all(q.make_contiguous())? }
        (false, false) => { let mut b = io::BufReader::new(r); let mut q = std::collections::VecDeque::new(); loop { let mut l = vec![]; if b.read_until(b'\n', &mut l)? == 0 { break } q.push_back(l); if q.len() > n { q.pop_front(); } } for l in q { out.write_all(&l)? } }
    }
    out.flush()
}
/// Fixed-string search; -i -v -n -c -r.
fn grep(a: &[String]) -> R {
    let o: String = a.iter().filter(|x| x.starts_with('-')).cloned().collect(); if let Some(c) = a.iter().filter(|x| x.starts_with('-')).flat_map(|x| x[1..].chars()).find(|c| !"ivncrF".contains(*c)) { eprintln!("grep: -{c} is not supported"); return Ok(usage("grep [-ivncr] TEXT [FILE...]  (fixed string, not a regex)")) } let p = pos(a); let Some(pat) = p.first() else { return Ok(usage("grep [-ivncr] TEXT [FILE...]  (fixed string, not a regex)")) }; let has = |c| o.contains(c); let pat = if has('i') { pat.to_lowercase() } else { pat.to_string() };
    let mut files: Vec<PathBuf> = p[1..].iter().map(PathBuf::from).collect(); if has('r') { let r = if files.is_empty() { vec![PathBuf::from(".")] } else { std::mem::take(&mut files) }; for d in r { walk(&d, &mut |p, m| if m.is_file() { files.push(p.into()) }) } }
    let multi = files.len() > 1; let mut hits = 0;
    let mut scan = |r: &mut dyn Read, name: &str| -> io::Result<()> { let mut c = 0; for (i, l) in io::BufReader::new(r).split(b'\n').enumerate() { let l = l?; let l = String::from_utf8_lossy(&l); if (if has('i') { l.to_lowercase().contains(&pat) } else { l.contains(&pat) }) != has('v') { c += 1; if !has('c') { let pre = if multi { format!("{name}:") } else { String::new() }; let no = if has('n') { format!("{}:", i + 1) } else { String::new() }; writeln!(io::stdout(), "{pre}{no}{l}")? } } } if has('c') { println!("{c}") } hits += c; Ok(()) };
    if files.is_empty() { scan(&mut io::stdin().lock(), "")? } else { for f in files { match fs::File::open(&f) { Ok(mut h) => scan(&mut h, &f.to_string_lossy())?, Err(e) => eprintln!("grep: {}: {e}", f.display()) } } }
    Ok((hits == 0) as i32)
}
fn walk(p: &Path, f: &mut dyn FnMut(&Path, &fs::Metadata)) { if let Ok(m) = fs::symlink_metadata(p) { f(p, &m); if m.is_dir() { let mut v: Vec<_> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect(); v.sort(); for q in v { walk(&q, f) } } } }
fn find(a: &[String]) -> R { let root = a.first().filter(|x| !x.starts_with('-')).map_or(".", |s| s); let name = a.iter().position(|x| x == "-name").and_then(|i| a.get(i + 1)); let ty = a.iter().position(|x| x == "-type").and_then(|i| a.get(i + 1));
    walk(Path::new(root), &mut |p, m| { let n = p.file_name().unwrap_or_default().to_string_lossy(); if name.is_none_or(|g| crate::glob_match(g.as_bytes(), n.as_bytes())) && ty.is_none_or(|t| match t.as_str() { "f" => m.is_file(), "d" => m.is_dir(), "l" => m.is_symlink(), _ => false }) { println!("{}", p.display()) } }); Ok(0) }
fn du(a: &[String]) -> R { let mut p = pos(a); let dot = ".".to_string(); if p.is_empty() { p.push(&dot) } for d in p { let mut t = 0; walk(Path::new(d), &mut |_, m| t += m.blocks() * 512); println!("{:>8}  {d}", human(t)) } Ok(0) }
fn df(a: &[String]) -> R {
    println!("{:<16}{:<10}{:>8}{:>8}{:>8}  MOUNT", "SOURCE", "TYPE", "SIZE", "USED", "FREE"); let all = a.iter().any(|x| x == "-a");
    for l in fs::read_to_string("/proc/mounts")?.lines() { let f: Vec<&str> = l.split(' ').collect(); let Ok(c) = std::ffi::CString::new(f[1]) else { continue }; let mut s: libc::statvfs = unsafe { std::mem::zeroed() }; if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 || (s.f_blocks == 0 && !all) { continue } let b = s.f_frsize as u64; println!("{:<16}{:<10}{:>8}{:>8}{:>8}  {}", f[0], f[2], human(s.f_blocks * b), human((s.f_blocks - s.f_bfree) * b), human(s.f_bavail * b), f[1]) } Ok(0)
}
fn ps() -> R { println!("{:>6} {:>5} {:<5}{:>9}  COMMAND", "PID", "UID", "STATE", "RSS"); let mut v: Vec<i32> = fs::read_dir("/proc")?.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect(); v.sort();
    for p in v { let s = fs::read_to_string(format!("/proc/{p}/status")).unwrap_or_default(); let g = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string(); let c = fs::read_to_string(format!("/proc/{p}/cmdline")).unwrap_or_default().replace('\0', " "); let rss = num(&g("VmRSS:")) as u64; let c = if c.is_empty() { format!("[{}]", g("Name:")) } else { c }; println!("{p:>6} {:>5} {:<5}{:>9}  {}", g("Uid:").split_whitespace().next().unwrap_or("?"), g("State:").chars().next().unwrap_or('?'), human(rss * 1024), c.trim()) } Ok(0) }
fn mount(a: &[String]) -> R {
    if a.is_empty() { return fs::read_to_string("/proc/mounts").map(|s| { print!("{s}"); 0 }) }
    let opt = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)); let (t, o) = (opt("-t"), opt("-o")); let p: Vec<&String> = pos(a).into_iter().filter(|x| Some(*x) != t && Some(*x) != o).collect(); if p.len() != 2 { return Ok(usage("mount [-t TYPE] [-o OPTS] DEV DIR")) }
    let mut fl = 0; let mut data = vec![]; for w in o.map_or("", |s| s).split(',').filter(|w| !w.is_empty()) { match w { "ro" => fl |= libc::MS_RDONLY, "rw" => {} "remount" => fl |= libc::MS_REMOUNT, "bind" => fl |= libc::MS_BIND, "noatime" => fl |= libc::MS_NOATIME, x => data.push(x) } }
    let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default(); let types: Vec<String> = match t { Some(t) => vec![t.clone()], None if fl & (libc::MS_BIND | libc::MS_REMOUNT) != 0 => vec!["none".into()], None => fs::read_to_string("/proc/filesystems")?.lines().filter(|l| !l.starts_with("nodev")).map(|l| l.trim().into()).collect() }; let mut last = io::Error::other("unknown filesystem");
    for t in types { if unsafe { libc::mount(c(p[0]).as_ptr(), c(p[1]).as_ptr(), c(&t).as_ptr(), fl, c(&data.join(",")).as_ptr() as *const _) } == 0 { return Ok(0) } last = io::Error::last_os_error() } Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Fails if read again after its data, like a terminal waiting for the next line.
    struct Tty(Option<&'static [u8]>);
    impl Read for Tty { fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { let d = self.0.take().expect("read past the needed data"); b[..d.len()].copy_from_slice(d); Ok(d.len()) } }
    fn go(d: &'static [u8], head: bool, bytes: bool, n: usize) -> String { let mut o = vec![]; pick(&mut &d[..], &mut o, head, bytes, n).unwrap(); String::from_utf8(o).unwrap() }
    #[test]
    fn head_and_tail() {
        let mut o = vec![]; pick(&mut Tty(Some(b"\n")), &mut o, true, false, 1).unwrap(); assert_eq!(o, b"\n");
        assert_eq!((go(b"a\nb\nc\n", true, false, 2), go(b"a\nb\nc\n", false, false, 2), go(b"abcdef", true, true, 2), go(b"abcdef", false, true, 2)), ("a\nb\n".into(), "b\nc\n".into(), "ab".into(), "ef".into()));
        assert_eq!((go(b"a\nb", false, false, 0), go(b"a\nb", true, false, 0)), (String::new(), String::new()));
        let mut o = vec![]; pick(&mut io::repeat(0), &mut o, true, true, 4096).unwrap(); assert_eq!(o.len(), 4096);
    }
}
