//! osctl: one command for the whole system.
mod install;
use common_ipc::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::exit;
type R = Result<(), String>;
fn e<T, E: std::fmt::Display>(w: &str, r: Result<T, E>) -> Result<T, String> { r.map_err(|x| format!("{w}: {x}")) }
fn init(q: InitReq) -> Result<InitResp, String> { match e("init", request(paths::INIT, &q))? { InitResp::Err { msg } => Err(msg), r => Ok(r) } }
fn hw(q: HwReq) -> Result<HwResp, String> { match e("hwctl", request(paths::HW, &q))? { HwResp::Err { msg } => Err(msg), r => Ok(r) } }
fn comp(q: CompReq) -> Result<CompMsg, String> { match e("compositor", request(session(paths::compositor()), &q))? { CompMsg::Err { msg } => Err(msg), r => Ok(r) } }
/// Root on a console has no XDG_RUNTIME_DIR; talk to the desktop user's session.
fn session(p: PathBuf) -> PathBuf { p }

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect(); let s: Vec<&str> = a.iter().map(String::as_str).collect(); let json = s.contains(&"--json"); let s: Vec<&str> = s.into_iter().filter(|x| *x != "--json").collect();
    let r = match s[..] {
        ["status"] => status(json), ["doctor"] => doctor(json), ["hw"] => hw(HwReq::Snapshot).map(|r| if let HwResp::Snapshot(h) = r { println!("{}", serde_json::to_string_pretty(&h).unwrap_or_default()) }),
        ["net"] => e("netd", request::<_, NetResp>(paths::NET, &NetReq::Status)).map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default())), ["net", "renew"] => e("netd", request::<_, NetResp>(paths::NET, &NetReq::Renew)).map(|_| ()),
        ["start", n] => init(InitReq::Start { name: n.into() }).map(|_| ()), ["stop", n] => init(InitReq::Stop { name: n.into() }).map(|_| ()), ["restart", n] => init(InitReq::Restart { name: n.into() }).map(|_| ()),
        ["logs", n] => e(n, fs::read_to_string(format!("/run/log/{n}.log"))).map(|l| print!("{l}")),
        ["poweroff"] => hw(HwReq::Power { action: PowerAction::Poweroff }).map(|_| ()), ["reboot"] => hw(HwReq::Power { action: PowerAction::Reboot }).map(|_| ()), ["suspend"] => hw(HwReq::Power { action: PowerAction::Suspend }).map(|_| ()),
        ["brightness", v] => num(v).and_then(|pct| hw(HwReq::SetBrightness { pct })).map(|_| ()), ["volume", v] => num(v).and_then(|pct| hw(HwReq::SetVolume { pct })).map(|_| ()),
        ["profile", p] => match p { "performance" => Ok(PowerProfile::Performance), "balanced" => Ok(PowerProfile::Balanced), "power-saver" => Ok(PowerProfile::PowerSaver), _ => Err("performance | balanced | power-saver".to_string()) }.and_then(|profile| hw(HwReq::SetProfile { profile })).map(|_| ()),
        ["theme"] => theme(ThemeReq::Get), ["theme", "dark"] => theme(ThemeReq::SetMode { mode: Mode::Dark }), ["theme", "light"] => theme(ThemeReq::SetMode { mode: Mode::Light }), ["theme", "auto"] => theme(ThemeReq::SetMode { mode: Mode::Auto }), ["theme", p] => theme(ThemeReq::SetWallpaper { path: fs::canonicalize(p).map(|p| p.to_string_lossy().into()).unwrap_or(p.into()) }),
        ["windows"] => comp(CompReq::State).map(|r| println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default())), ["metrics"] => comp(CompReq::Metrics).map(|r| println!("{}", serde_json::to_string(&r).unwrap_or_default())),
        ["workspace", n] => num(n).and_then(|n| comp(CompReq::Workspace { index: (n as usize).max(1) - 1 })).map(|_| ()), ["screenshot", p] => comp(CompReq::Screenshot { path: std::path::absolute(p).map(|p| p.to_string_lossy().into()).unwrap_or(p.into()) }).map(|_| ()),
        ["layout", l] => match l { "bsp" => Ok(Layout::Bsp), "master" => Ok(Layout::Master), "scroll" => Ok(Layout::Scroll), _ => Err("bsp | master | scroll".to_string()) }.and_then(|layout| comp(CompReq::SetLayout { layout })).map(|_| ()),
        ["hw", j] => e("request", serde_json::from_str::<HwReq>(j)).and_then(hw).map(|r| println!("{}", serde_json::to_string(&r).unwrap_or_default())),
        ["comp", j] => e("request", serde_json::from_str::<CompReq>(j)).and_then(comp).map(|r| println!("{}", serde_json::to_string(&r).unwrap_or_default())),
        ["notify", t, ref b @ ..] => e("shell", request::<_, ShellResp>(paths::shell(), &ShellReq::Notify { app: "osctl".into(), title: t.into(), body: b.join(" "), urgent: false })).map(|_| ()),
        ["lock"] => comp(CompReq::Action { action: ShellAction::Lock }).map(|_| ()), ["passwd"] => passwd(None), ["passwd", u] => passwd(Some(u)),
        ["deployments"] => deployments(), ["update", img] => update(Path::new(img)), ["rollback"] => rollback(None), ["rollback", id] => rollback(Some(id)),
        ["disks"] => { let d = install::disks(); if json { println!("{}", serde_json::json!(d)) } else { for x in d { println!("{:<14}{:>8.1} GB  {}{}", x.dev, x.bytes as f64 / 1e9, x.model, x.blocked.map(|b| format!("  ({b})")).unwrap_or_default()) } } Ok(()) }
        ["install", d] => install_cmd(d), ["install", d, "--password-stdin"] => { let mut s = String::new(); e("password", std::io::stdin().read_line(&mut s)).and_then(|_| install::install(d, s.trim_end_matches(['\n', '\r']))) }
        _ => { println!("osctl status|doctor|hw|net [--json]\n      start|stop|restart|logs SERVICE\n      theme [dark|light|auto|IMAGE]   layout bsp|master|scroll   workspace N\n      windows|metrics|screenshot FILE|notify TITLE [TEXT]|lock\n      brightness|volume PCT   profile performance|balanced|power-saver\n      deployments|update ROOT.squashfs|rollback [ID]   passwd [USER]\n      disks|install DISK   (from the live medium)\n      suspend|reboot|poweroff"); exit(if s.is_empty() { 0 } else { 2 }) }
    };
    if let Err(m) = r { eprintln!("osctl: {m}"); exit(1) }
}
fn num(s: &str) -> Result<u8, String> { s.trim_end_matches('%').parse().map_err(|_| format!("{s} is not a number")) }
fn theme(q: ThemeReq) -> R { match e("theme-engine", request(paths::theme(), &q))? { ThemeResp::Theme(t) => { println!("{} {} primary #{:06x} accent #{:06x} surface #{:06x} ({} us)", t.wallpaper, if t.dark { "dark" } else { "light" }, t.primary, t.accent, t.surface, t.generated_us); Ok(()) } ThemeResp::Err { msg } => Err(msg) } }

fn status(json: bool) -> R {
    let InitResp::Status { services, boot } = init(InitReq::Status)? else { return Err("unexpected reply".into()) };
    if json { println!("{}", serde_json::json!({ "services": services, "boot": boot })); return Ok(()) }
    println!("{}  {}\n", os_release("PRETTY_NAME").unwrap_or_default(), fs::read_to_string("/run/deployment").map(|d| format!("deployment {d}")).unwrap_or("live session".into()));
    for s in services { println!("  {:<16}{:<10}{:<8}{}", s.name, s.state, s.pid.map(|p| p.to_string()).unwrap_or("-".into()), if s.restarts > 0 { format!("{} restarts", s.restarts) } else { String::new() }) }
    println!("\nboot (ms since kernel start)"); for m in boot { println!("  {:<24}{:>6}", m.name, m.ms) } Ok(())
}

/// Health report. Exit status 1 if anything essential is broken.
fn doctor(json: bool) -> R {
    let mut v: Vec<(&str, bool, String)> = vec![]; let mut c = |n, ok, d: String| v.push((n, ok, d));
    match init(InitReq::Status) { Ok(InitResp::Status { services, .. }) => { let b: Vec<_> = services.iter().filter(|s| matches!(s.state.as_str(), "failed" | "backoff")).map(|s| s.name.clone()).collect(); c("services", b.is_empty(), if b.is_empty() { format!("{} running", services.iter().filter(|s| s.state == "running").count()) } else { b.join(", ") }) } r => c("services", false, format!("{r:?}")) }
    match comp(CompReq::State) { Ok(CompMsg::State(s)) => c("graphics", true, format!("tier {} ({}), {}x{}", s.tier, s.tier_reason, s.width, s.height)), r => c("graphics", false, r.err().unwrap_or_default()) }
    match hw(HwReq::Snapshot) { Ok(HwResp::Snapshot(h)) => { c("memory", h.mem_used_kb * 10 < h.mem_total_kb * 9, format!("{} of {} MiB used", h.mem_used_kb / 1024, h.mem_total_kb / 1024)); c("zram", h.swap_total_kb > 0, format!("{} MiB", h.swap_total_kb / 1024)); if let Some(t) = h.temp_c { c("temperature", t < 95., format!("{t:.0} °C")) } } r => c("hardware", false, r.err().unwrap_or_default()) }
    match request::<_, NetResp>(paths::NET, &NetReq::Status) { Ok(NetResp::Status(n)) => c("network", true, n.online().map(|i| format!("{} {}", i.name, i.addr.clone().unwrap_or_default())).unwrap_or("offline".into())), _ => c("network", false, "netd not answering".into()) }
    match request::<_, ThemeResp>(paths::theme(), &ThemeReq::Get) { Ok(ThemeResp::Theme(_)) => c("theme", true, String::new()), _ => c("theme", false, "theme-engine not answering".into()) }
    match pkg::Db::system().verify() { Ok(b) => c("packages", b.is_empty(), if b.is_empty() { "intact".into() } else { b.join(", ") }), Err(x) => c("packages", false, x) }
    let bad = v.iter().any(|x| !x.1); if json { println!("{}", serde_json::json!(v)) } else { for (n, ok, d) in &v { println!("{:<5}{n:<12} {d}", if *ok { "ok" } else { "FAIL" }) } } if bad { exit(1) } Ok(())
}

/// Ask twice without echo.
fn new_password(user: &str) -> Result<String, String> {
    let ask = |p: &str| -> Result<String, String> {
        eprint!("{p}: "); let mut t: libc::termios = unsafe { std::mem::zeroed() }; let tty = unsafe { libc::tcgetattr(0, &mut t) } == 0; let old = t; t.c_lflag &= !libc::ECHO;
        if tty { unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &t) }; }
        let mut s = String::new(); let r = std::io::stdin().read_line(&mut s);
        if tty { unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &old) }; }
        eprintln!(); e("password", r)?; Ok(s.trim_end_matches(['\n', '\r']).to_string())
    };
    let p = ask(&format!("New password for {user}"))?; if p.chars().count() < 4 { return Err("at least 4 characters".into()) } if ask("Again")? != p { return Err("passwords differ".into()) } Ok(p)
}
/// Copy a shadow file with one user's hash replaced. The new file appears atomically.
fn set_password(from: &Path, to: &Path, user: &str, p: &str) -> R {
    use std::io::Write; use std::os::unix::fs::OpenOptionsExt;
    let mut r = [0u8; 12]; unsafe { libc::getrandom(r.as_mut_ptr() as *mut _, 12, 0) };
    let salt: String = r.iter().map(|b| b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"[(b & 63) as usize] as char).collect(); let h = shadow::sha512_crypt(p.as_bytes(), &salt, 50_000, true);
    let s = e("shadow", fs::read_to_string(from))?; let mut hit = false;
    let n: String = s.lines().map(|l| { let mut f: Vec<&str> = l.split(':').collect(); if f[0] == user && f.len() > 1 { hit = true; f[1] = &h } f.join(":") + "\n" }).collect(); if !hit { return Err(format!("no user {user}")) }
    let t = to.with_file_name(".shadow.new"); let mut f = e("shadow", fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&t))?; e("shadow", f.write_all(n.as_bytes()).and_then(|_| f.sync_all()).and_then(|_| fs::rename(&t, to)))
}
fn passwd(user: Option<&str>) -> R {
    if unsafe { libc::getuid() } != 0 { return Err("changing passwords needs root: sudo osctl passwd".into()) }
    let user = user.map(String::from).or_else(|| std::env::var("SUDO_USER").ok()).unwrap_or("user".into());
    let p = new_password(&user)?; set_password(Path::new("/etc/shadow"), Path::new("/etc/shadow"), &user, &p)?; println!("password updated"); Ok(())
}
fn install_cmd(d: &str) -> R {
    let t = install::disks().into_iter().find(|x| x.dev == d).ok_or(format!("{d} is not a disk; see osctl disks"))?;
    println!("This erases everything on {} ({}, {:.1} GB).", t.dev, t.model, t.bytes as f64 / 1e9); eprint!("Type erase to continue: ");
    let mut s = String::new(); e("input", std::io::stdin().read_line(&mut s))?; if s.trim() != "erase" { return Err("cancelled, nothing was changed".into()) }
    let p = new_password("user")?; install::install(d, &p)?; println!("Remove the installation medium and restart."); Ok(())
}

// ---- system deployments (installed systems only)
fn dep() -> Result<PathBuf, String> { let d = Path::new(paths::STATE).join("deployments"); if d.exists() { Ok(d) } else { Err("this is a live session; deployments exist only on an installed system".into()) } }
fn link(d: &Path, n: &str) -> Option<String> { fs::read_link(d.join(n)).ok().map(|p| p.to_string_lossy().into_owned()) }
fn set_link(d: &Path, n: &str, to: &str) -> R { let t = d.join(format!(".{n}.new")); let _ = fs::remove_file(&t); e(n, std::os::unix::fs::symlink(to, &t).and_then(|_| fs::rename(&t, d.join(n)))) }
fn deployments() -> R { let d = dep()?; let (c, p, b) = (link(&d, "current"), link(&d, "previous"), fs::read_to_string("/run/deployment").unwrap_or_default()); let mut v: Vec<String> = e("deployments", fs::read_dir(&d))?.flatten().filter(|x| x.path().join("root.squashfs").exists() && !x.path().is_symlink()).map(|x| x.file_name().to_string_lossy().into_owned()).collect(); v.sort();
    for x in v { println!("{} {x}{}{}{}", if Some(&x) == c.as_ref() { "*" } else { " " }, if x == b { "  booted" } else { "" }, if Some(&x) == p.as_ref() { "  previous" } else { "" }, if Some(&x) == c.as_ref() && d.join("pending").exists() { "  unconfirmed" } else { "" }) } if let Ok(f) = fs::read_to_string(d.join("auto-rollback")) { println!("note: {f} failed to boot and was rolled back automatically") } Ok(()) }
/// Stage a new root image. It becomes current atomically and must reach the desktop within three boots to be kept.
fn update(img: &Path) -> R {
    let d = dep()?; let b = e("image", fs::read(img))?; if b.get(..4) != Some(b"hsqs") { return Err("not a squashfs image".into()) }
    let want = u64::from_le_bytes(b.get(40..48).and_then(|x| x.try_into().ok()).unwrap_or_default()); if (b.len() as u64) < want { return Err("image is truncated".into()) }
    let id = format!("{}-{}", os_release("VERSION_ID").unwrap_or("0".into()), pkg::hash_hex(&b, 8)); if d.join(&id).exists() { return Err(format!("{id} is already deployed; use rollback to switch")) } let cur = link(&d, "current").ok_or("no current deployment")?; let tmp = d.join(".staging"); let _ = fs::remove_dir_all(&tmp);
    let r: R = (|| { e("stage", fs::create_dir_all(tmp.join("upper")))?; use std::io::Write; let mut f = e("stage", fs::File::create(tmp.join("root.squashfs")))?; e("write", f.write_all(&b).and_then(|_| f.sync_all()))?; let etc = d.join(&cur).join("upper/etc"); if etc.is_dir() { e("carry over /etc", copy(&etc, &tmp.join("upper/etc")))? } e("stage", fs::rename(&tmp, d.join(&id))) })(); if r.is_err() { let _ = fs::remove_dir_all(&tmp); return r }
    let _ = fs::remove_file(d.join("auto-rollback")); set_link(&d, "previous", &cur)?; e("pending", fs::write(d.join("pending"), "0"))?; set_link(&d, "current", &id)?; unsafe { libc::sync() }; println!("{id} staged; reboot to use it. {cur} stays available for rollback."); Ok(())
}
fn rollback(id: Option<&str>) -> R { let d = dep()?; let cur = link(&d, "current").ok_or("no current deployment")?; let to = id.map(String::from).or_else(|| link(&d, "previous")).ok_or("nothing to roll back to")?; if to.contains('/') || !d.join(&to).join("root.squashfs").exists() { return Err(format!("no deployment {to}")) } let _ = fs::remove_file(d.join("pending")); set_link(&d, "previous", &cur)?; set_link(&d, "current", &to)?; unsafe { libc::sync() }; println!("{to} will be used after the next reboot"); Ok(()) }
fn copy(s: &Path, d: &Path) -> std::io::Result<()> { use std::os::unix::fs::*; let m = fs::symlink_metadata(s)?; let ft = m.file_type(); if ft.is_char_device() { let c = std::ffi::CString::new(d.as_os_str().as_encoded_bytes())?; if unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o600, 0) } != 0 { return Err(std::io::Error::last_os_error()) } return Ok(()) } /* overlay whiteout */
    if m.is_symlink() { return symlink(fs::read_link(s)?, d) } if m.is_dir() { fs::create_dir_all(d)?; for x in fs::read_dir(s)? { let x = x?; copy(&x.path(), &d.join(x.file_name()))? } } else { fs::copy(s, d)?; } chown(d, Some(m.uid()), Some(m.gid()))?; fs::set_permissions(d, fs::Permissions::from_mode(m.mode() & 0o7777)) }
