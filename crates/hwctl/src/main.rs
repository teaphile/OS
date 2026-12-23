//! Hardware daemon: telemetry, backlight, volume, power profile, lid/power key policy, device permissions, password checks.
use common_ipc::*;
use hwctl::{mixer::Mixer, *};
use std::fs;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct St { sampler: Sampler, profile: Option<PowerProfile>, lid: Option<bool>, auth_block: Option<Instant>, fails: u32, install: InstallState }

fn main() -> io::Result<()> {
    let st = Arc::new(Mutex::new(St { sampler: Sampler::default(), profile: None, lid: None, auth_block: None, fails: 0, install: InstallState::default() }));
    if profiles_supported() && set_profile(PowerProfile::Balanced).is_ok() { if let Ok(mut s) = st.lock() { s.profile = Some(PowerProfile::Balanced) } }
    if let Ok(m) = Mixer::open() { let _ = m.set_mute(false); if m.volume() == Some(0) { let _ = m.set_volume(60); } }
    let l = listen(paths::HW, 0o666)?;
    { let st = st.clone(); std::thread::spawn(move || loop { if let Ok(mut s) = st.lock() { s.sampler.tick() } std::thread::sleep(Duration::from_secs(1)) }); }
    { let st = st.clone(); std::thread::spawn(move || uevents(st)); }
    std::thread::spawn({ let st = st.clone(); move || buttons(st) });
    notify_ready("hwctl");
    serve(l, move |q: HwReq, uid, s| {
        // Root and the desktop user only; daemons with other uids have no business here.
        if uid != 0 && uid != 1000 { return send(s, &HwResp::Err { msg: "permission denied".into() }) }
        let r = |e: io::Result<()>| match e { Ok(_) => HwResp::Ok, Err(e) => HwResp::Err { msg: e.to_string() } };
        let out = match q {
            HwReq::Snapshot => snap(&st),
            HwReq::Subscribe => { let mut lid = None; let mut n = 0; loop {
                let now = st.lock().ok().and_then(|s| s.lid); if now != lid { lid = now; if let Some(closed) = now { send(s, &HwResp::Lid { closed })? } }
                if n % 8 == 0 { send(s, &snap(&st))? } n += 1; std::thread::sleep(Duration::from_millis(250)) } }
            HwReq::SetBrightness { pct } => r(set_brightness(pct)),
            HwReq::SetVolume { pct } => r(Mixer::open().and_then(|m| { m.set_volume(pct)?; m.set_mute(false) })),
            HwReq::SetMute { mute } => r(Mixer::open().and_then(|m| m.set_mute(mute))),
            HwReq::SetProfile { profile } => { let e = set_profile(profile); if e.is_ok() { if let Ok(mut s) = st.lock() { s.profile = Some(profile) } } r(e) }
            HwReq::Power { action } => power(action),
            HwReq::Disks => match std::process::Command::new("/usr/bin/osctl").args(["disks", "--json"]).output().ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()) { Some(d) => HwResp::Disks(d), None => HwResp::Err { msg: "cannot list disks".into() } },
            HwReq::InstallStatus => match st.lock() { Ok(s) => HwResp::Install(s.install.clone()), Err(_) => HwResp::Err { msg: "poisoned".into() } },
            HwReq::Install { disk, password } => install(&st, disk, password),
            HwReq::Auth { user, password } => {
                let blocked = st.lock().ok().and_then(|s| s.auth_block).is_some_and(|t| t > Instant::now());
                let ok = !blocked && shadow::verify_user(&user, &password);
                if let Ok(mut s) = st.lock() { if ok { s.fails = 0 } else if !blocked { s.fails += 1; if s.fails >= 5 { s.auth_block = Some(Instant::now() + Duration::from_secs(10 * (s.fails as u64 - 4).min(6))) } } }
                HwResp::Auth { ok }
            }
        };
        send(s, &out)
    });
    Ok(())
}
fn snap(st: &Mutex<St>) -> HwResp { match st.lock() { Ok(s) => HwResp::Snapshot(Box::new(s.sampler.snapshot(s.profile))), Err(_) => HwResp::Err { msg: "poisoned".into() } } }
/// Run the installer as a child and turn its output into progress. osctl itself refuses outside a live session.
fn install(st: &Arc<Mutex<St>>, disk: String, password: String) -> HwResp {
    use std::io::{BufRead, Write}; use std::process::{Command, Stdio};
    let Ok(mut s) = st.lock() else { return HwResp::Err { msg: "poisoned".into() } };
    if s.install.running { return HwResp::Err { msg: "an installation is already running".into() } }
    if password.contains('\n') { return HwResp::Err { msg: "the password contains a line break".into() } }
    let mut c = match Command::new("/usr/bin/osctl").args(["install", &disk, "--password-stdin"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() { Ok(c) => c, Err(e) => return HwResp::Err { msg: e.to_string() } };
    s.install = InstallState { running: true, step: "Starting".into(), ..Default::default() }; drop(s);
    let st = st.clone();
    std::thread::spawn(move || {
        if let Some(mut i) = c.stdin.take() { let _ = writeln!(i, "{password}"); }
        for l in c.stdout.take().into_iter().flat_map(|o| io::BufReader::new(o).lines()).map_while(Result::ok) { if let (Some((p, t)), Ok(mut s)) = (l.split_once("% "), st.lock()) { s.install.pct = p.parse().unwrap_or(s.install.pct); s.install.step = t.into() } }
        let mut err = String::new(); if let Some(mut e) = c.stderr.take() { let _ = e.read_to_string(&mut err); }
        let ok = c.wait().is_ok_and(|x| x.success());
        if let Ok(mut s) = st.lock() { s.install.running = false; s.install.done = ok; if !ok { let m = err.trim().trim_start_matches("osctl: "); eprintln!("install: {m}"); s.install.error = Some(if m.is_empty() { "the installer stopped unexpectedly".into() } else { m.into() }) } }
    });
    HwResp::Ok
}
fn power(a: PowerAction) -> HwResp {
    let q = match a { PowerAction::Poweroff => InitReq::Poweroff, PowerAction::Reboot => InitReq::Reboot, PowerAction::Suspend => InitReq::Suspend };
    match request::<_, InitResp>(paths::INIT, &q) { Ok(InitResp::Ok) => HwResp::Ok, Ok(InitResp::Err { msg }) => HwResp::Err { msg }, Ok(_) => HwResp::Ok, Err(e) => HwResp::Err { msg: e.to_string() } }
}

/// Kernel uevents: give new device nodes to their groups.
fn uevents(_st: Arc<Mutex<St>>) {
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
    let mut a: libc::sockaddr_nl = unsafe { std::mem::zeroed() }; a.nl_family = libc::AF_NETLINK as u16; a.nl_groups = 1;
    if unsafe { libc::bind(fd, &a as *const _ as *const _, std::mem::size_of_val(&a) as u32) } != 0 { eprintln!("uevent socket: {}", io::Error::last_os_error()); return }
    let gid = |n: &str| fs::read_to_string("/etc/group").ok()?.lines().find_map(|l| { let f: Vec<&str> = l.split(':').collect(); (f[0] == n).then(|| f.get(2)?.parse::<u32>().ok())? });
    let mut b = [0u8; 8192];
    loop {
        let n = unsafe { libc::recv(fd, b.as_mut_ptr() as *mut _, b.len(), 0) }; if n <= 0 { continue }
        let m = String::from_utf8_lossy(&b[..n as usize]).into_owned(); let g = |k: &str| m.split('\0').find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(String::from));
        if g("ACTION").as_deref() != Some("add") { continue }
        let (Some(dev), Some(sub)) = (g("DEVNAME"), g("SUBSYSTEM")) else { continue };
        let grp = match sub.as_str() { "input" => "input", "drm" => "video", "sound" => "audio", _ => continue };
        if let Some(gr) = gid(grp) { use std::os::unix::fs::PermissionsExt; let p = format!("/dev/{dev}"); let _ = std::os::unix::fs::chown(&p, None, Some(gr)); let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o660)); }
    }
}

/// Lid switch and power key. The lid suspends only on battery or without an external decision; the key powers off cleanly.
fn buttons(st: Arc<Mutex<St>>) {
    const EV_KEY: u16 = 1; const EV_SW: u16 = 5; const KEY_POWER: u16 = 116; const KEY_SLEEP: u16 = 142; const SW_LID: u16 = 0;
    let mut files = vec![];
    for e in fs::read_dir("/dev/input").into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned(); if !n.starts_with("event") { continue }
        let name = rd(format!("/sys/class/input/{n}/device/name")).unwrap_or_default();
        if name.contains("Power Button") || name.contains("Lid Switch") || name.contains("Sleep Button") { if let Ok(f) = fs::File::open(e.path()) { files.push(f) } }
    }
    if files.is_empty() { return }
    loop {
        let mut p: Vec<libc::pollfd> = files.iter().map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, -1) };
        for (i, f) in files.iter_mut().enumerate() {
            if p[i].revents == 0 { continue }
            let mut b = [0u8; 24]; if f.read_exact(&mut b).is_err() { std::thread::sleep(Duration::from_secs(1)); continue }
            let (t, c, v) = (u16::from_ne_bytes([b[16], b[17]]), u16::from_ne_bytes([b[18], b[19]]), i32::from_ne_bytes([b[20], b[21], b[22], b[23]]));
            match (t, c, v) {
                (EV_KEY, KEY_POWER, 1) => { power(PowerAction::Poweroff); }
                (EV_KEY, KEY_SLEEP, 1) => { power(PowerAction::Suspend); }
                (EV_SW, SW_LID, v) => {
                    // Announce first so the shell can lock, then suspend.
                    if let Ok(mut s) = st.lock() { s.lid = Some(v == 1) }
                    if v == 1 { std::thread::sleep(Duration::from_millis(900)); power(PowerAction::Suspend); }
                }
                _ => {}
            }
        }
    }
}
