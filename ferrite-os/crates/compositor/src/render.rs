//! Software compositor: an ordered list of items, damage found by diffing against the previous list, repaint of damaged boxes only.
use crate::kms::IRect;
use smithay::backend::renderer::utils::{with_renderer_surface_state, Buffer, CommitCounter};
use smithay::reexports::wayland_server::protocol::{wl_shm, wl_surface::WlSurface};
use smithay::wayland::shm::with_buffer_contents;
use std::rc::Rc;
use ui::canvas::{dist, over, scale};
use ui::image::Image;
use ui::{Canvas, Face, Rect, C};

pub enum Kind {
    Wall,
    Fill { r: Rect, rad: f32, c: C },
    Ring { r: Rect, rad: f32, w: f32, c: C },
    Shadow { r: Rect, rad: f32, blur: f32, a: f32 },
    Text { r: Rect, t: String, size: f32, c: C, center: bool },
    /// `dst`: where the whole surface goes, `src`: matching area in buffer pixels, `clip`: rounded window outline.
    Surf { s: WlSurface, buf: Buffer, commit: CommitCounter, dst: Rect, src: Rect, clip: Rect, rad: f32, a: f32, solid: bool },
    Img { im: Rc<Image>, x: i32, y: i32 },
}
pub struct Item { pub key: u64, pub sig: u64, pub bbox: IRect, pub kind: Kind }
struct Prev { key: u64, sig: u64, bbox: IRect, commit: Option<CommitCounter> }

fn hash(v: &[f32]) -> u64 { v.iter().fold(0xcbf29ce484222325, |h, x| (h ^ x.to_bits() as u64).wrapping_mul(0x100000001b3)) }
fn irect(r: Rect) -> IRect { (r.x.floor() as i32, r.y.floor() as i32, r.right().ceil() as i32, r.bottom().ceil() as i32) }
fn and(a: IRect, b: IRect) -> Option<IRect> { let r = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3)); (r.0 < r.2 && r.1 < r.3).then_some(r) }
fn union(a: IRect, b: IRect) -> IRect { (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)) }
fn area(a: IRect) -> i64 { (a.2 - a.0) as i64 * (a.3 - a.1) as i64 }
fn inside(a: IRect, b: IRect) -> bool { a.0 >= b.0 && a.1 >= b.1 && a.2 <= b.2 && a.3 <= b.3 }

impl Item {
    pub fn new(key: u64, kind: Kind) -> Item {
        let rgb = |c: &C| f32::from_bits(c.rgb);
        let (sig, bbox) = match &kind {
            Kind::Wall => (0, (0, 0, i32::MAX, i32::MAX)),
            Kind::Fill { r, rad, c } => (hash(&[r.x, r.y, r.w, r.h, *rad, rgb(c), c.a]), irect(*r)),
            Kind::Ring { r, rad, w, c } => (hash(&[r.x, r.y, r.w, r.h, *rad, *w, rgb(c), c.a]), irect(*r)),
            Kind::Shadow { r, rad, blur, a } => (hash(&[r.x, r.y, r.w, r.h, *rad, *blur, *a]), irect(r.inset(-*blur))),
            Kind::Text { r, t, size, c, .. } => (hash(&[r.x, r.y, r.w, r.h, *size, rgb(c), c.a]) ^ t.bytes().fold(7u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)), irect(*r)),
            Kind::Surf { dst, src, clip, rad, a, .. } => (hash(&[dst.x, dst.y, dst.w, dst.h, src.x, src.y, src.w, src.h, clip.x, clip.y, clip.w, clip.h, *rad, *a]), and(irect(*dst), irect(*clip)).unwrap_or((0, 0, 0, 0))),
            Kind::Img { im, x, y } => (hash(&[*x as f32, *y as f32]) ^ Rc::as_ptr(im) as u64, (*x, *y, *x + im.w, *y + im.h)),
        };
        Item { key, sig, bbox, kind }
    }
    /// The box this item covers with fully opaque pixels.
    fn covers(&self) -> Option<IRect> {
        match &self.kind {
            Kind::Wall => Some(self.bbox),
            Kind::Fill { r, rad, c } if c.a >= 1. => Some(irect(if *rad > 0. { r.inset(*rad + 1.) } else { *r })),
            Kind::Surf { dst, clip, rad, a, solid: true, .. } if *a >= 1. => and(irect(Rect::new(clip.x, clip.y + rad, clip.w, clip.h - 2. * rad).inset(1.)), irect(*dst)),
            _ => None,
        }
    }
}

pub struct Renderer { pub px: Vec<u32>, pub w: i32, pub h: i32, pub wall: Option<Image>, pub bg: u32, prev: Vec<Prev>, pub all: bool, pub last_px: i64 }
impl Renderer {
    pub fn new(w: i32, h: i32) -> Self { Renderer { px: vec![0xff000000; (w * h) as usize], w, h, wall: None, bg: 0xff141012, prev: vec![], all: true, last_px: 0 } }
    pub fn render(&mut self, items: &[Item]) -> Vec<IRect> {
        let full = (0, 0, self.w, self.h);
        let mut d: Vec<IRect> = vec![];
        if std::mem::take(&mut self.all) { d.push(full) } else {
            let common = |k: u64| items.iter().any(|i| i.key == k);
            let order_a: Vec<u64> = self.prev.iter().map(|p| p.key).filter(|k| common(*k)).collect();
            let order_b: Vec<u64> = items.iter().map(|i| i.key).filter(|k| self.prev.iter().any(|p| p.key == *k)).collect();
            for p in &self.prev { if !common(p.key) { d.push(p.bbox) } }
            for i in items {
                let Some(p) = self.prev.iter().find(|p| p.key == i.key) else { d.push(i.bbox); continue };
                if p.sig != i.sig { d.push(p.bbox); d.push(i.bbox); continue }
                if order_a != order_b && order_a.iter().position(|k| *k == i.key) != order_b.iter().position(|k| *k == i.key) { d.push(i.bbox) }
                let Kind::Surf { s, commit, dst, src, .. } = &i.kind else { continue };
                if p.commit == Some(*commit) { continue }
                let (kx, ky) = (dst.w / src.w.max(1.), dst.h / src.h.max(1.));
                let grow = if (kx - 1.).abs() < 1e-3 && (ky - 1.).abs() < 1e-3 { 0. } else { 1. };
                with_renderer_surface_state(s, |st| for r in st.damage_since(p.commit).iter() {
                    let q = Rect::new(dst.x + (r.loc.x as f32 - src.x) * kx, dst.y + (r.loc.y as f32 - src.y) * ky, r.size.w as f32 * kx, r.size.h as f32 * ky).inset(-grow);
                    if let Some(q) = and(irect(q), i.bbox) { d.push(q) }
                });
            }
        }
        self.prev = items.iter().map(|i| Prev { key: i.key, sig: i.sig, bbox: i.bbox, commit: if let Kind::Surf { commit, .. } = &i.kind { Some(*commit) } else { None } }).collect();
        let d = simplify(d.into_iter().filter_map(|r| and(r, full)).collect());
        self.last_px = d.iter().map(|r| area(*r)).sum();
        for r in &d { self.compose(items, *r) }
        d
    }
    fn compose(&mut self, items: &[Item], b: IRect) {
        // Nothing below the topmost item that fully hides this box needs drawing.
        let from = items.iter().rposition(|i| i.covers().is_some_and(|c| inside(b, c))).unwrap_or(0);
        let (w, h) = (self.w, self.h);
        let mut c = Canvas::new(&mut self.px, w, h, 1.);
        c.clip_dev(b);
        for i in &items[from..] {
            if and(i.bbox, b).is_none() { continue }
            match &i.kind {
                Kind::Wall => match &self.wall {
                    Some(m) if (m.w, m.h) == (w, h) => for y in b.1..b.3 { let r = (y * w + b.0) as usize..(y * w + b.2) as usize; c.px[r.clone()].copy_from_slice(&m.px[r]) },
                    _ => for y in b.1..b.3 { c.px[(y * w + b.0) as usize..(y * w + b.2) as usize].fill(self.bg) },
                },
                Kind::Fill { r, rad, c: col } => c.rrect(*r, *rad, *col),
                Kind::Ring { r, rad, w, c: col } => c.stroke(*r, *rad, *w, *col),
                Kind::Shadow { r, rad, blur, a } => c.shadow(*r, *rad, *blur, *a),
                Kind::Text { r, t, size, c: col, center } => { if *center && ui::text_width(t, Face::Medium, *size) < r.w { c.text_center(*r, t, Face::Medium, *size, *col) } else { c.label(*r, t, Face::Medium, *size, *col); } }
                Kind::Surf { buf, dst, src, clip, rad, a, .. } => blit(&mut c, b, buf, *dst, *src, *clip, *rad, *a),
                Kind::Img { im, x, y } => c.image(Rect::new(*x as f32, *y as f32, im.w as f32, im.h as f32), im, 0.),
            }
        }
    }
}
/// Merge overlapping boxes and keep the list short; a few larger boxes beat many small ones.
fn simplify(mut d: Vec<IRect>) -> Vec<IRect> {
    let mut i = 0;
    while i < d.len() {
        let (mut j, mut hit) = (i + 1, false);
        while j < d.len() { let u = union(d[i], d[j]); if area(u) <= area(d[i]) + area(d[j]) + 4096 { d[i] = u; d.swap_remove(j); hit = true } else { j += 1 } }
        if !hit { i += 1 }
    }
    while d.len() > 10 {
        let (mut best, mut at) = (i64::MAX, (0, 1));
        for i in 0..d.len() { for j in i + 1..d.len() { let w = area(union(d[i], d[j])) - area(d[i]) - area(d[j]); if w < best { best = w; at = (i, j) } } }
        d[at.0] = union(d[at.0], d[at.1]); d.swap_remove(at.1);
    }
    d
}

#[allow(clippy::too_many_arguments)]
fn blit(c: &mut Canvas, b: IRect, buf: &Buffer, dst: Rect, src: Rect, clip: Rect, rad: f32, alpha: f32) {
    let _ = with_buffer_contents(buf, |ptr, len, d| {
        let (bw, bh, st, off) = (d.width, d.height, d.stride as isize, d.offset as isize);
        if bw < 1 || bh < 1 || off < 0 || st < 0 || off as usize + st as usize * (bh as usize - 1) + bw as usize * 4 > len { return }
        let opaque = d.format == wl_shm::Format::Xrgb8888;
        if !opaque && d.format != wl_shm::Format::Argb8888 { return }
        let Some(r) = and(b, irect(dst)).and_then(|r| and(r, irect(clip))) else { return };
        let (kx, ky) = (src.w / dst.w, src.h / dst.h);
        let unit = (kx - 1.).abs() < 2e-3 && (ky - 1.).abs() < 2e-3;
        let a = (alpha.clamp(0., 1.) * 255. + 0.5) as u32;
        let force = if opaque { 0xff000000 } else { 0 };
        let (dx, dy) = (dst.x.round() as i32, dst.y.round() as i32);
        let (sx0, sy0) = (src.x.round() as i32, src.y.round() as i32);
        // SAFETY: coordinates are clamped to the buffer, whose extent was checked against the mapping above.
        let at = |x: i32, y: i32| unsafe { (ptr.offset(off + y.clamp(0, bh - 1) as isize * st + x.clamp(0, bw - 1) as isize * 4) as *const u32).read_unaligned() | force };
        for y in r.1..r.3 {
            let fy = y as f32 + 0.5;
            let round = rad > 0. && (fy < clip.y + rad || fy > clip.bottom() - rad);
            let row = (y * c.w) as usize;
            let edge = if round { rad.ceil() as i32 + 1 } else { 0 };
            let (cl, cr) = (clip.x as i32 + edge, clip.right() as i32 - edge);
            let put = |c: &mut Canvas, x: i32, s: u32| {
                let mut s = s;
                if a < 255 { s = scale(s, a) }
                if round && (x < cl || x >= cr) { let k = (0.5 - dist(x as f32 + 0.5, fy, clip, rad)).clamp(0., 1.); if k <= 0. { return } if k < 1. { s = scale(s, (k * 255.) as u32) } }
                let p = &mut c.px[row + x as usize];
                *p = match s >> 24 { 255 => s, 0 => *p, _ => over(*p, s) }
            };
            if unit {
                let sy = y - dy + sy0;
                if sy < 0 || sy >= bh { continue }
                let (x0, x1) = (r.0.max(dx - sx0), r.2.min(dx - sx0 + bw));
                // The straight part of an opaque row is a plain copy; only rounded ends need blending.
                let (m0, m1) = if opaque && a == 255 { if round { (cl.clamp(x0, x1.max(x0)), cr.clamp(x0, x1.max(x0))) } else { (x0, x1) } } else { (x1, x1) };
                let m1 = m1.max(m0);
                if m0 < m1 { unsafe { let to = c.px[row + m0 as usize..row + m1 as usize].as_mut_ptr() as *mut u8; std::ptr::copy_nonoverlapping(ptr.offset(off + sy as isize * st + (m0 - dx + sx0) as isize * 4), to, (m1 - m0) as usize * 4); for p in &mut c.px[row + m0 as usize..row + m1 as usize] { *p |= 0xff000000 } } }
                for x in (x0..m0).chain(m1..x1) { put(c, x, at(x - dx + sx0, sy)) }
            } else {
                // Bilinear, for clients that do not follow the output scale.
                let v = src.y + (fy - dst.y) * ky - 0.5;
                let (y0, fv) = (v.floor() as i32, (v.rem_euclid(1.) * 255.) as u32);
                for x in r.0..r.2 {
                    let u = src.x + (x as f32 + 0.5 - dst.x) * kx - 0.5;
                    let (x0, fu) = (u.floor() as i32, (u.rem_euclid(1.) * 255.) as u32);
                    let m = |y: i32| scale(at(x0, y), 255 - fu) + scale(at(x0 + 1, y), fu);
                    put(c, x, scale(m(y0), 255 - fv) + scale(m(y0 + 1), fv) | force)
                }
            }
        }
    });
}

/// Pointer images drawn once per scale; (image, hotspot).
pub fn cursor(shape: &str, s: f32) -> (Rc<Image>, (i32, i32)) {
    let n = (28. * s).ceil() as i32;
    let mut px = vec![0u32; (n * n) as usize];
    let mut c = Canvas::new(&mut px, n, n, s);
    let (w, k) = (C::rgb(0xffffff), C::rgb(0x1a1416));
    let line = |c: &mut Canvas, p: &[(f32, f32)]| { c.polyline(p, 4.4, k); c.polyline(p, 2., w) };
    let hot = match shape {
        "text" | "vertical-text" => { line(&mut c, &[(10., 4.), (14., 6.), (18., 4.)]); line(&mut c, &[(14., 6.), (14., 22.)]); line(&mut c, &[(10., 24.), (14., 22.), (18., 24.)]); (14., 14.) }
        "ew-resize" | "col-resize" | "e-resize" | "w-resize" => { line(&mut c, &[(4., 14.), (24., 14.)]); line(&mut c, &[(8., 10.), (4., 14.), (8., 18.)]); line(&mut c, &[(20., 10.), (24., 14.), (20., 18.)]); (14., 14.) }
        "ns-resize" | "row-resize" | "n-resize" | "s-resize" => { line(&mut c, &[(14., 4.), (14., 24.)]); line(&mut c, &[(10., 8.), (14., 4.), (18., 8.)]); line(&mut c, &[(10., 20.), (14., 24.), (18., 20.)]); (14., 14.) }
        "nwse-resize" | "se-resize" | "nw-resize" => { line(&mut c, &[(6., 6.), (22., 22.)]); line(&mut c, &[(6., 12.), (6., 6.), (12., 6.)]); line(&mut c, &[(16., 22.), (22., 22.), (22., 16.)]); (14., 14.) }
        "grabbing" | "move" | "all-scroll" => { line(&mut c, &[(14., 4.), (14., 24.)]); line(&mut c, &[(4., 14.), (24., 14.)]); (14., 14.) }
        "pointer" => { let p = [(9., 13.), (9., 4.), (10.5, 2.5), (12., 4.), (12., 10.), (20., 12.), (21., 14.), (19.5, 22.), (11., 22.), (5., 15.), (6., 13.)]; c.polyline(&[&p[..], &p[..1]].concat(), 3.4, k); c.polygon(&p, w); (10.5, 3.) }
        _ => { let p = [(4., 2.), (4., 21.), (8.6, 16.8), (11.8, 24.), (15., 22.6), (11.8, 15.6), (18., 15.2)]; c.polyline(&[&p[..], &p[..1]].concat(), 3., w); c.polygon(&p, k); (3., 1.) }
    };
    (Rc::new(Image { w: n, h: n, px }), ((hot.0 * s) as i32, (hot.1 * s) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_changed_boxes_are_repainted_and_match_a_full_repaint() {
        let it = |x: f32, c: u32| vec![Item::new(1, Kind::Wall), Item::new(2, Kind::Fill { r: Rect::new(10., 10., 50., 50.), rad: 8., c: C::rgb(0x00ff00) }), Item::new(3, Kind::Fill { r: Rect::new(x, 40., 30., 30.), rad: 6., c: C { rgb: c, a: 0.5 } })];
        let fresh = |v: &[Item]| { let mut b = Renderer::new(200, 200); b.render(v); b.px };
        let mut a = Renderer::new(200, 200); a.render(&it(30., 0xff));
        assert!(a.render(&it(30., 0xff)).is_empty(), "no change, no damage");
        let d = a.render(&it(120., 0xff)); assert!(!d.is_empty() && a.last_px < 200 * 200 / 4, "{d:?}"); assert!(a.px == fresh(&it(120., 0xff)), "incremental result differs");
        a.render(&it(120., 0xff0000)); assert!(a.px == fresh(&it(120., 0xff0000)));
        let mut v = it(120., 0xff0000); v.swap(1, 2); a.render(&v); assert!(a.px == fresh(&v), "restacking");
    }
    #[test]
    fn simplify_covers_everything() {
        let v: Vec<IRect> = (0..40).map(|i| (i * 13 % 300, i * 7 % 200, i * 13 % 300 + 10, i * 7 % 200 + 10)).collect();
        let s = simplify(v.clone()); assert!(s.len() <= 10); assert!(v.iter().all(|r| s.iter().any(|q| inside(*r, *q))))
    }
}
#[cfg(test)]
mod bench {
    use super::*;
    /// Not a check: `cargo test --release -p compositor bench -- --nocapture --ignored` prints the cost of an animation frame.
    #[test] #[ignore]
    fn animation_frame() {
        let mut r = Renderer::new(1920, 1080); let mut n = 0;
        let mut go = |name: &str, f: &dyn Fn(f32) -> Vec<Item>| { let t = std::time::Instant::now(); for i in 0..30 { r.all = true; n += r.render(&f(i as f32)).len() } println!("{name:<10}{:>8.2} ms", t.elapsed().as_secs_f32() * 1000. / 30.) };
        let win = |i: f32| Rect::new(8. + i, 8., 940., 1040.);
        go("wall", &|_| vec![Item::new(1, Kind::Wall)]);
        go("shadow", &|i| vec![Item::new(1, Kind::Wall), Item::new(2, Kind::Shadow { r: win(i), rad: 12., blur: 16., a: 0.3 })]);
        go("fill", &|i| vec![Item::new(1, Kind::Wall), Item::new(2, Kind::Fill { r: win(i), rad: 12., c: C::rgb(0xff) })]);
        go("ring", &|i| vec![Item::new(1, Kind::Wall), Item::new(2, Kind::Ring { r: win(i), rad: 12., w: 2., c: C::rgb(0xff) })]);
    }
}
