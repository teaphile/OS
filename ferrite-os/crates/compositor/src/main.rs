//! Ferrite's Wayland compositor: tiling window manager with a damage-tracked CPU renderer on KMS dumb buffers.
use common_ipc::*;
use serde::{Deserialize, Serialize};
use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState};
use smithay::backend::renderer::utils::{with_renderer_surface_state, RendererSurfaceStateUserData};
use smithay::desktop::{layer_map_for_output, utils::under_from_surface_tree, PopupKind, PopupManager, WindowSurfaceType};
use smithay::input::{keyboard::{FilterResult, Keycode, Keysym, ModifiersState, XkbConfig}, pointer::{AxisFrame, ButtonEvent, CursorImageStatus, CursorImageSurfaceData, MotionEvent}, touch::{DownEvent, MotionEvent as TouchMotion, UpEvent}, Seat, SeatState};
use smithay::output::{Mode as OutMode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as TopState;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;
use smithay::reexports::wayland_server::{protocol::wl_surface::WlSurface, Display, DisplayHandle, ListeningSocket, Resource};
use smithay::utils::{Logical, Point, Transform, SERIAL_COUNTER};
use smithay::wayland::{compositor::{with_states, with_surface_tree_upward, CompositorState, SurfaceAttributes, SurfaceData, TraversalAction}, cursor_shape::CursorShapeManagerState, fractional_scale::{with_fractional_scale, FractionalScaleManagerState}, output::OutputManagerState, selection::data_device::DataDeviceState, session_lock::{LockSurface, SessionLockManagerState, SessionLocker}, shell::{wlr_layer::{KeyboardInteractivity, Layer, WlrLayerShellState}, xdg::{decoration::XdgDecorationState, SurfaceCachedState, ToplevelSurface, XdgShellState}}, shm::ShmState, viewporter::ViewporterState};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ui::{image::Image, Rect, Spring, C};
mod input;
mod kms;
mod layout;
mod render;
mod wl;
use input::{Act, Input};
use kms::Kms;
use layout::{neighbour, Dir, Id, Ws};
use render::{Item, Kind, Renderer};

const WS: usize = 9;
const TAB: f32 = 30.;
const GAP: f32 = 8.;
pub struct Protos { comp: CompositorState, shm: ShmState, seats: SeatState<Comp>, data: DataDeviceState, xdg: XdgShellState, layers: WlrLayerShellState, lock: SessionLockManagerState, _keep: Box<dyn std::any::Any> }
pub struct Win { id: Id, top: ToplevelSurface, ws: usize, floating: bool, mapped: bool, r: [Spring; 4], a: Spring, frect: Rect, app_id: String, title: String }
impl Win {
    fn now(&self) -> Rect { Rect::new(self.r[0].x, self.r[1].x, self.r[2].x, self.r[3].x) }
    fn to(&self) -> Rect { Rect::new(self.r[0].to, self.r[1].to, self.r[2].to, self.r[3].to) }
    fn aim(&mut self, r: Rect, snap: bool) { for (s, v) in self.r.iter_mut().zip([r.x, r.y, r.w, r.h]) { if snap { s.snap(v) } else { s.to = v } } }
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Conf { layout: Layout, keyboard: String, /** 0 = automatic */ scale: f32, reduced: bool, mode: Option<(u32, u32, u32)> }
impl Default for Conf { fn default() -> Self { Conf { layout: Layout::Bsp, keyboard: "us".into(), scale: 0., reduced: false, mode: None } } }
fn conf_path() -> std::path::PathBuf { std::path::PathBuf::from(std::env::var("HOME").unwrap_or("/root".into())).join(".config/os/compositor.json") }
struct Drag { id: Id, resize: bool, last: (f64, f64) }
struct Peer { l: Lines, sub: bool }

pub struct Comp {
    dh: DisplayHandle, p: Protos, seat: Seat<Comp>, output: Output, popups: PopupManager, input: Input, kms: Kms, r: Renderer, start: Instant,
    wins: BTreeMap<Id, Win>, ws: Vec<Ws>, cur: usize, view: Spring, next: Id, conf: Conf, scale: f32, dirty: bool, last: Instant,
    cursor: CursorImageStatus, cursors: HashMap<String, (Rc<Image>, (i32, i32))>, pos: (f64, f64), show_cursor: bool, drag: Option<Drag>, tap: bool, tabs: Vec<(Rect, Id)>, shown: Vec<WlSurface>,
    locked: bool, lock_surf: Option<LockSurface>, locker: Option<SessionLocker>, theme: Option<Theme>, wall_path: String, wall_tx: std::sync::mpsc::Sender<Image>, wall_wake: OwnedFd,
    peers: Vec<Peer>, sent: CompState, acts: Vec<ShellAction>, m: Metrics, tier: (u8, String), quit: bool, /** when frame callbacks are due if no page flip will announce them */ cb_due: Option<Instant>,
}
enum Bind { Spawn(&'static str), Shell(ShellAction), Focus(Dir), Move(Dir), Ws(usize), Send(usize), Step(i32), Close, Full, Float, Group, Cycle, NextLayout, RestartShell, Shot, Nothing }

fn bind(m: &ModifiersState, k: Keysym) -> Option<Bind> {
    use Bind::*;
    let sup = m.logo;
    let plain = sup && !m.shift && !m.ctrl && !m.alt;
    let sh = sup && m.shift && !m.ctrl && !m.alt;
    let digit = (Keysym::_1.raw()..=Keysym::_9.raw()).contains(&k.raw()).then(|| (k.raw() - Keysym::_1.raw()) as usize);
    Some(match k {
        Keysym::XF86_AudioRaiseVolume => Shell(ShellAction::VolumeUp),
        Keysym::XF86_AudioLowerVolume => Shell(ShellAction::VolumeDown),
        Keysym::XF86_AudioMute => Shell(ShellAction::Mute),
        Keysym::XF86_MonBrightnessUp => Shell(ShellAction::BrightnessUp),
        Keysym::XF86_MonBrightnessDown => Shell(ShellAction::BrightnessDown),
        Keysym::Print => Shot,
        Keysym::r if sup && m.ctrl && m.alt => RestartShell,
        Keysym::Return if plain => Spawn("terminal"),
        Keysym::Return if sh => Spawn("terminal --fallback"),
        Keysym::space | Keysym::d if plain => Shell(ShellAction::Launcher),
        Keysym::a if plain => Shell(ShellAction::ControlCenter),
        Keysym::Escape if plain => Shell(ShellAction::Lock),
        Keysym::comma if plain => Spawn("settings-app"),
        Keysym::q if plain => Close,
        Keysym::f if plain => Full,
        Keysym::v if plain => Float,
        Keysym::g if plain => Group,
        Keysym::Tab if plain => Cycle,
        Keysym::t if plain => NextLayout,
        Keysym::Left | Keysym::h if plain => Focus(Dir::Left),
        Keysym::Right | Keysym::l if plain => Focus(Dir::Right),
        Keysym::Up | Keysym::k if plain => Focus(Dir::Up),
        Keysym::Down | Keysym::j if plain => Focus(Dir::Down),
        Keysym::Left | Keysym::h if sh => Move(Dir::Left),
        Keysym::Right | Keysym::l if sh => Move(Dir::Right),
        Keysym::Up | Keysym::k if sh => Move(Dir::Up),
        Keysym::Down | Keysym::j if sh => Move(Dir::Down),
        Keysym::Page_Up if plain => Step(-1),
        Keysym::Page_Down if plain => Step(1),
        _ if (plain || sh) && digit.is_some() => { let i = digit.unwrap_or(0); if sh { Send(i) } else { Ws(i) } }
        _ if sup => Nothing,
        _ => return None,
    })
}
/// Still allowed on the lock screen.
fn harmless(b: &Bind) -> bool { matches!(b, Bind::Shell(ShellAction::VolumeUp | ShellAction::VolumeDown | ShellAction::Mute | ShellAction::BrightnessUp | ShellAction::BrightnessDown)) }

impl Comp {
    pub fn logical(&self) -> (f32, f32) { ((self.r.w as f32 / self.scale).round(), (self.r.h as f32 / self.scale).round()) }
    fn id_of(&self, t: &ToplevelSurface) -> Option<Id> { self.wins.values().find(|w| &w.top == t).map(|w| w.id) }
    fn ms(&self) -> u32 { self.start.elapsed().as_millis() as u32 }

    // ---- windows
    fn new_window(&mut self, t: ToplevelSurface) {
        let id = self.next; self.next += 1;
        self.output.enter(t.wl_surface());
        self.wins.insert(id, Win { id, top: t, ws: self.cur, floating: false, mapped: false, r: [Spring::new(0.); 4], a: Spring::new(0.), frect: Rect::default(), app_id: String::new(), title: String::new() });
    }
    fn win_commit(&mut self, id: Id) {
        let (lw, lh) = self.logical();
        let Some(w) = self.wins.get_mut(&id) else { return };
        let s = w.top.wl_surface().clone();
        if !w.top.is_initial_configure_sent() {
            // Dialogs and fixed-size windows float; everything else tiles.
            let (min, max) = with_states(&s, |st| { let mut g = st.cached_state.get::<SurfaceCachedState>(); let c = g.current(); (c.min_size, c.max_size) });
            w.floating = w.top.parent().is_some() || (max.w > 0 && max.w == min.w && max.h == min.h);
            let (f, ws) = (w.floating, w.ws);
            if f { self.ws[ws].float.push(id); self.configure(id, None) } else { self.ws[ws].insert(id); self.ws[ws].focus = Some(id); self.relayout() }
            return
        }
        let has = wl::has_buffer(&s);
        if has && !w.mapped {
            w.mapped = true;
            let g = geometry(&s);
            if w.floating && w.frect.w == 0. { w.frect = Rect::new(((lw - g.w) / 2.).round(), ((lh - g.h) / 2.).round().max(48.), g.w, g.h) }
            let ws = w.ws;
            self.ws[ws].focus = Some(id); self.ws[ws].full = None; self.ws[ws].activate(id);
            self.relayout();
            let red = self.conf.reduced;
            if let Some(w) = self.wins.get_mut(&id) {
                let t = w.to();
                if red { w.aim(t, true); w.a.snap(1.) } else { let i = t.w.min(t.h) * 0.04; w.aim(t.inset(i), true); w.aim(t, false); w.a = Spring::new(0.); w.a.to = 1. }
            }
            self.update_focus(); self.refresh_pointer()
        } else if !has && w.mapped {
            w.mapped = false; w.top.reset_initial_configure_sent();
            let ws = w.ws; self.ws[ws].remove(id); self.relayout(); self.update_focus()
        } else if w.floating && w.mapped && self.drag.is_none() {
            let g = geometry(&s);
            if (g.w, g.h) != (w.frect.w, w.frect.h) { w.frect.w = g.w; w.frect.h = g.h; let r = w.frect; w.aim(r, true) }
        }
    }
    fn remove_window(&mut self, id: Id) {
        let Some(w) = self.wins.remove(&id) else { return };
        self.ws[w.ws].remove(id);
        if self.drag.as_ref().is_some_and(|d| d.id == id) { self.drag = None }
        self.relayout(); self.update_focus(); self.refresh_pointer(); self.dirty = true
    }
    fn configure(&mut self, id: Id, size: Option<Rect>) {
        let Some(w) = self.wins.get(&id) else { return };
        let focus = self.ws[w.ws].focus == Some(id) && w.ws == self.cur && !self.locked;
        let full = self.ws[w.ws].full == Some(id);
        let tile = !w.floating;
        w.top.with_pending_state(|s| {
            s.size = size.map(|r| (r.w.max(1.) as i32, r.h.max(1.) as i32).into());
            let mut f = |st, on| { if on { s.states.set(st); } else { s.states.unset(st); } };
            f(TopState::Activated, focus); f(TopState::Fullscreen, full);
            for t in [TopState::TiledLeft, TopState::TiledRight, TopState::TiledTop, TopState::TiledBottom] { f(t, tile && !full) }
        });
        if w.top.is_initial_configure_sent() { w.top.send_pending_configure(); } else { w.top.send_configure(); }
    }
    fn area(&self) -> Rect { let z = layer_map_for_output(&self.output).non_exclusive_zone(); Rect::new(z.loc.x as f32, z.loc.y as f32, z.size.w as f32, z.size.h as f32).inset(GAP) }
    fn relayout(&mut self) {
        let (lw, lh) = self.logical();
        let (area, red) = (self.area(), self.conf.reduced);
        let mut set: Vec<(Id, Rect)> = vec![];
        self.tabs.clear();
        for i in 0..WS {
            for t in self.ws[i].arrange(self.conf.layout, area, GAP) {
                let mut r = t.r;
                let n = t.wins.len() as f32;
                if t.wins.len() > 1 {
                    let w = (r.w - 4. * (n - 1.)) / n;
                    if i == self.cur { for (k, id) in t.wins.iter().enumerate() { self.tabs.push((Rect::new(r.x + k as f32 * (w + 4.), r.y, w, TAB - 4.), *id)) } }
                    r.y += TAB; r.h -= TAB
                }
                for w in t.wins { set.push((w, r)) }
            }
            for f in &self.ws[i].float { if let Some(w) = self.wins.get(f) { if w.mapped { set.push((*f, w.frect)) } } }
            if let Some(f) = self.ws[i].full { set.retain(|x| x.0 != f); set.push((f, Rect::new(0., 0., lw, lh))) }
        }
        for (id, r) in set { if let Some(w) = self.wins.get_mut(&id) { w.aim(r, red || !w.mapped) } self.configure(id, Some(r)) }
        self.dirty = true
    }
    pub fn update_focus(&mut self) {
        let Some(k) = self.seat.get_keyboard() else { return };
        let layer = { let m = layer_map_for_output(&self.output); let l = m.layers().rev().find(|l| matches!(l.layer(), Layer::Overlay | Layer::Top) && l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive && wl::has_buffer(l.wl_surface())).map(|l| l.wl_surface().clone()); l };
        let f = if self.locked { self.lock_surf.as_ref().filter(|s| s.alive()).map(|s| s.wl_surface().clone()) } else { layer.or_else(|| self.wins.get(&self.ws[self.cur].focus?).map(|w| w.top.wl_surface().clone())) };
        if k.current_focus() != f { k.set_focus(self, f, SERIAL_COUNTER.next_serial()); self.dirty = true }
        let ids: Vec<(Id, Rect)> = self.wins.values().filter(|w| w.mapped).map(|w| (w.id, w.to())).collect();
        for (id, r) in ids { self.configure(id, Some(r)) }
    }
    fn focus(&mut self, id: Id) {
        let c = self.cur;
        self.ws[c].focus = Some(id); self.ws[c].activate(id);
        if self.ws[c].full.is_some_and(|f| f != id) { self.ws[c].full = None }
        self.relayout(); self.update_focus()
    }
    pub fn set_fullscreen(&mut self, id: Id, on: bool) { if let Some(w) = self.wins.get(&id) { let ws = w.ws; self.ws[ws].full = on.then_some(id); self.relayout() } }
    fn goto(&mut self, i: usize) {
        if i >= WS || i == self.cur { return }
        self.cur = i; self.view.to = i as f32;
        if self.conf.reduced { self.view.snap(i as f32) }
        self.relayout(); self.update_focus()
    }
    fn send_to(&mut self, i: usize) {
        let c = self.cur;
        let Some(id) = self.ws[c].focus else { return };
        if i >= WS || i == c { return }
        let fl = self.wins.get(&id).is_some_and(|w| w.floating);
        self.ws[c].remove(id);
        if fl { self.ws[i].float.push(id) } else { self.ws[i].insert(id) }
        self.ws[i].focus = Some(id);
        if let Some(w) = self.wins.get_mut(&id) { w.ws = i }
        self.goto(i)
    }
    fn rects(&self) -> Vec<(Id, Rect)> { let w = &self.ws[self.cur]; w.arrange(self.conf.layout, self.area(), GAP).iter().map(|t| (t.shown(), t.r)).chain(w.float.iter().filter_map(|f| Some((*f, self.wins.get(f)?.frect)))).collect() }
    fn go(&mut self, d: Dir, mv: bool) {
        let (r, c) = (self.rects(), self.cur);
        let Some(f) = self.ws[c].focus else { return };
        let Some(from) = r.iter().find(|x| x.0 == f) else { return };
        let Some(n) = neighbour(from.1, &r, d) else { return };
        let fl = |i| self.wins.get(&i).is_some_and(|w| w.floating);
        if !mv { self.focus(n) } else if !fl(f) && !fl(n) { self.ws[c].swap(f, n); self.relayout() }
    }
    fn toggle_float(&mut self) {
        let c = self.cur;
        let Some(id) = self.ws[c].focus else { return };
        let Some(w) = self.wins.get_mut(&id) else { return };
        w.floating = !w.floating;
        let fl = w.floating;
        if fl { let t = w.to(); let (nw, nh) = ((t.w * 0.7).max(360.).min(t.w).round(), (t.h * 0.7).max(260.).min(t.h).round()); w.frect = Rect::new((t.cx() - nw / 2.).round(), (t.cy() - nh / 2.).round(), nw, nh) }
        self.ws[c].remove(id);
        if fl { self.ws[c].float.push(id) } else { self.ws[c].insert(id) }
        self.ws[c].focus = Some(id); self.relayout(); self.update_focus()
    }
    fn start_drag(&mut self, id: Id, resize: bool) { if self.wins.contains_key(&id) { self.drag = Some(Drag { id, resize, last: self.pos }) } }
    fn drag_to(&mut self) {
        let Some(d) = &mut self.drag else { return };
        let (dx, dy) = ((self.pos.0 - d.last.0) as f32, (self.pos.1 - d.last.1) as f32);
        d.last = self.pos;
        let (id, resize) = (d.id, d.resize);
        let (area, kind, c) = (self.area(), self.conf.layout, self.cur);
        let Some(w) = self.wins.get_mut(&id) else { return };
        if w.floating {
            if resize { w.frect.w = (w.frect.w + dx).max(200.); w.frect.h = (w.frect.h + dy).max(140.) } else { w.frect.x += dx; w.frect.y += dy }
            let r = Rect::new(w.frect.x.round(), w.frect.y.round(), w.frect.w.round(), w.frect.h.round());
            w.aim(r, true); self.configure(id, Some(r))
        } else if resize {
            self.ws[c].resize(kind, id, area, dx, dy, GAP); self.relayout();
            for w in self.wins.values_mut() { let t = w.to(); if w.mapped { w.aim(t, true) } }
        } else {
            let p = self.pos;
            let over = self.rects().into_iter().find(|(i, r)| *i != id && r.has(p.0 as f32, p.1 as f32) && !self.wins.get(i).is_some_and(|w| w.floating));
            if let Some((o, _)) = over { self.ws[c].swap(id, o); self.relayout() }
        }
        self.dirty = true
    }

    // ---- hit testing and input
    /// Surface under the pointer, its origin, and the window it belongs to.
    fn under(&self) -> (Option<(WlSurface, Point<f64, Logical>)>, Option<Id>) {
        let p: Point<f64, Logical> = self.pos.into();
        let tree = |s: &WlSurface, x: f32, y: f32| under_from_surface_tree(s, p, (x.round() as i32, y.round() as i32), WindowSurfaceType::ALL).map(|(s, l)| (s, l.to_f64()));
        if self.locked { return (self.lock_surf.as_ref().and_then(|l| tree(l.wl_surface(), 0., 0.)), None) }
        let stack = self.stack_of(self.cur); // before the guard below: it locks the same mutex
        let m = layer_map_for_output(&self.output);
        let layers = |ls: &[Layer]| ls.iter().find_map(|k| m.layers_on(*k).rev().find_map(|l| { let g = m.layer_geometry(l)?; tree(l.wl_surface(), g.loc.x as f32, g.loc.y as f32) }));
        for (r, id) in stack.iter().rev() { if let Some(w) = self.wins.get(id) { for (k, o) in PopupManager::popups_for_surface(w.top.wl_surface()) { let g = k.geometry(); if let Some(h) = tree(k.wl_surface(), r.x + (o.x - g.loc.x) as f32, r.y + (o.y - g.loc.y) as f32) { return (Some(h), Some(*id)) } } } }
        if let Some(h) = layers(if self.ws[self.cur].full.is_some() { &[Layer::Overlay] } else { &[Layer::Overlay, Layer::Top] }) { return (Some(h), None) }
        for (r, id) in stack.iter().rev() { if !r.has(p.x as f32, p.y as f32) { continue } if let Some(w) = self.wins.get(id) { let g = geometry(w.top.wl_surface()); return (tree(w.top.wl_surface(), r.x - g.x, r.y - g.y), Some(*id)) } }
        (layers(&[Layer::Bottom, Layer::Background]), None)
    }
    /// Visible windows of a workspace, bottom to top.
    fn stack_of(&self, i: usize) -> Vec<(Rect, Id)> {
        let w = &self.ws[i];
        let v: Vec<Id> = match w.full { Some(f) => vec![f], None => w.arrange(self.conf.layout, self.area(), GAP).iter().map(|t| t.shown()).chain(w.float.iter().copied()).collect() };
        v.into_iter().filter_map(|id| { let w = self.wins.get(&id)?; w.mapped.then(|| (w.now(), id)) }).collect()
    }
    pub fn refresh_pointer(&mut self) {
        let Some(p) = self.seat.get_pointer() else { return };
        let u = if self.drag.is_some() { None } else { self.under().0 };
        if u.is_none() { self.cursor = CursorImageStatus::default_named() }
        let t = self.ms();
        p.motion(self, u, &MotionEvent { location: self.pos.into(), serial: SERIAL_COUNTER.next_serial(), time: t }); p.frame(self);
        self.dirty = true
    }
    fn key(&mut self, code: u32, down: bool) {
        let Some(k) = self.seat.get_keyboard() else { return };
        let t = self.ms();
        let st = if down { KeyState::Pressed } else { KeyState::Released };
        let b = k.input::<Option<Bind>, _>(self, Keycode::new(code + 8), st, SERIAL_COUNTER.next_serial(), t, |c, m, h| {
            let sym = h.raw_latin_sym_or_raw_current_sym().unwrap_or(h.modified_sym());
            let sup = matches!(sym, Keysym::Super_L | Keysym::Super_R);
            if !down {
                // Super pressed and released on its own opens the launcher.
                if sup && std::mem::take(&mut c.tap) && !c.locked { c.acts.push(ShellAction::Launcher) }
                return FilterResult::Forward
            }
            c.tap = sup && !m.shift && !m.ctrl && !m.alt;
            if sup { return FilterResult::Forward }
            match bind(m, sym) { Some(b) if !c.locked || harmless(&b) => FilterResult::Intercept(Some(b)), Some(_) => FilterResult::Intercept(None), None => FilterResult::Forward }
        }).flatten();
        if let Some(b) = b { self.exec(b) }
    }
    fn button(&mut self, code: u32, down: bool) {
        self.tap = false; self.show_cursor = true;
        if !down && self.drag.take().is_some() { self.refresh_pointer(); return }
        if down {
            let (hit, win) = self.under();
            if hit.is_none() && win.is_none() && !self.locked {
                let tab = self.tabs.iter().find(|(r, _)| r.has(self.pos.0 as f32, self.pos.1 as f32)).map(|x| x.1);
                if let Some(t) = tab { if code == 0x112 { self.close(t) } else { self.focus(t) } return }
            }
            self.dismiss_popups(hit.as_ref().map(|h| &h.0));
            // A click outside the launcher or panel (whichever holds the keyboard) closes it.
            let kf = self.seat.get_keyboard().and_then(|k| k.current_focus());
            if !self.locked && kf.as_ref().is_some_and(|f| hit.as_ref().map(|h| &h.0) != Some(f) && !self.wins.values().any(|w| w.top.wl_surface() == f)) { self.acts.push(ShellAction::Dismiss) }
            let sup = self.seat.get_keyboard().is_some_and(|k| k.modifier_state().logo);
            if let Some(w) = win {
                if self.ws[self.cur].focus != Some(w) { self.focus(w) }
                if sup && self.ws[self.cur].full.is_none() { self.start_drag(w, code != 0x110); self.refresh_pointer(); return }
            }
        }
        let t = self.ms();
        if let Some(p) = self.seat.get_pointer() { p.button(self, &ButtonEvent { button: code, state: if down { ButtonState::Pressed } else { ButtonState::Released }, serial: SERIAL_COUNTER.next_serial(), time: t }); p.frame(self) }
        if !down { self.refresh_pointer() }
    }
    fn scroll(&mut self, dx: f64, dy: f64, finger: bool) {
        if self.seat.get_keyboard().is_some_and(|k| k.modifier_state().logo) && !self.locked { self.tap = false; if !finger && dy != 0. { self.step(dy.signum() as i32) } return }
        let Some(p) = self.seat.get_pointer() else { return };
        let mut f = AxisFrame::new(self.ms()).source(if finger { AxisSource::Finger } else { AxisSource::Wheel });
        for (ax, v) in [(Axis::Horizontal, dx), (Axis::Vertical, dy)] { if v != 0. { f = f.value(ax, if finger { v } else { v * 15. }); if !finger { f = f.v120(ax, (v * 120.) as i32) } } }
        p.axis(self, f); p.frame(self)
    }
    fn step(&mut self, d: i32) { let n = self.cur as i32 + d; if n >= 0 { self.goto(n as usize) } }
    fn act(&mut self, a: Act) {
        let (lw, lh) = self.logical();
        let (lw, lh, t) = (lw as f64, lh as f64, self.ms());
        match a {
            Act::Key { code, down } => self.key(code, down),
            Act::Move { dx, dy } => { self.pos = ((self.pos.0 + dx).clamp(0., lw - 1.), (self.pos.1 + dy).clamp(0., lh - 1.)); self.moved() }
            Act::Abs { x, y } => { self.pos = ((x * lw).min(lw - 1.), (y * lh).min(lh - 1.)); self.moved() }
            Act::Button { code, down } => self.button(code, down),
            Act::Scroll { dx, dy, finger } => self.scroll(dx, dy, finger),
            Act::ScrollEnd => if let Some(p) = self.seat.get_pointer() { p.axis(self, AxisFrame::new(t).source(AxisSource::Finger).stop(Axis::Vertical).stop(Axis::Horizontal)); p.frame(self) },
            Act::Swipe { dx, done } => if !self.locked {
                if !done { self.view.snap((self.cur as f64 - dx / 50.).clamp(0., WS as f64 - 1.) as f32) }
                else { let i = if dx > 12. { self.cur.saturating_sub(1) } else if dx < -12. { (self.cur + 1).min(WS - 1) } else { self.cur }; if i == self.cur { self.view.to = i as f32 } else { self.goto(i) } }
                self.dirty = true
            },
            Act::TouchDown { id, x, y } => {
                self.show_cursor = false; self.pos = (x * lw, y * lh);
                let (h, w) = self.under();
                self.dismiss_popups(h.as_ref().map(|h| &h.0));
                if let Some(w) = w { if self.ws[self.cur].focus != Some(w) { self.focus(w) } }
                if let Some(q) = self.seat.get_touch() { q.down(self, h, &DownEvent { slot: Some(id).into(), location: self.pos.into(), serial: SERIAL_COUNTER.next_serial(), time: t }) }
                self.dirty = true
            }
            Act::TouchMove { id, x, y } => if let Some(q) = self.seat.get_touch() { q.motion(self, None, &TouchMotion { slot: Some(id).into(), location: (x * lw, y * lh).into(), time: t }) },
            Act::TouchUp { id } => if let Some(q) = self.seat.get_touch() { q.up(self, &UpEvent { slot: Some(id).into(), serial: SERIAL_COUNTER.next_serial(), time: t }) },
            Act::TouchFrame => if let Some(q) = self.seat.get_touch() { q.frame(self) },
        }
    }
    fn moved(&mut self) { self.show_cursor = true; self.tap = false; if self.drag.is_some() { self.drag_to() } else { self.refresh_pointer() } }
    fn dismiss_popups(&mut self, hit: Option<&WlSurface>) {
        for w in self.wins.values() {
            let v: Vec<_> = PopupManager::popups_for_surface(w.top.wl_surface()).map(|p| p.0).collect();
            if v.iter().any(|p| Some(p.wl_surface()) == hit) { continue }
            for p in v { if let PopupKind::Xdg(x) = &p { x.send_popup_done() } }
        }
    }
    fn close(&mut self, id: Id) { if let Some(w) = self.wins.get(&id) { w.top.send_close() } }
    fn exec(&mut self, b: Bind) {
        let c = self.cur;
        match b {
            Bind::Spawn(c) => self.spawn(c.split(' ').map(String::from).collect()),
            Bind::Shell(a) => self.acts.push(a),
            Bind::Focus(d) => self.go(d, false),
            Bind::Move(d) => self.go(d, true),
            Bind::Ws(i) => self.goto(i),
            Bind::Send(i) => self.send_to(i),
            Bind::Step(d) => self.step(d),
            Bind::Close => if let Some(f) = self.ws[c].focus { self.close(f) },
            Bind::Full => if let Some(f) = self.ws[c].focus { let on = self.ws[c].full != Some(f); self.set_fullscreen(f, on) },
            Bind::Float => self.toggle_float(),
            Bind::Group => { self.ws[c].toggle_group(); self.relayout(); self.update_focus() }
            Bind::Cycle => { self.ws[c].cycle_group(); self.relayout(); self.update_focus() }
            Bind::NextLayout => { self.conf.layout = match self.conf.layout { Layout::Bsp => Layout::Master, Layout::Master => Layout::Scroll, Layout::Scroll => Layout::Bsp }; self.save(); self.relayout() }
            Bind::RestartShell => { std::thread::spawn(|| { let _ = request::<_, InitResp>(paths::INIT, &InitReq::Restart { name: "shell".into() }); }); }
            Bind::Shot => {
                let d = std::path::PathBuf::from(std::env::var("HOME").unwrap_or("/tmp".into())).join("Pictures");
                let _ = std::fs::create_dir_all(&d);
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let p = d.join(format!("screenshot-{t}.png"));
                if Image::save_png(&p, self.r.w, self.r.h, &self.r.px).is_ok() { let p = p.display().to_string(); std::thread::spawn(move || { let _ = request::<_, ShellResp>(paths::shell(), &ShellReq::Notify { app: "Screenshot".into(), title: "Screenshot saved".into(), body: p, urgent: false }); }); }
            }
            Bind::Nothing => {}
        }
    }
    fn spawn(&self, argv: Vec<String>) {
        use std::os::unix::process::CommandExt;
        let Some(p) = argv.first() else { return };
        let mut c = std::process::Command::new(p);
        c.args(&argv[1..]).env("WAYLAND_DISPLAY", "wayland-0").stdin(std::process::Stdio::null());
        if let Ok(h) = std::env::var("HOME") { c.current_dir(h); }
        // Programs must not inherit our protection from the OOM killer, nor our ignored SIGCHLD.
        unsafe { c.pre_exec(|| { libc::setsid(); libc::signal(libc::SIGCHLD, libc::SIG_DFL); let _ = std::fs::write("/proc/self/oom_score_adj", "0"); Ok(()) }); }
        if let Err(e) = c.spawn() { eprintln!("{p}: {e}") }
    }
    fn save(&self) {
        let p = conf_path();
        if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
        if let Ok(b) = serde_json::to_vec_pretty(&self.conf) { let t = p.with_extension("tmp"); if std::fs::write(&t, b).is_ok() { let _ = std::fs::rename(t, p); } }
    }

    // ---- output
    fn resized(&mut self) {
        let (w, h) = self.kms.size();
        self.scale = if self.conf.scale > 0. { self.conf.scale } else if h >= 1800 { 1.5 } else { 1. };
        let bg = self.r.bg; self.r = Renderer::new(w, h); self.r.bg = bg;
        self.cursors.clear();
        let m = OutMode { size: (w, h).into(), refresh: kms::dims(&self.kms.mode).2 as i32 * 1000 };
        self.output.change_current_state(Some(m), Some(Transform::Normal), Some(Scale::Fractional(self.scale as f64)), Some((0, 0).into()));
        self.output.set_preferred(m);
        layer_map_for_output(&self.output).arrange();
        let (lw, lh) = self.logical();
        let mut all: Vec<WlSurface> = self.wins.values().map(|w| w.top.wl_surface().clone()).collect();
        all.extend(layer_map_for_output(&self.output).layers().map(|l| l.wl_surface().clone()));
        if let Some(l) = &self.lock_surf { all.push(l.wl_surface().clone()); l.with_pending_state(|s| s.size = Some((lw as u32, lh as u32).into())); l.send_configure() }
        let k = self.scale as f64;
        for s in all { with_states(&s, |st| with_fractional_scale(st, |f| f.set_preferred_scale(k))) }
        self.pos = (self.pos.0.min(lw as f64 - 1.), self.pos.1.min(lh as f64 - 1.));
        let p = std::mem::take(&mut self.wall_path);
        self.load_wall(&p); self.relayout()
    }
    /// Decode off the main loop; until it arrives the background is the theme's surface colour.
    fn load_wall(&mut self, p: &str) {
        if p.is_empty() || self.wall_path == p { return }
        self.wall_path = p.into();
        let (w, h, p, tx, wake) = (self.r.w, self.r.h, p.to_string(), self.wall_tx.clone(), self.wall_wake.try_clone());
        std::thread::spawn(move || match Image::load(&p) { Ok(i) => { let _ = tx.send(i.cover(w, h)); if let Ok(f) = wake { unsafe { libc::write(f.as_raw_fd(), b"x".as_ptr() as *const _, 1) }; } } Err(e) => eprintln!("wallpaper {p}: {e}") });
    }
    fn items(&mut self) -> Vec<Item> {
        let k = self.scale;
        let q = |r: Rect| { let (x, y) = ((r.x * k).round(), (r.y * k).round()); Rect::new(x, y, (r.right() * k).round() - x, (r.bottom() * k).round() - y) };
        let mut o = vec![];
        let mut shown = vec![];
        let (lw, _) = self.logical();
        let key = |id: u32, n: u64| ((id as u64) << 8) | n;
        let huge = Rect::new(-1e5, -1e5, 2e5, 2e5);
        let screen = Rect::new(0., 0., self.r.w as f32, self.r.h as f32);
        if self.locked {
            o.push(Item::new(1, Kind::Fill { r: screen, rad: 0., c: C::rgb(0x0b090a) }));
            match self.lock_surf.as_ref().filter(|l| l.alive()) { Some(l) => tree(&mut o, &mut shown, l.wl_surface(), 0., 0., huge, 0., 1., k), None => o.push(Item::new(2, Kind::Text { r: screen, t: "Locked".into(), size: 22. * k, c: C::rgb(0x9a8f90), center: true })) }
        } else {
            let th = self.theme.as_ref();
            let (pri, out, sur, on, cont, on_p) = th.map_or((0xe8927c, 0x5a4a48, 0x1b1613, 0xe8ddd6, 0x2a2320, 0x2a1410), |t| (t.primary, t.outline, t.surface_container, t.on_surface, t.surface_high, t.on_primary));
            o.push(Item::new(1, Kind::Wall));
            // The layer map is a mutex guard and stack_of() locks it too, so the stacks come first.
            let stacks: Vec<_> = (0..WS).map(|i| self.stack_of(i)).collect();
            let map = layer_map_for_output(&self.output);
            let layer = |o: &mut Vec<Item>, sh: &mut Vec<WlSurface>, l: Layer| for s in map.layers_on(l) { if let Some(g) = map.layer_geometry(s) { tree(o, sh, s.wl_surface(), g.loc.x as f32 * k, g.loc.y as f32 * k, huge, 0., 1., k) } };
            layer(&mut o, &mut shown, Layer::Background);
            layer(&mut o, &mut shown, Layer::Bottom);
            for i in 0..WS {
                let dx = (i as f32 - self.view.x) * (lw + 24.);
                if dx.abs() >= lw { continue }
                let (focus, full) = (self.ws[i].focus, self.ws[i].full);
                for &(r, id) in &stacks[i] {
                    let Some(w) = self.wins.get(&id) else { continue };
                    let r = q(Rect::new(r.x + dx, r.y, r.w, r.h));
                    let a = w.a.x.clamp(0., 1.);
                    let rad = if full == Some(id) && w.now().w >= lw - 1. { 0. } else { 12. * k };
                    let s = w.top.wl_surface();
                    let g = geometry(s);
                    let f = focus == Some(id) && i == self.cur;
                    if rad > 0. { o.push(Item::new(key(id, 1), Kind::Shadow { r: Rect::new(r.x, r.y + 4. * k, r.w, r.h), rad, blur: if w.floating { 28. } else { 16. } * k, a: if f { 0.34 } else { 0.2 } * a })) }
                    // The client has not caught up with an animated resize yet.
                    if g.w * k < r.w - 0.6 || g.h * k < r.h - 0.6 { o.push(Item::new(key(id, 2), Kind::Fill { r, rad, c: C { rgb: sur, a } })) }
                    tree(&mut o, &mut shown, s, r.x - g.x * k, r.y - g.y * k, r, rad, a, k);
                    if rad > 0. { o.push(Item::new(key(id, 3), Kind::Ring { r, rad, w: if f { 2. * k } else { k }, c: C { rgb: if f { pri } else { out }, a: a * if f { 1. } else { 0.5 } } })) }
                    for (p, off) in PopupManager::popups_for_surface(s) {
                        let g = p.geometry();
                        let c = Rect::new(r.x + off.x as f32 * k, r.y + off.y as f32 * k, g.size.w as f32 * k, g.size.h as f32 * k);
                        tree(&mut o, &mut shown, p.wl_surface(), c.x - g.loc.x as f32 * k, c.y - g.loc.y as f32 * k, c, 8. * k, 1., k)
                    }
                }
            }
            if self.view.done() && self.ws[self.cur].full.is_none() {
                for (r, id) in &self.tabs {
                    let Some(w) = self.wins.get(id) else { continue };
                    let f = self.ws[self.cur].focus == Some(*id);
                    let r = q(*r);
                    o.push(Item::new(key(*id, 4), Kind::Fill { r, rad: 9. * k, c: C { rgb: if f { pri } else { cont }, a: if f { 1. } else { 0.92 } } }));
                    o.push(Item::new(key(*id, 5), Kind::Text { r: Rect::new(r.x + 12. * k, r.y, r.w - 24. * k, r.h), t: if w.title.is_empty() { w.app_id.clone() } else { w.title.clone() }, size: 12.5 * k, c: C::rgb(if f { on_p } else { on }), center: true }))
                }
            }
            if self.ws[self.cur].full.is_none() || !self.view.done() { layer(&mut o, &mut shown, Layer::Top) }
            layer(&mut o, &mut shown, Layer::Overlay);
        }
        if self.show_cursor {
            let (x, y) = ((self.pos.0 as f32 * k) as i32, (self.pos.1 as f32 * k) as i32);
            let named = match &self.cursor {
                CursorImageStatus::Hidden => None,
                CursorImageStatus::Named(n) => Some(n.name().to_string()),
                CursorImageStatus::Surface(s) if s.is_alive() && wl::has_buffer(s) => { let h = with_states(s, |st| st.data_map.get::<CursorImageSurfaceData>().and_then(|d| d.lock().ok().map(|d| d.hotspot)).unwrap_or_default()); tree(&mut o, &mut shown, s, x as f32 - h.x as f32 * k, y as f32 - h.y as f32 * k, huge, 0., 1., k); None }
                _ => Some("default".into()),
            };
            if let Some(n) = named {
                let n = match &self.drag { Some(d) if d.resize => "nwse-resize".into(), Some(_) => "move".into(), None => n };
                let (im, h) = self.cursors.entry(n.clone()).or_insert_with(|| render::cursor(&n, k)).clone();
                o.push(Item::new(3, Kind::Img { im, x: x - h.0, y: y - h.1 }))
            }
        }
        self.shown = shown;
        o
    }
    /// Returns true while a flip is outstanding.
    fn frame(&mut self) -> bool {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.05);
        self.last = now;
        let mut moving = false;
        for s in self.wins.values_mut().flat_map(|w| w.r.iter_mut().chain([&mut w.a])).chain([&mut self.view]) { if !s.done() { s.step(dt); moving = true } }
        let it = self.items();
        let t = Instant::now();
        let d = self.r.render(&it);
        drop(it);
        self.dirty = moving;
        let mut flip = false;
        if !d.is_empty() {
            match self.kms.present(&self.r.px, &d) { Ok(f) => flip = f, Err(e) => { eprintln!("display: {e}"); self.quit = true } }
            let us = t.elapsed().as_micros() as u64;
            let m = &mut self.m;
            m.frames += 1; m.last_frame_us = us; m.max_frame_us = m.max_frame_us.max(us);
            m.avg_frame_us = if m.frames == 1 { us } else { (m.avg_frame_us * 15 + us) / 16 };
            m.damage_pct = self.r.last_px as f32 * 100. / (self.r.w * self.r.h) as f32
        }
        if !flip { self.cb_due = Some(now + Duration::from_millis(16)) }
        if moving { self.refresh_pointer() }
        flip
    }
    /// The last frame reached the screen: let clients draw the next one.
    fn presented(&mut self) {
        let t = self.ms();
        for s in &self.shown { if s.is_alive() { with_states(s, |st| for c in st.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.drain(..) { c.done(t) }) } }
        if let Some(l) = self.locker.take() { l.lock() }
    }

    // ---- control socket
    fn state(&self) -> CompState {
        let group = |w: &Win| self.ws[w.ws].arrange(self.conf.layout, Rect::new(0., 0., 1e3, 1e3), 0.).iter().find(|t| t.wins.len() > 1 && t.wins.contains(&w.id)).map(|t| t.wins[0]);
        let mut modes: Vec<_> = self.kms.modes.iter().map(kms::dims).collect(); modes.dedup();
        CompState {
            workspace: self.cur, workspaces: self.ws.iter().map(|w| w.all().len()).collect(), layout: Some(self.conf.layout), output: self.kms.name.clone(), width: self.r.w as u32, height: self.r.h as u32, refresh: kms::dims(&self.kms.mode).2, modes,
            tier: self.tier.0, tier_reason: self.tier.1.clone(), reduced: self.conf.reduced, locked: self.locked, scale: self.scale, keyboard: self.conf.keyboard.clone(),
            windows: self.wins.values().filter(|w| w.mapped).map(|w| WindowInfo { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), workspace: w.ws, focused: w.ws == self.cur && self.ws[self.cur].focus == Some(w.id), floating: w.floating, fullscreen: self.ws[w.ws].full == Some(w.id), group: group(w) }).collect(),
        }
    }
    fn ipc(&mut self, q: CompReq) -> CompMsg {
        let err = |m: &str| CompMsg::Err { msg: m.into() };
        match q {
            CompReq::State | CompReq::Subscribe => return CompMsg::State(self.state()),
            CompReq::Metrics => return CompMsg::Metrics(self.m.clone()),
            CompReq::Action { action } => self.acts.push(action),
            // While locked nothing may reveal or alter the session.
            _ if self.locked => return err("the session is locked"),
            CompReq::Workspace { index } => self.goto(index),
            CompReq::MoveToWorkspace { index } => self.send_to(index),
            CompReq::Focus { id } => { let Some(w) = self.wins.get(&id) else { return err("no such window") }; let ws = w.ws; self.goto(ws); self.focus(id) }
            CompReq::Close { id } => if let Some(i) = id.or(self.ws[self.cur].focus) { self.close(i) },
            CompReq::ToggleFloating => self.toggle_float(),
            CompReq::ToggleFullscreen => self.exec(Bind::Full),
            CompReq::ToggleGroup => self.exec(Bind::Group),
            CompReq::CycleGroup => self.exec(Bind::Cycle),
            CompReq::SetLayout { layout } => { self.conf.layout = layout; self.save(); self.relayout() }
            CompReq::Reduced { reduced } => { self.conf.reduced = reduced; self.save(); self.relayout() }
            CompReq::SetMode { width, height, refresh } => { if let Err(e) = self.kms.set_mode((width, height, refresh)) { return err(&e) } self.conf.mode = Some((width, height, refresh)); self.save(); self.resized() }
            CompReq::SetScale { scale } => { if !(0.75..=3.).contains(&scale) { return err("scale must be between 0.75 and 3") } self.conf.scale = (scale * 120.).round() / 120.; self.save(); self.resized() }
            CompReq::KeyboardLayout { layout } => { if let Err(e) = self.keymap(&layout) { return err(&e) } self.conf.keyboard = layout; self.save() }
            CompReq::Spawn { argv } => self.spawn(argv),
            CompReq::Screenshot { path } => return match Image::save_png(&path, self.r.w, self.r.h, &self.r.px) { Ok(_) => CompMsg::Ok, Err(e) => err(&e) },
            CompReq::Quit => self.quit = true,
        }
        CompMsg::Ok
    }
    fn keymap(&mut self, l: &str) -> Result<(), String> {
        let Some(k) = self.seat.get_keyboard() else { return Ok(()) };
        let options = l.contains(',').then(|| "grp:alt_shift_toggle".to_string());
        k.set_xkb_config(self, XkbConfig { layout: l, options, ..Default::default() }).map_err(|_| format!("unknown keyboard layout {l}"))
    }
}
/// The visible part of a window, without client-drawn shadows.
fn geometry(s: &WlSurface) -> Rect {
    if let Some(g) = with_states(s, |st| st.cached_state.get::<SurfaceCachedState>().current().geometry) { return Rect::new(g.loc.x as f32, g.loc.y as f32, g.size.w as f32, g.size.h as f32) }
    let z = with_renderer_surface_state(s, |r| r.surface_size()).flatten().unwrap_or_default();
    Rect::new(0., 0., z.w as f32, z.h as f32)
}
/// Append every surface of a tree, bottom to top. (x, y) is physical.
#[allow(clippy::too_many_arguments)]
fn tree(o: &mut Vec<Item>, shown: &mut Vec<WlSurface>, s: &WlSurface, x: f32, y: f32, clip: Rect, rad: f32, a: f32, k: f32) {
    let view = |st: &SurfaceData| {
        let d = st.data_map.get::<RendererSurfaceStateUserData>()?.lock().ok()?;
        let solid = d.opaque_regions().is_some_and(|r| r.iter().any(|r| Some(r.size) == d.surface_size()));
        Some((d.view()?, d.buffer()?.clone(), d.current_commit(), d.buffer_scale() as f32, solid))
    };
    with_surface_tree_upward(s, (x, y),
        |_, st, (x, y)| match view(st) { Some((v, ..)) => TraversalAction::DoChildren((x + v.offset.x as f32 * k, y + v.offset.y as f32 * k)), None => TraversalAction::SkipChildren },
        |s, st, (x, y)| {
            let Some((v, buf, commit, bs, solid)) = view(st) else { return };
            let mut dst = Rect::new((x + v.offset.x as f32 * k).round(), (y + v.offset.y as f32 * k).round(), (v.dst.w as f32 * k).round(), (v.dst.h as f32 * k).round());
            let src = Rect::new(v.src.loc.x as f32 * bs, v.src.loc.y as f32 * bs, v.src.size.w as f32 * bs, v.src.size.h as f32 * bs);
            // A surface rendered for this scale may differ from our rounding by a pixel; never resample for that.
            if (dst.w - src.w).abs() <= 1. && (dst.h - src.h).abs() <= 1. { dst.w = src.w; dst.h = src.h }
            if dst.w < 1. || dst.h < 1. { return }
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.id().hash(&mut h);
            o.push(Item::new((1 << 63) | h.finish(), Kind::Surf { s: s.clone(), buf, commit, dst, src, clip, rad, a, solid }));
            shown.push(s.clone())
        },
        |_, _, _| true);
}

fn main() { if let Err(e) = run() { eprintln!("compositor: {e}"); std::process::exit(1) } }
fn run() -> Result<(), String> {
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN); libc::signal(libc::SIGPIPE, libc::SIG_IGN); }
    let conf: Conf = std::fs::read(conf_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let kms = Kms::open(conf.mode)?;
    let (w, h) = kms.size();
    let forced = std::fs::read_to_string("/proc/cmdline").unwrap_or_default().split_whitespace().any(|x| x.starts_with("os.tier="));
    let hw = hwctl::gpu_tier(kms.path.rsplit('/').next().unwrap_or("card0"));
    // Only the software tier is implemented; say what the hardware could do so `osctl doctor` is honest about it.
    let why = if forced { "requested on the kernel command line".into() } else if hw.0 < 3 { format!("hardware is capable of tier {}", hw.0) } else { hw.1 };
    let tier = (3, format!("software rendering on {}, {why}", kms.driver));
    println!("{} {}x{}@{} on {}: {}", kms.name, w, h, kms::dims(&kms.mode).2, kms.path, tier.1);
    let mut display: Display<Comp> = Display::new().map_err(|e| e.to_string())?;
    let dh = display.handle();
    let listen_wl = ListeningSocket::bind("wayland-0").map_err(|e| format!("wayland socket: {e}"))?;
    let ipc = listen(paths::compositor(), 0o600).map_err(|e| format!("control socket: {e}"))?;
    let _ = ipc.set_nonblocking(true);
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&dh, "seat0");
    let input = Input::new();
    seat.add_keyboard(XkbConfig { layout: "us", ..Default::default() }, 280, 32).map_err(|e| format!("keyboard: {e}"))?;
    seat.add_pointer();
    if input.has_touch() { seat.add_touch(); }
    let output = Output::new(kms.name.clone(), PhysicalProperties { size: (kms.mm.0 as i32, kms.mm.1 as i32).into(), subpixel: Subpixel::Unknown, make: kms.driver.clone(), model: kms.name.clone() });
    let _ = output.create_global::<Comp>(&dh);
    dh.create_global::<Comp, ZwlrScreencopyManagerV1, _>(3, ());
    let keep = (XdgDecorationState::new::<Comp>(&dh), FractionalScaleManagerState::new::<Comp>(&dh), ViewporterState::new::<Comp>(&dh), CursorShapeManagerState::new::<Comp>(&dh), OutputManagerState::new_with_xdg_output::<Comp>(&dh));
    let p = Protos { comp: CompositorState::new_v6::<Comp>(&dh), shm: ShmState::new::<Comp>(&dh, vec![]), seats, data: DataDeviceState::new::<Comp>(&dh), xdg: XdgShellState::new::<Comp>(&dh), layers: WlrLayerShellState::new::<Comp>(&dh), lock: SessionLockManagerState::new::<Comp, _>(&dh, |_| true), _keep: Box::new(keep) };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut pipe = [0; 2];
    if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 { return Err("pipe".into()) }
    let (mut pr, pw) = unsafe { (std::fs::File::from_raw_fd(pipe[0]), OwnedFd::from_raw_fd(pipe[1])) };
    let kb = conf.keyboard.clone();
    let mut c = Comp {
        dh: dh.clone(), p, seat, output, popups: PopupManager::default(), input, r: Renderer::new(w, h), kms, start: Instant::now(), wins: BTreeMap::new(), ws: (0..WS).map(|_| Ws::default()).collect(), cur: 0, view: Spring::new(0.), next: 1, scale: 1., conf, dirty: true, last: Instant::now(),
        cursor: CursorImageStatus::default_named(), cursors: HashMap::new(), pos: (w as f64 / 2., h as f64 / 2.), show_cursor: true, drag: None, tap: false, tabs: vec![], shown: vec![], locked: false, lock_surf: None, locker: None, theme: None, wall_path: String::new(), wall_tx: tx, wall_wake: pw,
        peers: vec![], sent: CompState::default(), acts: vec![], m: Metrics::default(), tier, quit: false, cb_due: None,
    };
    c.resized();
    if kb != "us" { if let Err(e) = c.keymap(&kb) { eprintln!("{e}") } }
    // Kernel uevents tell us about monitors being plugged in or resized (virtual machines).
    let uev = unsafe {
        let f = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, libc::NETLINK_KOBJECT_UEVENT);
        let mut a: libc::sockaddr_nl = std::mem::zeroed(); a.nl_family = libc::AF_NETLINK as u16; a.nl_groups = 1;
        libc::bind(f, &a as *const _ as *const _, std::mem::size_of_val(&a) as u32); f
    };
    let mut flip = c.frame();
    notify_ready("compositor");
    let mut theme: Option<Lines> = None;
    let mut theme_try = Instant::now();
    loop {
        if theme.is_none() && Instant::now() >= theme_try {
            theme_try = Instant::now() + Duration::from_millis(500);
            if let Ok(mut l) = Lines::connect(paths::theme()) { l.send(&ThemeReq::Subscribe); theme = Some(l) }
        }
        let mut wait = if theme.is_none() { 500 } else { 60_000 };
        if let Some(t) = c.cb_due { wait = wait.min(t.saturating_duration_since(Instant::now()).as_millis() as i32 + 1) } else if c.dirty && !flip { wait = 0 }
        let mut fds: Vec<RawFd> = vec![display.backend().poll_fd().as_raw_fd(), listen_wl.as_raw_fd(), ipc.as_raw_fd(), c.kms.fd(), pr.as_raw_fd(), uev];
        let base = fds.len();
        let inp = c.input.fds(); fds.extend(&inp);
        let pb = fds.len();
        let np = c.peers.len(); fds.extend(c.peers.iter().map(|p| p.l.as_raw_fd()));
        if let Some(t) = &theme { fds.push(t.as_raw_fd()) }
        let mut pf: Vec<libc::pollfd> = fds.iter().map(|fd| libc::pollfd { fd: *fd, events: libc::POLLIN, revents: 0 }).collect();
        unsafe { libc::poll(pf.as_mut_ptr(), pf.len() as _, wait) };
        let hot = |i: usize| pf[i].revents != 0;
        // Input first, so a frame always shows the newest pointer position.
        for (i, fd) in inp.iter().enumerate() { if hot(base + i) { for a in c.input.read(*fd) { c.act(a) } } }
        if hot(1) { while let Ok(Some(s)) = listen_wl.accept() { let _ = display.handle().insert_client(s, Arc::new(wl::ClientState::default())); } }
        display.dispatch_clients(&mut c).map_err(|e| e.to_string())?;
        for i in 0..np {
            if !hot(pb + i) { continue }
            let q: Vec<CompReq> = c.peers[i].l.read();
            for q in q { let sub = matches!(q, CompReq::Subscribe); let r = c.ipc(q); c.peers[i].l.send(&r); c.peers[i].sub |= sub }
        }
        if hot(2) { while let Ok((s, _)) = ipc.accept() { if let Ok(l) = Lines::new(s) { c.peers.push(Peer { l, sub: false }) } } }
        c.peers.retain(|p| !p.l.closed);
        if let Some(t) = &mut theme {
            for m in t.read::<ThemeResp>() { if let ThemeResp::Theme(t) = m { c.r.bg = 0xff000000 | t.surface; c.load_wall(&t.wallpaper); c.theme = Some(*t); c.dirty = true } }
            if t.closed { theme = None }
        }
        if hot(4) { let mut b = [0u8; 64]; let _ = pr.read(&mut b); while let Ok(i) = rx.try_recv() { if (i.w, i.h) == (c.r.w, c.r.h) { c.r.wall = Some(i); c.r.all = true; c.dirty = true } } }
        if hot(5) {
            let mut b = [0u8; 8192]; let mut drm = false;
            loop { let n = unsafe { libc::recv(uev, b.as_mut_ptr() as *mut _, b.len(), 0) }; if n <= 0 { break } drm |= b[..n as usize].windows(13).any(|w| w == b"SUBSYSTEM=drm") }
            if drm && c.kms.rescan() { flip = false; c.resized() }
        }
        if hot(3) && c.kms.events() { flip = false; c.presented() }
        if c.cb_due.is_some_and(|t| Instant::now() >= t) { c.cb_due = None; c.presented() }
        c.popups.cleanup();
        for a in std::mem::take(&mut c.acts) { for p in c.peers.iter_mut().filter(|p| p.sub) { p.l.send(&CompMsg::Action { action: a }) } }
        let st = c.state();
        if st != c.sent { for p in c.peers.iter_mut().filter(|p| p.sub) { p.l.send(&CompMsg::State(st.clone())) } c.sent = st }
        if c.dirty && !flip && c.cb_due.is_none() { flip = c.frame() }
        display.flush_clients().map_err(|e| e.to_string())?;
        if c.quit { return Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings() {
        let m = |logo, shift, ctrl, alt| ModifiersState { logo, shift, ctrl, alt, ..Default::default() };
        assert!(matches!(bind(&m(true, true, false, false), Keysym::Return), Some(Bind::Spawn("terminal --fallback"))));
        assert!(matches!(bind(&m(true, false, true, true), Keysym::r), Some(Bind::RestartShell)));
        assert!(matches!(bind(&m(true, true, false, false), Keysym::_3), Some(Bind::Send(2))));
        assert!(bind(&m(false, false, false, false), Keysym::a).is_none());
        assert!(bind(&m(false, false, true, false), Keysym::q).is_none());
    }
}
