//! Terminal state: cell grid, scrollback and the escape sequences xterm-256color programs use.
use std::collections::VecDeque;
use vte::{Params, Perform};

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDER: u8 = 8;
pub const INVERSE: u8 = 16;
pub const STRIKE: u8 = 32;
pub const HIDDEN: u8 = 64;
/// Second half of a double-width character.
pub const TAIL: u8 = 128;
const HISTORY: usize = 5000;

/// 0 = default, 1<<24|n = palette, 2<<24|rgb = direct.
pub type Col = u32;
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cell { pub c: char, pub fg: Col, pub bg: Col, pub fl: u8 }
impl Default for Cell { fn default() -> Self { Cell { c: ' ', fg: 0, bg: 0, fl: 0 } } }
#[derive(Clone, Default)]
pub struct Row { pub cells: Vec<Cell>, /** continues on the next row */ pub wrapped: bool, pub dirty: bool }
#[derive(Clone, Copy, Default)]
struct Cursor { x: usize, y: usize, pen: Cell, origin: bool, graphics: bool }
struct Screen { rows: Vec<Row>, cur: Cursor, saved: Cursor, top: usize, bot: usize }

pub struct Term {
    pub w: usize, pub h: usize, scr: [Screen; 2], alt: usize, pub hist: VecDeque<Row>, /** lines scrolled back */ pub view: usize,
    pub title: Option<String>, pub reply: Vec<u8>, pub bell: bool, pub show_cursor: bool, pub cursor_style: u16, wrap_next: bool, autowrap: bool, insert: bool, tabs: Vec<bool>, last: char,
    pub app_cursor: bool, pub paste: bool, pub focus: bool, /** 0, 1000, 1002 or 1003 */ pub mouse: u16, pub sgr_mouse: bool,
}
fn wide(c: char) -> usize {
    let u = c as u32;
    if u < 0x300 { return 1 }
    match u {
        0x300..=0x36f | 0x200b..=0x200f | 0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f => 0,
        0x1100..=0x115f | 0x2e80..=0x303e | 0x3041..=0x33ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xa000..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1f64f | 0x1f680..=0x1f6ff | 0x1f900..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}
impl Screen { fn new(w: usize, h: usize) -> Self { Screen { rows: (0..h).map(|_| blank(w, Cell::default())).collect(), cur: Cursor::default(), saved: Cursor::default(), top: 0, bot: h - 1 } } }
fn blank(w: usize, pen: Cell) -> Row { Row { cells: vec![Cell { bg: pen.bg, ..Cell::default() }; w], wrapped: false, dirty: true } }

impl Term {
    pub fn new(w: usize, h: usize) -> Self {
        let (w, h) = (w.max(2), h.max(1));
        Term { w, h, scr: [Screen::new(w, h), Screen::new(w, h)], alt: 0, hist: VecDeque::new(), view: 0, title: None, reply: vec![], bell: false, show_cursor: true, cursor_style: 0, wrap_next: false, autowrap: true, insert: false, tabs: (0..w).map(|i| i % 8 == 0).collect(), last: ' ', app_cursor: false, paste: false, focus: false, mouse: 0, sgr_mouse: false }
    }
    fn s(&mut self) -> &mut Screen { &mut self.scr[self.alt] }
    pub fn cursor(&self) -> (usize, usize) { let c = &self.scr[self.alt].cur; (c.x, c.y) }
    pub fn is_alt(&self) -> bool { self.alt == 1 }
    pub fn dirty_all(&mut self) { for r in &mut self.scr[self.alt].rows { r.dirty = true } }
    /// Row `y` of the visible area, honouring scrollback.
    pub fn row(&self, y: usize) -> &Row { if y < self.view { &self.hist[self.hist.len() - self.view + y] } else { &self.scr[self.alt].rows[y - self.view] } }
    pub fn take_dirty(&mut self, y: usize) -> bool { if y < self.view { return false } let v = self.view; std::mem::take(&mut self.scr[self.alt].rows[y - v].dirty) }
    pub fn scroll_view(&mut self, d: i32) { let n = if self.alt == 1 { 0 } else { self.hist.len() }; let v = (self.view as i32 + d).clamp(0, n as i32) as usize; if v != self.view { self.view = v; self.dirty_all() } }

    pub fn resize(&mut self, w: usize, h: usize) {
        let (w, h) = (w.max(2), h.max(1));
        if (w, h) == (self.w, self.h) { return }
        for (i, s) in self.scr.iter_mut().enumerate() {
            for r in &mut s.rows { r.cells.resize(w, Cell::default()); }
            while s.rows.len() > h {
                // Drop empty lines below the cursor first, then scroll the top into history.
                let below = s.cur.y + 1 < s.rows.len();
                if below { s.rows.pop(); } else { let r = s.rows.remove(0); if i == 0 { self.hist.push_back(r) } s.cur.y -= 1 }
            }
            while s.rows.len() < h {
                match if i == 0 { self.hist.pop_back() } else { None } { Some(mut r) => { r.cells.resize(w, Cell::default()); s.rows.insert(0, r); s.cur.y += 1 } None => s.rows.push(blank(w, Cell::default())) }
            }
            s.top = 0; s.bot = h - 1;
            s.cur.x = s.cur.x.min(w - 1); s.cur.y = s.cur.y.min(h - 1); s.saved.x = s.saved.x.min(w - 1); s.saved.y = s.saved.y.min(h - 1);
        }
        self.w = w; self.h = h; self.wrap_next = false; self.view = 0;
        self.tabs = (0..w).map(|i| i % 8 == 0).collect();
        self.dirty_all()
    }

    fn scroll_up(&mut self, n: usize) {
        let (w, alt) = (self.w, self.alt);
        let s = &mut self.scr[alt];
        let (top, bot, pen) = (s.top, s.bot, s.cur.pen);
        for _ in 0..n.min(bot - top + 1) {
            let mut r = s.rows.remove(top);
            s.rows.insert(bot, blank(w, pen));
            if alt == 0 && top == 0 {
                while r.cells.last().is_some_and(|c| *c == Cell::default()) { r.cells.pop(); }
                r.cells.shrink_to_fit();
                self.hist.push_back(r);
                if self.hist.len() > HISTORY { self.hist.pop_front(); } else if self.view > 0 { self.view += 1 }
            }
        }
        for r in &mut s.rows[top..=bot] { r.dirty = true }
    }
    fn scroll_down(&mut self, n: usize) {
        let w = self.w;
        let s = self.s();
        let (top, bot, pen) = (s.top, s.bot, s.cur.pen);
        for _ in 0..n.min(bot - top + 1) { s.rows.remove(bot); s.rows.insert(top, blank(w, pen)); }
        for r in &mut s.rows[top..=bot] { r.dirty = true }
    }
    fn feed(&mut self) { let h = self.h; let s = self.s(); if s.cur.y == s.bot { self.scroll_up(1) } else if s.cur.y + 1 < h { s.cur.y += 1 } self.wrap_next = false }
    fn goto(&mut self, x: usize, y: usize) {
        let (w, h) = (self.w, self.h);
        let s = self.s();
        let (a, b) = if s.cur.origin { (s.top, s.bot) } else { (0, h - 1) };
        s.cur.x = x.min(w - 1); s.cur.y = (y + a).min(b);
        self.wrap_next = false
    }
    fn erase(&mut self, y: usize, a: usize, b: usize) { let w = self.w; let s = self.s(); let bg = s.cur.pen.bg; let r = &mut s.rows[y]; for c in &mut r.cells[a.min(w)..b.min(w)] { *c = Cell { bg, ..Cell::default() } } r.dirty = true; if b >= w { r.wrapped = false } }
    fn enter_alt(&mut self, on: bool) { let (w, h) = (self.w, self.h); if on != (self.alt == 1) { if on { let c = self.scr[0].cur; self.scr[1] = Screen::new(w, h); self.scr[1].cur = c } self.alt = on as usize; self.view = 0; self.wrap_next = false; self.dirty_all() } }
    fn mode(&mut self, p: u16, on: bool) {
        match p {
            1 => self.app_cursor = on,
            6 => { self.s().cur.origin = on; self.goto(0, 0) }
            7 => self.autowrap = on,
            25 => self.show_cursor = on,
            1000 | 1002 | 1003 => self.mouse = if on { p } else { 0 },
            1004 => self.focus = on,
            1006 => self.sgr_mouse = on,
            47 | 1047 => self.enter_alt(on),
            1048 => if on { let c = self.s().cur; self.s().saved = c } else { let c = self.s().saved; self.s().cur = c },
            1049 => if on { let c = self.scr[0].cur; self.scr[0].saved = c; self.enter_alt(true) } else { self.enter_alt(false); let c = self.scr[0].saved; self.scr[0].cur = c },
            2004 => self.paste = on,
            _ => {}
        }
    }
    fn sgr(&mut self, p: &Params) {
        let pen = &mut self.scr[self.alt].cur.pen;
        let mut it = p.iter();
        while let Some(q) = it.next() {
            let n = q[0];
            match n {
                0 => *pen = Cell::default(),
                1 => pen.fl |= BOLD, 2 => pen.fl |= DIM, 3 => pen.fl |= ITALIC, 7 => pen.fl |= INVERSE, 8 => pen.fl |= HIDDEN, 9 => pen.fl |= STRIKE,
                4 => if q.get(1) == Some(&0) { pen.fl &= !UNDER } else { pen.fl |= UNDER },
                22 => pen.fl &= !(BOLD | DIM), 23 => pen.fl &= !ITALIC, 24 => pen.fl &= !UNDER, 27 => pen.fl &= !INVERSE, 28 => pen.fl &= !HIDDEN, 29 => pen.fl &= !STRIKE,
                30..=37 => pen.fg = 1 << 24 | (n - 30) as u32, 90..=97 => pen.fg = 1 << 24 | (n - 82) as u32, 39 => pen.fg = 0,
                40..=47 => pen.bg = 1 << 24 | (n - 40) as u32, 100..=107 => pen.bg = 1 << 24 | (n - 92) as u32, 49 => pen.bg = 0,
                38 | 48 => {
                    let rgb = |v: &[u16]| 2 << 24 | v.iter().fold(0u32, |a, b| a << 8 | (*b).min(255) as u32);
                    // Both 38:2:r:g:b (one parameter with sub-parameters) and 38;2;r;g;b are in use.
                    let c = if q.len() > 1 { match q[1] { 5 => q.get(2).map(|n| 1 << 24 | (*n).min(255) as u32), 2 if q.len() >= 5 => Some(rgb(&q[q.len() - 3..])), _ => None } }
                        else { match it.next().map(|m| m[0]) { Some(5) => it.next().map(|m| 1 << 24 | m[0].min(255) as u32), Some(2) => { let v: Vec<u16> = it.by_ref().take(3).map(|m| m[0]).collect(); (v.len() == 3).then(|| rgb(&v)) } _ => None } };
                    if let Some(c) = c { if n == 38 { pen.fg = c } else { pen.bg = c } }
                }
                _ => {}
            }
        }
    }
    /// Text between two (column, absolute row) positions; row 0 is the oldest history line.
    pub fn text(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let (a, b) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
        let mut o = String::new();
        for y in a.1..=b.1 {
            let r = if y < self.hist.len() { &self.hist[y] } else { match self.scr[self.alt].rows.get(y - self.hist.len()) { Some(r) => r, None => break } };
            let n = r.cells.len();
            let (x0, x1) = (if y == a.1 { a.0.min(n) } else { 0 }, if y == b.1 { (b.0 + 1).min(n) } else { n });
            let t: String = r.cells[x0..x1.max(x0)].iter().filter(|c| c.fl & TAIL == 0).map(|c| c.c).collect();
            if r.wrapped && y != b.1 { o.push_str(&t) } else { o.push_str(t.trim_end()); if y != b.1 { o.push('\n') } }
        }
        o
    }
}

impl Perform for Term {
    fn print(&mut self, c: char) {
        let c = if self.scr[self.alt].cur.graphics { match c { 'q' => '─', 'x' => '│', 'l' => '┌', 'k' => '┐', 'm' => '└', 'j' => '┘', 't' => '├', 'u' => '┤', 'v' => '┴', 'w' => '┬', 'n' => '┼', 'a' => '▒', '`' => '◆', '~' => '·', c => c } } else { c };
        let n = wide(c);
        if n == 0 { return }
        let (w, ins) = (self.w, self.insert);
        if (self.wrap_next || self.s().cur.x + n > w) && self.autowrap { let y = self.s().cur.y; self.s().rows[y].wrapped = true; self.s().cur.x = 0; self.feed() }
        self.last = c;
        let s = self.s();
        let (x, y, pen) = (s.cur.x.min(w - n), s.cur.y, s.cur.pen);
        let r = &mut s.rows[y];
        if ins { for _ in 0..n { r.cells.pop(); r.cells.insert(x, Cell::default()) } }
        // Overwriting half of a wide character leaves no stray half behind.
        if r.cells[x].fl & TAIL != 0 && x > 0 { r.cells[x - 1].c = ' ' }
        if x + n < w && r.cells[x + n].fl & TAIL != 0 { r.cells[x + n] = Cell::default() }
        r.cells[x] = Cell { c, ..pen };
        if n == 2 { r.cells[x + 1] = Cell { c: ' ', fl: pen.fl | TAIL, ..pen } }
        r.dirty = true;
        if x + n >= w { s.cur.x = w - 1; self.wrap_next = true } else { s.cur.x = x + n }
    }
    fn execute(&mut self, b: u8) {
        match b {
            7 => self.bell = true,
            8 => { let s = self.s(); s.cur.x = s.cur.x.saturating_sub(1); self.wrap_next = false }
            9 => { let x = self.s().cur.x; let n = (x + 1..self.w).find(|i| self.tabs[*i]).unwrap_or(self.w - 1); self.s().cur.x = n }
            10..=12 => self.feed(),
            13 => { self.s().cur.x = 0; self.wrap_next = false }
            14 => self.s().cur.graphics = true,
            15 => self.s().cur.graphics = false,
            _ => {}
        }
    }
    fn osc_dispatch(&mut self, p: &[&[u8]], _: bool) { if let [b"0" | b"2", t, ..] = p { self.title = Some(String::from_utf8_lossy(t).chars().filter(|c| !c.is_control()).take(200).collect()) } }
    fn esc_dispatch(&mut self, i: &[u8], _: bool, b: u8) {
        match (i, b) {
            ([], b'7') => { let c = self.s().cur; self.s().saved = c }
            ([], b'8') => { let c = self.s().saved; self.s().cur = c; self.wrap_next = false }
            ([], b'D') => self.feed(),
            ([], b'E') => { self.s().cur.x = 0; self.feed() }
            ([], b'M') => if self.s().cur.y == self.s().top { self.scroll_down(1) } else { let s = self.s(); s.cur.y = s.cur.y.saturating_sub(1) },
            ([], b'H') => { let x = self.s().cur.x; self.tabs[x] = true }
            ([], b'c') => { let h = std::mem::take(&mut self.hist); *self = Term { hist: h, ..Term::new(self.w, self.h) } }
            ([b'('], b'0') => self.s().cur.graphics = true,
            ([b'('], _) => self.s().cur.graphics = false,
            ([b'#'], b'8') => { let (w, h) = (self.w, self.h); for y in 0..h { self.s().rows[y] = Row { cells: vec![Cell { c: 'E', ..Cell::default() }; w], wrapped: false, dirty: true } } }
            _ => {}
        }
    }
    fn csi_dispatch(&mut self, p: &Params, i: &[u8], bad: bool, act: char) {
        if bad { return }
        let v: Vec<u16> = p.iter().map(|q| q[0]).collect();
        let raw = |k: usize| v.get(k).copied().unwrap_or(0) as usize;
        let n = |k: usize| raw(k).max(1);
        let (x, y) = self.cursor();
        let (w, h) = (self.w, self.h);
        let (top, bot) = (self.scr[self.alt].top, self.scr[self.alt].bot);
        match (i, act) {
            ([b'?'], 'h') | ([b'?'], 'l') => for m in v { self.mode(m, act == 'h') },
            ([], 'h') | ([], 'l') => if raw(0) == 4 { self.insert = act == 'h' },
            ([], 'm') => self.sgr(p),
            ([], 'A') => { let lim = if y >= top { top } else { 0 }; self.s().cur.y = y.saturating_sub(n(0)).max(lim); self.wrap_next = false }
            ([], 'B' | 'e') => { let lim = if y <= bot { bot } else { h - 1 }; self.s().cur.y = (y + n(0)).min(lim); self.wrap_next = false }
            ([], 'C' | 'a') => { self.s().cur.x = (x + n(0)).min(w - 1); self.wrap_next = false }
            ([], 'D') => { self.s().cur.x = x.saturating_sub(n(0)); self.wrap_next = false }
            ([], 'E') => { self.s().cur.y = (y + n(0)).min(bot); self.s().cur.x = 0; self.wrap_next = false }
            ([], 'F') => { self.s().cur.y = y.saturating_sub(n(0)).max(top); self.s().cur.x = 0; self.wrap_next = false }
            ([], 'G' | '`') => { self.s().cur.x = (n(0) - 1).min(w - 1); self.wrap_next = false }
            ([], 'H' | 'f') => self.goto(n(1) - 1, n(0) - 1),
            ([], 'd') => self.goto(x, n(0) - 1),
            ([], 'I') => for _ in 0..n(0).min(w) { self.execute(9) },
            ([], 'Z') => for _ in 0..n(0).min(w) { let x = self.s().cur.x; let t = (0..x).rev().find(|i| self.tabs[*i]).unwrap_or(0); self.s().cur.x = t },
            ([], 'J') => match raw(0) {
                0 => { self.erase(y, x, w); for r in y + 1..h { self.erase(r, 0, w) } }
                1 => { for r in 0..y { self.erase(r, 0, w) } self.erase(y, 0, x + 1) }
                2 => for r in 0..h { self.erase(r, 0, w) },
                3 => { self.hist.clear(); self.view = 0; self.dirty_all() }
                _ => {}
            },
            ([], 'K') => match raw(0) { 0 => self.erase(y, x, w), 1 => self.erase(y, 0, x + 1), 2 => self.erase(y, 0, w), _ => {} },
            ([], 'X') => self.erase(y, x, x + n(0)),
            ([], '@') => { let r = &mut self.s().rows[y]; for _ in 0..n(0).min(w - x) { r.cells.pop(); r.cells.insert(x, Cell::default()) } r.dirty = true }
            ([], 'P') => { let bg = self.s().cur.pen.bg; let r = &mut self.s().rows[y]; for _ in 0..n(0).min(w - x) { r.cells.remove(x); r.cells.push(Cell { bg, ..Cell::default() }) } r.dirty = true }
            ([], 'L') | ([], 'M') => if y >= top && y <= bot { self.s().top = y; if act == 'L' { self.scroll_down(n(0)) } else { let a = self.alt; if y == 0 && a == 0 { /* deleted lines are not history */ let k = self.hist.len(); self.scroll_up(n(0)); self.hist.truncate(k) } else { self.scroll_up(n(0)) } } self.s().top = top; self.s().cur.x = 0; self.wrap_next = false },
            ([], 'S') => self.scroll_up(n(0)),
            ([], 'T') => self.scroll_down(n(0)),
            ([], 'b') => { let c = self.last; for _ in 0..n(0).min(w * h) { self.print(c) } }
            ([], 'g') => if raw(0) == 3 { self.tabs.fill(false) } else { self.tabs[x] = false },
            ([], 'r') => { let (a, b) = (n(0) - 1, if raw(1) == 0 { h } else { raw(1).min(h) }); if a + 1 < b { let s = self.s(); s.top = a; s.bot = b - 1; self.goto(0, 0) } }
            ([], 's') => { let c = self.s().cur; self.s().saved = c }
            ([], 'u') => { let c = self.s().saved; self.s().cur = c }
            ([], 'n') => match raw(0) { 5 => self.reply.extend(b"\x1b[0n"), 6 => { let oy = if self.s().cur.origin { top } else { 0 }; self.reply.extend(format!("\x1b[{};{}R", y - oy + 1, x + 1).bytes()) } _ => {} },
            ([], 'c') => self.reply.extend(b"\x1b[?62;22c"),
            ([b'>'], 'c') => self.reply.extend(b"\x1b[>0;10;0c"),
            ([], 't') => if raw(0) == 18 { self.reply.extend(format!("\x1b[8;{h};{w}t").bytes()) },
            ([b' '], 'q') => self.cursor_style = raw(0) as u16,
            ([b'!'], 'p') => { let s = self.s(); s.top = 0; s.bot = h - 1; s.cur.pen = Cell::default(); s.cur.origin = false; self.insert = false; self.autowrap = true; self.show_cursor = true; self.app_cursor = false }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(w: usize, h: usize, s: &str) -> Term { let mut t = Term::new(w, h); vte::Parser::new().advance(&mut t, s.as_bytes()); t }
    fn screen(t: &Term) -> Vec<String> { (0..t.h).map(|y| t.row(y).cells.iter().map(|c| c.c).collect::<String>().trim_end().to_string()).collect() }
    #[test] fn wraps_and_scrolls_into_history() { let t = run(4, 2, "abcdefgh\r\nxy"); assert_eq!(screen(&t), ["efgh", "xy"]); assert_eq!(t.hist.len(), 1); assert_eq!(t.text((0, 0), (1, 2)), "abcdefgh\nxy") }
    #[test] fn last_column_does_not_wrap_early() { let t = run(4, 2, "abcd\r\nz"); assert_eq!(screen(&t), ["abcd", "z"]); assert!(t.hist.is_empty()) }
    #[test] fn erase_insert_delete() { assert_eq!(screen(&run(8, 2, "abcdef\x1b[3G\x1b[2P")), ["abef", ""]); assert_eq!(screen(&run(8, 2, "abcdef\x1b[3G\x1b[2@")), ["ab  cdef", ""]); assert_eq!(screen(&run(8, 2, "abcdef\x1b[3G\x1b[K")), ["ab", ""]); assert_eq!(screen(&run(8, 2, "abcdef\x1b[3G\x1b[1K")), ["   def", ""]) }
    #[test] fn scroll_region_leaves_the_rest() { let t = run(4, 4, "a\r\nb\r\nc\r\nd\x1b[2;3r\x1b[3;1H\n"); assert_eq!(screen(&t), ["a", "c", "", "d"]); assert!(t.hist.is_empty()) }
    #[test] fn reverse_index_and_insert_line() { assert_eq!(screen(&run(4, 3, "a\r\nb\x1b[H\x1bM")), ["", "a", "b"]); assert_eq!(screen(&run(4, 3, "a\r\nb\r\nc\x1b[2H\x1b[L")), ["a", "", "b"]); let t = run(4, 3, "a\r\nb\r\nc\x1b[H\x1b[M"); assert_eq!(screen(&t), ["b", "c", ""]); assert!(t.hist.is_empty()) }
    #[test] fn alternate_screen_restores() { let t = run(6, 2, "hi\x1b[?1049h\x1b[Hfull\x1b[?1049l!"); assert_eq!(screen(&t), ["hi!", ""]) }
    #[test] fn colours() { let t = run(9, 1, "\x1b[31ma\x1b[38;5;200mb\x1b[38;2;1;2;3mc\x1b[38:2::4:5:6md\x1b[0;97me"); let f: Vec<u32> = t.row(0).cells[..5].iter().map(|c| c.fg).collect(); assert_eq!(f, [1 << 24 | 1, 1 << 24 | 200, 2 << 24 | 0x010203, 2 << 24 | 0x040506, 1 << 24 | 15]) }
    #[test] fn wide_characters_take_two_cells() { let t = run(5, 2, "a漢b\x1b[2Gx"); assert_eq!(t.row(0).cells[1].c, 'x'); assert_eq!(t.row(0).cells[2].fl & TAIL, 0); assert_eq!(run(3, 2, "ab漢").cursor(), (2, 1)) }
    #[test] fn resize_keeps_the_cursor_line() { let mut t = run(5, 4, "1\r\n2\r\n3\r\n4"); t.resize(5, 2); assert_eq!(screen(&t), ["3", "4"]); assert_eq!(t.hist.len(), 2); t.resize(9, 4); assert_eq!(screen(&t), ["1", "2", "3", "4"]) }
    #[test] fn replies() { assert_eq!(run(9, 3, "ab\r\ncd\x1b[6n").reply, b"\x1b[2;3R") }
    #[test] fn garbage_never_panics() {
        let mut r = 12345u32; let mut t = Term::new(7, 3); let mut p = vte::Parser::new();
        for i in 0..200_000 { r = r.wrapping_mul(1664525).wrapping_add(1013904223); let k = (r >> 16) as usize; let b = match r >> 29 { 0 => 0x1b, 1 => b'[', 2 | 3 => b"0123456789;?"[k % 12], 4 => b"ABCDEFGHJKLMPSTXZ@bdfghlmrsu"[k % 28], _ => (k & 255) as u8 }; p.advance(&mut t, &[b]); if i % 997 == 0 { t.resize(2 + k % 20, 1 + k % 9) } }
    }
}
