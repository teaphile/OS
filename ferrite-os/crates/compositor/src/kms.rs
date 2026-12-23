//! KMS output with dumb buffers: works on every DRM driver, including the firmware framebuffer.
//! Composition happens in ordinary RAM; only damaged rows are copied to (slow, write-combined) scanout memory.
use drm::control::{connector, crtc, framebuffer, Device as Ctl, Event, Mode, ModeTypeFlags, PageFlipFlags};
use drm::{buffer::DrmFourcc, Device};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
pub type IRect = (i32, i32, i32, i32); // x0 y0 x1 y1
pub struct Card(std::fs::File);
impl AsFd for Card { fn as_fd(&self) -> BorrowedFd<'_> { self.0.as_fd() } }
impl Device for Card {} impl Ctl for Card {}
struct Scan { db: drm::control::dumbbuffer::DumbBuffer, fb: framebuffer::Handle, ptr: *mut u8, len: usize, pitch: usize }
pub struct Kms { card: Card, pub path: String, pub driver: String, conn: connector::Handle, crtc: crtc::Handle, pub name: String, pub mm: (u32, u32), pub mode: Mode, pub modes: Vec<Mode>, bufs: Vec<Scan>, cur: usize, stale: Vec<IRect>, pub flips: bool, set: bool }

pub fn dims(m: &Mode) -> (u32, u32, u32) { (m.size().0 as u32, m.size().1 as u32, m.vrefresh()) }
impl Kms {
    pub fn open(want: Option<(u32, u32, u32)>) -> Result<Kms, String> {
        let mut v: Vec<_> = std::fs::read_dir("/dev/dri").map_err(|e| format!("/dev/dri: {e}"))?.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("card"))).collect(); v.sort(); let mut why = "no display device".to_string();
        for p in v { match Self::try_open(&p, want) { Ok(k) => return Ok(k), Err(e) => why = format!("{}: {e}", p.display()) } } Err(why)
    }
    fn try_open(p: &std::path::Path, want: Option<(u32, u32, u32)>) -> Result<Kms, String> {
        let card = Card(std::fs::OpenOptions::new().read(true).write(true).open(p).map_err(|e| e.to_string())?); let e = |w: &'static str| move |e: std::io::Error| format!("{w}: {e}"); let _ = card.acquire_master_lock(); let driver = card.get_driver().map(|d| d.name().to_string_lossy().into_owned()).unwrap_or_default();
        let res = card.resource_handles().map_err(e("resources"))?; let mut c: Vec<_> = res.connectors().iter().filter_map(|h| card.get_connector(*h, true).ok()).filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty()).collect();
        // Internal panels first, then whatever else is plugged in.
        c.sort_by_key(|c| !matches!(c.interface(), connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS | connector::Interface::DSI)); let c = c.into_iter().next().ok_or("nothing connected")?;
        let crtc = c.current_encoder().and_then(|e| card.get_encoder(e).ok()?.crtc()).or_else(|| c.encoders().iter().filter_map(|e| card.get_encoder(*e).ok()).flat_map(|e| res.filter_crtcs(e.possible_crtcs())).next()).ok_or("no usable CRTC")?;
        let modes = c.modes().to_vec(); let mode = pick(&modes, want); let mut k = Kms { path: p.display().to_string(), driver, conn: c.handle(), crtc, name: format!("{}-{}", c.interface().as_str(), c.interface_id()), mm: c.size().unwrap_or((0, 0)), mode, modes, bufs: vec![], cur: 0, stale: vec![], flips: true, set: false, card }; k.alloc()?; Ok(k)
    }
    fn alloc(&mut self) -> Result<(), String> {
        let (w, h, _) = dims(&self.mode); let mut v = vec![]; for _ in 0..2 { let e = |e: std::io::Error| e.to_string(); let mut db = self.card.create_dumb_buffer((w, h), DrmFourcc::Xrgb8888, 32).map_err(e)?; let fb = self.card.add_framebuffer(&db, 24, 32).map_err(e)?; let pitch = drm::buffer::Buffer::pitch(&db) as usize; let (ptr, len) = { let mut m = self.card.map_dumb_buffer(&mut db).map_err(e)?; let r = (m.as_mut_ptr(), m.len()); std::mem::forget(m); r }; v.push(Scan { db, fb, ptr, len, pitch }) }
        self.free(); self.bufs = v; self.set = false; self.cur = 0; Ok(())
    }
    fn free(&mut self) { for b in self.bufs.drain(..) { unsafe { libc::munmap(b.ptr as *mut _, b.len) }; let _ = self.card.destroy_framebuffer(b.fb); let _ = self.card.destroy_dumb_buffer(b.db); } }
    pub fn fd(&self) -> RawFd { self.card.as_fd().as_raw_fd() }
    pub fn size(&self) -> (i32, i32) { let d = dims(&self.mode); (d.0 as i32, d.1 as i32) }
    pub fn set_mode(&mut self, want: (u32, u32, u32)) -> Result<(), String> { let old = self.mode; let m = *self.modes.iter().find(|m| dims(m) == want).ok_or("the display does not offer this mode")?; self.mode = m; if let Err(e) = self.alloc() { self.mode = old; return Err(e) } Ok(()) }
    /// Re-read the connector after a hotplug event; true when the mode list changed.
    pub fn rescan(&mut self) -> bool { let Ok(c) = self.card.get_connector(self.conn, true) else { return false }; if c.state() != connector::State::Connected || c.modes().is_empty() || c.modes() == &self.modes[..] { return false } self.modes = c.modes().to_vec(); self.mode = pick(&self.modes, None); self.alloc().is_ok() }
    /// Copy damage out of `px` and show it. Ok(true) means a flip event will follow.
    pub fn present(&mut self, px: &[u32], damage: &[IRect]) -> Result<bool, String> {
        let (w, h) = self.size(); let all = [(0, 0, w, h)]; let first = !self.set; let next = if self.flips && !first { 1 - self.cur } else { self.cur }; let b = &self.bufs[next];
        let mut list: Vec<IRect> = if first { all.to_vec() } else { damage.to_vec() }; if !first && self.flips { list.extend(&self.stale) }
        for (x0, y0, x1, y1) in &list { let (x0, y0, x1, y1) = ((*x0).max(0), (*y0).max(0), (*x1).min(w), (*y1).min(h)); if x0 >= x1 { continue } for y in y0..y1 { unsafe { std::ptr::copy_nonoverlapping(px.as_ptr().add((y * w + x0) as usize), b.ptr.add(y as usize * b.pitch + x0 as usize * 4) as *mut u32, (x1 - x0) as usize) } } }
        self.stale = if first { all.to_vec() } else { damage.to_vec() };
        if first { self.card.set_crtc(self.crtc, Some(b.fb), (0, 0), &[self.conn], Some(self.mode)).map_err(|e| format!("modeset: {e}"))?; self.set = true; let _ = self.card.dirty_framebuffer(b.fb, &[]); return Ok(false) }
        if self.flips { match self.card.page_flip(self.crtc, b.fb, PageFlipFlags::EVENT, None) { Ok(_) => { self.cur = next; return Ok(true) } Err(e) => { eprintln!("page flips unavailable ({e}); updating in place"); self.flips = false; self.set = false; return self.present(px, damage) } } }
        let c: Vec<_> = list.iter().take(200).map(|r| drm::control::ClipRect::new(r.0.max(0) as u16, r.1.max(0) as u16, r.2.min(w) as u16, r.3.min(h) as u16)).collect(); let _ = self.card.dirty_framebuffer(b.fb, &c); Ok(false)
    }
    /// Returns true if a page flip finished.
    pub fn events(&self) -> bool { self.card.receive_events().map(|mut e| e.any(|x| matches!(x, Event::PageFlip(_)))).unwrap_or(false) }
}
fn pick(m: &[Mode], want: Option<(u32, u32, u32)>) -> Mode { want.and_then(|w| m.iter().find(|m| dims(m) == w)).or_else(|| m.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))).copied().unwrap_or(m[0]) }
impl Drop for Kms { fn drop(&mut self) { self.free() } }
