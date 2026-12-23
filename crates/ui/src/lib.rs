//! Drawing primitives, text, springs and a small Wayland client toolkit shared by the desktop components.
//! Everything is CPU rendering into 0xAARRGGBB premultiplied buffers, which is exactly wl_shm ARGB8888.
pub mod canvas;
#[cfg(feature = "client")]
pub mod client;
pub mod icons;
pub mod image;
pub mod text;
pub use canvas::{Canvas, Rect, C};
pub use text::{text_width, Face};

/// Critically damped-ish spring; frame-rate independent because it integrates in fixed sub-steps.
#[derive(Clone, Copy, Debug)]
pub struct Spring { pub x: f32, pub v: f32, pub to: f32, pub k: f32, pub d: f32 }
impl Spring {
    pub fn new(x: f32) -> Self { Spring { x, v: 0., to: x, k: 420., d: 36. } }
    pub fn snap(&mut self, x: f32) { self.x = x; self.to = x; self.v = 0. }
    pub fn step(&mut self, dt: f32) {
        let mut t = dt.min(0.1);
        while t > 0. { let h = t.min(0.004); self.v += (-self.k * (self.x - self.to) - self.d * self.v) * h; self.x += self.v * h; t -= h }
        if self.done() { self.x = self.to; self.v = 0. }
    }
    pub fn done(&self) -> bool { (self.x - self.to).abs() < 0.002 * (1. + self.to.abs()).min(150.) && self.v.abs() < 0.5 }
}

/// Clickable areas registered while drawing; the last one added wins, like paint order.
pub struct Hits<M>(pub Vec<(Rect, M)>);
impl<M> Default for Hits<M> { fn default() -> Self { Hits(vec![]) } }
impl<M: Clone> Hits<M> {
    pub fn add(&mut self, r: Rect, m: M) { self.0.push((r, m)) }
    pub fn at(&self, x: f32, y: f32) -> Option<(Rect, M)> { self.0.iter().rev().find(|(r, _)| r.has(x, y)).cloned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn spring_settles_without_exploding() { for dt in [0.001, 0.016, 0.1, 5.0] { let mut s = Spring::new(0.); s.to = 1000.; let mut n = 0; while !s.done() { s.step(dt); assert!(s.x < 1200. && s.x > -200.); n += 1; assert!(n < 10_000) } assert_eq!(s.x, 1000.) } }
    #[test] fn rounded_rect_edges() {
        let mut b = vec![0u32; 64 * 64]; let mut c = Canvas::new(&mut b, 64, 64, 1.); c.rrect(Rect::new(8., 8., 48., 48.), 12., C::rgb(0xffffff));
        assert_eq!(b[32 * 64 + 32], 0xffffffff); assert_eq!(b[8 * 64 + 8], 0, "corner is cut"); assert_eq!(b[8 * 64 + 32], 0xffffffff); assert_eq!(b[7 * 64 + 32], 0); assert_eq!(b[55 * 64 + 55], 0); let a = b[9 * 64 + 16] >> 24; assert!(a > 0);
    }
    #[test] fn drawing_out_of_bounds_is_clipped() { let mut b = vec![0u32; 16 * 16]; let mut c = Canvas::new(&mut b, 16, 16, 1.5); for r in [Rect::new(-50., -50., 500., 500.), Rect::new(12., 12., 9., 9.), Rect::new(3., 3., -4., 2.)] { c.rrect(r, 9., C::rgb(0xff0000)); c.stroke(r, 4., 2., C::rgb(0xff)); c.shadow(r, 4., 9., 0.4) } }
    #[test] fn solid_blend_is_exact() { assert_eq!(canvas::over(0xff112233, 0xffaabbcc), 0xffaabbcc); assert_eq!(canvas::over(0xff112233, 0), 0xff112233) }
}
