use crate::image::Image;
use crate::text::{self, Face};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Rect { x, y, w, h } }
    pub fn has(&self, x: f32, y: f32) -> bool { x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h }
    pub fn inset(&self, d: f32) -> Self { Rect::new(self.x + d, self.y + d, self.w - 2. * d, self.h - 2. * d) }
    pub fn right(&self) -> f32 { self.x + self.w }
    pub fn bottom(&self) -> f32 { self.y + self.h }
    pub fn cx(&self) -> f32 { self.x + self.w / 2. }
    pub fn cy(&self) -> f32 { self.y + self.h / 2. }
}

/// Straight-alpha colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct C { pub rgb: u32, pub a: f32 }
impl C {
    pub const fn rgb(rgb: u32) -> C { C { rgb, a: 1. } }
    pub fn a(self, a: f32) -> C { C { a: self.a * a, ..self } }
    pub fn mix(self, o: C, t: f32) -> C { let f = |s: u32| { let (a, b) = ((self.rgb >> s & 255) as f32, (o.rgb >> s & 255) as f32); ((a + (b - a) * t) as u32) << s }; C { rgb: f(16) | f(8) | f(0), a: self.a + (o.a - self.a) * t } }
    pub fn premul(self) -> u32 { let a = (self.a.clamp(0., 1.) * 255. + 0.5) as u32; scale(0xff000000 | self.rgb, a) }
}

/// Multiply all four channels by m/255.
#[inline(always)]
pub fn scale(p: u32, m: u32) -> u32 {
    let m = m + (m >> 7); // 0..=256
    let rb = ((p & 0x00ff00ff) * m >> 8) & 0x00ff00ff; let ag = ((p >> 8 & 0x00ff00ff) * m) & 0xff00ff00; rb | ag
}
#[inline(always)]
pub fn over(d: u32, s: u32) -> u32 { s.wrapping_add(scale(d, 255 - (s >> 24))) }

pub struct Canvas<'a> { pub px: &'a mut [u32], pub w: i32, pub h: i32, pub s: f32, clip: (i32, i32, i32, i32), /** global opacity */ pub alpha: f32, /** logical translation */ pub ox: f32, pub oy: f32 }
impl<'a> Canvas<'a> {
    /// `w`/`h` are physical pixels; all drawing coordinates are logical and multiplied by `s`.
    pub fn new(px: &'a mut [u32], w: i32, h: i32, s: f32) -> Self { assert!(px.len() >= (w * h) as usize); Canvas { px, w, h, s, clip: (0, 0, w, h), alpha: 1., ox: 0., oy: 0. } }
    pub fn width(&self) -> f32 { self.w as f32 / self.s }
    pub fn height(&self) -> f32 { self.h as f32 / self.s }
    pub fn clear(&mut self, c: C) { self.px.fill(c.premul()) }
    fn dev(&self, r: Rect) -> Rect { Rect::new((r.x + self.ox) * self.s, (r.y + self.oy) * self.s, r.w * self.s, r.h * self.s) }
    /// Restrict drawing to `r` for the duration of `f`.
    pub fn clipped<T>(&mut self, r: Rect, f: impl FnOnce(&mut Self) -> T) -> T {
        let d = self.dev(r); let o = self.clip;
        self.clip = (o.0.max(d.x.round() as i32), o.1.max(d.y.round() as i32), o.2.min(d.right().round() as i32), o.3.min(d.bottom().round() as i32));
        let t = f(self); self.clip = o; t
    }
    /// Restrict all drawing to a device-pixel box (x0, y0, x1, y1).
    pub fn clip_dev(&mut self, c: (i32, i32, i32, i32)) { self.clip = (c.0.max(0), c.1.max(0), c.2.min(self.w), c.3.min(self.h)) }
    pub fn clip_box(&self) -> (i32, i32, i32, i32) { self.clip }
    #[inline] fn row(&mut self, y: i32, x0: i32, x1: i32) -> Option<&mut [u32]> { let (x0, x1) = (x0.max(self.clip.0), x1.min(self.clip.2)); if y < self.clip.1 || y >= self.clip.3 || x0 >= x1 { return None } let o = (y * self.w) as usize; Some(&mut self.px[o + x0 as usize..o + x1 as usize]) }
    #[inline] pub fn blend_px(&mut self, x: i32, y: i32, src: u32, cov: f32) { if cov <= 0. || x < self.clip.0 || x >= self.clip.2 || y < self.clip.1 || y >= self.clip.3 { return } let p = &mut self.px[(y * self.w + x) as usize]; *p = over(*p, scale(src, (cov.min(1.) * 255. + 0.5) as u32)) }

    pub fn rect(&mut self, r: Rect, c: C) { self.rrect(r, 0., c) }
    pub fn rrect(&mut self, r: Rect, rad: f32, c: C) { let d = self.dev(r); let s = c.a(self.alpha).premul(); let rad = rad * self.s; self.sdf(d, rad, s, |x| (0.5 - x).clamp(0., 1.), true) }
    pub fn stroke(&mut self, r: Rect, rad: f32, width: f32, c: C) { let d = self.dev(r); let s = c.a(self.alpha).premul(); let (rad, w) = (rad * self.s, width * self.s); self.sdf(d, rad, s, move |x| (0.5 - x).clamp(0., 1.) - (0.5 - (x + w)).clamp(0., 1.), false) }
    pub fn circle(&mut self, x: f32, y: f32, r: f32, c: C) { self.rrect(Rect::new(x - r, y - r, 2. * r, 2. * r), r, c) }
    /// Soft drop shadow outside `r`. The middle of `r` is left alone: whatever casts the shadow covers it.
    pub fn shadow(&mut self, r: Rect, rad: f32, blur: f32, a: f32) {
        let o = Rect::new(r.x - blur, r.y - blur, r.w + 2. * blur, r.h + 2. * blur); let (d, i) = (self.dev(o), self.dev(r)); let (rad, b) = (rad * self.s, blur * self.s); let a = a * self.alpha;
        if i.w <= 0. || i.h <= 0. || b <= 0. { return }
        let f = |q: f32| { let t = 1. - q.max(0.) / b; ((if q > b { 0. } else { a * t * t }).min(1.) * 255. + 0.5) as u32 };
        let (x0, x1) = ((d.x as i32).max(self.clip.0), (d.right() as i32).min(self.clip.2)); let m = rad.ceil() + 1.;
        // Between the corners a row (or column) has one distance to the edge.
        let (l, r) = (((i.x + m) as i32).clamp(x0, x1.max(x0)), ((i.right() - m) as i32).clamp(x0, x1.max(x0))); let r = r.max(l);
        let cols: Vec<u32> = (x0..x1).map(|x| { let c = x as f32 + 0.5; f((i.x - c).max(c - i.right())) << 24 }).collect();
        for y in (d.y as i32).max(self.clip.1)..(d.bottom() as i32).min(self.clip.3) {
            let c = y as f32 + 0.5; let row = (y * self.w) as usize; let inner = c > i.y + m && c < i.bottom() - m;
            for (x, k) in (x0..l).chain(r..x1).zip(cols[..(l - x0) as usize].iter().chain(&cols[(r - x0) as usize..])) { let v = if inner { if x as f32 > i.x + m && (x as f32) < i.right() - m { continue } *k } else { f(dist(x as f32 + 0.5, c, i, rad)) << 24 }; if v != 0 { let p = &mut self.px[row + x as usize]; *p = over(*p, v) } }
            if !inner && l < r { let v = f((i.y - c).max(c - i.bottom())) << 24; if v != 0 { for p in &mut self.px[row + l as usize..row + r as usize] { *p = over(*p, v) } } }
        }
    }
    fn sdf(&mut self, d: Rect, rad: f32, src: u32, cov: impl Fn(f32) -> f32, solid: bool) {
        if d.w <= 0. || d.h <= 0. || src == 0 { return } let rad = rad.min(d.w / 2.).min(d.h / 2.);
        let (y0, y1) = ((d.y.floor() as i32).max(self.clip.1), (d.bottom().ceil() as i32).min(self.clip.3)); let (x0, x1) = (d.x.floor() as i32, d.right().ceil() as i32);
        // Only a band near each edge needs per-pixel coverage; the interior of a filled shape is one span.
        let m = rad.max(if solid { 1. } else { 8. * self.s }).ceil() as i32 + 1;
        for y in y0..y1 {
            let fy = y as f32 + 0.5; let mid = fy > d.y + m as f32 && fy < d.bottom() - m as f32; let inner_y = solid && fy >= d.y + 0.5 && fy <= d.bottom() - 0.5;
            let (l, r) = if mid || inner_y { (x0 + m, x1 - m) } else { (x1, x1) };
            for x in x0.max(self.clip.0)..l.min(x1).min(self.clip.2) { self.blend_px(x, y, src, cov(dist(x as f32 + 0.5, fy, d, rad))) }
            if l < r && solid { if let Some(p) = self.row(y, l, r) { if src >> 24 == 255 { p.fill(src) } else { for q in p { *q = over(*q, src) } } } }
            for x in r.max(l.min(x1)).max(self.clip.0)..x1.min(self.clip.2) { self.blend_px(x, y, src, cov(dist(x as f32 + 0.5, fy, d, rad))) }
        }
    }

    /// Draws at a baseline-independent position: `y` is the top of the line box. Returns the advance width.
    pub fn text(&mut self, x: f32, y: f32, t: &str, f: Face, size: f32, c: C) -> f32 {
        let s = c.a(self.alpha).premul(); let px = size * self.s; let (dx, dy) = ((x + self.ox) * self.s, ((y + self.oy) * self.s).round()); let clip = self.clip; let w = self.w;
        let buf = &mut *self.px;
        text::layout(t, f, px, |g, gx, asc| {
            let (bx, by) = ((dx + gx).floor() as i32 + g.left, dy as i32 + asc + g.top);
            for r in 0..g.h { let yy = by + r; if yy < clip.1 || yy >= clip.3 { continue } let o = (yy * w) as usize;
                for q in 0..g.w { let xx = bx + q; let cv = g.cov[(r * g.w + q) as usize]; if cv == 0 || xx < clip.0 || xx >= clip.2 { continue } let p = &mut buf[o + xx as usize]; *p = over(*p, scale(s, cv as u32)) } }
        }) / self.s
    }
    pub fn text_center(&mut self, r: Rect, t: &str, f: Face, size: f32, c: C) { let w = text::text_width(t, f, size); self.text(r.x + (r.w - w) / 2., r.y + (r.h - text::line_height(f, size)) / 2., t, f, size, c); }
    /// Vertically centred in `r`, cut with an ellipsis when it does not fit.
    pub fn label(&mut self, r: Rect, t: &str, f: Face, size: f32, c: C) -> f32 {
        let y = r.y + (r.h - text::line_height(f, size)) / 2.; if text::text_width(t, f, size) <= r.w { return self.text(r.x, y, t, f, size, c) }
        let e = text::text_width("…", f, size); let mut w = 0.; let mut o = String::new(); for ch in t.chars() { let q = text::text_width(ch.encode_utf8(&mut [0; 4]), f, size); if w + q + e > r.w { break } w += q; o.push(ch) } o.push('…'); self.text(r.x, y, &o, f, size, c)
    }
    /// Material symbol centred on (cx, cy).
    pub fn icon(&mut self, cx: f32, cy: f32, i: char, size: f32, c: C) { self.text_center(Rect::new(cx - size, cy - size, 2. * size, 2. * size), i.encode_utf8(&mut [0; 4]), Face::Icons, size, c) }

    /// `im` must already have the physical size of `r`; it is cropped, never scaled.
    pub fn image(&mut self, r: Rect, im: &Image, rad: f32) {
        let d = self.dev(r); let (x0, y0) = (d.x.round() as i32, d.y.round() as i32); let rad = rad * self.s; let a = (self.alpha.clamp(0., 1.) * 255.) as u32;
        for y in 0..im.h.min(d.h.round() as i32) { let yy = y0 + y; if yy < self.clip.1 || yy >= self.clip.3 { continue } for x in 0..im.w.min(d.w.round() as i32) { let xx = x0 + x; if xx < self.clip.0 || xx >= self.clip.2 { continue }
            let cv = if (y as f32) < rad || (y as f32) > d.h - rad { (0.5 - dist(xx as f32 + 0.5, yy as f32 + 0.5, d, rad)).clamp(0., 1.) } else { 1. }; let p = &mut self.px[(yy * self.w + xx) as usize]; *p = over(*p, scale(im.px[(y * im.w + x) as usize], (cv * a as f32) as u32)) } }
    }
    fn skia(&mut self, f: impl FnOnce(&mut tiny_skia::PixmapMut, tiny_skia::Transform)) { let t = tiny_skia::Transform::from_translate(self.ox, self.oy).post_scale(self.s, self.s); let (w, h) = (self.w as u32, self.h as u32); let b = unsafe { std::slice::from_raw_parts_mut(self.px.as_mut_ptr() as *mut u8, (w * h * 4) as usize) }; if let Some(mut p) = tiny_skia::PixmapMut::from_bytes(b, w, h) { f(&mut p, t) } }
    /// tiny-skia writes RGBA bytes while our words are BGRA, so red and blue are swapped on the way in.
    fn paint(&self, c: C) -> tiny_skia::Paint<'static> { let mut p = tiny_skia::Paint::default(); p.set_color_rgba8(c.rgb as u8, (c.rgb >> 8) as u8, (c.rgb >> 16) as u8, (c.a * self.alpha * 255.) as u8); p.anti_alias = true; p }
    pub fn polygon(&mut self, pts: &[(f32, f32)], c: C) { let p = self.paint(c); if let Some(path) = path(pts, true) { self.skia(|m, t| m.fill_path(&path, &p, tiny_skia::FillRule::Winding, t, None)) } }
    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, c: C) { let p = self.paint(c); if let Some(path) = path(pts, false) { let s = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() }; self.skia(|m, t| m.stroke_path(&path, &p, &s, t, None)) } }
    /// Gauge arc, clockwise from 12 o'clock; `f` in 0..=1.
    pub fn arc(&mut self, x: f32, y: f32, r: f32, f: f32, width: f32, c: C) { let n = (48. * f.clamp(0., 1.)) as usize; if n < 1 { return } let v: Vec<_> = (0..=n).map(|i| { let a = f * std::f32::consts::TAU * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2; (x + r * a.cos(), y + r * a.sin()) }).collect(); self.polyline(&v, width, c) }
    /// Filled history graph; values in 0..=1, newest last.
    pub fn graph(&mut self, r: Rect, v: &[f32], n: usize, c: C) { if v.len() < 2 { return } let st = r.w / (n.max(2) - 1) as f32; let x0 = r.right() - st * (v.len() - 1) as f32; let mut p: Vec<_> = v.iter().enumerate().map(|(i, q)| (x0 + st * i as f32, r.bottom() - q.clamp(0.02, 1.) * r.h)).collect(); let l = p.clone(); p.push((r.right(), r.bottom())); p.push((x0, r.bottom())); self.polygon(&p, c.a(0.22)); self.polyline(&l, 1.6, c) }
}
fn path(p: &[(f32, f32)], close: bool) -> Option<tiny_skia::Path> { let mut b = tiny_skia::PathBuilder::new(); b.move_to(p.first()?.0, p.first()?.1); for q in &p[1..] { b.line_to(q.0, q.1) } if close { b.close() } b.finish() }
/// Signed distance to a rounded rectangle.
#[inline(always)]
pub fn dist(x: f32, y: f32, r: Rect, rad: f32) -> f32 { let qx = (x - r.x - r.w / 2.).abs() - r.w / 2. + rad; let qy = (y - r.y - r.h / 2.).abs() - r.h / 2. + rad; let (ax, ay) = (qx.max(0.), qy.max(0.)); (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.) - rad }
