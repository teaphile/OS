//! Terminal emulator. `terminal [--fallback] [-e PROGRAM ARGS...]`; --fallback ignores the theme service and settings.
use common_ipc::{paths, Lines, Theme, ThemeReq, ThemeResp};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};
use ui::client::{self, sym, App, Ev, Id, Mods, Shape, Ui};
use ui::{Canvas, Face, Rect, C};
mod term;
use term::*;

const PAD: f32 = 12.;
const FALLBACK: [u32; 16] = [0x2a2422, 0xe5736a, 0x9cbf7a, 0xe0b36a, 0x7aa7d6, 0xc48fc8, 0x76bdb6, 0xd8cfc9, 0x6d625e, 0xf08d84, 0xb4d694, 0xf0c884, 0x96bfe8, 0xd8a8dc, 0x92d4cd, 0xf4ece7];
struct Pal { bg: u32, fg: u32, cur: u32, sel: u32, ansi: [u32; 16] }
struct T { id: Id, t: Term, p: vte::Parser, pty: std::fs::File, child: std::process::Child, out: Vec<u8>, pal: Pal, theme: Option<Lines>, retry: Option<Instant>, size: f32, cell: (f32, f32), all: bool, focus: bool, sel: Option<((usize, usize), (usize, usize))>, drag: bool, held: Option<u32>, last: (usize, usize), cur_at: (usize, usize), acc: f32, click: (Instant, u32), quit: bool }

fn open_pty(argv: &[String]) -> Result<(std::fs::File, std::process::Child), String> {
    use std::os::unix::process::CommandExt;
    let e = |w: &str| format!("{w}: {}", std::io::Error::last_os_error());
    unsafe {
        let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK);
        if m < 0 { return Err(e("no pseudo-terminal")) }
        let m = OwnedFd::from_raw_fd(m);
        let mut n = [0 as libc::c_char; 64];
        if libc::grantpt(m.as_raw_fd()) != 0 || libc::unlockpt(m.as_raw_fd()) != 0 || libc::ptsname_r(m.as_raw_fd(), n.as_mut_ptr(), 64) != 0 { return Err(e("pseudo-terminal")) }
        let s = libc::open(n.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if s < 0 { return Err(e("pseudo-terminal")) }
        let s = OwnedFd::from_raw_fd(s);
        let d = |s: &OwnedFd| s.try_clone().map_err(|e| e.to_string());
        let mut c = std::process::Command::new(&argv[0]);
        c.args(&argv[1..]).env("TERM", "xterm-256color").env("COLORTERM", "truecolor").stdin(d(&s)?).stdout(d(&s)?).stderr(d(&s)?);
        c.pre_exec(|| { libc::setsid(); libc::ioctl(0, libc::TIOCSCTTY as _, 0); for s in [libc::SIGCHLD, libc::SIGPIPE] { libc::signal(s, libc::SIG_DFL); } Ok(()) });
        let c = c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
        Ok((m.into(), c))
    }
}
/// Bytes a key press sends to the program.
fn encode(s: u32, text: &str, m: Mods, app: bool) -> Vec<u8> {
    let k = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let csi = |c: char| if k > 1 { format!("\x1b[1;{k}{c}") } else if app { format!("\x1bO{c}") } else { format!("\x1b[{c}") }.into_bytes();
    let fk = |c: char| if k > 1 { format!("\x1b[1;{k}{c}") } else { format!("\x1bO{c}") }.into_bytes();
    let til = |n: u8| if k > 1 { format!("\x1b[{n};{k}~") } else { format!("\x1b[{n}~") }.into_bytes();
    let alt = |b: &[u8]| if m.alt { [b"\x1b", b].concat() } else { b.to_vec() };
    match s {
        sym::KEY_Up | sym::KEY_KP_Up => csi('A'), sym::KEY_Down | sym::KEY_KP_Down => csi('B'), sym::KEY_Right | sym::KEY_KP_Right => csi('C'), sym::KEY_Left | sym::KEY_KP_Left => csi('D'),
        sym::KEY_Home | sym::KEY_KP_Home => csi('H'), sym::KEY_End | sym::KEY_KP_End => csi('F'),
        sym::KEY_Insert => til(2), sym::KEY_Delete | sym::KEY_KP_Delete => til(3), sym::KEY_Page_Up => til(5), sym::KEY_Page_Down => til(6),
        sym::KEY_F1 => fk('P'), sym::KEY_F2 => fk('Q'), sym::KEY_F3 => fk('R'), sym::KEY_F4 => fk('S'),
        sym::KEY_F5 => til(15), sym::KEY_F6..=sym::KEY_F10 => til((s - sym::KEY_F6) as u8 + 17), sym::KEY_F11 => til(23), sym::KEY_F12 => til(24),
        sym::KEY_BackSpace => alt(if m.ctrl { b"\x08" } else { b"\x7f" }),
        sym::KEY_ISO_Left_Tab => b"\x1b[Z".to_vec(),
        sym::KEY_Return | sym::KEY_KP_Enter => alt(b"\r"),
        _ if text.is_empty() => vec![],
        _ => alt(text.as_bytes()),
    }
}

impl T {
    fn colour(&self, c: Col, def: u32, bold: bool) -> u32 {
        match (c >> 24, c & 0xffffff) {
            (1, n @ 0..=7) if bold => self.pal.ansi[n as usize + 8],
            (1, n @ 0..=15) => self.pal.ansi[n as usize],
            (1, n @ 16..=231) => { let q = |v: u32| if v == 0 { 0 } else { 55 + 40 * v }; let n = n - 16; q(n / 36) << 16 | q(n / 6 % 6) << 8 | q(n % 6) }
            (1, n) => { let v = 8 + 10 * (n - 232); v << 16 | v << 8 | v }
            (2, rgb) => rgb,
            _ => def,
        }
    }
    fn fit(&mut self, ui: &Ui) {
        let k = ui.scale(self.id);
        // Whole physical pixels per cell keep columns aligned and glyphs crisp.
        let r = |v: f32| (v * k).round().max(1.) / k;
        self.cell = (r(ui::text_width("M", Face::Mono, self.size)), r(ui::text::line_height(Face::Mono, self.size) * 1.04));
        let (w, h) = ui.size(self.id);
        let (cw, ch) = (((w - 2. * PAD) / self.cell.0).max(2.) as usize, ((h - 2. * PAD) / self.cell.1).max(1.) as usize);
        if (cw, ch) != (self.t.w, self.t.h) { self.t.resize(cw, ch); self.sel = None }
        let ws = libc::winsize { ws_row: ch as u16, ws_col: cw as u16, ws_xpixel: (w * k) as u16, ws_ypixel: (h * k) as u16 };
        unsafe { libc::ioctl(self.pty.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
        self.all = true
    }
    fn send(&mut self, b: &[u8]) { self.out.extend_from_slice(b); self.flush() }
    fn flush(&mut self) { while !self.out.is_empty() { match self.pty.write(&self.out) { Ok(n) if n > 0 => { self.out.drain(..n); } _ => break } } }
    fn at(&self, x: f32, y: f32) -> (usize, usize) { ((((x - PAD) / self.cell.0).max(0.) as usize).min(self.t.w - 1), (((y - PAD) / self.cell.1).max(0.) as usize).min(self.t.h - 1)) }
    fn abs(&self, p: (usize, usize)) -> (usize, usize) { (p.0, self.t.hist.len() - self.t.view + p.1) }
    fn mouse(&mut self, b: u32, at: (usize, usize), down: bool) {
        let (x, y) = (at.0 + 1, at.1 + 1);
        if self.t.sgr_mouse { let s = format!("\x1b[<{b};{x};{y}{}", if down { 'M' } else { 'm' }); self.send(s.as_bytes()) }
        else if x < 223 && y < 223 { let b = if down { b } else { 3 }; self.send(&[0x1b, b'[', b'M', 32 + b as u8, 32 + x as u8, 32 + y as u8]) }
    }
    fn word(&self, p: (usize, usize)) -> ((usize, usize), (usize, usize)) {
        let r = &self.t.row(p.1).cells;
        let ok = |x: usize| r.get(x).is_some_and(|c| !c.c.is_whitespace() && !"\"'`()[]{}<>|,;".contains(c.c));
        let (mut a, mut b) = (p.0, p.0);
        while a > 0 && ok(a) && ok(a - 1) { a -= 1 }
        while ok(b) && ok(b + 1) { b += 1 }
        (self.abs((a, p.1)), self.abs((b, p.1)))
    }
    fn use_theme(&mut self, t: &Theme) { self.pal = Pal { bg: t.surface, fg: t.on_surface, cur: t.primary, sel: t.primary_container, ansi: t.ansi }; self.all = true }
}
impl App for T {
    fn fds(&self) -> Vec<RawFd> { let mut v = vec![self.pty.as_raw_fd()]; if let Some(t) = &self.theme { v.push(t.as_raw_fd()) } v }
    fn ready(&mut self, ui: &mut Ui, fd: RawFd) {
        if fd == self.pty.as_raw_fd() {
            let mut b = [0u8; 65536];
            // Bounded per wake-up so a flood of output cannot starve key presses.
            for _ in 0..4 {
                match self.pty.read(&mut b) {
                    Ok(0) => { self.quit = true; break }
                    Ok(n) => { let k = self.t.hist.len(); self.p.advance(&mut self.t, &b[..n]); if self.sel.is_some() && !self.drag && (self.t.hist.len() != k || self.t.is_alt()) { self.sel = None; self.all = true } }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => { self.quit = true; break }
                }
            }
            let r = std::mem::take(&mut self.t.reply);
            if !r.is_empty() { self.send(&r) }
            if let Some(t) = self.t.title.take() { ui.set_title(self.id, &t) }
            ui.redraw(self.id)
        } else if let Some(l) = &mut self.theme {
            let v: Vec<ThemeResp> = l.read();
            if l.closed { self.theme = None; self.retry = Some(Instant::now() + Duration::from_secs(2)) }
            for t in v { if let ThemeResp::Theme(t) = t { self.use_theme(&t); ui.redraw(self.id) } }
        }
    }
    fn tick(&mut self, ui: &mut Ui) -> Option<Duration> {
        if self.quit { let _ = self.child.try_wait(); ui.quit = true; return None }
        if self.retry.is_some_and(|t| Instant::now() >= t) { self.retry = None; self.theme = Lines::connect(paths::theme()).ok(); match &mut self.theme { Some(t) => t.send(&ThemeReq::Subscribe), None => self.retry = Some(Instant::now() + Duration::from_secs(5)) } }
        self.flush();
        if !self.out.is_empty() { return Some(Duration::from_millis(5)) }
        self.retry.map(|t| t.saturating_duration_since(Instant::now()))
    }
    fn event(&mut self, ui: &mut Ui, id: Id, ev: Ev) {
        match ev {
            Ev::Resized => self.fit(ui),
            Ev::Close => self.quit = true,
            Ev::Focus(f) => { self.focus = f; let y = self.t.cursor().1; self.t.dirty_all(); let _ = y; if self.t.focus { self.send(if f { b"\x1b[I" } else { b"\x1b[O" }) } }
            Ev::Paste(s) => { let s = s.replace("\r\n", "\r").replace('\n', "\r"); if self.t.paste { let s = format!("\x1b[200~{}\x1b[201~", s.replace('\x1b', "")); self.send(s.as_bytes()) } else { self.send(s.as_bytes()) } }
            Ev::Key { sym: s, text, mods, .. } => {
                let zoom = match s { sym::KEY_plus | sym::KEY_equal if mods.ctrl => Some((self.size + 1.).min(40.)), sym::KEY_minus | sym::KEY_underscore if mods.ctrl => Some((self.size - 1.).max(7.)), sym::KEY_0 if mods.ctrl => Some(14.), _ => None };
                if let Some(z) = zoom { self.size = z; self.fit(ui) }
                else if mods.ctrl && mods.shift && matches!(s, sym::KEY_C | sym::KEY_c) { if let Some((a, b)) = self.sel { ui.copy(self.t.text(a, b)) } }
                else if mods.ctrl && mods.shift && matches!(s, sym::KEY_V | sym::KEY_v) { ui.paste() }
                else if mods.shift && s == sym::KEY_Insert { ui.paste() }
                else if mods.shift && matches!(s, sym::KEY_Page_Up | sym::KEY_Page_Down) { let h = self.t.h as i32 - 1; self.t.scroll_view(if s == sym::KEY_Page_Up { h } else { -h }); self.all = true }
                else { let b = encode(s, &text, mods, self.t.app_cursor); if !b.is_empty() { self.t.scroll_view(i32::MIN / 2); if self.sel.take().is_some() { self.all = true } self.send(&b) } }
            }
            Ev::Button { button, down, x, y, mods } => {
                let p = self.at(x, y);
                if self.t.mouse > 0 && !mods.shift { let b = match button { 0x110 => 0, 0x112 => 1, _ => 2 }; self.held = down.then_some(b); self.mouse(b, p, down) }
                else if button == 0x110 {
                    if down { let n = if self.click.0.elapsed() < Duration::from_millis(350) { self.click.1 % 3 + 1 } else { 1 }; self.click = (Instant::now(), n); self.sel = match n { 1 => None, 2 => Some(self.word(p)), _ => Some((self.abs((0, p.1)), self.abs((self.t.w - 1, p.1)))) }; self.last = self.abs(p); self.drag = n == 1; self.all = true }
                    else { self.drag = false; if let Some((a, b)) = self.sel { ui.copy(self.t.text(a, b)) } }
                } else if button == 0x112 && down { ui.paste() }
            }
            Ev::Move(x, y) => {
                ui.cursor(if self.t.mouse > 0 { Shape::Default } else { Shape::Text });
                let p = self.at(x, y);
                if self.drag { let q = self.abs(p); if q != self.last || self.sel.is_some() { self.sel = Some((self.last, q)); self.all = true } }
                else if (self.t.mouse == 1003 || self.t.mouse == 1002 && self.held.is_some()) && p != self.last { self.last = p; self.mouse(32 + self.held.unwrap_or(3), p, true) } else { return }
            }
            Ev::Scroll { dy, .. } => {
                self.acc += dy / 15. * 3.;
                let n = self.acc.trunc() as i32;
                self.acc -= n as f32;
                if n == 0 { return }
                if self.t.mouse > 0 { let (_, x, y) = ui.pointer(); let p = self.at(x, y); for _ in 0..n.abs().min(20) { self.mouse(if n < 0 { 64 } else { 65 }, p, true) } }
                else if self.t.is_alt() { let k: &[u8] = match (n < 0, self.t.app_cursor) { (true, false) => b"\x1b[A", (true, true) => b"\x1bOA", (false, false) => b"\x1b[B", (false, true) => b"\x1bOB" }; for _ in 0..n.abs().min(20) { self.send(k) } }
                else { self.t.scroll_view(-n); self.all = true }
            }
            _ => return,
        }
        ui.redraw(id)
    }
    fn draw(&mut self, _: &mut Ui, _: Id, c: &mut Canvas) {
        let (cw, ch) = self.cell;
        let all = std::mem::take(&mut self.all) || c.px[0] == 0;
        if all { c.clear(C::rgb(self.pal.bg)) }
        let cur = if self.t.show_cursor && self.t.view == 0 { self.t.cursor() } else { (usize::MAX, usize::MAX) };
        let old = std::mem::replace(&mut self.cur_at, cur);
        let sel = self.sel.map(|(a, b)| { let (a, b) = ((a.1, a.0), (b.1, b.0)); if a <= b { (a, b) } else { (b, a) } });
        for y in 0..self.t.h {
            if !(self.t.take_dirty(y) | all | (y == cur.1) | (y == old.1) | (self.t.view > 0)) { continue }
            let top = PAD + y as f32 * ch;
            // Rows own their full width, so leftovers of the previous content cannot remain.
            let line = Rect::new(0., top, c.width(), ch);
            let bg = C::rgb(self.pal.bg);
            c.clipped(line, |c| c.rrect(line, 0., bg));
            let ay = self.abs((0, y)).1;
            let row = self.t.row(y);
            for (x, cell) in row.cells.iter().enumerate() {
                let bold = cell.fl & BOLD != 0;
                let (mut f, mut b) = (self.colour(cell.fg, self.pal.fg, bold), self.colour(cell.bg, self.pal.bg, false));
                if cell.fl & INVERSE != 0 { std::mem::swap(&mut f, &mut b) }
                if sel.is_some_and(|(a, z)| (ay, x) >= a && (ay, x) <= z) { b = self.pal.sel }
                let here = (x, y) == cur;
                let block = here && self.focus && self.t.cursor_style <= 2;
                if block { b = self.pal.cur; f = self.pal.bg }
                let r = Rect::new(PAD + x as f32 * cw, top, cw, ch);
                if b != self.pal.bg { c.rrect(r, 0., C::rgb(b)) }
                if cell.c != ' ' && cell.fl & (HIDDEN | TAIL) == 0 {
                    let k = C { rgb: f, a: if cell.fl & DIM != 0 { 0.6 } else { 1. } };
                    c.text(r.x, r.y, cell.c.encode_utf8(&mut [0; 4]), if bold { Face::MonoBold } else { Face::Mono }, self.size, k);
                }
                if cell.fl & UNDER != 0 { c.rrect(Rect::new(r.x, r.bottom() - 2., cw, 1.), 0., C::rgb(f)) }
                if cell.fl & STRIKE != 0 { c.rrect(Rect::new(r.x, r.cy(), cw, 1.), 0., C::rgb(f)) }
                if here && !block { let k = C::rgb(self.pal.cur); match self.t.cursor_style { _ if !self.focus => c.stroke(r, 0., 1., k), 3 | 4 => c.rrect(Rect::new(r.x, r.bottom() - 2., cw, 2.), 0., k), _ => c.rrect(Rect::new(r.x, r.y, 2., ch), 0., k) } }
            }
        }
        if self.t.view > 0 { let h = c.height() - 2. * PAD; let n = (self.t.hist.len() + self.t.h) as f32; let l = (h * self.t.h as f32 / n).max(24.); let y = PAD + (h - l) * (1. - self.t.view as f32 / self.t.hist.len() as f32); let r = Rect::new(c.width() - 7., y, 4., l); c.rrect(r, 2., C::rgb(self.pal.fg).a(0.4)) }
    }
}

fn main() { if let Err(e) = run() { eprintln!("terminal: {e}"); std::process::exit(1) } }
fn run() -> Result<(), String> {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let fallback = a.first().is_some_and(|x| x == "--fallback");
    if fallback { a.remove(0); }
    let argv = if a.first().is_some_and(|x| x == "-e") && a.len() > 1 { a.split_off(1) } else { vec![if fallback { "/usr/bin/sh".into() } else { std::env::var("SHELL").unwrap_or("/usr/bin/sh".into()) }] };
    let (mut ui, q) = client::connect()?;
    let id = ui.toplevel(if fallback { "Fallback terminal" } else { "Terminal" }, "terminal", 860, 540, (240, 120)).ok_or("the compositor has no window support")?;
    let (pty, child) = open_pty(&argv)?;
    let mut t = T { id, t: Term::new(80, 24), p: vte::Parser::new(), pty, child, out: vec![], pal: Pal { bg: 0x171211, fg: 0xeae0da, cur: 0xe8927c, sel: 0x5a3a32, ansi: FALLBACK }, theme: None, retry: None, size: 14., cell: (8., 18.), all: true, focus: false, sel: None, drag: false, held: None, last: (0, 0), cur_at: (0, 0), acc: 0., click: (Instant::now(), 0), quit: false };
    if !fallback {
        t.theme = Lines::connect(paths::theme()).ok();
        match &mut t.theme { Some(l) => { l.send(&ThemeReq::Subscribe); /* avoid a flash of the wrong colours */ let mut p = libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 }; unsafe { libc::poll(&mut p, 1, 100) }; let v: Vec<ThemeResp> = l.read(); for r in v { if let ThemeResp::Theme(r) = r { t.use_theme(&r) } } } None => t.retry = Some(Instant::now()) }
    }
    client::run(ui, q, &mut t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn keys() {
        let m = Mods::default();
        assert_eq!(encode(sym::KEY_Up, "", m, false), b"\x1b[A"); assert_eq!(encode(sym::KEY_Up, "", m, true), b"\x1bOA");
        assert_eq!(encode(sym::KEY_Left, "", Mods { ctrl: true, ..m }, false), b"\x1b[1;5D"); assert_eq!(encode(sym::KEY_F10, "", m, false), b"\x1b[21~");
        assert_eq!(encode(sym::KEY_x, "x", Mods { alt: true, ..m }, false), b"\x1bx"); assert_eq!(encode(sym::KEY_Shift_L, "", m, false), b"")
    }
}
