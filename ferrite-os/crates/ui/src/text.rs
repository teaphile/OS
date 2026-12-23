//! Glyph cache and simple left-to-right layout with kerning. No complex shaping: Arabic, Indic scripts etc. are not joined.
use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Face { Regular, Medium, Semi, Bold, Mono, MonoBold, Icons }
const FILES: [&str; 7] = ["Inter-Regular", "Inter-Medium", "Inter-SemiBold", "Inter-Bold", "JetBrainsMono-Regular", "JetBrainsMono-Bold", "MaterialSymbols"];
pub struct Glyph { pub w: i32, pub h: i32, pub left: i32, pub top: i32, pub cov: Vec<u8> }
struct Loaded { f: FontVec, k: f32, adv: HashMap<char, (GlyphId, f32)> }
#[derive(Default)]
struct Cache { fonts: [Option<Rc<RefCell<Loaded>>>; 7], g: HashMap<(Face, GlyphId, u32, u8), Rc<Glyph>> }
thread_local!(static CACHE: RefCell<Cache> = Default::default());

fn load(f: Face) -> Option<Rc<RefCell<Loaded>>> {
    CACHE.with(|c| { let mut c = c.borrow_mut(); let s = &mut c.fonts[f as usize]; if s.is_none() {
        let dir = std::env::var("OS_FONTS").unwrap_or("/usr/share/fonts".into()); let b = std::fs::read(format!("{dir}/{}.ttf", FILES[f as usize])).map_err(|e| eprintln!("font {}: {e}", FILES[f as usize])).ok()?; let f = FontVec::try_from_vec(b).ok()?;
        // ab_glyph scales by line height; we want the usual em size.
        let k = f.height_unscaled() / f.units_per_em().unwrap_or(1000.); *s = Some(Rc::new(RefCell::new(Loaded { f, k, adv: HashMap::new() }))) } s.clone() })
}
fn metrics(l: &mut Loaded, ch: char) -> (GlyphId, f32) { if let Some(m) = l.adv.get(&ch) { return *m } let id = l.f.glyph_id(ch); let m = (id, l.f.h_advance_unscaled(id) / l.f.units_per_em().unwrap_or(1000.)); l.adv.insert(ch, m); m }

fn glyph(l: &Loaded, f: Face, id: GlyphId, px: f32, sub: u8) -> Rc<Glyph> {
    let key = (f, id, (px * 8.) as u32, sub);
    if let Some(g) = CACHE.with(|c| c.borrow().g.get(&key).cloned()) { return g }
    let g = l.f.outline_glyph(id.with_scale_and_position(PxScale::from(px * l.k), ab_glyph::point(sub as f32 / 4., 0.))).map(|o| { let b = o.px_bounds(); let (w, h) = (b.width() as i32, b.height() as i32); let mut cov = vec![0u8; (w * h) as usize]; o.draw(|x, y, v| if let Some(p) = cov.get_mut((y as i32 * w + x as i32) as usize) { *p = (v.clamp(0., 1.).powf(0.88) * 255.) as u8 }); Glyph { w, h, left: b.min.x as i32, top: b.min.y as i32, cov } }).unwrap_or(Glyph { w: 0, h: 0, left: 0, top: 0, cov: vec![] });
    let g = Rc::new(g); CACHE.with(|c| { let m = &mut c.borrow_mut().g; if m.len() > 4096 { m.clear() } m.insert(key, g.clone()) }); g
}

/// Calls `draw(glyph, pen x, ascent)` for each glyph; returns the total advance in the units of `px`.
pub fn layout(t: &str, f: Face, px: f32, mut draw: impl FnMut(&Glyph, f32, i32)) -> f32 {
    let Some(l) = load(f) else { return 0. }; let mut l = l.borrow_mut(); let l = &mut *l; let mut x = 0f32; let mut prev = None; let asc = (l.f.as_scaled(PxScale::from(px * l.k)).ascent()).round() as i32; let upm = l.f.units_per_em().unwrap_or(1000.); let mono = matches!(f, Face::Mono | Face::MonoBold);
    for ch in t.chars() {
        let (mut id, mut a) = metrics(l, ch); if id.0 == 0 && ch != ' ' { if ch.is_control() { continue } (id, a) = metrics(l, '·') }
        if let (Some(p), false) = (prev, mono) { x += l.f.kern_unscaled(p, id) / upm * px } prev = Some(id);
        let fx = x.fract(); let sub = if f == Face::Icons || mono { 0 } else { (fx * 4.) as u8 }; let g = glyph(l, f, id, px, sub); if g.w > 0 { draw(&g, x.floor(), asc) } x += a * px;
    } x
}
pub fn text_width(t: &str, f: Face, size: f32) -> f32 {
    let Some(l) = load(f) else { return 0. }; let mut l = l.borrow_mut(); let l = &mut *l; let upm = l.f.units_per_em().unwrap_or(1000.); let mut x = 0.; let mut prev = None;
    for ch in t.chars() { let (id, a) = metrics(l, ch); if let Some(p) = prev { x += l.f.kern_unscaled(p, id) / upm } prev = Some(id); x += a } x * size
}
pub fn line_height(f: Face, size: f32) -> f32 { load(f).map_or(size * 1.2, |l| { let l = l.borrow(); let s = l.f.as_scaled(PxScale::from(size * l.k)); s.ascent() - s.descent() }) }
