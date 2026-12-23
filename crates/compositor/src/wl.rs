//! Protocol handlers: glue between smithay's state machines and `Comp`.
use crate::Comp;
use smithay::backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state};
use smithay::desktop::{layer_map_for_output, LayerSurface, PopupKind};
use smithay::input::{keyboard::LedState, pointer::CursorImageStatus, Seat, SeatHandler, SeatState};
use smithay::reexports::wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel::ResizeEdge};
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1}, zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1}};
use smithay::reexports::wayland_server::{backend::{ClientData, ClientId, DisconnectReason}, protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_shm, wl_surface::WlSurface}, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use smithay::utils::Serial;
use smithay::wayland::{
    buffer::BufferHandler, compositor::{get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState}, fractional_scale::{with_fractional_scale, FractionalScaleHandler}, output::OutputHandler,
    selection::{data_device::{set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler}, SelectionHandler}, session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    shell::{wlr_layer::{Layer, LayerSurface as WlrLayer, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState}, xdg::{decoration::XdgDecorationHandler, PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData}},
    shm::{with_buffer_contents_mut, ShmHandler, ShmState}, tablet_manager::TabletSeatHandler,
};

#[derive(Default)]
pub struct ClientState { pub cs: CompositorClientState }
impl ClientData for ClientState { fn initialized(&self, _: ClientId) {} fn disconnected(&self, _: ClientId, _: DisconnectReason) {} }

impl BufferHandler for Comp { fn buffer_destroyed(&mut self, _: &WlBuffer) {} }
impl ShmHandler for Comp { fn shm_state(&self) -> &ShmState { &self.p.shm } }
impl OutputHandler for Comp {}
impl TabletSeatHandler for Comp {}
impl SelectionHandler for Comp { type SelectionUserData = (); }
impl DataDeviceHandler for Comp { fn data_device_state(&self) -> &DataDeviceState { &self.p.data } }
impl ClientDndGrabHandler for Comp {}
impl ServerDndGrabHandler for Comp {}
impl FractionalScaleHandler for Comp { fn new_fractional_scale(&mut self, s: WlSurface) { let k = self.scale as f64; with_states(&s, |st| with_fractional_scale(st, |f| f.set_preferred_scale(k))) } }
impl SeatHandler for Comp {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> { &mut self.p.seats }
    fn focus_changed(&mut self, seat: &Seat<Self>, f: Option<&WlSurface>) { let c = f.and_then(|s| s.client()); set_data_device_focus(&self.dh, seat, c) }
    fn cursor_image(&mut self, _: &Seat<Self>, i: CursorImageStatus) { self.cursor = i; self.dirty = true }
    fn led_state_changed(&mut self, _: &Seat<Self>, l: LedState) { self.input.leds(l.caps.unwrap_or(false), l.num.unwrap_or(false), l.scroll.unwrap_or(false)) }
}
pub fn has_buffer(s: &WlSurface) -> bool { with_renderer_surface_state(s, |r| r.buffer().is_some()).unwrap_or(false) }

impl CompositorHandler for Comp {
    fn compositor_state(&mut self) -> &mut CompositorState { &mut self.p.comp }
    fn client_compositor_state<'a>(&self, c: &'a Client) -> &'a CompositorClientState { match c.get_data::<ClientState>() { Some(d) => &d.cs, None => unreachable!("every client is inserted with ClientState") } }
    fn commit(&mut self, s: &WlSurface) {
        on_commit_buffer_handler::<Self>(s);
        self.dirty = true;
        if is_sync_subsurface(s) { return }
        let mut root = s.clone();
        while let Some(p) = get_parent(&root) { root = p }
        self.popups.commit(s);
        if let Some(PopupKind::Xdg(p)) = self.popups.find_popup(s) { if !p.is_initial_configure_sent() { let _ = p.send_configure(); } return }
        if let Some(id) = self.wins.values().find(|w| w.top.wl_surface() == &root).map(|w| w.id) { self.win_commit(id); return }
        // Layer surfaces get their first configure after the first commit, once their anchors are known.
        let out = self.output.clone();
        let layer = layer_map_for_output(&out).layer_for_surface(&root, smithay::desktop::WindowSurfaceType::TOPLEVEL).cloned();
        let Some(l) = layer else { return };
        let first = with_states(&root, |st| st.data_map.get::<LayerSurfaceData>().is_some_and(|d| d.lock().is_ok_and(|d| !d.initial_configure_sent)));
        let before = self.area();
        layer_map_for_output(&out).arrange();
        if first { l.layer_surface().send_configure(); }
        if self.area() != before { self.relayout() }
        self.update_focus()
    }
}
impl WlrLayerShellHandler for Comp {
    fn shell_state(&mut self) -> &mut WlrLayerShellState { &mut self.p.layers }
    fn new_layer_surface(&mut self, s: WlrLayer, _: Option<WlOutput>, _: Layer, ns: String) { self.output.enter(s.wl_surface()); let l = LayerSurface::new(s, ns); let _ = layer_map_for_output(&self.output).map_layer(&l); }
    fn layer_destroyed(&mut self, s: WlrLayer) {
        { let mut m = layer_map_for_output(&self.output); let l = m.layers().find(|l| l.layer_surface() == &s).cloned(); if let Some(l) = l { m.unmap_layer(&l) } }
        self.relayout(); self.update_focus(); self.dirty = true
    }
}
impl XdgShellHandler for Comp {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState { &mut self.p.xdg }
    fn new_toplevel(&mut self, t: ToplevelSurface) { self.new_window(t) }
    fn toplevel_destroyed(&mut self, t: ToplevelSurface) { if let Some(id) = self.id_of(&t) { self.remove_window(id) } }
    fn new_popup(&mut self, p: PopupSurface, pos: PositionerState) { p.with_pending_state(|s| s.geometry = pos.get_geometry()); let _ = self.popups.track_popup(PopupKind::Xdg(p)); }
    fn grab(&mut self, _: PopupSurface, _: WlSeat, _: Serial) {}
    fn reposition_request(&mut self, p: PopupSurface, pos: PositionerState, token: u32) { p.with_pending_state(|s| { s.geometry = pos.get_geometry(); s.positioner = pos }); p.send_repositioned(token); }
    fn move_request(&mut self, t: ToplevelSurface, _: WlSeat, _: Serial) { if let Some(id) = self.id_of(&t) { self.start_drag(id, false) } }
    fn resize_request(&mut self, t: ToplevelSurface, _: WlSeat, _: Serial, _: ResizeEdge) { if let Some(id) = self.id_of(&t) { self.start_drag(id, true) } }
    fn fullscreen_request(&mut self, t: ToplevelSurface, _: Option<WlOutput>) { if let Some(id) = self.id_of(&t) { self.set_fullscreen(id, true) } }
    fn unfullscreen_request(&mut self, t: ToplevelSurface) { if let Some(id) = self.id_of(&t) { self.set_fullscreen(id, false) } }
    fn title_changed(&mut self, t: ToplevelSurface) { self.names(&t) }
    fn app_id_changed(&mut self, t: ToplevelSurface) { self.names(&t) }
}
impl Comp {
    fn names(&mut self, t: &ToplevelSurface) {
        let (a, b) = with_states(t.wl_surface(), |s| s.data_map.get::<XdgToplevelSurfaceData>().and_then(|d| d.lock().ok().map(|d| (d.app_id.clone(), d.title.clone()))).unwrap_or_default());
        if let Some(w) = self.id_of(t).and_then(|i| self.wins.get_mut(&i)) { w.app_id = a.unwrap_or_default(); w.title = b.unwrap_or_default(); self.dirty = true }
    }
}
/// Decorations are always ours: a border and, for groups, tabs.
impl XdgDecorationHandler for Comp {
    fn new_decoration(&mut self, t: ToplevelSurface) { t.with_pending_state(|s| s.decoration_mode = Some(Mode::ServerSide)) }
    fn request_mode(&mut self, t: ToplevelSurface, _: Mode) { t.with_pending_state(|s| s.decoration_mode = Some(Mode::ServerSide)); if t.is_initial_configure_sent() { t.send_pending_configure(); } }
    fn unset_mode(&mut self, _: ToplevelSurface) {}
}

impl SessionLockHandler for Comp {
    fn lock_state(&mut self) -> &mut SessionLockManagerState { &mut self.p.lock }
    // `locked` hides everything from the very next frame; the client hears about it once that frame is on screen.
    fn lock(&mut self, c: SessionLocker) { if self.lock_surf.as_ref().is_some_and(|s| s.alive()) { return } self.locked = true; self.lock_surf = None; self.locker = Some(c); self.dirty = true; self.update_focus(); self.refresh_pointer() }
    fn unlock(&mut self) { self.locked = false; self.lock_surf = None; self.dirty = true; self.update_focus(); self.refresh_pointer() }
    fn new_surface(&mut self, s: LockSurface, _: WlOutput) { let (w, h) = self.logical(); s.with_pending_state(|st| st.size = Some((w as u32, h as u32).into())); s.send_configure(); self.lock_surf = Some(s); self.update_focus() }
}

// ---- wlr-screencopy (shm only)
pub struct Shot { region: (i32, i32, i32, i32) }
impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Comp { fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, r: New<ZwlrScreencopyManagerV1>, _: &(), d: &mut DataInit<'_, Self>) { d.init(r, ()); } }
impl Dispatch<ZwlrScreencopyManagerV1, ()> for Comp {
    fn request(c: &mut Self, _: &Client, _: &ZwlrScreencopyManagerV1, q: zwlr_screencopy_manager_v1::Request, _: &(), _: &DisplayHandle, d: &mut DataInit<'_, Self>) {
        use zwlr_screencopy_manager_v1::Request::*;
        let (w, h, k) = (c.r.w, c.r.h, c.scale);
        let (frame, reg) = match q {
            CaptureOutput { frame, .. } => (frame, (0, 0, w, h)),
            CaptureOutputRegion { frame, x, y, width, height, .. } => { let s = |v: i32| (v as f32 * k) as i32; let (x0, y0) = (s(x).clamp(0, w - 1), s(y).clamp(0, h - 1)); (frame, (x0, y0, s(x.saturating_add(width)).clamp(x0 + 1, w), s(y.saturating_add(height)).clamp(y0 + 1, h))) }
            _ => return,
        };
        let f = d.init(frame, Shot { region: reg });
        f.buffer(wl_shm::Format::Xrgb8888, (reg.2 - reg.0) as u32, (reg.3 - reg.1) as u32, (reg.2 - reg.0) as u32 * 4);
        if f.version() >= 3 { f.buffer_done() }
    }
}
impl Dispatch<ZwlrScreencopyFrameV1, Shot> for Comp {
    fn request(c: &mut Self, _: &Client, f: &ZwlrScreencopyFrameV1, q: zwlr_screencopy_frame_v1::Request, s: &Shot, _: &DisplayHandle, _: &mut DataInit<'_, Self>) {
        use zwlr_screencopy_frame_v1::Request::*;
        let buffer = match q { Copy { buffer } | CopyWithDamage { buffer } => buffer, _ => return };
        let (r, src) = (s.region, &c.r);
        let (w, h) = (r.2 - r.0, r.3 - r.1);
        // The mode may have changed since the frame was announced.
        let ok = r.2 <= src.w && r.3 <= src.h && with_buffer_contents_mut(&buffer, |p, len, d| {
            if d.width != w || d.height != h || d.stride < w * 4 || d.offset < 0 || d.offset as usize + d.stride as usize * (h as usize - 1) + w as usize * 4 > len { return false }
            for y in 0..h { unsafe { std::ptr::copy_nonoverlapping(src.px[((r.1 + y) * src.w + r.0) as usize..].as_ptr() as *const u8, p.offset((d.offset + y * d.stride) as isize), w as usize * 4) } }
            true
        }).unwrap_or(false);
        if ok { let t = c.start.elapsed(); f.flags(Flags::empty()); f.ready(0, t.as_secs() as u32, t.subsec_nanos()) } else { f.failed() }
    }
}

smithay::delegate_compositor!(Comp);
smithay::delegate_shm!(Comp);
smithay::delegate_seat!(Comp);
smithay::delegate_data_device!(Comp);
smithay::delegate_output!(Comp);
smithay::delegate_xdg_shell!(Comp);
smithay::delegate_xdg_decoration!(Comp);
smithay::delegate_layer_shell!(Comp);
smithay::delegate_session_lock!(Comp);
smithay::delegate_fractional_scale!(Comp);
smithay::delegate_viewporter!(Comp);
smithay::delegate_cursor_shape!(Comp);
