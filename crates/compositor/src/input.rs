//! Raw evdev input: keyboards, mice, absolute pointers, touchpads (tap, two-finger scroll, three-finger swipe) and touchscreens.
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, Clone, PartialEq)]
pub enum Act { Key { code: u32, down: bool }, Move { dx: f64, dy: f64 }, /** 0..=1 of the output */ Abs { x: f64, y: f64 }, Button { code: u32, down: bool }, /** wheel notches, or pixels when `finger` */ Scroll { dx: f64, dy: f64, finger: bool }, ScrollEnd, /** three fingers; `done` when lifted */ Swipe { dx: f64, done: bool }, TouchDown { id: u32, x: f64, y: f64 }, TouchMove { id: u32, x: f64, y: f64 }, TouchUp { id: u32 }, TouchFrame }

const EV_SYN: u16 = 0; const EV_KEY: u16 = 1; const EV_REL: u16 = 2; const EV_ABS: u16 = 3; const EV_LED: u16 = 0x11;
const MT_SLOT: u16 = 0x2f; const MT_X: u16 = 0x35; const MT_Y: u16 = 0x36; const MT_ID: u16 = 0x39;
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Keys, Mouse, AbsMouse, Touchpad, Touch }
struct Dev { f: std::fs::File, kind: Kind, x: Range, y: Range, slots: Vec<Slot>, slot: usize, rel: (f64, f64, f64, f64), tp: Tp }
#[derive(Clone, Copy, Default, Debug)]
pub struct Range { min: i32, max: i32, res: i32 }
impl Range { fn f(&self, v: i32) -> f64 { ((v - self.min) as f64 / (self.max - self.min).max(1) as f64).clamp(0., 1.) } fn mm(&self) -> f64 { if self.res > 0 { self.res as f64 } else { (self.max - self.min).max(1) as f64 / 100. } } }
#[derive(Clone, Copy, Default, Debug)]
pub struct Slot { on: bool, x: i32, y: i32, was: bool, fresh: bool }

fn ioc(dir: u64, nr: u64, len: u64) -> libc::Ioctl { ((dir << 30) | (len << 16) | ((b'E' as u64) << 8) | nr) as libc::Ioctl }
fn bits(fd: RawFd, ev: u64, n: usize) -> Vec<u8> { let mut b = vec![0u8; n]; unsafe { libc::ioctl(fd, ioc(2, 0x20 + ev, n as u64), b.as_mut_ptr()) }; b }
fn has(b: &[u8], i: u16) -> bool { b.get(i as usize / 8).is_some_and(|x| x >> (i % 8) & 1 == 1) }
fn abs(fd: RawFd, a: u16) -> Range { let mut v = [0i32; 6]; unsafe { libc::ioctl(fd, ioc(2, 0x40 + a as u64, 24), v.as_mut_ptr()) }; Range { min: v[1], max: v[2], res: v[5] } }

pub struct Input { devs: HashMap<String, Dev>, watch: Option<std::fs::File> }
impl Input {
    pub fn new() -> Input {
        let w = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) }; let watch = (w >= 0).then(|| { unsafe { libc::inotify_add_watch(w, c"/dev/input".as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE) }; std::fs::File::from(unsafe { OwnedFd::from_raw_fd(w) }) });
        let mut i = Input { devs: HashMap::new(), watch }; i.scan(); i
    }
    pub fn fds(&self) -> Vec<RawFd> { self.devs.values().map(|d| d.f.as_raw_fd()).chain(self.watch.iter().map(|w| w.as_raw_fd())).collect() }
    pub fn has_touch(&self) -> bool { self.devs.values().any(|d| d.kind == Kind::Touch) }
    fn scan(&mut self) { for e in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with("event") && !self.devs.contains_key(&n) { if let Some(d) = open(&n) { self.devs.insert(n, d); } } } }
    pub fn leds(&mut self, caps: bool, num: bool, scroll: bool) { for d in self.devs.values_mut().filter(|d| d.kind == Kind::Keys) { let mut b = vec![]; for (c, v) in [(1u16, caps), (0, num), (2, scroll)] { b.extend(raw(EV_LED, c, v as i32)) } b.extend(raw(EV_SYN, 0, 0)); let _ = d.f.write_all(&b); } }
    /// Drain a readable descriptor.
    pub fn read(&mut self, fd: RawFd) -> Vec<Act> {
        if let Some(w) = self.watch.as_mut().filter(|w| w.as_raw_fd() == fd) { let mut b = [0u8; 4096]; while matches!(w.read(&mut b), Ok(n) if n > 0) {} self.scan(); return vec![] }
        let Some(name) = self.devs.iter().find(|(_, d)| d.f.as_raw_fd() == fd).map(|x| x.0.clone()) else { return vec![] }; let Some(d) = self.devs.get_mut(&name) else { return vec![] }; let mut o = vec![]; let mut b = [0u8; 24 * 64];
        loop { match d.f.read(&mut b) { Ok(n) if n >= 24 => for e in b[..n].chunks_exact(24) { let t = i64::from_ne_bytes(e[..8].try_into().unwrap_or_default()) as f64 + i64::from_ne_bytes(e[8..16].try_into().unwrap_or_default()) as f64 / 1e6; d.event(t, u16::from_ne_bytes([e[16], e[17]]), u16::from_ne_bytes([e[18], e[19]]), i32::from_ne_bytes([e[20], e[21], e[22], e[23]]), &mut o) }, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {} _ => { self.devs.remove(&name); break } } }
        o
    }
}
fn raw(t: u16, c: u16, v: i32) -> [u8; 24] { let mut b = [0u8; 24]; b[16..18].copy_from_slice(&t.to_ne_bytes()); b[18..20].copy_from_slice(&c.to_ne_bytes()); b[20..24].copy_from_slice(&v.to_ne_bytes()); b }
fn open(n: &str) -> Option<Dev> {
    let name = std::fs::read_to_string(format!("/sys/class/input/{n}/device/name")).unwrap_or_default(); if ["Power Button", "Lid Switch", "Sleep Button"].iter().any(|x| name.contains(x)) { return None } // hwctl's
    let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(format!("/dev/input/{n}")).ok()?; let fd = f.as_raw_fd(); let (keys, rel, ab) = (bits(fd, 1, 96), bits(fd, 2, 2), bits(fd, 3, 8)); let mut props = [0u8; 4]; unsafe { libc::ioctl(fd, ioc(2, 9, 4), props.as_mut_ptr()) };
    let mt = has(&ab, MT_X); let kind = if has(&props, 1) && (mt || has(&ab, 0)) { Kind::Touch } else if has(&keys, 0x145) && has(&ab, 0) { Kind::Touchpad } else if has(&rel, 0) { Kind::Mouse } else if has(&ab, 0) && has(&keys, 0x110) { Kind::AbsMouse } else if (1..0xf0).any(|k| has(&keys, k)) { Kind::Keys } else { return None };
    let (x, y) = if mt { (abs(fd, MT_X), abs(fd, MT_Y)) } else { (abs(fd, 0), abs(fd, 1)) };
    // Exclusive access keeps keystrokes (passwords included) away from the kernel console underneath.
    unsafe { libc::ioctl(fd, ioc(1, 0x90, 4), 1) }; println!("input: {} as {kind:?}", name.trim()); Some(Dev { f, kind, x, y, slots: vec![Slot::default(); 16], slot: 0, rel: (0., 0., 0., 0.), tp: Tp::default() })
}
impl Dev {
    fn event(&mut self, t: f64, ty: u16, c: u16, v: i32, o: &mut Vec<Act>) {
        match (ty, c) {
            (EV_KEY, 0x110..=0x117) if self.kind == Kind::Touchpad => self.tp.button(v == 1, o),
            (EV_KEY, 0x110..=0x117) => o.push(Act::Button { code: c as u32, down: v == 1 }),
            (EV_KEY, 0x14a) if self.kind == Kind::Touch && self.slots.iter().all(|s| !s.on && !s.was) || (EV_KEY, 0x14a) == (ty, c) && self.kind == Kind::Touchpad && !self.mt_seen() => { self.slots[0].on = v == 1; self.slots[0].fresh = v == 1 }
            (EV_KEY, 0x140..=0x14f) => {}
            (EV_KEY, _) if v != 2 => o.push(Act::Key { code: c as u32, down: v == 1 }),
            (EV_REL, 0) => self.rel.0 += v as f64, (EV_REL, 1) => self.rel.1 += v as f64, (EV_REL, 8) => self.rel.3 -= v as f64, (EV_REL, 6) => self.rel.2 += v as f64,
            (EV_ABS, MT_SLOT) => self.slot = (v.max(0) as usize).min(self.slots.len() - 1), (EV_ABS, MT_X) => self.slots[self.slot].x = v, (EV_ABS, MT_Y) => self.slots[self.slot].y = v,
            (EV_ABS, MT_ID) => { let s = &mut self.slots[self.slot]; s.on = v >= 0; s.fresh |= v >= 0; self.tp.mt = true }
            (EV_ABS, 0) if !self.tp.mt => self.slots[0].x = v, (EV_ABS, 1) if !self.tp.mt => self.slots[0].y = v,
            (EV_SYN, 0) => self.sync(t, o), _ => {}
        }
    }
    fn mt_seen(&self) -> bool { self.tp.mt }
    fn sync(&mut self, t: f64, o: &mut Vec<Act>) {
        match self.kind {
            Kind::Mouse | Kind::Keys => { let (x, y, h, w) = std::mem::take(&mut self.rel); if (x, y) != (0., 0.) { let s = x.hypot(y); let k = 1. + (s / 24.).min(1.2); o.push(Act::Move { dx: x * k, dy: y * k }) } if (h, w) != (0., 0.) { o.push(Act::Scroll { dx: h, dy: w, finger: false }) } }
            Kind::AbsMouse => { let s = self.slots[0]; let n = Act::Abs { x: self.x.f(s.x), y: self.y.f(s.y) }; let (_, _, h, w) = std::mem::take(&mut self.rel); if self.tp.last_abs != Some((s.x, s.y)) { self.tp.last_abs = Some((s.x, s.y)); let i = o.iter().rposition(|a| matches!(a, Act::Button { .. })).filter(|i| *i + 1 == o.len()); if let Some(i) = i { o.insert(i, n) } else { o.push(n) } } if (h, w) != (0., 0.) { o.push(Act::Scroll { dx: h, dy: w, finger: false }) } }
            Kind::Touch => { for (i, s) in self.slots.iter_mut().enumerate() { let (x, y, id) = (self.x.f(s.x), self.y.f(s.y), i as u32); match (s.was, s.on) { (false, true) => o.push(Act::TouchDown { id, x, y }), (true, true) => o.push(Act::TouchMove { id, x, y }), (true, false) => o.push(Act::TouchUp { id }), _ => continue } s.was = s.on } o.push(Act::TouchFrame) }
            Kind::Touchpad => self.tp.sync(t, &mut self.slots, self.x.mm(), self.y.mm(), o),
        }
    }
}

/// Touchpad gesture recogniser, independent of the device so it can be tested.
#[derive(Default)]
pub struct Tp { mt: bool, last_abs: Option<(i32, i32)>, fingers: usize, max: usize, start: f64, moved: f64, prev: Vec<(usize, i32, i32)>, pressed: Option<u32>, swipe: f64, scrolling: bool }
impl Tp {
    fn button(&mut self, down: bool, o: &mut Vec<Act>) { if down { let c = match self.fingers { 2 => 0x111, 3 => 0x112, _ => 0x110 }; self.pressed = Some(c); o.push(Act::Button { code: c, down: true }) } else if let Some(c) = self.pressed.take() { o.push(Act::Button { code: c, down: false }); self.max = 9 } }
    fn sync(&mut self, t: f64, s: &mut [Slot], rx: f64, ry: f64, o: &mut Vec<Act>) {
        let cur: Vec<(usize, i32, i32)> = s.iter().enumerate().filter(|(_, s)| s.on).map(|(i, s)| (i, s.x, s.y)).collect(); let n = cur.len(); if n > 0 && self.fingers == 0 { self.start = t; self.moved = 0.; self.max = 0; self.swipe = 0. } self.max = self.max.max(n);
        // Average movement of fingers that were already down, in millimetres.
        let mut d = (0., 0.); let mut k = 0.; for (i, x, y) in &cur { if s[*i].fresh { continue } if let Some(p) = self.prev.iter().find(|p| p.0 == *i) { d.0 += (x - p.1) as f64 / rx; d.1 += (y - p.2) as f64 / ry; k += 1. } } if k > 0. { d = (d.0 / k, d.1 / k) } for x in s.iter_mut() { x.fresh = false }
        let was = self.fingers; if n == was { self.moved += d.0.hypot(d.1) } let settled = self.moved > 0.6 || self.pressed.is_some();
        match n { _ if n != was => {} 1 if settled && self.max < 9 || n == 1 && self.pressed.is_some() => if d != (0., 0.) { let v = d.0.hypot(d.1); let g = 13. + (v * 14.).min(22.); o.push(Act::Move { dx: d.0 * g, dy: d.1 * g }) }, 2 if settled && self.pressed.is_none() => { self.scrolling = true; o.push(Act::Scroll { dx: -d.0 * 14., dy: -d.1 * 14., finger: true }) } 3 if settled => { self.swipe += d.0; o.push(Act::Swipe { dx: self.swipe, done: false }) } _ => {} }
        if n != 2 && self.scrolling { self.scrolling = false; o.push(Act::ScrollEnd) } if n == 0 && was > 0 { if self.swipe != 0. { o.push(Act::Swipe { dx: self.swipe, done: true }); self.swipe = 0. } else if t - self.start < 0.22 && self.moved < 1.2 && self.max < 4 { let c = [0x110, 0x111, 0x112][self.max - 1]; o.push(Act::Button { code: c, down: true }); o.push(Act::Button { code: c, down: false }) } }
        self.fingers = n; self.prev = cur;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(frames: &[(f64, &[(i32, i32)])]) -> Vec<Act> { let mut tp = Tp::default(); let mut s = vec![Slot::default(); 5]; let mut o = vec![]; for (t, f) in frames { for (i, x) in s.iter_mut().enumerate() { let on = i < f.len(); x.fresh = on && !x.on; x.on = on; if on { (x.x, x.y) = f[i] } } tp.sync(*t, &mut s, 10., 10., &mut o) } o }
    #[test] fn taps_become_clicks() { assert_eq!(run(&[(0., &[(5, 5)]), (0.1, &[])]), [Act::Button { code: 0x110, down: true }, Act::Button { code: 0x110, down: false }]); assert_eq!(run(&[(0., &[(5, 5), (50, 5)]), (0.1, &[])])[0], Act::Button { code: 0x111, down: true }); assert!(run(&[(0., &[(5, 5)]), (0.5, &[])]).is_empty(), "long press is not a tap") }
    #[test] fn one_finger_moves_two_scroll_three_swipe() {
        let m = run(&[(0., &[(0, 0)]), (0.01, &[(20, 0)]), (0.02, &[(40, 0)]), (0.4, &[])]); assert!(matches!(m[0], Act::Move { dx, dy } if dx > 0. && dy == 0.)); assert!(!m.iter().any(|a| matches!(a, Act::Button { .. })));
        let s = run(&[(0., &[(0, 0), (90, 0)]), (0.01, &[(0, 20), (90, 20)]), (0.02, &[])]); assert!(matches!(s[0], Act::Scroll { dy, finger: true, .. } if dy < 0.)); assert!(s.contains(&Act::ScrollEnd));
        let w = run(&[(0., &[(0, 0), (90, 0), (180, 0)]), (0.01, &[(90, 0), (180, 0), (270, 0)]), (0.02, &[])]); assert!(matches!(w.last(), Some(Act::Swipe { dx, done: true }) if *dx > 5.));
    }
    #[test] fn landing_a_second_finger_does_not_jump() { let m = run(&[(0., &[(0, 0)]), (0.01, &[(0, 0), (900, 900)]), (0.02, &[(0, 0), (900, 900)]), (0.6, &[])]); assert!(!m.iter().any(|a| matches!(a, Act::Move { .. } | Act::Scroll { .. })), "{m:?}") }
}
