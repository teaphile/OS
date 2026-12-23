//! Pure window layout: no Wayland types, so it can be tested on its own.
use common_ipc::Layout;
use ui::Rect;
pub type Id = u32;

#[derive(Debug, Clone, PartialEq)]
pub enum Node { Leaf { wins: Vec<Id>, active: usize }, Split { ratio: f32, a: Box<Node>, b: Box<Node> } }
use Node::*;
#[derive(Debug, Clone, PartialEq)]
pub struct Tile { pub wins: Vec<Id>, pub active: usize, pub r: Rect }
impl Tile { pub fn shown(&self) -> Id { self.wins[self.active.min(self.wins.len() - 1)] } }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir { Left, Right, Up, Down }

#[derive(Default, Debug)]
pub struct Ws { pub root: Option<Node>, pub float: Vec<Id>, pub full: Option<Id>, pub focus: Option<Id>, pub master: Option<f32> }

impl Node {
    fn leaves<'a>(&'a self, o: &mut Vec<&'a Node>) { match self { Leaf { .. } => o.push(self), Split { a, b, .. } => { a.leaves(o); b.leaves(o) } } }
    fn find(&mut self, id: Id) -> Option<&mut Node> { match self { Leaf { wins, .. } => if wins.contains(&id) { Some(self) } else { None }, Split { a, b, .. } => match a.find(id) { Some(n) => Some(n), None => b.find(id) } } }
    fn has(&self, id: Id) -> bool { match self { Leaf { wins, .. } => wins.contains(&id), Split { a, b, .. } => a.has(id) || b.has(id) } }
    /// Returns what is left of this subtree without `id`.
    fn without(self, id: Id) -> Option<Node> { match self {
        Leaf { mut wins, active } => { let i = wins.iter().position(|w| *w == id); if let Some(i) = i { wins.remove(i); } if wins.is_empty() { None } else { let active = if i.is_some_and(|i| i < active) { active - 1 } else { active.min(wins.len() - 1) }; Some(Leaf { wins, active }) } }
        Split { ratio, a, b } => match (a.without(id), b.without(id)) { (Some(a), Some(b)) => Some(Split { ratio, a: Box::new(a), b: Box::new(b) }), (a, b) => a.or(b) } } }
    fn bsp(&self, r: Rect, gap: f32, o: &mut Vec<Tile>) { match self {
        Leaf { wins, active } => o.push(Tile { wins: wins.clone(), active: *active, r }),
        Split { ratio, a, b } => { let (x, y) = halves(r, *ratio, gap); a.bsp(x, gap, o); b.bsp(y, gap, o) } } }
    /// Nudge the closest split on `id`'s path that divides along the wanted axis.
    fn nudge(&mut self, id: Id, r: Rect, dx: f32, dy: f32, gap: f32) -> (bool, bool) { match self { Leaf { .. } => (dx == 0., dy == 0.), Split { ratio, a, b } => {
        let (ra, rb) = halves(r, *ratio, gap); let in_a = a.has(id); let (mut x, mut y) = if in_a { a.nudge(id, ra, dx, dy, gap) } else { b.nudge(id, rb, dx, dy, gap) }; let h = r.w >= r.h; let s = if in_a { 1. } else { -1. };
        if h && !x { *ratio = (*ratio + s * dx / r.w.max(1.)).clamp(0.1, 0.9); x = true } if !h && !y { *ratio = (*ratio + s * dy / r.h.max(1.)).clamp(0.1, 0.9); y = true } (x, y) } } }
}
fn halves(r: Rect, q: f32, gap: f32) -> (Rect, Rect) { if r.w >= r.h { let w = ((r.w - gap) * q).round(); (Rect::new(r.x, r.y, w, r.h), Rect::new(r.x + w + gap, r.y, r.w - w - gap, r.h)) } else { let h = ((r.h - gap) * q).round(); (Rect::new(r.x, r.y, r.w, h), Rect::new(r.x, r.y + h + gap, r.w, r.h - h - gap)) } }

impl Ws {
    pub fn tiled(&self) -> Vec<Id> { let mut l = vec![]; if let Some(r) = &self.root { r.leaves(&mut l) } l.iter().flat_map(|n| if let Leaf { wins, .. } = n { wins.clone() } else { vec![] }).collect() }
    pub fn all(&self) -> Vec<Id> { let mut v = self.tiled(); v.extend(&self.float); v }
    pub fn insert(&mut self, id: Id) {
        let new = Leaf { wins: vec![id], active: 0 }; let at = self.focus.filter(|f| self.root.as_ref().is_some_and(|r| r.has(*f))).or_else(|| self.tiled().last().copied());
        match (self.root.as_mut(), at) { (Some(r), Some(f)) => if let Some(n) = r.find(f) { let old = std::mem::replace(n, new.clone()); *n = Split { ratio: 0.5, a: Box::new(old), b: Box::new(new) } }, _ => self.root = Some(new) }
    }
    pub fn remove(&mut self, id: Id) {
        let order = self.all(); if let Some(r) = self.root.take() { self.root = r.without(id) } self.float.retain(|f| *f != id); if self.full == Some(id) { self.full = None }
        if self.focus == Some(id) { let i = order.iter().position(|x| *x == id).unwrap_or(0); let left = self.all(); self.focus = left.get(i.min(left.len().saturating_sub(1))).copied(); if let Some(f) = self.focus { self.activate(f) } }
    }
    /// Bring a window to the front of its tab group.
    pub fn activate(&mut self, id: Id) { if let Some(Leaf { wins, active }) = self.root.as_mut().and_then(|r| r.find(id)) { *active = wins.iter().position(|w| *w == id).unwrap_or(0) } if let Some(i) = self.float.iter().position(|f| *f == id) { let f = self.float.remove(i); self.float.push(f) } }
    pub fn arrange(&self, kind: Layout, area: Rect, gap: f32) -> Vec<Tile> {
        let Some(root) = &self.root else { return vec![] }; let mut o = vec![]; root.bsp(area, gap, &mut o); let n = o.len(); if n < 2 { return o }
        match kind {
            Layout::Bsp => {}
            Layout::Master => { let m = self.master.unwrap_or(0.55); let w = ((area.w - gap) * m).round(); let h = (area.h - gap * (n - 2) as f32) / (n - 1) as f32; for (i, t) in o.iter_mut().enumerate() { t.r = if i == 0 { Rect::new(area.x, area.y, w, area.h) } else { Rect::new(area.x + w + gap, (area.y + (i - 1) as f32 * (h + gap)).round(), area.w - w - gap, h.round()) } } }
            Layout::Scroll => { let w = ((area.w - gap) * self.master.unwrap_or(0.55)).round(); let f = o.iter().position(|t| self.focus.is_some_and(|f| t.wins.contains(&f))).unwrap_or(0) as f32; let total = n as f32 * (w + gap) - gap; let off = (f * (w + gap) - (area.w - w) / 2.).clamp(0., (total - area.w).max(0.)); for (i, t) in o.iter_mut().enumerate() { t.r = Rect::new((area.x + i as f32 * (w + gap) - off).round(), area.y, w, area.h) } }
        } o
    }
    /// Join the focused window's tile with the next one, or split a group back into tiles.
    pub fn toggle_group(&mut self) {
        let Some(f) = self.focus else { return }; let Some(r) = self.root.as_mut() else { return }; let Some(Leaf { wins, .. }) = r.find(f) else { return };
        if wins.len() > 1 { let rest: Vec<Id> = wins.iter().copied().filter(|w| *w != f).collect(); for w in &rest { if let Some(r) = self.root.take() { self.root = r.without(*w) } } for w in rest { self.insert(w) } self.activate(f) }
        else { let order = self.tiled(); let i = order.iter().position(|w| *w == f).unwrap_or(0); let Some(o) = order.get(i + 1).or_else(|| i.checked_sub(1).and_then(|i| order.get(i))).copied() else { return }; if let Some(r) = self.root.take() { self.root = r.without(f) } if let Some(Leaf { wins, active }) = self.root.as_mut().and_then(|r| r.find(o)) { wins.push(f); *active = wins.len() - 1 } }
    }
    pub fn cycle_group(&mut self) { let Some(f) = self.focus else { return }; if let Some(Leaf { wins, active }) = self.root.as_mut().and_then(|r| r.find(f)) { *active = (*active + 1) % wins.len(); self.focus = Some(wins[*active]) } }
    pub fn swap(&mut self, x: Id, y: Id) { fn go(n: &mut Node, x: Id, y: Id) { match n { Leaf { wins, .. } => for w in wins { if *w == x { *w = y } else if *w == y { *w = x } }, Split { a, b, .. } => { go(a, x, y); go(b, x, y) } } } if let Some(r) = self.root.as_mut() { go(r, x, y) } }
    pub fn resize(&mut self, kind: Layout, id: Id, area: Rect, dx: f32, dy: f32, gap: f32) { if kind == Layout::Bsp { if let Some(r) = self.root.as_mut() { r.nudge(id, area, dx, dy, gap); } } else { let first = self.tiled().first() == Some(&id); let s = if first || kind == Layout::Scroll { 1. } else { -1. }; self.master = Some((self.master.unwrap_or(0.55) + s * dx / area.w.max(1.)).clamp(0.15, 0.9)) } }
}
/// Closest rectangle in a direction, preferring overlap on the other axis.
pub fn neighbour(from: Rect, others: &[(Id, Rect)], d: Dir) -> Option<Id> {
    others.iter().filter_map(|(i, r)| { let (ahead, side) = match d { Dir::Left => (from.cx() - r.cx(), (from.cy() - r.cy()).abs() - (from.h + r.h) / 2.), Dir::Right => (r.cx() - from.cx(), (from.cy() - r.cy()).abs() - (from.h + r.h) / 2.), Dir::Up => (from.cy() - r.cy(), (from.cx() - r.cx()).abs() - (from.w + r.w) / 2.), Dir::Down => (r.cy() - from.cy(), (from.cx() - r.cx()).abs() - (from.w + r.w) / 2.) }; (ahead > 1. && side < 0.).then_some((ahead, *i)) }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Rect = Rect::new(0., 0., 1000., 600.);
    fn ws(n: u32) -> Ws { let mut w = Ws::default(); for i in 1..=n { w.insert(i); w.focus = Some(i) } w }
    fn overlap(a: Rect, b: Rect) -> bool { a.x < b.right() - 0.5 && b.x < a.right() - 0.5 && a.y < b.bottom() - 0.5 && b.y < a.bottom() - 0.5 }
    #[test] fn tiles_never_overlap_and_fill_the_area() { for k in [Layout::Bsp, Layout::Master] { for n in 1..9 { let t = ws(n).arrange(k, A, 8.); assert_eq!(t.len(), n as usize); for i in 0..t.len() { assert!(t[i].r.w > 0. && t[i].r.h > 0.); for j in 0..i { assert!(!overlap(t[i].r, t[j].r), "{k:?} {n}") } } let area: f32 = t.iter().map(|t| t.r.w * t.r.h).sum(); assert!(area > 0.9 * 600_000., "{k:?} {n} {area}") } } }
    #[test] fn scroll_keeps_focus_visible() { let mut w = ws(6); for f in 1..=6 { w.focus = Some(f); let t = w.arrange(Layout::Scroll, A, 8.); let r = t.iter().find(|t| t.shown() == f).unwrap().r; assert!(r.x >= -0.5 && r.right() <= 1000.5, "{f} {r:?}") } }
    #[test] fn remove_focuses_a_neighbour_and_empties() { let mut w = ws(3); w.remove(3); assert_eq!(w.focus, Some(2)); w.remove(1); w.remove(2); assert_eq!((w.focus, w.root.clone()), (None, None)); w.remove(9) }
    #[test] fn groups_join_and_split() { let mut w = ws(3); w.toggle_group(); let t = w.arrange(Layout::Bsp, A, 8.); assert_eq!(t.len(), 2); assert!(t.iter().any(|t| t.wins.len() == 2 && t.shown() == 3)); w.cycle_group(); assert_ne!(w.focus, Some(3)); w.toggle_group(); assert_eq!(w.arrange(Layout::Bsp, A, 8.).len(), 3); let mut v = w.tiled(); v.sort(); assert_eq!(v, [1, 2, 3]) }
    #[test] fn resize_moves_the_right_split() { let mut w = ws(2); w.resize(Layout::Bsp, 1, A, 100., 0., 0.); let t = w.arrange(Layout::Bsp, A, 0.); assert_eq!(t[0].r.w, 600.); w.resize(Layout::Bsp, 2, A, 100., 0., 0.); assert_eq!(w.arrange(Layout::Bsp, A, 0.)[0].r.w, 500.) }
    #[test] fn directional_focus() { let w = ws(3); let t: Vec<_> = w.arrange(Layout::Bsp, A, 8.).iter().map(|t| (t.shown(), t.r)).collect(); let r = |i| t.iter().find(|x| x.0 == i).unwrap().1; assert_eq!(neighbour(r(1), &t, Dir::Left), None); assert!(neighbour(r(1), &t, Dir::Right).is_some()); assert_eq!(neighbour(r(3), &t, Dir::Up), Some(2)); assert_eq!(neighbour(r(3), &t, Dir::Left), Some(1)) }
}
