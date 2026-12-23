//! Desktop shell: bar, launcher, side panel, on-screen display, notifications and lock screen.
//! It only talks to the compositor and daemons through sockets, so it can crash or be restarted without losing windows.
use common_ipc::*;
use serde::{Deserialize, Serialize};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixListener;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use ui::client::{self, sym, Anchor, App, Ev, Id, Layer, LayerOpts, Ui};
use ui::{icons as ic, image::Image, text_width, Canvas, Face::*, Hits, Rect, Spring, C};
mod draw;
mod launch;
use launch::{Act, Index, Item};

pub const BAR: f32 = 40.;
pub const LW: f32 = 660.;
pub const LH: f32 = 560.;
pub const PW: f32 = 384.;
pub const ROW: f32 = 52.;
#[derive(Clone, Debug, PartialEq)]
pub enum Hit { Ws(usize), Launcher, Panel, Page(usize), Item(usize), Mute, Vol, Bri, Profile(PowerProfile), Net, Dnd, Mode, Layout, Power(PowerAction), Lock, Settings, Toast(u32), Clear, Month(i32) }
#[derive(Clone)]
pub struct Note { pub id: u32, pub app: String, pub title: String, pub body: String, pub urgent: bool, pub at: Instant, pub time: String }
enum Work { Wall(Image), Auth(bool), Net(NetStatus), Index(Box<Index>), Msg(String) }
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Conf { pub dnd: bool, /** POSIX TZ string, e.g. "IST-5:30" */ pub tz: String, pub clock12: bool }
pub struct Launch { pub id: Id, pub q: String, pub items: Vec<Item>, pub sel: usize, pub top: usize, pub w: Spring, pub h: Spring, pub open: Spring, pub closing: bool, pub month: i32, pub armed: Option<(usize, Instant)> }
pub struct Panel { pub id: Id, pub x: Spring, pub page: usize, pub closing: bool, pub scroll: f32 }
pub struct Lock { pub id: Id, pub pass: String, pub busy: bool, pub msg: String, pub shake: Spring, pub wall: Option<Image>, pub shown: bool }
pub struct Osd { pub id: Id, pub icon: char, pub val: f32, pub until: Instant, pub a: Spring }

pub struct S {
    pub theme: Theme, pub comp: CompState, pub hw: HwSnapshot, pub net: NetStatus, pub conf: Conf, pub hits: Hits<(Id, Hit)>, pub over: Option<(Id, Hit)>,
    pub bar: Id, pub launch: Option<Launch>, pub panel: Option<Panel>, pub lock: Option<Lock>, pub osd: Option<Osd>, pub toasts: Option<Id>, pub notes: Vec<Note>, pub live_notes: Vec<u32>, next: u32,
    pub index: Index, pub cpu: Vec<f32>, pub mem: Vec<f32>, pub ws_x: Spring, drag: Option<(Rect, Hit)>, pub armed: Option<(Hit, Instant)>, dismissed: Instant, sent_vol: Instant, minute: i64, last: Instant, net_at: Instant,
    c_comp: Option<Lines>, c_theme: Option<Lines>, c_hw: Option<Lines>, retry: Instant, srv: UnixListener, peers: Vec<Lines>, tx: Sender<Work>, rx: Receiver<Work>, wake: (OwnedFd, OwnedFd), synced: bool, conf_at: Option<std::time::SystemTime>,
}

pub fn now() -> libc::tm { unsafe { let t = libc::time(std::ptr::null_mut()); let mut m: libc::tm = std::mem::zeroed(); libc::localtime_r(&t, &mut m); m } }
fn conf_path() -> std::path::PathBuf { std::path::PathBuf::from(std::env::var("HOME").unwrap_or("/root".into())).join(".config/os/shell.json") }
extern "C" { fn tzset(); }
fn bg<Q: Serialize + Send + 'static>(p: impl AsRef<std::path::Path> + Send + 'static, q: Q) { std::thread::spawn(move || { if let Err(e) = request::<_, serde_json::Value>(p, &q) { eprintln!("request: {e}") } }); }

impl S {
    fn work(&self, f: impl FnOnce() -> Work + Send + 'static) {
        let tx = self.tx.clone();
        let Ok(w) = self.wake.1.try_clone() else { return };
        std::thread::spawn(move || { let _ = tx.send(f()); unsafe { libc::write(w.as_raw_fd(), b"x".as_ptr() as *const _, 1) }; });
    }
    pub fn clock(&self) -> String { let t = now(); if self.conf.clock12 { format!("{}:{:02} {}", (t.tm_hour + 11) % 12 + 1, t.tm_min, if t.tm_hour < 12 { "am" } else { "pm" }) } else { format!("{:02}:{:02}", t.tm_hour, t.tm_min) } }
    pub fn center(&self) -> String { let t = now(); format!("{} {}  {}", draw::DAYS[t.tm_wday as usize % 7], t.tm_mday, self.clock()) }
    fn load_conf(&mut self) {
        let m = std::fs::metadata(conf_path()).and_then(|m| m.modified()).ok();
        if m == self.conf_at && m.is_some() { return }
        self.conf_at = m;
        self.conf = std::fs::read(conf_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !self.conf.tz.is_empty() { std::env::set_var("TZ", &self.conf.tz) } else { std::env::remove_var("TZ") }
        unsafe { tzset() }
    }
    fn save_conf(&mut self) { let p = conf_path(); if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); } if let Ok(b) = serde_json::to_vec_pretty(&self.conf) { let t = p.with_extension("tmp"); if std::fs::write(&t, b).is_ok() { let _ = std::fs::rename(&t, &p); } } self.conf_at = std::fs::metadata(p).and_then(|m| m.modified()).ok() }
    fn open_launcher(&mut self, ui: &mut Ui) {
        if let Some(l) = &mut self.launch { l.closing = !l.closing; let (id, o) = (l.id, if l.closing { 0. } else { 1. }); l.open.to = o; ui.layer_keyboard(id, o > 0.); ui.redraw(id); return }
        if self.lock.is_some() { return }
        self.close_panel(ui);
        let Some(id) = ui.layer(LayerOpts { ns: "launcher", layer: Layer::Overlay, anchor: Anchor::Top, size: (LW as u32, LH as u32), exclusive: -1, margin: (0, 0, 0, 0), keyboard: true }) else { return };
        let mut o = Spring::new(0.); o.to = 1.;
        let w = text_width(&self.center(), Semi, 13.) + 36.;
        self.launch = Some(Launch { id, q: String::new(), items: launch::search("", &self.index), sel: 0, top: 0, w: Spring::new(w), h: Spring::new(BAR - 10.), open: o, closing: false, month: 0, armed: None });
        self.fit_launcher();
        self.work(|| Work::Index(Box::new(launch::index())));
        ui.redraw(self.bar)
    }
    pub fn visible_rows(&self) -> usize { self.launch.as_ref().map_or(0, |l| if l.q.is_empty() { 0 } else { l.items.len().min(8) }) }
    fn fit_launcher(&mut self) {
        let n = self.visible_rows() as f32;
        if let Some(l) = &mut self.launch { let (w, h) = if l.q.is_empty() { (520., 380.) } else { (600., 76. + n.max(1.) * ROW + 10.) }; l.w.to = w; l.h.to = h }
    }
    fn close_launcher(&mut self, ui: &mut Ui) { if let Some(l) = &mut self.launch { if !l.closing { l.closing = true; l.open.to = 0.; ui.layer_keyboard(l.id, false); ui.redraw(l.id) } } }
    fn open_panel(&mut self, ui: &mut Ui) {
        if self.panel.as_ref().is_some_and(|p| !p.closing) { self.close_panel(ui); return }
        if let Some(p) = &mut self.panel { p.closing = false; p.x.to = 1.; ui.redraw(p.id); return }
        if self.lock.is_some() { return }
        self.close_launcher(ui);
        let Some(id) = ui.layer(LayerOpts { ns: "panel", layer: Layer::Overlay, anchor: Anchor::Top | Anchor::Right | Anchor::Bottom, size: (PW as u32 + 16, 0), exclusive: 0, margin: (0, 0, 0, 0), keyboard: true }) else { return };
        let mut x = Spring::new(0.); x.to = 1.;
        self.panel = Some(Panel { id, x, page: 0, closing: false, scroll: 0. });
        self.net_at = Instant::now()
    }
    fn close_panel(&mut self, ui: &mut Ui) { if let Some(p) = &mut self.panel { if !p.closing { p.closing = true; p.x.to = 0.; ui.layer_keyboard(p.id, false); ui.redraw(p.id) } } }
    fn lock_now(&mut self, ui: &mut Ui) {
        if self.lock.is_some() { return }
        self.close_launcher(ui); self.close_panel(ui);
        let Some(id) = ui.lock() else { return };
        self.lock = Some(Lock { id, pass: String::new(), busy: false, msg: String::new(), shake: Spring::new(0.), wall: None, shown: false })
    }
    fn show_osd(&mut self, ui: &mut Ui, icon: char, val: f32) {
        if self.lock.is_some() { return }
        let until = Instant::now() + Duration::from_millis(1400);
        if let Some(o) = &mut self.osd { o.icon = icon; o.val = val; o.until = until; o.a.to = 1.; ui.redraw(o.id); return }
        if let Some(id) = ui.layer(LayerOpts { ns: "osd", layer: Layer::Overlay, anchor: Anchor::Bottom, size: (300, 72), exclusive: 0, margin: (0, 0, 48, 0), keyboard: false }) { ui.input_region(id, &[]); let mut a = Spring::new(0.); a.to = 1.; self.osd = Some(Osd { id, icon, val, until, a }) }
    }
    pub fn vol_icon(&self) -> char { match self.hw.volume { Some(v) if !self.hw.muted && v > 50 => ic::VOLUME_UP, Some(v) if !self.hw.muted && v > 0 => ic::VOLUME_DOWN, _ => ic::VOLUME_OFF } }
    fn set_volume(&mut self, ui: &mut Ui, v: u8, osd: bool) {
        if self.hw.volume.is_none() { if osd { self.notify(ui, "Sound", "No sound device", "This computer has no working audio output.", false) } return }
        self.hw.volume = Some(v); self.hw.muted = false; self.sent_vol = Instant::now(); bg(paths::HW, HwReq::SetVolume { pct: v });
        if osd { self.show_osd(ui, self.vol_icon(), v as f32 / 100.) }
        self.redraw(ui)
    }
    fn set_bright(&mut self, ui: &mut Ui, v: u8, osd: bool) {
        if self.hw.brightness.is_none() { return }
        let v = v.max(2); // never fully dark: the user could not find the way back
        self.hw.brightness = Some(v); self.sent_vol = Instant::now(); bg(paths::HW, HwReq::SetBrightness { pct: v });
        if osd { self.show_osd(ui, ic::BRIGHTNESS_6, v as f32 / 100.) }
        self.redraw(ui)
    }
    fn action(&mut self, ui: &mut Ui, a: ShellAction) {
        use ShellAction::*;
        let (v, b) = (self.hw.volume.unwrap_or(0) as i32, self.hw.brightness.unwrap_or(0) as i32);
        let up = |v: i32, d: i32| (v + d).clamp(0, 100) as u8;
        match a {
            Launcher => self.open_launcher(ui),
            ControlCenter => self.open_panel(ui),
            Lock => self.lock_now(ui),
            VolumeUp => self.set_volume(ui, up(v, 5), true),
            VolumeDown => self.set_volume(ui, up(v, -5), true),
            Mute => if self.hw.volume.is_some() { self.hw.muted = !self.hw.muted; self.sent_vol = Instant::now(); bg(paths::HW, HwReq::SetMute { mute: self.hw.muted }); self.show_osd(ui, self.vol_icon(), if self.hw.muted { 0. } else { v as f32 / 100. }); self.redraw(ui) },
            BrightnessUp => self.set_bright(ui, up(b, 5), true),
            BrightnessDown => self.set_bright(ui, up(b, -5), true),
            Dismiss => { if self.launch.as_ref().is_some_and(|l| !l.closing) || self.panel.as_ref().is_some_and(|p| !p.closing) { self.dismissed = Instant::now() } self.close_launcher(ui); self.close_panel(ui) }
        }
    }
    fn notify(&mut self, ui: &mut Ui, app: &str, title: &str, body: &str, urgent: bool) {
        let cut = |s: &str, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
        let id = self.next; self.next += 1;
        self.notes.push(Note { id, app: cut(app, 40), title: cut(title, 120), body: cut(body, 400), urgent, at: Instant::now(), time: self.clock() });
        if self.notes.len() > 50 { self.notes.remove(0); }
        if !self.conf.dnd || urgent { self.live_notes.push(id); if self.live_notes.len() > 4 { self.live_notes.remove(0); } }
        self.fit_toasts(ui); self.redraw(ui)
    }
    fn fit_toasts(&mut self, ui: &mut Ui) {
        let n = if self.lock.is_some() { 0 } else { self.live_notes.len() } as u32;
        match (n, self.toasts) {
            (0, Some(id)) => { ui.close(id); self.toasts = None; self.hits.0.retain(|h| h.1 .0 != id) }
            (0, None) => {}
            (n, Some(id)) => { ui.resize_layer(id, 356, n * 84 + 8); ui.redraw(id) }
            (n, None) => self.toasts = ui.layer(LayerOpts { ns: "toasts", layer: Layer::Overlay, anchor: Anchor::Top | Anchor::Right, size: (356, n * 84 + 8), exclusive: 0, margin: (0, 0, 0, 0), keyboard: false }),
        }
    }
    fn redraw(&self, ui: &mut Ui) { ui.redraw(self.bar); for id in [self.panel.as_ref().map(|p| p.id), self.launch.as_ref().map(|p| p.id), self.osd.as_ref().map(|o| o.id), self.lock.as_ref().map(|l| l.id), self.toasts].into_iter().flatten() { ui.redraw(id) } }
    fn send(&mut self, q: CompReq) { if let Some(c) = &mut self.c_comp { c.send(&q) } }
    fn run(&mut self, ui: &mut Ui, a: Act) {
        match a {
            Act::Run(argv) => self.send(CompReq::Spawn { argv }),
            Act::Comp(q) => self.send(q),
            Act::Theme(q) => { let tx = self.tx.clone(); let w = self.wake.1.try_clone(); std::thread::spawn(move || if let Ok(ThemeResp::Err { msg }) = request(paths::theme(), &q) { let _ = tx.send(Work::Msg(msg)); if let Ok(w) = w { unsafe { libc::write(w.as_raw_fd(), b"x".as_ptr() as *const _, 1) }; } }); }
            Act::Power(action) => { if action == PowerAction::Suspend { self.lock_now(ui) } bg(paths::HW, HwReq::Power { action }) }
            Act::Shell(a) => self.action(ui, a),
            Act::Copy(t) => ui.copy(t),
            Act::Restart => bg(paths::INIT, InitReq::Restart { name: "shell".into() }),
        }
    }
    fn activate(&mut self, ui: &mut Ui, i: usize) {
        let Some(l) = &mut self.launch else { return };
        let Some(it) = l.items.get(i).cloned() else { return };
        // Ending the session needs a second Enter.
        if matches!(it.act, Act::Power(PowerAction::Poweroff | PowerAction::Reboot)) && !l.armed.is_some_and(|(k, t)| k == i && t.elapsed() < Duration::from_secs(4)) { l.armed = Some((i, Instant::now())); ui.redraw(l.id); return }
        self.close_launcher(ui); self.run(ui, it.act)
    }
    fn click(&mut self, ui: &mut Ui, h: Hit) {
        let fresh = self.dismissed.elapsed() > Duration::from_millis(250);
        match h {
            Hit::Ws(index) => self.send(CompReq::Workspace { index }),
            Hit::Launcher => if fresh { self.open_launcher(ui) },
            Hit::Panel => if fresh { self.open_panel(ui) },
            Hit::Page(p) => if let Some(q) = &mut self.panel { q.page = p; q.scroll = 0. },
            Hit::Item(i) => self.activate(ui, i),
            Hit::Mute => self.action(ui, ShellAction::Mute),
            Hit::Vol | Hit::Bri => {}
            Hit::Profile(profile) => { self.hw.profile = Some(profile); bg(paths::HW, HwReq::SetProfile { profile }) }
            Hit::Net => { let e = !self.net.enabled; self.net.enabled = e; if !e { for i in &mut self.net.ifaces { i.addr = None } } bg(paths::NET, NetReq::SetEnabled { enabled: e }); self.net_at = Instant::now() + Duration::from_secs(2) }
            Hit::Dnd => { self.conf.dnd = !self.conf.dnd; self.save_conf() }
            Hit::Mode => { let mode = if self.theme.dark { Mode::Light } else { Mode::Dark }; self.run(ui, Act::Theme(ThemeReq::SetMode { mode })) }
            Hit::Layout => { let layout = match self.comp.layout { Some(Layout::Bsp) => Layout::Master, Some(Layout::Master) => Layout::Scroll, _ => Layout::Bsp }; self.send(CompReq::SetLayout { layout }) }
            Hit::Power(a) => { let h = Hit::Power(a); if a == PowerAction::Suspend || self.armed.as_ref().is_some_and(|(k, t)| *k == h && t.elapsed() < Duration::from_secs(4)) { self.armed = None; self.close_panel(ui); self.run(ui, Act::Power(a)) } else { self.armed = Some((h, Instant::now())) } }
            Hit::Lock => self.lock_now(ui),
            Hit::Settings => { self.close_panel(ui); self.send(CompReq::Spawn { argv: vec!["settings-app".into()] }) }
            Hit::Toast(i) => { self.live_notes.retain(|n| *n != i); self.fit_toasts(ui) }
            Hit::Clear => { self.notes.clear(); self.live_notes.clear(); self.fit_toasts(ui) }
            Hit::Month(d) => if let Some(l) = &mut self.launch { l.month = (l.month + d).clamp(-1200, 1200) },
        }
        self.redraw(ui)
    }
    fn slide(&mut self, ui: &mut Ui, x: f32) { let Some((r, h)) = self.drag.clone() else { return }; let v = (((x - r.x) / r.w).clamp(0., 1.) * 100.).round() as u8; if h == Hit::Vol { if self.hw.volume != Some(v) { self.set_volume(ui, v, false) } } else if self.hw.brightness != Some(v) { self.set_bright(ui, v, false) } }
    fn submit(&mut self, ui: &mut Ui) {
        let Some(l) = &mut self.lock else { return };
        if l.busy || l.pass.is_empty() { return }
        l.busy = true; l.msg.clear();
        let password = std::mem::take(&mut l.pass); let user = std::env::var("USER").unwrap_or("user".into());
        ui.redraw(l.id);
        self.work(move || Work::Auth(matches!(request::<_, HwResp>(paths::HW, &HwReq::Auth { user, password }), Ok(HwResp::Auth { ok: true }))))
    }
    fn lock_key(&mut self, ui: &mut Ui, s: u32, text: &str, ctrl: bool) {
        let Some(l) = &mut self.lock else { return };
        match s {
            sym::KEY_Return | sym::KEY_KP_Enter => return self.submit(ui),
            sym::KEY_Escape => l.pass.clear(),
            sym::KEY_BackSpace => { if ctrl { l.pass.clear() } else { l.pass.pop(); } }
            _ if !l.busy && l.pass.len() < 256 => l.pass.extend(text.chars().filter(|c| !c.is_control())),
            _ => {}
        }
        ui.redraw(l.id)
    }
    fn launch_key(&mut self, ui: &mut Ui, s: u32, text: &str, ctrl: bool) {
        let rows = self.visible_rows();
        let Some(l) = &mut self.launch else { return };
        if l.closing { return }
        let mut changed = false;
        let n = l.items.len();
        match s {
            sym::KEY_Escape => { if l.q.is_empty() { return self.close_launcher(ui) } l.q.clear(); changed = true }
            sym::KEY_Return | sym::KEY_KP_Enter => { let i = l.sel; return if l.items.is_empty() { () } else { self.activate(ui, i) } }
            sym::KEY_Down | sym::KEY_Tab if n > 0 => l.sel = (l.sel + 1) % n,
            sym::KEY_Up | sym::KEY_ISO_Left_Tab if n > 0 => l.sel = (l.sel + n - 1) % n,
            sym::KEY_Right if l.q.is_empty() && n > 0 => l.sel = (l.sel + 1) % n,
            sym::KEY_Left if l.q.is_empty() && n > 0 => l.sel = (l.sel + n - 1) % n,
            sym::KEY_Page_Down if n > 0 => l.sel = (l.sel + 8).min(n - 1),
            sym::KEY_Page_Up => l.sel = l.sel.saturating_sub(8),
            sym::KEY_BackSpace => { if ctrl { let t = l.q.trim_end().rfind(' ').map_or(0, |i| i + 1); l.q.truncate(t) } else { l.q.pop(); } changed = true }
            _ if !ctrl => { let t: String = text.chars().filter(|c| !c.is_control()).collect(); if !t.is_empty() && l.q.len() < 200 { l.q.push_str(&t); changed = true } }
            _ => {}
        }
        if changed { l.items = launch::search(&l.q, &self.index); l.sel = 0; l.top = 0; l.armed = None; let id = l.id; self.fit_launcher(); ui.redraw(id); return }
        if rows > 0 { l.top = l.top.min(l.sel).max((l.sel + 1).saturating_sub(rows)) }
        ui.redraw(l.id)
    }
    fn connect(&mut self) {
        if self.c_comp.is_none() { self.c_comp = Lines::connect(paths::compositor()).ok(); if let Some(c) = &mut self.c_comp { c.send(&CompReq::Subscribe) } }
        if self.c_theme.is_none() { self.c_theme = Lines::connect(paths::theme()).ok(); if let Some(c) = &mut self.c_theme { c.send(&ThemeReq::Subscribe) } }
        if self.c_hw.is_none() { self.c_hw = Lines::connect(paths::HW).ok(); if let Some(c) = &mut self.c_hw { c.send(&HwReq::Subscribe) } }
        self.retry = Instant::now() + Duration::from_secs(1)
    }
    fn msgs(&mut self, ui: &mut Ui, fd: RawFd) {
        if let Some(c) = self.c_comp.as_mut().filter(|c| c.as_raw_fd() == fd) {
            let v: Vec<CompMsg> = c.read(); if c.closed { self.c_comp = None }
            for m in v { match m {
                CompMsg::State(s) => {
                    self.ws_x.to = s.workspace as f32; self.comp = s;
                    // A previous shell died while the screen was locked: take the lock over instead of leaving it stuck.
                    if !self.synced { self.synced = true; if self.comp.locked { self.lock_now(ui) } }
                    ui.redraw(self.bar); if let Some(p) = &self.panel { ui.redraw(p.id) }
                }
                CompMsg::Action { action } => self.action(ui, action),
                CompMsg::Err { msg } => self.notify(ui, "Desktop", "That did not work", &msg, false),
                _ => {}
            } }
        } else if let Some(c) = self.c_theme.as_mut().filter(|c| c.as_raw_fd() == fd) {
            let v: Vec<ThemeResp> = c.read(); if c.closed { self.c_theme = None }
            for m in v { if let ThemeResp::Theme(t) = m { self.theme = *t; self.redraw(ui) } }
        } else if let Some(c) = self.c_hw.as_mut().filter(|c| c.as_raw_fd() == fd) {
            let v: Vec<HwResp> = c.read(); if c.closed { self.c_hw = None }
            for m in v { match m {
                HwResp::Snapshot(mut s) => {
                    // A snapshot taken before our last change must not make the slider jump back.
                    if self.sent_vol.elapsed() < Duration::from_millis(600) { s.volume = self.hw.volume; s.muted = self.hw.muted; s.brightness = self.hw.brightness }
                    let bar = |h: &HwSnapshot| (h.volume.map(|v| v > 50), h.muted, h.battery.as_ref().map(|b| (b.pct, b.charging)));
                    let ch = bar(&s) != bar(&self.hw);
                    if let (Some(n), Some(o)) = (&s.battery, &self.hw.battery) { if n.pct <= 10 && o.pct > 10 && !n.charging { self.notify(ui, "Power", "Battery low", &format!("{} % left. Connect the charger.", n.pct), true) } }
                    self.cpu.push(s.cpu_pct / 100.); self.mem.push(s.mem_used_kb as f32 / s.mem_total_kb.max(1) as f32);
                    for v in [&mut self.cpu, &mut self.mem] { if v.len() > 60 { v.remove(0); } }
                    self.hw = *s;
                    if ch { ui.redraw(self.bar) } if let Some(p) = &self.panel { ui.redraw(p.id) }
                }
                HwResp::Lid { closed: true } => self.lock_now(ui),
                _ => {}
            } }
        }
    }
    fn works(&mut self, ui: &mut Ui) {
        while let Ok(w) = self.rx.try_recv() {
            match w {
                Work::Wall(i) => if let Some(l) = &mut self.lock { l.wall = Some(i); ui.redraw(l.id) },
                Work::Auth(true) => { if let Some(l) = self.lock.take() { ui.unlock(l.id) } self.fit_toasts(ui); self.redraw(ui) }
                Work::Auth(false) => if let Some(l) = &mut self.lock { l.busy = false; l.msg = "Wrong password".into(); l.shake.snap(0.); l.shake.v = 900.; ui.redraw(l.id) },
                Work::Net(n) => { let ch = self.net.online().is_some() != n.online().is_some(); self.net = n; if ch { ui.redraw(self.bar) } if let Some(p) = &self.panel { ui.redraw(p.id) } }
                Work::Index(i) => { self.index = *i; if let Some(l) = &mut self.launch { let sel = l.sel; l.items = launch::search(&l.q, &self.index); l.sel = sel.min(l.items.len().saturating_sub(1)); ui.redraw(l.id) } self.fit_launcher() }
                Work::Msg(m) => self.notify(ui, "Theme", "That did not work", &m, false),
            }
        }
    }
}

impl App for S {
    fn fds(&self) -> Vec<RawFd> { let mut v = vec![self.srv.as_raw_fd(), self.wake.0.as_raw_fd()]; v.extend([&self.c_comp, &self.c_theme, &self.c_hw].into_iter().flatten().map(|c| c.as_raw_fd())); v.extend(self.peers.iter().map(|p| p.as_raw_fd())); v }
    fn ready(&mut self, ui: &mut Ui, fd: RawFd) {
        if fd == self.srv.as_raw_fd() { while let Ok((s, _)) = self.srv.accept() { if let Ok(l) = Lines::new(s) { if self.peers.len() < 32 { self.peers.push(l) } } } return }
        if fd == self.wake.0.as_raw_fd() { let mut b = [0u8; 64]; unsafe { libc::read(fd, b.as_mut_ptr() as *mut _, 64) }; return self.works(ui) }
        if let Some(i) = self.peers.iter().position(|p| p.as_raw_fd() == fd) {
            let v: Vec<ShellReq> = self.peers[i].read();
            for q in v {
                let mut r = ShellResp::Ok;
                match q {
                    ShellReq::Notify { app, title, body, urgent } => self.notify(ui, &app, &title, &body, urgent),
                    ShellReq::Action { action } => self.action(ui, action),
                    // Text goes to the launcher only, never into the lock screen's password field.
                    ShellReq::Type { text } => if self.lock.is_some() || self.launch.is_none() { r = ShellResp::Err { msg: "the launcher is not open".into() } } else { for c in text.chars() { self.launch_key(ui, 0, c.encode_utf8(&mut [0; 4]), false) } },
                }
                if let Some(p) = self.peers.get_mut(i) { p.send(&r) }
            }
            self.peers.retain(|p| !p.closed);
            return
        }
        self.msgs(ui, fd)
    }
    fn tick(&mut self, ui: &mut Ui) -> Option<Duration> {
        let n = Instant::now();
        let dt = n.duration_since(self.last).as_secs_f32().min(0.05);
        self.last = n;
        let mut wait = Duration::from_secs(30);
        if (self.c_comp.is_none() || self.c_theme.is_none() || self.c_hw.is_none()) && n >= self.retry { self.connect(); wait = Duration::from_secs(1) }
        let st = |s: &mut Spring| { let d = s.done(); if !d { s.step(dt) } !d };
        if st(&mut self.ws_x) { ui.redraw(self.bar) }
        let mut gone = vec![];
        if let Some(l) = &mut self.launch { if st(&mut l.w) | st(&mut l.h) | st(&mut l.open) { ui.redraw(l.id) } if l.closing && l.open.x < 0.02 { gone.push(l.id) } }
        if let Some(p) = &mut self.panel { if st(&mut p.x) { ui.redraw(p.id) } if p.closing && p.x.x < 0.02 { gone.push(p.id) } }
        if let Some(o) = &mut self.osd { if n >= o.until { o.a.to = 0. } else { wait = wait.min(o.until - n) } if st(&mut o.a) { ui.redraw(o.id) } if o.a.to == 0. && o.a.x < 0.02 { gone.push(o.id) } }
        if let Some(l) = &mut self.lock { if st(&mut l.shake) { ui.redraw(l.id) } }
        for id in gone {
            ui.close(id); self.hits.0.retain(|h| h.1 .0 != id);
            if self.launch.as_ref().is_some_and(|l| l.id == id) { self.launch = None; ui.redraw(self.bar) }
            if self.panel.as_ref().is_some_and(|l| l.id == id) { self.panel = None }
            if self.osd.as_ref().is_some_and(|l| l.id == id) { self.osd = None }
        }
        let k = self.live_notes.len();
        let notes = &self.notes;
        self.live_notes.retain(|i| notes.iter().any(|x| x.id == *i && (x.urgent || x.at.elapsed() < Duration::from_secs(6))));
        if self.live_notes.len() != k { self.fit_toasts(ui) }
        if !self.live_notes.is_empty() { wait = wait.min(Duration::from_millis(500)) }
        let every = if self.panel.is_some() { 3 } else { 10 };
        if n >= self.net_at { self.net_at = n + Duration::from_secs(every); self.work(|| Work::Net(match request(paths::NET, &NetReq::Status) { Ok(NetResp::Status(s)) => s, _ => NetStatus::default() })) }
        wait = wait.min(self.net_at - n);
        let t = now(); let m = t.tm_yday as i64 * 1440 + (t.tm_hour * 60 + t.tm_min) as i64;
        if m != self.minute { self.minute = m; self.load_conf(); self.redraw(ui) }
        Some(wait.min(Duration::from_secs(60 - (t.tm_sec as u64).min(59))))
    }
    fn event(&mut self, ui: &mut Ui, id: Id, ev: Ev) {
        let is = |x: Option<Id>| x == Some(id);
        let (la, pa, lo) = (is(self.launch.as_ref().map(|l| l.id)), is(self.panel.as_ref().map(|p| p.id)), is(self.lock.as_ref().map(|l| l.id)));
        match ev {
            Ev::Key { sym: s, text, mods, .. } => if lo { self.lock_key(ui, s, &text, mods.ctrl) } else if la { self.launch_key(ui, s, &text, mods.ctrl) } else if pa && s == sym::KEY_Escape { self.close_panel(ui) },
            Ev::Paste(t) => if la { let t: String = t.chars().take(200).collect(); self.launch_key(ui, 0, &t, false) },
            Ev::Move(x, y) => {
                if self.drag.is_some() { return self.slide(ui, x) }
                let h = self.hits_at(id, x, y).map(|h| (id, h.1));
                if h != self.over {
                    if let (Some((_, Hit::Item(i))), Some(l)) = (&h, &mut self.launch) { l.sel = *i }
                    self.over = h; ui.cursor(if self.over.is_some() { client::Shape::Pointer } else { client::Shape::Default }); ui.redraw(id)
                }
            }
            Ev::Leave => if self.over.take().is_some() { ui.redraw(id) },
            Ev::Button { button: 0x110, down, x, y, .. } => {
                if !down { self.drag = None; return }
                if let Some((r, h)) = self.hits_at(id, x, y) { if matches!(h, Hit::Vol | Hit::Bri) { self.drag = Some((r, h)); self.slide(ui, x) } else { self.click(ui, h) } }
                else if la { self.close_launcher(ui) }
            }
            Ev::Scroll { dy, .. } => {
                if la { if let Some(l) = &mut self.launch { let n = l.items.len(); let r = if l.q.is_empty() { n } else { 8 }; let m = n.saturating_sub(r); l.top = if dy > 0. { (l.top + 1).min(m) } else { l.top.saturating_sub(1) }; ui.redraw(id) } }
                else if pa { if let Some(p) = &mut self.panel { p.scroll = (p.scroll + dy * 2.).max(0.); ui.redraw(id) } }
                else if id == self.bar { let v = self.hw.volume.unwrap_or(0) as i32; let (_, x, _) = ui.pointer(); if x > ui.size(id).0 - 200. { self.set_volume(ui, (v - dy.signum() as i32 * 5).clamp(0, 100) as u8, true) } else if x < 260. { let w = self.comp.workspace as i32 + dy.signum() as i32; if (0..9).contains(&w) { self.send(CompReq::Workspace { index: w as usize }) } } }
            }
            Ev::Resized if lo => {
                let (w, h) = ui.size(id); let k = ui.scale(id);
                let (w, h, p) = ((w * k).round() as i32, (h * k).round() as i32, self.theme.wallpaper.clone());
                // Blurring a quarter-size copy looks the same and costs a sixteenth.
                if !p.is_empty() && w > 1 { self.work(move || match Image::load(&p) { Ok(i) => { let mut s = i.cover((w / 4).max(1), (h / 4).max(1)); drop(i); s.blur(5); Work::Wall(s.cover(w, h)) } Err(e) => Work::Msg(e) }) }
            }
            Ev::Locked => { if let Some(l) = &mut self.lock { l.shown = true } }
            Ev::LockLost => { self.lock = None; ui.close(id) }
            Ev::Close => { if id == self.bar { ui.quit = true } else { ui.close(id); if la { self.launch = None } if pa { self.panel = None } } }
            _ => {}
        }
    }
    fn draw(&mut self, ui: &mut Ui, id: Id, c: &mut Canvas) {
        c.px.fill(0);
        self.hits.0.retain(|h| h.1 .0 != id);
        if id == self.bar { draw::bar(self, c) }
        else if self.launch.as_ref().is_some_and(|l| l.id == id) { let r = draw::launcher(self, c); ui.input_region(id, &[r]) }
        else if self.panel.as_ref().is_some_and(|l| l.id == id) { draw::panel(self, c) }
        else if self.osd.as_ref().is_some_and(|l| l.id == id) { draw::osd(self, c) }
        else if self.lock.as_ref().is_some_and(|l| l.id == id) { draw::lock(self, c) }
        else if self.toasts == Some(id) { draw::toasts(self, c, id) }
    }
}
impl S { fn hits_at(&self, id: Id, x: f32, y: f32) -> Option<(Rect, Hit)> { self.hits.0.iter().rev().find(|(r, h)| h.0 == id && r.has(x, y)).map(|(r, h)| (*r, h.1.clone())) } }

fn main() { if let Err(e) = run() { eprintln!("shell: {e}"); std::process::exit(1) } }
fn run() -> Result<(), String> {
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN); }
    let srv = listen(paths::shell(), 0o600).map_err(|e| format!("shell socket: {e}"))?;
    let _ = srv.set_nonblocking(true);
    let (mut ui, q) = client::connect()?;
    let bar = ui.layer(LayerOpts { ns: "bar", layer: Layer::Top, anchor: Anchor::Top | Anchor::Left | Anchor::Right, size: (0, BAR as u32), exclusive: BAR as i32, margin: (0, 0, 0, 0), keyboard: false }).ok_or("the compositor has no layer-shell support")?;
    let (tx, rx) = channel();
    let mut p = [0; 2];
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 { return Err("pipe".into()) }
    let wake = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    let n = Instant::now();
    let past = n.checked_sub(Duration::from_secs(5)).unwrap_or(n);
    let mut s = S { theme: theme_engine::fallback(), comp: CompState::default(), hw: HwSnapshot::default(), net: NetStatus { enabled: true, ..Default::default() }, conf: Conf::default(), hits: Hits::default(), over: None, bar, launch: None, panel: None, lock: None, osd: None, toasts: None, notes: vec![], live_notes: vec![], next: 1, index: Index::default(), cpu: vec![], mem: vec![], ws_x: Spring::new(0.), drag: None, armed: None, dismissed: past, sent_vol: past, minute: -1, last: n, net_at: n, c_comp: None, c_theme: None, c_hw: None, retry: n, srv, peers: vec![], tx, rx, wake, synced: false, conf_at: None };
    s.connect(); s.load_conf();
    s.work(|| Work::Index(Box::new(launch::index())));
    // The bar's first frame is drawn as soon as the loop runs; report from a thread so PID 1 never delays it.
    std::thread::spawn(|| { std::thread::sleep(Duration::from_millis(150)); notify_ready("shell") });
    client::run(ui, q, &mut s)
}
