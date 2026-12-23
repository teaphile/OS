//! Settings: hardware dossier, display, theme, keybinds, system snapshots. `settings-app [hardware|display|theme|keybinds|system]`
use common_ipc::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use ui::client::{self, sym, App, Ev, Id, Shape, Ui};
use ui::{icons as ic, image::Image, text_width, Canvas, Face::*, Rect, C};

const PAGES: [(&str, char); 6] = [("Hardware", ic::DEVELOPER_BOARD), ("Display", ic::DISPLAY_SETTINGS), ("Theme", ic::PALETTE), ("Keybinds", ic::KEYBOARD), ("System", ic::HISTORY), ("Install", ic::HARD_DRIVE)];
const SCALES: [f32; 6] = [0.75, 1., 1.25, 1.5, 1.75, 2.];
const KEYS: [(&str, &str); 10] = [("us", "English (US)"), ("gb", "English (UK)"), ("in", "Indian"), ("de", "German"), ("fr", "French"), ("es", "Spanish"), ("it", "Italian"), ("pt", "Portuguese"), ("ru,us", "Russian + US"), ("ara,us", "Arabic + US")];
/// POSIX TZ strings: the sign is inverted (IST is UTC+5:30, written -5:30). Zones with daylight saving carry their rule.
const ZONES: [(&str, &str); 12] = [("", "UTC"), ("IST-5:30", "India"), ("GMT0BST,M3.5.0/1,M10.5.0", "London"), ("CET-1CEST,M3.5.0,M10.5.0/3", "Central Europe"), ("EET-2EEST,M3.5.0/3,M10.5.0/4", "Eastern Europe"), ("<+04>-4", "Dubai"), ("CST-8", "China, Singapore"), ("JST-9", "Japan, Korea"), ("AEST-10AEDT,M10.1.0,M4.1.0/3", "Sydney"), ("EST5EDT,M3.2.0,M11.1.0", "New York"), ("CST6CDT,M3.2.0,M11.1.0", "Chicago"), ("PST8PDT,M3.2.0,M11.1.0", "Los Angeles")];
const BINDS: [(&str, &[(&str, &str)]); 4] = [
    ("Desktop", &[("Super", "Open the launcher"), ("Super + Space", "Open the launcher"), ("Super + A", "Control panel"), ("Super + ,", "Settings"), ("Super + Esc", "Lock the screen"), ("Print", "Screenshot to ~/Pictures"), ("Super + Ctrl + Alt + R", "Restart the shell")]),
    ("Programs", &[("Super + Return", "Terminal"), ("Super + Shift + Return", "Fallback terminal"), ("Super + Q", "Close the window")]),
    ("Windows", &[("Super + arrows / HJKL", "Move focus"), ("Super + Shift + arrows / HJKL", "Swap tiles"), ("Super + F", "Fullscreen"), ("Super + V", "Float or tile"), ("Super + G", "Group into tabs"), ("Super + Tab", "Next tab in the group"), ("Super + T", "Next layout"), ("Super + drag", "Move a window"), ("Super + right drag", "Resize a window")]),
    ("Workspaces", &[("Super + 1 … 9", "Go to a workspace"), ("Super + Shift + 1 … 9", "Send the window there"), ("Super + scroll", "Previous or next"), ("Super + Page Up / Down", "Previous or next"), ("Three-finger swipe", "Previous or next")]),
];
#[derive(Clone, Debug, PartialEq)]
enum Hit { Page(usize), Mode(u32, u32, u32), Scale(f32), Reduced, Layout(Layout), Keyboard(&'static str), Zone(&'static str), Clock, Wall(String), Theme(Mode), Rollback(String), PkgRollback(u32), Profile(PowerProfile), Disk(String), Field(usize), Install, Rescan, Restart }
enum Work { Comp(Box<CompState>), Hw(Box<HwSnapshot>), Net(NetStatus), Thumb(String, Image), Msg(String), Disks(Vec<InstallTarget>), Install(InstallState) }
#[derive(Default)]
struct Sys { live: bool, deployments: Vec<(String, bool, bool)>, gens: Vec<pkg::Generation>, cur: u32 }
#[derive(Default)]
struct Inst { disks: Option<Vec<InstallTarget>>, st: InstallState, sel: String, pw: [String; 2], field: usize }
impl Inst {
    fn problem(&self) -> Option<&'static str> { if self.sel.is_empty() { Some("Choose a disk first.") } else if self.pw[0].chars().count() < 4 { Some("Choose a password of at least 4 characters.") } else if self.pw[0] != self.pw[1] { Some("The two passwords are not the same.") } else { None } }
}
struct S { inst: Inst, id: Id, page: usize, theme: Theme, comp: CompState, hw: HwSnapshot, net: NetStatus, sys: Sys, shell: serde_json::Value, walls: Vec<(String, Option<Image>)>, hits: Vec<(Rect, Hit)>, over: Option<Hit>, scroll: f32, max: f32, msg: Option<(String, Instant)>, armed: Option<(Hit, Instant)>, c_theme: Option<Lines>, tx: Sender<Work>, rx: Receiver<Work>, wake: (OwnedFd, OwnedFd), poll: Instant }

fn c(v: u32) -> C { C::rgb(v) }
fn home(p: &str) -> std::path::PathBuf { std::path::PathBuf::from(std::env::var("HOME").unwrap_or("/root".into())).join(p) }
fn system() -> Sys {
    let mut s = Sys { live: !std::path::Path::new("/run/deployment").exists(), ..Default::default() };
    let d = std::path::Path::new(paths::STATE).join("deployments");
    let link = |n: &str| std::fs::read_link(d.join(n)).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned()));
    let (cur, booted) = (link("current"), std::fs::read_to_string("/run/deployment").unwrap_or_default().trim().to_string());
    for e in std::fs::read_dir(&d).into_iter().flatten().flatten() { if e.file_type().is_ok_and(|t| t.is_dir()) { let n = e.file_name().to_string_lossy().into_owned(); s.deployments.push((n.clone(), n == booted, Some(&n) == cur.as_ref())) } }
    s.deployments.sort_by(|a, b| b.cmp(a));
    let db = pkg::Db::system(); s.gens = db.generations(); s.gens.reverse(); s.cur = db.current().id;
    s
}
impl S {
    fn work(&self, f: impl FnOnce() -> Option<Work> + Send + 'static) {
        let tx = self.tx.clone();
        let Ok(w) = self.wake.1.try_clone() else { return };
        std::thread::spawn(move || if let Some(r) = f() { let _ = tx.send(r); unsafe { libc::write(w.as_raw_fd(), b"x".as_ptr() as *const _, 1) }; });
    }
    fn refresh(&mut self) {
        self.poll = Instant::now() + Duration::from_secs(2);
        self.work(|| match request(paths::compositor(), &CompReq::State) { Ok(CompMsg::State(s)) => Some(Work::Comp(Box::new(s))), _ => None });
        if self.page == 0 { self.work(|| match request(paths::HW, &HwReq::Snapshot) { Ok(HwResp::Snapshot(s)) => Some(Work::Hw(s)), _ => None }); self.work(|| match request(paths::NET, &NetReq::Status) { Ok(NetResp::Status(s)) => Some(Work::Net(s)), _ => None }) }
        if self.page == 5 && self.sys.live { if self.inst.st.running { self.poll = Instant::now() + Duration::from_millis(400) } self.work(|| match request(paths::HW, &HwReq::InstallStatus) { Ok(HwResp::Install(s)) => Some(Work::Install(s)), _ => None }); if self.inst.disks.is_none() { self.scan() } }
    }
    fn scan(&mut self) { self.work(|| match request(paths::HW, &HwReq::Disks) { Ok(HwResp::Disks(d)) => Some(Work::Disks(d)), Ok(HwResp::Err { msg }) => Some(Work::Msg(msg)), Err(e) => Some(Work::Msg(e.to_string())), _ => None }) }
    /// The Install page only exists in a live session.
    fn pages(&self) -> usize { if self.sys.live { 6 } else { 5 } }
    fn typing(&self) -> bool { self.page == 5 && self.sys.live && !self.inst.st.running && !self.inst.st.done }
    fn comp(&mut self, q: CompReq) { self.work(move || match request(paths::compositor(), &q) { Ok(CompMsg::Err { msg }) => Some(Work::Msg(msg)), Err(e) => Some(Work::Msg(e.to_string())), _ => match request(paths::compositor(), &CompReq::State) { Ok(CompMsg::State(s)) => Some(Work::Comp(Box::new(s))), _ => None } }) }
    fn set_theme(&mut self, q: ThemeReq) { self.work(move || match request(paths::theme(), &q) { Ok(ThemeResp::Err { msg }) => Some(Work::Msg(msg)), Err(e) => Some(Work::Msg(e.to_string())), _ => None }) }
    fn shell_conf(&mut self, k: &str, v: serde_json::Value) {
        // Merge into the file so keys owned by the shell survive.
        let p = home(".config/os/shell.json");
        let mut j: serde_json::Value = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|j: &serde_json::Value| j.is_object()).unwrap_or(serde_json::json!({}));
        j[k] = v;
        if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
        let t = p.with_extension("new");
        match std::fs::write(&t, j.to_string()).and_then(|_| std::fs::rename(&t, &p)) { Ok(_) => self.msg = Some(("Saved. The clock follows within a minute.".into(), Instant::now())), Err(e) => self.msg = Some((e.to_string(), Instant::now())) }
        self.shell = j
    }
    fn thumbs(&mut self) {
        if !self.walls.is_empty() { return }
        for d in ["/usr/share/wallpapers".into(), home("Pictures")] {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); let n = p.to_string_lossy().into_owned(); if e.file_type().is_ok_and(|t| t.is_file()) && [".jpg", ".jpeg", ".png"].iter().any(|x| n.to_lowercase().ends_with(x)) && self.walls.len() < 24 { self.walls.push((n, None)) } }
        }
        self.walls.sort_by(|a, b| a.0.cmp(&b.0));
        let v: Vec<String> = self.walls.iter().map(|w| w.0.clone()).collect();
        let tx = self.tx.clone(); let Ok(w) = self.wake.1.try_clone() else { return };
        // One decoder at a time keeps memory use flat.
        std::thread::spawn(move || for p in v { if let Ok(i) = Image::load(&p) { let _ = tx.send(Work::Thumb(p, i.cover(400, 225))); unsafe { libc::write(w.as_raw_fd(), b"x".as_ptr() as *const _, 1) }; } });
    }
    fn go(&mut self, p: usize) { self.page = p; self.scroll = 0.; self.armed = None; if p == 2 { self.thumbs() } if p == 4 { self.sys = system() } self.refresh() }
    /// First click arms, second confirms.
    fn sure(&mut self, h: &Hit) -> bool { if self.armed.as_ref().is_some_and(|(k, t)| k == h && t.elapsed() < Duration::from_secs(4)) { self.armed = None; true } else { self.armed = Some((h.clone(), Instant::now())); false } }
    fn click(&mut self, h: Hit) {
        match h.clone() {
            Hit::Page(p) => self.go(p),
            Hit::Mode(width, height, refresh) => self.comp(CompReq::SetMode { width, height, refresh }),
            Hit::Scale(scale) => self.comp(CompReq::SetScale { scale }),
            Hit::Reduced => { let reduced = !self.comp.reduced; self.comp(CompReq::Reduced { reduced }) }
            Hit::Layout(layout) => self.comp(CompReq::SetLayout { layout }),
            Hit::Keyboard(l) => self.comp(CompReq::KeyboardLayout { layout: l.into() }),
            Hit::Zone(z) => self.shell_conf("tz", z.into()),
            Hit::Clock => { let v = self.shell["clock12"] != true; self.shell_conf("clock12", v.into()) }
            Hit::Wall(path) => self.set_theme(ThemeReq::SetWallpaper { path }),
            Hit::Theme(mode) => self.set_theme(ThemeReq::SetMode { mode }),
            Hit::Profile(profile) => { self.hw.profile = Some(profile); self.work(move || match request(paths::HW, &HwReq::SetProfile { profile }) { Ok(HwResp::Err { msg }) => Some(Work::Msg(msg)), _ => None }) }
            Hit::Disk(d) => self.inst.sel = d, Hit::Field(i) => self.inst.field = i, Hit::Rescan => self.scan(),
            Hit::Install => if let Some(m) = self.inst.problem() { self.msg = Some((m.into(), Instant::now())) } else if self.sure(&h) {
                let (disk, password) = (self.inst.sel.clone(), self.inst.pw[0].clone()); self.inst.st = InstallState { running: true, step: "Starting".into(), ..Default::default() };
                self.work(move || match request(paths::HW, &HwReq::Install { disk, password }) { Ok(HwResp::Ok) => None, Ok(HwResp::Err { msg }) => Some(Work::Install(InstallState { error: Some(msg), ..Default::default() })), Err(e) => Some(Work::Install(InstallState { error: Some(e.to_string()), ..Default::default() })), _ => None })
            },
            Hit::Restart => self.work(|| match request(paths::HW, &HwReq::Power { action: PowerAction::Reboot }) { Ok(HwResp::Err { msg }) => Some(Work::Msg(msg)), _ => None }),
            Hit::Rollback(id) => if self.sure(&h) { self.comp(CompReq::Spawn { argv: ["terminal", "-e", "/usr/bin/sh", "-c"].iter().map(|s| s.to_string()).chain([format!("sudo osctl rollback {id}; echo; echo 'Restart to use it. Press Enter to close.'; head -n 1 > /dev/null")]).collect() }) },
            Hit::PkgRollback(id) => if self.sure(&h) { self.comp(CompReq::Spawn { argv: ["terminal", "-e", "/usr/bin/sh", "-c"].iter().map(|s| s.to_string()).chain([format!("sudo pkg rollback {id}; echo; echo 'Press Enter to close.'; head -n 1 > /dev/null")]).collect() }) },
        }
    }
}

/// Drawing cursor for the content column.
struct P<'a, 'b> { v: &'a mut Canvas<'b>, t: Theme, x: f32, y: f32, w: f32, hits: Vec<(Rect, Hit)>, over: Option<Hit>, armed: Option<Hit> }
impl P<'_, '_> {
    fn head(&mut self, s: &str) { self.y += 12.; self.v.text(self.x + 4., self.y, s, Semi, 13., c(self.t.primary)); self.y += 26. }
    fn card(&mut self, h: f32) -> Rect { let r = Rect::new(self.x, self.y, self.w, h); self.v.rrect(r, 18., c(self.t.surface_container)); self.y += h + 8.; r }
    fn rows(&mut self, rows: &[(&str, String)]) {
        let r = self.card(rows.len() as f32 * 34. + 8.);
        for (i, (a, b)) in rows.iter().enumerate() { let q = Rect::new(r.x + 18., r.y + 4. + i as f32 * 34., r.w - 36., 34.); if i > 0 { self.v.rrect(Rect::new(q.x, q.y, q.w, 1.), 0., c(self.t.outline).a(0.2)) } self.v.label(Rect { w: 150., ..q }, a, Regular, 13., c(self.t.on_surface_dim)); self.v.label(Rect::new(q.x + 160., q.y, q.w - 160., q.h), b, Medium, 13., c(self.t.on_surface)); }
    }
    fn chips(&mut self, v: Vec<(String, bool, Hit)>) {
        let (mut x, h) = (self.x, 34.);
        for (s, on, hit) in v {
            let w = text_width(&s, Medium, 13.) + 30.;
            if x + w > self.x + self.w { x = self.x; self.y += h + 8. }
            let r = Rect::new(x, self.y, w, h);
            self.v.rrect(r, 17., c(if on { self.t.primary } else { self.t.surface_high })); if self.over.as_ref() == Some(&hit) && !on { self.v.rrect(r, 17., c(self.t.on_surface).a(0.07)) }
            self.v.text_center(r, &s, Medium, 13., c(if on { self.t.on_primary } else { self.t.on_surface })); self.hits.push((r, hit)); x += w + 8.
        }
        self.y += h + 8.
    }
    fn switch(&mut self, a: &str, b: &str, on: bool, h: Hit) {
        let r = self.card(56.);
        self.v.label(Rect::new(r.x + 18., r.y + 9., r.w - 100., 20.), a, Medium, 13.5, c(self.t.on_surface)); self.v.label(Rect::new(r.x + 18., r.y + 29., r.w - 100., 17.), b, Regular, 12., c(self.t.on_surface_dim));
        let k = Rect::new(r.right() - 64., r.cy() - 13., 46., 26.); self.v.rrect(k, 13., c(if on { self.t.primary } else { self.t.surface_high })); if !on { self.v.stroke(k, 13., 1.5, c(self.t.outline)) } self.v.circle(if on { k.right() - 13. } else { k.x + 13. }, k.cy(), if on { 9. } else { 7. }, c(if on { self.t.on_primary } else { self.t.on_surface_dim })); self.hits.push((r, h))
    }
    fn restore(&mut self, a: &str, b: &str, tag: Option<&str>, h: Option<Hit>) {
        let r = self.card(56.); self.v.icon(r.x + 28., r.cy(), ic::HISTORY, 21., c(self.t.primary));
        self.v.label(Rect::new(r.x + 54., r.y + 9., r.w - 190., 20.), a, Medium, 13.5, c(self.t.on_surface)); self.v.label(Rect::new(r.x + 54., r.y + 29., r.w - 190., 17.), b, Regular, 12., c(self.t.on_surface_dim));
        if let Some(t) = tag { let w = text_width(t, Medium, 12.) + 22.; let k = Rect::new(r.right() - 14. - w, r.cy() - 13., w, 26.); self.v.rrect(k, 13., c(self.t.primary_container)); self.v.text_center(k, t, Medium, 12., c(self.t.on_primary_container)) }
        else if let Some(h) = h { let on = self.armed.as_ref() == Some(&h); let t = if on { "Click to confirm" } else { "Roll back" }; let w = text_width(t, Medium, 12.) + 26.; let k = Rect::new(r.right() - 14. - w, r.cy() - 14., w, 28.); self.v.rrect(k, 14., c(if on { self.t.error } else { self.t.surface_high })); self.v.text_center(k, t, Medium, 12., c(if on { self.t.on_error } else { self.t.on_surface })); self.hits.push((k, h)) }
    }
    fn note(&mut self, s: &str) {
        // Wrap by words.
        let mut l = String::new();
        for w in s.split(' ').chain([""]) { let n = if l.is_empty() { w.to_string() } else { format!("{l} {w}") }; if text_width(&n, Regular, 12.5) > self.w - 8. || w.is_empty() { self.v.text(self.x + 4., self.y, &l, Regular, 12.5, c(self.t.on_surface_dim)); self.y += 19.; l = w.into() } else { l = n } }
        self.y += 6.
    }
}
impl S {
    fn page(&self, p: &mut P) {
        let g = |k: u64| if k >= 1048576 { format!("{:.1} GiB", k as f64 / 1048576.) } else { format!("{} MiB", k / 1024) };
        let h = &self.hw; let s = &self.comp;
        match self.page {
            0 => {
                p.head("Computer"); p.rows(&[("Model", h.board.clone()), ("Firmware", h.firmware.clone()), ("System", os_release("PRETTY_NAME").unwrap_or_default()), ("Kernel", h.kernel.clone())]);
                p.head("Processor and memory"); p.rows(&[("Processor", h.cpu_model.clone()), ("Threads", format!("{}, now at {} MHz", h.cpu_cores, h.cpu_mhz)), ("Load", format!("{:.0}% now, {:.2} average", h.cpu_pct, h.load1)), ("Memory", format!("{} used of {}", g(h.mem_used_kb), g(h.mem_total_kb))), ("Compressed swap", if h.swap_total_kb > 0 { format!("{} used of {}{}", g(h.swap_used_kb), g(h.swap_total_kb), if h.swap_used_kb > 1024 { format!(", {:.1}:1", h.zram_ratio) } else { String::new() }) } else { "Off".into() }), ("Temperature", h.temp_c.map_or("No sensor".into(), |t| format!("{t:.0} °C")))]);
                p.head("Graphics"); p.rows(&[("Adapter", h.gpu.clone()), ("Tier", format!("{}: {}", s.tier, s.tier_reason)), ("Display", format!("{}, {} × {} at {} Hz", s.output, s.width, s.height, s.refresh))]);
                p.head("Storage"); let d: Vec<_> = h.disks.iter().map(|d| (d.name.as_str(), format!("{} used of {} on {}", g(d.used_kb), g(d.total_kb), d.mount))).collect(); if d.is_empty() { p.note("No writable disk is mounted. The live session keeps changes in memory.") } else { p.rows(&d) }
                p.head("Network"); let n: Vec<_> = self.net.ifaces.iter().map(|i| (i.name.as_str(), match &i.addr { Some(a) => format!("{a}, {}", i.driver), None if i.wireless => format!("{} (Wi-Fi is not supported yet)", i.driver), None => format!("{}, {}", if i.carrier { "no address" } else { "no cable" }, i.driver) })).collect(); if n.is_empty() { p.note("No network adapter found.") } else { p.rows(&n) }
                if let Some(b) = &h.battery { p.head("Battery"); p.rows(&[("Charge", format!("{}%, {}", b.pct, if b.charging { "charging" } else { "on battery" })), ("Power", format!("{:.1} W", b.watts)), ("Health", b.health_pct.map_or("Unknown".into(), |h| format!("{h}% of design capacity")))]) }
                if h.profiles_supported { p.head("Power profile"); p.chips([(PowerProfile::PowerSaver, "Power saver"), (PowerProfile::Balanced, "Balanced"), (PowerProfile::Performance, "Performance")].into_iter().map(|(a, n)| (n.into(), h.profile == Some(a), Hit::Profile(a))).collect()) }
            }
            1 => {
                p.head(&format!("Resolution of {}", s.output)); let mut m = s.modes.clone(); m.sort_by(|a, b| b.cmp(a)); m.dedup(); p.chips(m.into_iter().take(18).map(|m| (format!("{} × {}  {} Hz", m.0, m.1, m.2), m == (s.width, s.height, s.refresh), Hit::Mode(m.0, m.1, m.2))).collect());
                p.head("Scale"); p.chips(SCALES.iter().map(|k| (format!("{:.0}%", k * 100.), (s.scale - k).abs() < 0.01, Hit::Scale(*k))).collect());
                p.head("Tiling"); p.chips([(Layout::Bsp, "Split"), (Layout::Master, "Master and stack"), (Layout::Scroll, "Scrolling columns")].into_iter().map(|(l, n)| (n.into(), s.layout == Some(l), Hit::Layout(l))).collect());
                p.head("Motion"); p.switch("Reduce motion", "Windows and workspaces change without animation", s.reduced, Hit::Reduced);
                p.head("Keyboard layout"); p.chips(KEYS.iter().map(|(k, n)| (n.to_string(), s.keyboard == *k, Hit::Keyboard(k))).collect()); p.note("With two layouts, Alt + Shift switches between them.");
                p.head("Time"); p.chips(ZONES.iter().map(|(z, n)| (n.to_string(), self.shell["tz"].as_str().unwrap_or("") == *z, Hit::Zone(z))).collect()); p.switch("12-hour clock", "Show am and pm", self.shell["clock12"] == true, Hit::Clock);
            }
            2 => {
                p.head("Appearance"); p.chips([(Mode::Auto, "Follow the wallpaper"), (Mode::Dark, "Dark"), (Mode::Light, "Light")].into_iter().map(|(m, n)| (n.into(), self.theme.mode == m, Hit::Theme(m))).collect());
                p.head("Wallpaper"); let n = ((p.w + 10.) / 210.).floor().max(1.); let w = (p.w - 10. * (n - 1.)) / n; let hh = (w * 9. / 16.).round();
                for (i, (f, im)) in self.walls.iter().enumerate() {
                    let r = Rect::new(p.x + (i as f32 % n) * (w + 10.), p.y + (i as f32 / n).floor() * (hh + 10.), w, hh); p.v.rrect(r, 16., c(p.t.surface_high));
                    if let Some(im) = im { let k = p.v.s; p.v.image(r, &im.cover((r.w * k) as i32, (r.h * k) as i32), 16.) }
                    if self.theme.wallpaper == *f { p.v.stroke(r, 16., 3., c(p.t.primary)); let b = Rect::new(r.right() - 34., r.y + 8., 26., 26.); p.v.rrect(b, 13., c(p.t.primary)); p.v.icon(b.cx(), b.cy(), ic::CHECK, 17., c(p.t.on_primary)) } p.hits.push((r, Hit::Wall(f.clone())))
                }
                p.y += (self.walls.len() as f32 / n).ceil() * (hh + 10.); p.note("Pictures in ~/Pictures appear here too.");
                p.head("Palette"); let t = p.t.clone(); let sw = [("Primary", t.primary, t.on_primary), ("Container", t.primary_container, t.on_primary_container), ("Secondary", t.secondary_container, t.on_secondary_container), ("Surface", t.surface_high, t.on_surface), ("Error", t.error, t.on_error)]; let w = (p.w - 32.) / 5.;
                for (i, (n, b, f)) in sw.into_iter().enumerate() { let r = Rect::new(p.x + i as f32 * (w + 8.), p.y, w, 64.); p.v.rrect(r, 16., c(b)); p.v.label(Rect::new(r.x + 12., r.y + 12., r.w - 16., 18.), n, Medium, 12.5, c(f)); p.v.label(Rect::new(r.x + 12., r.y + 32., r.w - 16., 18.), &format!("{:.1}:1", theme_engine::contrast(b, f)), Regular, 12., c(f)); } p.y += 74.;
                p.note(&format!("Text contrast is shown on each colour; 4.5:1 is the accessibility minimum. Generated in {:.1} ms.", self.theme.generated_us as f32 / 1000.));
            }
            3 => for (n, b) in BINDS {
                p.head(n); let r = p.card(b.len() as f32 * 38. + 8.);
                for (i, (k, d)) in b.iter().enumerate() {
                    let y = r.y + 4. + i as f32 * 38.; p.v.label(Rect::new(r.x + 18., y, r.w * 0.42, 38.), d, Regular, 13., c(p.t.on_surface));
                    let mut x = r.x + r.w * 0.46; for (j, s) in k.split(" + ").enumerate() { if j > 0 { p.v.label(Rect::new(x, y, 14., 38.), "+", Regular, 12., c(p.t.on_surface_dim)); x += 13. } let w = text_width(s, Medium, 12.) + 18.; let q = Rect::new(x, y + 7., w, 24.); p.v.rrect(q, 8., c(p.t.surface_high)); p.v.stroke(q, 8., 1., c(p.t.outline).a(0.4)); p.v.text_center(q, s, Medium, 12., c(p.t.on_surface)); x += w + 5. }
                }
            },
            5 => {
                let i = &self.inst; if !self.sys.live { p.note("Installing is only possible from the live medium."); return; }
                if i.st.running || i.st.done {
                    p.head(if i.st.done { "Ferrite is installed" } else { "Installing" }); let r = p.card(76.);
                    p.v.label(Rect::new(r.x + 18., r.y + 14., r.w - 100., 20.), &i.st.step, Medium, 13.5, c(p.t.on_surface)); let k = format!("{}%", i.st.pct); p.v.text(r.right() - 18. - text_width(&k, Medium, 13.5), r.y + 16., &k, Medium, 13.5, c(p.t.on_surface_dim));
                    let b = Rect::new(r.x + 18., r.y + 48., r.w - 36., 8.); p.v.rrect(b, 4., c(p.t.surface_high)); if i.st.pct > 0 { p.v.rrect(Rect { w: (b.w * i.st.pct.min(100) as f32 / 100.).max(8.), ..b }, 4., c(p.t.primary)) }
                    if i.st.done { p.note("Restart now. The CD opens by itself; take out the CD or USB stick when the screen goes dark. If this live session comes back, it was still in. Sign in as \"user\" with the password you chose."); p.y += 6.; p.chips(vec![("Restart now".into(), true, Hit::Restart)]) } else { p.note("Keep the computer switched on. You can use other windows meanwhile.") }
                    return
                }
                if let Some(e) = &i.st.error { let r = p.card(48.); p.v.rrect(r, 18., c(p.t.error)); p.v.label(Rect::new(r.x + 18., r.y, r.w - 36., r.h), &format!("Not installed: {e}"), Medium, 13., c(p.t.on_error)); }
                if let Some(d) = i.disks.iter().flatten().find(|d| d.installed) { let r = p.card(56.); p.v.icon(r.x + 28., r.cy(), ic::CHECK, 21., c(p.t.primary)); p.v.label(Rect::new(r.x + 54., r.y + 9., r.w - 70., 20.), &format!("Ferrite is already installed on {}", d.dev), Medium, 13.5, c(p.t.on_surface)); p.v.label(Rect::new(r.x + 54., r.y + 29., r.w - 70., 17.), "To use it, take out the CD or USB stick and restart.", Regular, 12., c(p.t.on_surface_dim)); }
                p.head("1. Choose the disk"); p.note("Everything on the chosen disk is erased, including other systems.");
                match &i.disks {
                    None => p.note("Looking for disks…"),
                    Some(d) if d.is_empty() => p.note("No disk was found. In VirtualBox, add a virtual hard disk of 8 GB or more in Settings, Storage."),
                    Some(d) => for d in d {
                        let on = i.sel == d.dev; let r = p.card(56.); if on { p.v.stroke(r, 18., 2., c(p.t.primary)) } let dim = d.blocked.is_some(); let f = c(if dim { p.t.on_surface_dim } else { p.t.on_surface });
                        p.v.icon(r.x + 28., r.cy(), ic::HARD_DRIVE, 21., c(if dim { p.t.on_surface_dim } else { p.t.primary })); p.v.label(Rect::new(r.x + 54., r.y + 9., r.w - 100., 20.), &format!("{}, {:.1} GB", d.model, d.bytes as f64 / 1e9), Medium, 13.5, f);
                        p.v.label(Rect::new(r.x + 54., r.y + 29., r.w - 100., 17.), &format!("{}{}{}", d.dev, if d.removable { ", removable" } else { "" }, d.blocked.as_ref().map(|b| format!(", {b}")).unwrap_or_default()), Regular, 12., c(p.t.on_surface_dim));
                        if on { p.v.icon(r.right() - 28., r.cy(), ic::CHECK, 20., c(p.t.primary)) } if !dim { p.hits.push((r, Hit::Disk(d.dev.clone()))) }
                    }
                }
                p.chips(vec![("Look again".into(), false, Hit::Rescan)]);
                p.head("2. Choose a password"); let w = (p.w - 10.) / 2.;
                for (k, n) in ["Password", "Password again"].iter().enumerate() {
                    let r = Rect::new(p.x + k as f32 * (w + 10.), p.y, w, 46.); p.v.rrect(r, 14., c(p.t.surface_container)); let on = i.field == k; p.v.stroke(r, 14., if on { 2. } else { 1. }, c(if on { p.t.primary } else { p.t.outline }));
                    let l = i.pw[k].chars().count(); if l == 0 { p.v.label(Rect::new(r.x + 16., r.y, r.w - 30., r.h), n, Regular, 13., c(p.t.on_surface_dim)); }
                    let fit = l.min(((r.w - 40.) / 13.) as usize); for q in 0..fit { p.v.circle(r.x + 21. + q as f32 * 13., r.cy(), 4., c(p.t.on_surface)) } if on && l > 0 { p.v.rrect(Rect::new(r.x + 18. + fit as f32 * 13., r.y + 14., 2., 18.), 1., c(p.t.primary)) } p.hits.push((r, Hit::Field(k)))
                }
                p.y += 54.; p.note("The password is for the user \"user\", for unlocking the screen and for sudo.");
                p.head("3. Install"); let ok = i.problem().is_none(); let sure = p.armed == Some(Hit::Install); let t = if sure { format!("Click again to erase {}", i.sel) } else { "Erase the disk and install".into() };
                p.chips(vec![(t, ok, Hit::Install)]); if let Some(m) = i.problem() { p.note(m) }
            }
            _ => {
                p.head("System versions");
                if self.sys.live { p.note("This is a live session: changes are lost at power off. Open Install to put the system on a disk; versions and rollback are available there.") }
                else { for (id, booted, cur) in &self.sys.deployments { p.restore(id, if *cur && !booted { "Starts at the next boot" } else if *booted { "Running now" } else { "Kept for rollback" }, if *booted && *cur { Some("Current") } else if *cur { Some("Next boot") } else { None }, Some(Hit::Rollback(id.clone()))) } p.note("Your files in /home are shared by every version and are not changed by a rollback. A new version that fails to reach the desktop three times is rolled back automatically.") }
                p.head("Package history");
                if self.sys.gens.is_empty() { p.note("No packages have been installed.") }
                for g in self.sys.gens.iter().take(12) { let k = g.packages.len(); p.restore(&format!("{}. {}", g.id, g.reason), &format!("{k} package{}", if k == 1 { "" } else { "s" }), (g.id == self.sys.cur).then_some("Current"), Some(Hit::PkgRollback(g.id))) }
                p.head("Update"); p.note("Copy a root image to this computer and run: sudo osctl update root.squashfs");
            }
        }
    }
}
impl App for S {
    fn fds(&self) -> Vec<RawFd> { let mut v = vec![self.wake.0.as_raw_fd()]; if let Some(t) = &self.c_theme { v.push(t.as_raw_fd()) } v }
    fn ready(&mut self, ui: &mut Ui, fd: RawFd) {
        if fd == self.wake.0.as_raw_fd() {
            let mut b = [0u8; 64]; unsafe { libc::read(fd, b.as_mut_ptr() as *mut _, 64) };
            while let Ok(w) = self.rx.try_recv() { match w { Work::Comp(s) => self.comp = *s, Work::Hw(h) => self.hw = *h, Work::Net(n) => self.net = n, Work::Thumb(p, i) => if let Some(w) = self.walls.iter_mut().find(|w| w.0 == p) { w.1 = Some(i) }, Work::Msg(m) => self.msg = Some((m, Instant::now())),
                Work::Install(i) => { if i.running != self.inst.st.running { self.scroll = 0.; self.poll = Instant::now() } if i.error.is_some() && self.inst.st.running { self.scan() } if i.done { self.inst.pw = Default::default() } self.inst.st = i }
                Work::Disks(d) => { let free: Vec<_> = d.iter().filter(|d| d.blocked.is_none()).collect(); if !free.iter().any(|d| d.dev == self.inst.sel) { self.inst.sel = match &free[..] { [one] => one.dev.clone(), _ => String::new() } } self.inst.disks = Some(d) } } }
        } else if let Some(l) = &mut self.c_theme { let v: Vec<ThemeResp> = l.read(); if l.closed { self.c_theme = None } for t in v { if let ThemeResp::Theme(t) = t { self.theme = *t } } }
        ui.redraw(self.id)
    }
    fn tick(&mut self, ui: &mut Ui) -> Option<Duration> {
        let n = Instant::now();
        if n >= self.poll { self.refresh() }
        if self.msg.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(5)) { self.msg = None; ui.redraw(self.id) }
        if self.armed.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(4)) { self.armed = None; ui.redraw(self.id) }
        if self.c_theme.is_none() { self.c_theme = Lines::connect(paths::theme()).ok(); if let Some(t) = &mut self.c_theme { t.send(&ThemeReq::Subscribe) } }
        Some(self.poll.saturating_duration_since(n))
    }
    fn event(&mut self, ui: &mut Ui, id: Id, ev: Ev) {
        match ev {
            Ev::Close => ui.quit = true,
            Ev::Move(x, y) => { let h = self.hits.iter().rev().find(|(r, _)| r.has(x, y)).map(|h| h.1.clone()); if h == self.over { return } ui.cursor(if h.is_some() { Shape::Pointer } else { Shape::Default }); self.over = h }
            Ev::Leave => self.over = None,
            Ev::Button { button: 0x110, down: true, x, y, .. } => if let Some(h) = self.hits.iter().rev().find(|(r, _)| r.has(x, y)).map(|h| h.1.clone()) { self.click(h) },
            Ev::Scroll { dy, .. } => self.scroll = (self.scroll + dy * 3.).clamp(0., self.max),
            Ev::Key { sym: s, mods, text, .. } => match s {
                sym::KEY_Tab | sym::KEY_Page_Down if mods.ctrl => self.go((self.page + 1) % self.pages()), sym::KEY_ISO_Left_Tab | sym::KEY_Page_Up if mods.ctrl => self.go((self.page + self.pages() - 1) % self.pages()),
                sym::KEY_Down => self.scroll = (self.scroll + 60.).min(self.max), sym::KEY_Up => self.scroll = (self.scroll - 60.).max(0.), sym::KEY_Page_Down => self.scroll = (self.scroll + 400.).min(self.max), sym::KEY_Page_Up => self.scroll = (self.scroll - 400.).max(0.),
                sym::KEY_Tab | sym::KEY_ISO_Left_Tab if self.typing() => self.inst.field ^= 1, sym::KEY_Return | sym::KEY_KP_Enter if self.typing() => if self.inst.field == 0 { self.inst.field = 1 } else { self.click(Hit::Install) },
                sym::KEY_BackSpace if self.typing() => { let f = self.inst.field; if mods.ctrl { self.inst.pw[f].clear() } else { self.inst.pw[f].pop(); } }
                _ if self.typing() && !mods.ctrl && !text.is_empty() => { let f = self.inst.field; if self.inst.pw[f].len() < 128 { self.inst.pw[f].extend(text.chars().filter(|c| !c.is_control())) } }
                sym::KEY_1..=sym::KEY_5 => self.go((s - sym::KEY_1) as usize), _ => return,
            },
            Ev::Resized => {}
            _ => return,
        }
        ui.redraw(id)
    }
    fn draw(&mut self, _: &mut Ui, _: Id, v: &mut Canvas) {
        let t = self.theme.clone(); let (w, h) = (v.width(), v.height());
        v.clear(c(t.surface));
        let slim = w < 620.; let nav = if slim { 68. } else { 196. };
        let mut hits = vec![];
        v.rrect(Rect::new(10., 10., nav - 10., h - 20.), 18., c(t.surface_container));
        for (i, (n, ico)) in PAGES.iter().take(self.pages()).enumerate() {
            let r = Rect::new(18., 18. + i as f32 * 48., nav - 26., 42.); let on = i == self.page;
            if on { v.rrect(r, 21., c(t.primary_container)) } else if self.over == Some(Hit::Page(i)) { v.rrect(r, 21., c(t.surface_high)) }
            let f = c(if on { t.on_primary_container } else { t.on_surface }); v.icon(if slim { r.cx() } else { r.x + 24. }, r.cy(), *ico, 20., f); if !slim { v.label(Rect::new(r.x + 46., r.y, r.w - 50., r.h), n, if on { Semi } else { Medium }, 13.5, f); } hits.push((r, Hit::Page(i)))
        }
        let area = Rect::new(nav + 8., 0., w - nav - 8., h); let cw = (area.w - 40.).min(760.); let x = area.x + (area.w - cw) / 2.;
        let top = 64.; let s0 = self.scroll;
        v.text(x + 4., 20., PAGES[self.page].0, Bold, 24., c(t.on_surface));
        let body = Rect::new(area.x, top, area.w, h - top);
        let (end, ph) = v.clipped(body, |v| { let mut p = P { v, t: t.clone(), x, y: top - s0, w: cw, hits: vec![], over: self.over.clone(), armed: self.armed.as_ref().map(|a| a.0.clone()) }; self.page(&mut p); (p.y + s0, p.hits) });
        // Rows scrolled under the heading must not catch clicks.
        hits.extend(ph.into_iter().filter(|(r, _)| r.cy() > top));
        self.max = (end + 16. - h).max(0.); self.scroll = self.scroll.min(self.max);
        if self.max > 0. { let l = (body.h * body.h / (body.h + self.max)).max(30.); v.rrect(Rect::new(w - 8., top + (body.h - l - 8.) * (self.scroll / self.max), 4., l), 2., c(t.on_surface).a(0.3)) }
        if let Some((m, _)) = &self.msg { let tw = (text_width(m, Medium, 13.) + 40.).min(area.w - 20.); let r = Rect::new(area.cx() - tw / 2., h - 58., tw, 40.); v.rrect(r, 20., c(t.on_surface)); v.label(Rect::new(r.x + 20., r.y, r.w - 38., r.h), m, Medium, 13., c(t.surface)); }
        self.hits = hits
    }
}
fn main() {
    let page = std::env::args().nth(1).and_then(|a| PAGES.iter().position(|p| p.0.eq_ignore_ascii_case(&a))).unwrap_or(0);
    if let Err(e) = run(page) { eprintln!("settings: {e}"); std::process::exit(1) }
}
fn run(page: usize) -> Result<(), String> {
    let (mut ui, q) = client::connect()?;
    let id = ui.toplevel("Settings", "settings", 900, 640, (420, 320)).ok_or("the compositor has no window support")?;
    let (tx, rx) = channel(); let mut p = [0; 2];
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 { return Err("pipe".into()) }
    let wake = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    let theme = match request(paths::theme(), &ThemeReq::Get) { Ok(ThemeResp::Theme(t)) => *t, _ => theme_engine::fallback() };
    let shell = std::fs::read(home(".config/os/shell.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut s = S { inst: Inst::default(), id, page, theme, comp: CompState::default(), hw: HwSnapshot::default(), net: NetStatus::default(), sys: system(), shell, walls: vec![], hits: vec![], over: None, scroll: 0., max: 0., msg: None, armed: None, c_theme: None, tx, rx, wake, poll: Instant::now() };
    s.go(page);
    client::run(ui, q, &mut s)
}
