//! Single-threaded Wayland client toolkit: layer/toplevel/lock surfaces, shm double buffering with automatic damage,
//! keyboard with repeat, pointer, touch, clipboard, fractional scaling.
use crate::Canvas;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer::*, wl_callback::*, wl_compositor::*, wl_data_device::*, wl_data_device_manager::*, wl_data_offer::*, wl_data_source::*, wl_keyboard::{self, *}, wl_output::*, wl_pointer::{self, *}, wl_region::*, wl_registry::*, wl_seat::{self, *}, wl_shm::{self, *}, wl_shm_pool::*, wl_surface::{self, *}, wl_touch::{self, *}};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::session_lock::v1::client::{ext_session_lock_manager_v1::*, ext_session_lock_surface_v1::{self, *}, ext_session_lock_v1::{self, *}};
use wayland_protocols::wp::{cursor_shape::v1::client::{wp_cursor_shape_device_v1::*, wp_cursor_shape_manager_v1::*}, fractional_scale::v1::client::{wp_fractional_scale_manager_v1::*, wp_fractional_scale_v1::{self, *}}, viewporter::client::{wp_viewport::*, wp_viewporter::*}};
use wayland_protocols::xdg::shell::client::{xdg_surface::{self, *}, xdg_toplevel::{self, *}, xdg_wm_base::{self, *}};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1::*, zwlr_layer_surface_v1::{self, *}};
use xkbcommon::xkb;
pub use xkb::keysyms as sym;
pub use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
pub use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor};

pub type Id = u32;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods { pub ctrl: bool, pub alt: bool, pub shift: bool, pub logo: bool }
#[derive(Clone, Debug)]
pub enum Ev {
    Key { sym: u32, text: String, mods: Mods, repeat: bool }, KeyUp { sym: u32 }, Focus(bool), Move(f32, f32), Leave,
    /// Linux button code; position in logical pixels.
    Button { button: u32, down: bool, x: f32, y: f32, mods: Mods }, Scroll { dx: f32, dy: f32 },
    Resized, Close, Locked, LockLost, Paste(String),
}
pub trait App {
    fn event(&mut self, ui: &mut Ui, id: Id, ev: Ev);
    /// Repaint the whole surface. The canvas starts with the previous frame's pixels.
    fn draw(&mut self, ui: &mut Ui, id: Id, c: &mut Canvas);
    /// Extra descriptors to poll.
    fn fds(&self) -> Vec<RawFd> { vec![] }
    fn ready(&mut self, _ui: &mut Ui, _fd: RawFd) {}
    /// Called every loop iteration; return how long the loop may sleep.
    fn tick(&mut self, _ui: &mut Ui) -> Option<Duration> { None }
}

struct Buf { wl: WlBuffer, ptr: *mut u32, len: usize, w: i32, h: i32, busy: bool }
impl Drop for Buf { fn drop(&mut self) { self.wl.destroy(); unsafe { libc::munmap(self.ptr as *mut _, self.len) }; } }
enum Role { Layer(ZwlrLayerSurfaceV1), Top(XdgSurface, XdgToplevel), Lock(ExtSessionLockSurfaceV1) }
struct Surf { wl: WlSurface, role: Role, vp: WpViewport, frac: WpFractionalScaleV1, w: i32, h: i32, scale: f32, configured: bool, dirty: bool, frame: bool, bufs: Vec<Buf>, last: Option<usize>, want: (i32, i32) }
impl Drop for Surf { fn drop(&mut self) { self.bufs.clear(); self.frac.destroy(); self.vp.destroy(); match &self.role { Role::Layer(l) => l.destroy(), Role::Top(x, t) => { t.destroy(); x.destroy() } Role::Lock(l) => l.destroy() } self.wl.destroy(); } }

pub struct LayerOpts<'a> { pub ns: &'a str, pub layer: Layer, pub anchor: Anchor, pub size: (u32, u32), pub exclusive: i32, pub margin: (i32, i32, i32, i32), pub keyboard: bool }

pub struct Ui {
    pub quit: bool, pub mods: Mods, qh: QueueHandle<Ui>, conn: Connection,
    comp: WlCompositor, shm: WlShm, seat: WlSeat, layer: Option<ZwlrLayerShellV1>, wm: Option<XdgWmBase>, lockm: Option<ExtSessionLockManagerV1>, viewporter: WpViewporter, fracm: WpFractionalScaleManagerV1, shapes: Option<WpCursorShapeManagerV1>, ddm: Option<WlDataDeviceManager>,
    output: Option<WlOutput>, surfs: HashMap<Id, Surf>, next: Id, events: Vec<(Id, Ev)>,
    ptr: Option<WlPointer>, shape: Option<WpCursorShapeDeviceV1>, enter: u32, over: Option<Id>, pos: (f32, f32), cur: Option<Shape>, kbd: Option<WlKeyboard>, touch: Option<WlTouch>, focus: Option<Id>, serial: u32,
    xkb: Option<xkb::State>, rate: (i32, i32), rep: Option<(u32, Instant)>, lock: Option<ExtSessionLockV1>, dd: Option<WlDataDevice>, offer: Option<WlDataOffer>, clip: String, src: Option<WlDataSource>, paste: Option<(std::fs::File, Vec<u8>)>, scroll: (f32, f32),
}

/// Connect, retrying for a while: at boot the compositor may still be starting.
pub fn connect() -> Result<(Ui, EventQueue<Ui>), String> {
    let t = Instant::now(); let conn = loop { match Connection::connect_to_env() { Ok(c) => break c, Err(e) if t.elapsed() > Duration::from_secs(5) => return Err(format!("no Wayland compositor: {e}")), Err(_) => std::thread::sleep(Duration::from_millis(20)) } };
    let (g, q) = registry_queue_init::<Ui>(&conn).map_err(|e| e.to_string())?; let qh = q.handle(); macro_rules! b { ($v:expr) => { g.bind(&qh, $v, ()) } }
    let e = |x: wayland_client::globals::BindError| format!("compositor lacks a required protocol: {x}");
    let seat: WlSeat = b!(5..=8).map_err(e)?; let ddm: Option<WlDataDeviceManager> = b!(1..=3).ok(); let dd = ddm.as_ref().map(|m| m.get_data_device(&seat, &qh, ()));
    let u = Ui { quit: false, mods: Mods::default(), comp: b!(4..=5).map_err(e)?, shm: b!(1..=1).map_err(e)?, seat, layer: b!(1..=4).ok(), wm: b!(1..=5).ok(), lockm: b!(1..=1).ok(), viewporter: b!(1..=1).map_err(e)?, fracm: b!(1..=1).map_err(e)?, shapes: b!(1..=1).ok(), ddm, output: b!(2..=4).ok(),
        qh, conn, surfs: HashMap::new(), next: 1, events: vec![], ptr: None, shape: None, enter: 0, over: None, pos: (0., 0.), cur: None, kbd: None, touch: None, focus: None, serial: 0, xkb: None, rate: (30, 300), rep: None, lock: None, dd, offer: None, clip: String::new(), src: None, paste: None, scroll: (0., 0.) };
    Ok((u, q))
}

impl Ui {
    fn add(&mut self, wl: WlSurface, role: Role, w: i32, h: i32) -> Id { let id = self.next; let vp = self.viewporter.get_viewport(&wl, &self.qh, ()); let frac = self.fracm.get_fractional_scale(&wl, &self.qh, id); wl.commit(); self.next += 1; self.surfs.insert(id, Surf { wl, role, vp, frac, w, h, scale: 1., configured: false, dirty: true, frame: false, bufs: vec![], last: None, want: (w, h) }); id }
    pub fn layer(&mut self, o: LayerOpts) -> Option<Id> {
        let ls = self.layer.clone()?; let id = self.next; let wl = self.comp.create_surface(&self.qh, id); let l = ls.get_layer_surface(&wl, self.output.as_ref(), o.layer, o.ns.into(), &self.qh, id);
        l.set_size(o.size.0, o.size.1); l.set_anchor(o.anchor); l.set_exclusive_zone(o.exclusive); l.set_margin(o.margin.0, o.margin.1, o.margin.2, o.margin.3); if o.keyboard { l.set_keyboard_interactivity(KeyboardInteractivity::Exclusive) }
        Some(self.add(wl, Role::Layer(l), o.size.0 as i32, o.size.1 as i32))
    }
    pub fn toplevel(&mut self, title: &str, app_id: &str, w: i32, h: i32, min: (i32, i32)) -> Option<Id> {
        let wm = self.wm.clone()?; let id = self.next; let wl = self.comp.create_surface(&self.qh, id); let x = wm.get_xdg_surface(&wl, &self.qh, id); let t = x.get_toplevel(&self.qh, id); t.set_title(title.into()); t.set_app_id(app_id.into()); t.set_min_size(min.0, min.1); Some(self.add(wl, Role::Top(x, t), w, h))
    }
    pub fn set_title(&self, id: Id, s: &str) { if let Some(Surf { role: Role::Top(_, t), .. }) = self.surfs.get(&id) { t.set_title(s.into()) } }
    pub fn close(&mut self, id: Id) { self.surfs.remove(&id); if self.focus == Some(id) { self.focus = None; self.rep = None } if self.over == Some(id) { self.over = None } }
    pub fn redraw(&mut self, id: Id) { if let Some(s) = self.surfs.get_mut(&id) { s.dirty = true } }
    pub fn redraw_all(&mut self) { for s in self.surfs.values_mut() { s.dirty = true } }
    pub fn size(&self, id: Id) -> (f32, f32) { self.surfs.get(&id).map_or((0., 0.), |s| (s.w as f32, s.h as f32)) }
    pub fn scale(&self, id: Id) -> f32 { self.surfs.get(&id).map_or(1., |s| s.scale) }
    pub fn exists(&self, id: Id) -> bool { self.surfs.contains_key(&id) }
    pub fn pointer(&self) -> (Option<Id>, f32, f32) { (self.over, self.pos.0, self.pos.1) }
    pub fn focused(&self) -> Option<Id> { self.focus }
    pub fn resize_layer(&mut self, id: Id, w: u32, h: u32) { if let Some(s) = self.surfs.get_mut(&id) { if s.want == (w as i32, h as i32) { return } s.want = (w as i32, h as i32); if let Role::Layer(l) = &s.role { l.set_size(w, h); s.wl.commit() } } }
    pub fn layer_keyboard(&mut self, id: Id, on: bool) { if let Some(Surf { role: Role::Layer(l), wl, .. }) = self.surfs.get(&id) { l.set_keyboard_interactivity(if on { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None }); wl.commit() } }
    /// Only these logical rectangles receive pointer input. Takes effect with the next frame.
    pub fn input_region(&mut self, id: Id, rs: &[crate::Rect]) { if let Some(s) = self.surfs.get(&id) { let r = self.comp.create_region(&self.qh, ()); for q in rs { r.add(q.x.floor() as i32, q.y.floor() as i32, q.w.ceil() as i32, q.h.ceil() as i32) } s.wl.set_input_region(Some(&r)); r.destroy() } }
    pub fn cursor(&mut self, s: Shape) { if self.cur != Some(s) { if let Some(d) = &self.shape { d.set_shape(self.enter, s); self.cur = Some(s) } } }
    pub fn copy(&mut self, t: String) { let (Some(m), Some(d)) = (&self.ddm, &self.dd) else { return }; let s = m.create_data_source(&self.qh, ()); for x in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] { s.offer(x.into()) } d.set_selection(Some(&s), self.serial); self.clip = t; self.src = Some(s) }
    /// Result arrives as `Ev::Paste` on the focused surface.
    pub fn paste(&mut self) {
        if self.src.is_some() { if let Some(f) = self.focus { let t = self.clip.clone(); self.events.push((f, Ev::Paste(t))) } return }
        let Some(o) = &self.offer else { return }; let mut p = [0; 2]; if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 { return } let (r, w) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) }; unsafe { libc::fcntl(w.as_raw_fd(), libc::F_SETFL, 0) }; o.receive("text/plain;charset=utf-8".into(), w.as_fd()); let _ = self.conn.flush(); self.paste = Some((r.into(), vec![]))
    }
    pub fn begin_move(&self, id: Id) { if let Some(Surf { role: Role::Top(_, t), .. }) = self.surfs.get(&id) { t._move(&self.seat, self.serial) } }

    /// Ask for a session lock and create its surface; `Ev::Locked` follows once the screen is really covered.
    pub fn lock(&mut self) -> Option<Id> { if self.lock.is_some() { return None } let m = self.lockm.clone()?; let id = self.next; let l = m.lock(&self.qh, id); let wl = self.comp.create_surface(&self.qh, id); let s = l.get_lock_surface(&wl, self.output.as_ref()?, &self.qh, id); self.lock = Some(l); let vp = self.viewporter.get_viewport(&wl, &self.qh, ()); let frac = self.fracm.get_fractional_scale(&wl, &self.qh, id); self.next += 1; self.surfs.insert(id, Surf { wl, role: Role::Lock(s), vp, frac, w: 1, h: 1, scale: 1., configured: false, dirty: true, frame: false, bufs: vec![], last: None, want: (0, 0) }); Some(id) }
    pub fn unlock(&mut self, id: Id) { if let Some(l) = self.lock.take() { l.unlock_and_destroy() } self.close(id) }

    fn render(&mut self, app: &mut impl App) -> Result<(), String> {
        let ids: Vec<Id> = self.surfs.iter().filter(|(_, s)| s.dirty && s.configured && !s.frame && s.w > 0 && s.h > 0).map(|(i, _)| *i).collect();
        for id in ids {
            let Some(s) = self.surfs.get_mut(&id) else { continue }; let (pw, ph) = ((s.w as f32 * s.scale).round() as i32, (s.h as f32 * s.scale).round() as i32);
            if s.bufs.iter().any(|b| (b.w, b.h) != (pw, ph)) { s.last = None; s.bufs.retain(|b| (b.w, b.h) == (pw, ph)); }
            let i = match s.bufs.iter().position(|b| !b.busy) { Some(i) => i, None if s.bufs.len() < 3 => { s.bufs.push(new_buf(&self.shm, &self.qh, pw, ph, id, !matches!(s.role, Role::Layer(_)))?); s.bufs.len() - 1 } None => continue };
            s.dirty = false; let scale = s.scale; let n = (pw * ph) as usize; let slice = |b: &Buf| unsafe { std::slice::from_raw_parts_mut(b.ptr, n) };
            let px = slice(&s.bufs[i]); let prev: Option<&[u32]> = s.last.map(|l| &*slice(&s.bufs[l])); let same = s.last == Some(i);
            // Keep a pristine copy of the previous frame so damage can be found by comparison.
            let keep: Vec<u32>; let prev = match prev { Some(p) if same => { keep = p.to_vec(); Some(&keep[..]) } Some(p) => { px.copy_from_slice(p); Some(p) } None => { px.fill(0); None } };
            let mut c = Canvas::new(px, pw, ph, scale); app.draw(self, id, &mut c);
            let Some(s) = self.surfs.get_mut(&id) else { continue }; let mut any = false;
            match prev { None => { s.wl.damage_buffer(0, 0, pw, ph); any = true }
                Some(p) => { let px = slice(&s.bufs[i]); let w = pw as usize; let band = 16; for y0 in (0..ph as usize).step_by(band) { let (mut lo, mut hi, mut ya, mut yb) = (w, 0, usize::MAX, 0); for y in y0..(y0 + band).min(ph as usize) { let (a, b) = (&p[y * w..(y + 1) * w], &px[y * w..(y + 1) * w]); if a == b { continue } let l = a.iter().zip(b).position(|(a, b)| a != b).unwrap_or(0); let r = w - a.iter().rev().zip(b.iter().rev()).position(|(a, b)| a != b).unwrap_or(0); lo = lo.min(l); hi = hi.max(r); ya = ya.min(y); yb = y + 1 } if lo < hi { any = true; s.wl.damage_buffer(lo as i32, ya as i32, (hi - lo) as i32, (yb - ya) as i32) } } } }
            if any { s.vp.set_destination(s.w, s.h); s.wl.attach(Some(&s.bufs[i].wl), 0, 0); s.bufs[i].busy = true; s.last = Some(i) }
            // Commit even when nothing changed so pending input regions apply and animations keep getting callbacks.
            if any || s.dirty { s.wl.frame(&self.qh, id); s.frame = true } s.wl.commit();
        }
        Ok(())
    }
    fn fire_key(&mut self, code: u32, down: bool, repeat: bool) {
        let (Some(f), Some(x)) = (self.focus, &self.xkb) else { return }; let k = xkb::Keycode::new(code + 8); let sym = x.key_get_one_sym(k).raw(); if !down { self.events.push((f, Ev::KeyUp { sym })); return }
        let text = x.key_get_utf8(k); self.events.push((f, Ev::Key { sym, text, mods: self.mods, repeat }))
    }
}

fn new_buf(shm: &WlShm, qh: &QueueHandle<Ui>, w: i32, h: i32, id: Id, solid: bool) -> Result<Buf, String> { unsafe {
    let len = (w * h * 4) as usize; let fd = libc::memfd_create(c"ui".as_ptr(), libc::MFD_CLOEXEC); if fd < 0 { return Err("memfd".into()) } let fd = OwnedFd::from_raw_fd(fd); if libc::ftruncate(fd.as_raw_fd(), len as i64) != 0 { return Err("out of memory".into()) }
    let ptr = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0); if ptr == libc::MAP_FAILED { return Err("mmap".into()) }
    let p = shm.create_pool(fd.as_fd(), len as i32, qh, ()); let wl = p.create_buffer(0, w, h, w * 4, if solid { wl_shm::Format::Xrgb8888 } else { wl_shm::Format::Argb8888 }, qh, id); p.destroy(); Ok(Buf { wl, ptr: ptr as *mut u32, len, w, h, busy: false })
} }

pub fn run(mut ui: Ui, mut q: EventQueue<Ui>, app: &mut impl App) -> Result<(), String> {
    loop {
        q.dispatch_pending(&mut ui).map_err(|e| e.to_string())?;
        if ui.scroll != (0., 0.) { if let Some(o) = ui.over { let (dx, dy) = ui.scroll; ui.events.push((o, Ev::Scroll { dx, dy })) } ui.scroll = (0., 0.) }
        while !ui.events.is_empty() { for (id, e) in std::mem::take(&mut ui.events) { app.event(&mut ui, id, e) } }
        let mut wait = app.tick(&mut ui).unwrap_or(Duration::from_secs(3600));
        if ui.quit { let _ = ui.conn.flush(); return Ok(()) }
        ui.render(app)?;
        if let Some((k, t)) = ui.rep { let n = Instant::now(); if n >= t { ui.fire_key(k, true, true); ui.rep = Some((k, n + Duration::from_millis((1000 / ui.rate.0.max(1)) as u64))); continue } wait = wait.min(t - n) }
        if ui.surfs.values().any(|s| s.dirty && s.configured && !s.frame && s.bufs.iter().any(|b| !b.busy)) { continue }
        let _ = ui.conn.flush(); let Some(g) = ui.conn.prepare_read() else { continue };
        let mut p = vec![libc::pollfd { fd: ui.conn.as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 }]; if let Some((f, _)) = &ui.paste { p.push(libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }) } let base = p.len(); p.extend(app.fds().into_iter().map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
        unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, wait.as_millis().min(3_600_000) as i32 + (wait.subsec_micros() % 1000 != 0) as i32) };
        if p[0].revents != 0 { if let Err(e) = g.read() { if !matches!(&e, wayland_client::backend::WaylandError::Io(i) if i.kind() == std::io::ErrorKind::WouldBlock) { return Err(format!("lost the compositor: {e}")) } } } else { drop(g) }
        if base == 2 && p[1].revents != 0 { let mut done = false; if let Some((f, v)) = &mut ui.paste { let mut b = [0u8; 4096]; match f.read(&mut b) { Ok(0) => done = true, Ok(n) => { v.extend(&b[..n]); done = v.len() > 1 << 20 } Err(e) => done = e.kind() != std::io::ErrorKind::WouldBlock } } if done { if let (Some((_, v)), Some(f)) = (ui.paste.take(), ui.focus) { ui.events.push((f, Ev::Paste(String::from_utf8_lossy(&v).into_owned()))) } } }
        for f in &p[base..] { if f.revents != 0 { app.ready(&mut ui, f.fd) } }
    }
}

// ---- protocol glue
macro_rules! ignore { ($($t:ty),* $(,)?) => { $(impl Dispatch<$t, ()> for Ui { fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {} })* } }
ignore!(WlCompositor, WlShm, WlShmPool, WlRegion, WlOutput, WlDataDeviceManager, WpViewporter, WpViewport, WpFractionalScaleManagerV1, WpCursorShapeManagerV1, WpCursorShapeDeviceV1, ZwlrLayerShellV1, ExtSessionLockManagerV1);
macro_rules! on { ($t:ty, $d:ty, |$s:ident, $p:ident, $e:ident, $u:ident, $qh:ident| $b:block) => { impl Dispatch<$t, $d> for Ui { #[allow(unused_variables)] fn event($s: &mut Self, $p: &$t, $e: <$t as Proxy>::Event, $u: &$d, _: &Connection, $qh: &QueueHandle<Self>) $b } } }
impl Dispatch<WlRegistry, GlobalListContents> for Ui { fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {} }
on!(WlSurface, Id, |s, p, e, u, qh| { let _: &wl_surface::WlSurface = p; });
on!(WlBuffer, Id, |s, p, e, u, qh| { if let Some(x) = s.surfs.get_mut(u) { for b in &mut x.bufs { if b.wl == *p { b.busy = false } } } });
on!(WlCallback, Id, |s, p, e, u, qh| { if let Some(x) = s.surfs.get_mut(u) { x.frame = false } });
on!(XdgWmBase, (), |s, p, e, u, qh| { if let xdg_wm_base::Event::Ping { serial } = e { p.pong(serial) } });
fn resize(s: &mut Ui, id: Id, w: i32, h: i32) { if let Some(x) = s.surfs.get_mut(&id) { let ch = (w, h) != (x.w, x.h) || !x.configured; x.w = w; x.h = h; x.configured = true; x.dirty = true; if ch { s.events.push((id, Ev::Resized)) } } }
on!(XdgSurface, Id, |s, p, e, u, qh| { if let xdg_surface::Event::Configure { serial } = e { p.ack_configure(serial); if let Some(x) = s.surfs.get(u) { let (w, h) = x.want; resize(s, *u, w, h) } } });
on!(XdgToplevel, Id, |s, p, e, u, qh| { match e { xdg_toplevel::Event::Configure { width, height, .. } => if let Some(x) = s.surfs.get_mut(u) { if width > 0 && height > 0 { x.want = (width, height) } }, xdg_toplevel::Event::Close => s.events.push((*u, Ev::Close)), _ => {} } });
on!(ZwlrLayerSurfaceV1, Id, |s, p, e, u, qh| { match e { zwlr_layer_surface_v1::Event::Configure { serial, width, height } => { p.ack_configure(serial); resize(s, *u, width as i32, height as i32) } zwlr_layer_surface_v1::Event::Closed => s.events.push((*u, Ev::Close)), _ => {} } });
on!(ExtSessionLockSurfaceV1, Id, |s, p, e, u, qh| { if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = e { p.ack_configure(serial); resize(s, *u, width as i32, height as i32) } });
on!(ExtSessionLockV1, Id, |s, p, e, u, qh| { match e { ext_session_lock_v1::Event::Locked => s.events.push((*u, Ev::Locked)), ext_session_lock_v1::Event::Finished => { if let Some(l) = s.lock.take() { l.destroy() } s.events.push((*u, Ev::LockLost)) } _ => {} } });
on!(WpFractionalScaleV1, Id, |s, p, e, u, qh| { if let wp_fractional_scale_v1::Event::PreferredScale { scale } = e { if let Some(x) = s.surfs.get_mut(u) { let n = scale as f32 / 120.; if x.scale != n { x.scale = n; x.dirty = true; s.events.push((*u, Ev::Resized)) } } } });
on!(WlSeat, (), |s, p, e, u, qh| { if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e {
    if c.contains(Capability::Pointer) && s.ptr.is_none() { let q = p.get_pointer(qh, ()); s.shape = s.shapes.as_ref().map(|m| m.get_pointer(&q, qh, ())); s.ptr = Some(q) }
    if c.contains(Capability::Keyboard) && s.kbd.is_none() { s.kbd = Some(p.get_keyboard(qh, ())) } if c.contains(Capability::Touch) && s.touch.is_none() { s.touch = Some(p.get_touch(qh, ())) } } });
fn find(s: &Ui, w: &WlSurface) -> Option<Id> { s.surfs.iter().find(|(_, x)| x.wl == *w).map(|(i, _)| *i) }
on!(WlPointer, (), |s, p, e, u, qh| { match e {
    wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => { s.enter = serial; s.cur = None; s.over = find(s, &surface); s.pos = (surface_x as f32, surface_y as f32); s.cursor(Shape::Default); if let Some(o) = s.over { s.events.push((o, Ev::Move(s.pos.0, s.pos.1))) } }
    wl_pointer::Event::Leave { .. } => if let Some(o) = s.over.take() { s.events.push((o, Ev::Leave)) },
    wl_pointer::Event::Motion { surface_x, surface_y, .. } => { s.pos = (surface_x as f32, surface_y as f32); if let Some(o) = s.over { if let Some((i, Ev::Move(x, y))) = s.events.last_mut() { if *i == o { (*x, *y) = s.pos; return } } s.events.push((o, Ev::Move(s.pos.0, s.pos.1))) } }
    wl_pointer::Event::Button { serial, button, state, .. } => { s.serial = serial; if let Some(o) = s.over { s.events.push((o, Ev::Button { button, down: state == WEnum::Value(wl_pointer::ButtonState::Pressed), x: s.pos.0, y: s.pos.1, mods: s.mods })) } }
    wl_pointer::Event::Axis { axis, value, .. } => if axis == WEnum::Value(wl_pointer::Axis::VerticalScroll) { s.scroll.1 += value as f32 } else { s.scroll.0 += value as f32 }, _ => {} } });
on!(WlTouch, (), |s, p, e, u, qh| { match e {
    wl_touch::Event::Down { serial, surface, id: 0, x, y, .. } => { s.serial = serial; s.over = find(s, &surface); s.pos = (x as f32, y as f32); if let Some(o) = s.over { s.events.push((o, Ev::Button { button: 0x110, down: true, x: s.pos.0, y: s.pos.1, mods: s.mods })) } }
    wl_touch::Event::Motion { id: 0, x, y, .. } => { s.pos = (x as f32, y as f32); if let Some(o) = s.over { s.events.push((o, Ev::Move(s.pos.0, s.pos.1))) } }
    wl_touch::Event::Up { id: 0, .. } => if let Some(o) = s.over.take() { s.events.push((o, Ev::Button { button: 0x110, down: false, x: s.pos.0, y: s.pos.1, mods: s.mods })); s.events.push((o, Ev::Leave)) }, _ => {} } });
on!(WlKeyboard, (), |s, p, e, u, qh| { match e {
    wl_keyboard::Event::Keymap { fd, size, .. } => { let m = unsafe { let q = libc::mmap(std::ptr::null_mut(), size as usize, libc::PROT_READ, libc::MAP_PRIVATE, fd.as_raw_fd(), 0); if q == libc::MAP_FAILED { return } let t = std::slice::from_raw_parts(q as *const u8, size as usize); let t = String::from_utf8_lossy(t.split(|b| *b == 0).next().unwrap_or(t)).into_owned(); libc::munmap(q, size as usize); t };
        let cx = xkb::Context::new(xkb::CONTEXT_NO_DEFAULT_INCLUDES); s.xkb = xkb::Keymap::new_from_string(&cx, m, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS).map(|k| xkb::State::new(&k)) }
    wl_keyboard::Event::Enter { serial, surface, .. } => { s.serial = serial; s.focus = find(s, &surface); if let Some(f) = s.focus { s.events.push((f, Ev::Focus(true))) } }
    wl_keyboard::Event::Leave { .. } => { s.rep = None; if let Some(f) = s.focus.take() { s.events.push((f, Ev::Focus(false))) } }
    wl_keyboard::Event::Key { serial, key, state, .. } => { s.serial = serial; let down = state == WEnum::Value(wl_keyboard::KeyState::Pressed); s.fire_key(key, down, false);
        if down { if s.rate.0 > 0 && s.xkb.as_ref().is_some_and(|x| x.get_keymap().key_repeats(xkb::Keycode::new(key + 8))) { s.rep = Some((key, Instant::now() + Duration::from_millis(s.rate.1 as u64))) } } else if s.rep.is_some_and(|r| r.0 == key) { s.rep = None } }
    wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => if let Some(x) = &mut s.xkb { x.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group); let a = |n: &str| x.mod_name_is_active(n, xkb::STATE_MODS_EFFECTIVE); s.mods = Mods { ctrl: a("Control"), alt: a("Mod1"), shift: a("Shift"), logo: a("Mod4") } },
    wl_keyboard::Event::RepeatInfo { rate, delay } => s.rate = (rate, delay), _ => {} } });
impl Dispatch<WlDataDevice, ()> for Ui {
    fn event(s: &mut Self, _: &WlDataDevice, e: <WlDataDevice as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) { if let wayland_client::protocol::wl_data_device::Event::Selection { id } = e { if let Some(o) = std::mem::replace(&mut s.offer, id) { o.destroy() } } }
    event_created_child!(Ui, WlDataDevice, [0 => (WlDataOffer, ())]);
}
on!(WlDataOffer, (), |s, p, e, u, qh| {});
on!(WlDataSource, (), |s, p, e, u, qh| { match e { wayland_client::protocol::wl_data_source::Event::Send { fd, .. } => { let t = s.clip.clone(); std::thread::spawn(move || { let _ = std::fs::File::from(fd).write_all(t.as_bytes()); }); } wayland_client::protocol::wl_data_source::Event::Cancelled => { if s.src.as_ref() == Some(p) { s.src = None } p.destroy() } _ => {} } });
