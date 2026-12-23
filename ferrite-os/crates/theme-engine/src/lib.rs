//! Wallpaper -> semantic colour tokens, in OKLCH. Pure functions; the daemon in main.rs only adds IPC.
use common_ipc::{Mode, Theme};
use std::path::Path;

pub struct Image { pub w: usize, pub h: usize, pub rgb: Vec<u8> }
pub fn load_image(p: &Path) -> Result<Image, String> {
    let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut d = jpeg_decoder::Decoder::new(&b[..]); let px = d.decode().map_err(|e| e.to_string())?; let i = d.info().ok_or("no jpeg info")?;
        let rgb = match i.pixel_format { jpeg_decoder::PixelFormat::RGB24 => px, jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|v| [*v; 3]).collect(), f => return Err(format!("unsupported JPEG format {f:?}")) };
        return Ok(Image { w: i.width as usize, h: i.height as usize, rgb });
    }
    if b.starts_with(b"\x89PNG") {
        let mut d = png::Decoder::new(std::io::Cursor::new(&b)); d.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = d.read_info().map_err(|e| e.to_string())?; let mut buf = vec![0; r.output_buffer_size().ok_or("image too large")?]; let i = r.next_frame(&mut buf).map_err(|e| e.to_string())?; buf.truncate(i.buffer_size());
        let rgb = match i.color_type { png::ColorType::Rgb => buf, png::ColorType::Rgba => buf.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect(), png::ColorType::Grayscale => buf.iter().flat_map(|v| [*v; 3]).collect(), png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|c| [c[0]; 3]).collect(), c => return Err(format!("unsupported PNG colour type {c:?}")) };
        return Ok(Image { w: i.width as usize, h: i.height as usize, rgb });
    }
    Err("unsupported image format (JPEG and PNG only)".into())
}

fn lin(c: f32) -> f32 { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } }
fn gam(c: f32) -> f32 { if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 } }
pub fn rgb_to_oklab(rgb: u32) -> [f32; 3] {
    let [r, g, b] = [16, 8, 0].map(|s| lin((rgb >> s & 255) as f32 / 255.));
    let l = (0.41222146 * r + 0.53633255 * g + 0.051445995 * b).cbrt(); let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt(); let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s]
}
fn oklab_to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let x = (l + 0.39633778 * a + 0.21580376 * b).powi(3); let y = (l - 0.105561346 * a - 0.06385417 * b).powi(3); let z = (l - 0.08948418 * a - 1.2914855 * b).powi(3);
    [4.0767417 * x - 3.3077116 * y + 0.23096994 * z, -1.268438 * x + 2.6097574 * y - 0.34131938 * z, -0.0041960863 * x - 0.7034186 * y + 1.7076147 * z]
}
/// OKLCH to sRGB, reducing chroma (never hue or lightness) until the colour is displayable.
pub fn oklch(l: f32, c: f32, h: f32) -> u32 {
    let try_c = |c: f32| oklab_to_linear([l, c * h.cos(), c * h.sin()]); let ok = |v: [f32; 3]| v.iter().all(|x| (-0.0005..=1.0005).contains(x));
    let (mut lo, mut hi) = (0., c); let v = if ok(try_c(c)) { try_c(c) } else { for _ in 0..12 { let m = (lo + hi) / 2.; if ok(try_c(m)) { lo = m } else { hi = m } } try_c(lo) };
    v.iter().fold(0, |a, x| a << 8 | (gam(x.clamp(0., 1.)) * 255. + 0.5) as u32)
}
pub fn luminance(c: u32) -> f32 { let [r, g, b] = [16, 8, 0].map(|s| lin((c >> s & 255) as f32 / 255.)); 0.2126 * r + 0.7152 * g + 0.0722 * b }
/// WCAG 2 contrast ratio.
pub fn contrast(a: u32, b: u32) -> f32 { let (a, b) = (luminance(a), luminance(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) }
/// A tone of (c, h) that reaches `ratio` against every background, moving lightness away from them as needed.
fn on(bgs: &[u32], l: f32, c: f32, h: f32, ratio: f32) -> u32 {
    let up = bgs.iter().map(|b| rgb_to_oklab(*b)[0]).sum::<f32>() / (bgs.len() as f32) < 0.6; let mut l = l;
    loop { let x = oklch(l, c, h); if bgs.iter().all(|b| contrast(x, *b) >= ratio) || !(0.0..=1.0).contains(&l) { return if (0.0..=1.0).contains(&l) { x } else if up { 0xFFFFFF } else { 0 } } l += if up { 0.01 } else { -0.01 } }
}

pub struct Extracted { pub primary: (f32, f32), pub accent: (f32, f32), pub lightness: f32 }
/// Dominant and contrasting hues: k-means in OKLab over a downsampled image, scored by chroma and coverage.
pub fn extract(img: &Image) -> Extracted {
    let step = ((img.w * img.h) as f32 / 6000.).sqrt().max(1.) as usize; let mut px = vec![];
    for y in (0..img.h).step_by(step) { for x in (0..img.w).step_by(step) { let i = (y * img.w + x) * 3; px.push(rgb_to_oklab((img.rgb[i] as u32) << 16 | (img.rgb[i + 1] as u32) << 8 | img.rgb[i + 2] as u32)) } }
    let lightness = px.iter().map(|p| p[0]).sum::<f32>() / px.len().max(1) as f32;
    const K: usize = 8; let mut cen: Vec<[f32; 3]> = vec![px.first().copied().unwrap_or([0.5, 0., 0.])];
    let d2 = |a: &[f32; 3], b: &[f32; 3]| (a[0] - b[0]).powi(2) * 0.5 + (a[1] - b[1]).powi(2) * 4. + (a[2] - b[2]).powi(2) * 4.;
    // Deterministic farthest-point seeding: the same wallpaper always gives the same theme.
    while cen.len() < K { let f = px.iter().max_by(|a, b| { let m = |p: &[f32; 3]| cen.iter().map(|c| d2(p, c)).fold(f32::MAX, f32::min); m(a).total_cmp(&m(b)) }).copied().unwrap_or([0.5, 0., 0.]); cen.push(f) }
    let mut n = [0usize; K];
    for _ in 0..10 {
        let mut s = [[0f32; 3]; K]; n = [0; K];
        for p in &px { let k = (0..K).min_by(|a, b| d2(p, &cen[*a]).total_cmp(&d2(p, &cen[*b]))).unwrap_or(0); n[k] += 1; for j in 0..3 { s[k][j] += p[j] } }
        for k in 0..K { if n[k] > 0 { for j in 0..3 { cen[k][j] = s[k][j] / n[k] as f32 } } }
    }
    let info: Vec<(f32, f32, f32)> = (0..K).filter(|k| n[*k] > 0).map(|k| { let c = cen[k]; let ch = c[1].hypot(c[2]); (c[2].atan2(c[1]), ch, ch.min(0.18) * (n[k] as f32 / px.len() as f32).powf(0.35) * (1. - (c[0] - 0.62).abs() * 0.8)) }).collect();
    let best = info.iter().copied().max_by(|a, b| a.2.total_cmp(&b.2)).unwrap_or((0.8, 0.0, 0.));
    let gap = |a: f32, b: f32| { let d = (a - b).rem_euclid(std::f32::consts::TAU); d.min(std::f32::consts::TAU - d) };
    let second = info.iter().copied().filter(|c| gap(c.0, best.0) > 0.7 && c.1 > 0.025).max_by(|a, b| a.2.total_cmp(&b.2)).unwrap_or((best.0 + 1.05, best.1 * 0.9, 0.));
    Extracted { primary: (best.0, best.1), accent: (second.0, second.1), lightness }
}

pub fn build(e: &Extracted, wallpaper: &str, mode: Mode) -> Theme {
    let dark = match mode { Mode::Dark => true, Mode::Light => false, Mode::Auto => e.lightness < 0.62 };
    let (h, c0) = e.primary; let mono = c0 < 0.02;
    let c = if mono { 0.012 } else { c0.clamp(0.075, 0.15) }; let (ah, ac) = (e.accent.0, e.accent.1.clamp(0.07, 0.14));
    let nc = if mono { 0.004 } else { 0.016 }; // neutrals keep a hint of the source hue
    let (s, sc, sh) = if dark { (oklch(0.185, nc, h), oklch(0.235, nc * 1.2, h), oklch(0.295, nc * 1.4, h)) } else { (oklch(0.975, nc * 0.5, h), oklch(0.945, nc * 0.8, h), oklch(0.90, nc, h)) };
    let bg = [s, sc, sh]; let t = |d: f32, l: f32| if dark { d } else { l };
    let primary = on(&bg, t(0.80, 0.50), c, h, 4.5); let pc = oklch(t(0.40, 0.88), c * 0.8, h); let sec = on(&bg, t(0.78, 0.50), c * 0.45, h, 4.5); let sec_c = oklch(t(0.34, 0.90), c * 0.35, h);
    let accent = on(&bg, t(0.80, 0.52), ac, ah, 4.5); let error = on(&bg, t(0.75, 0.52), 0.15, 0.45, 4.5);
    let deg = |d: f32| d.to_radians(); let term = |hh: f32, cc: f32, up: f32| on(&[s], t(0.72, 0.50) + up * t(0.09, -0.06), cc, deg(hh), 4.5);
    let mut ansi = [0; 16];
    for (i, (hh, cc)) in [(25., 0.13), (145., 0.12), (90., 0.11), (255., 0.11), (325., 0.11), (200., 0.09)].into_iter().enumerate() { ansi[i + 1] = term(hh, cc, 0.); ansi[i + 9] = term(hh, cc, 1.) }
    ansi[0] = sh; ansi[8] = on(&[s], t(0.55, 0.60), nc, h, 3.0); ansi[7] = on(&[s], t(0.86, 0.35), nc, h, 4.5); ansi[15] = on(&[s], t(0.96, 0.22), nc * 0.5, h, 7.0);
    Theme {
        wallpaper: wallpaper.into(), mode, dark, generated_us: 0, surface: s, surface_container: sc, surface_high: sh, outline: oklch(t(0.42, 0.78), nc * 1.2, h),
        on_surface: on(&bg, t(0.93, 0.24), nc * 0.6, h, 7.0), on_surface_dim: on(&bg, t(0.74, 0.45), nc, h, 4.5),
        primary, on_primary: on(&[primary], t(0.25, 0.99), c * 0.4, h, 4.5), primary_container: pc, on_primary_container: on(&[pc], t(0.92, 0.28), c * 0.4, h, 4.5),
        secondary: sec, secondary_container: sec_c, on_secondary_container: on(&[sec_c], t(0.92, 0.28), c * 0.3, h, 4.5), accent, error, on_error: on(&[error], t(0.2, 0.99), 0.03, 0.45, 4.5), ansi,
    }
}
pub fn generate(wallpaper: &str, mode: Mode) -> Result<Theme, String> { let img = load_image(Path::new(wallpaper))?; let t0 = std::time::Instant::now(); let mut t = build(&extract(&img), wallpaper, mode); t.generated_us = t0.elapsed().as_micros() as u64; Ok(t) }
/// Used until the daemon answers, and if a wallpaper cannot be read.
pub fn fallback() -> Theme { build(&Extracted { primary: (0.75, 0.11), accent: (5.5, 0.1), lightness: 0.3 }, "", Mode::Auto) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn oklab_roundtrip() { for c in [0x000000, 0xFFFFFF, 0xFF0000, 0x3366CC, 0x808080u32] { let [l, a, b] = rgb_to_oklab(c); let r = oklch(l, a.hypot(b), b.atan2(a)); for s in [0, 8, 16] { assert!(((r >> s & 255) as i32 - (c >> s & 255) as i32).abs() <= 1, "{c:06x} {r:06x}") } } }
    #[test] fn every_palette_meets_wcag_aa() {
        for i in 0..72 { for ch in [0., 0.03, 0.1, 0.25] { for m in [Mode::Dark, Mode::Light] {
            let t = build(&Extracted { primary: (i as f32 / 72. * std::f32::consts::TAU, ch), accent: (i as f32 / 20., ch), lightness: 0.5 }, "", m);
            for bg in [t.surface, t.surface_container, t.surface_high] { for fg in [t.on_surface, t.on_surface_dim, t.primary, t.secondary, t.accent, t.error] { assert!(contrast(fg, bg) >= 4.5, "hue {i} chroma {ch} {m:?}: {fg:06x} on {bg:06x} = {}", contrast(fg, bg)) } }
            for (f, b) in [(t.on_primary, t.primary), (t.on_primary_container, t.primary_container), (t.on_secondary_container, t.secondary_container), (t.on_error, t.error)] { assert!(contrast(f, b) >= 4.5, "{f:06x} on {b:06x}") }
        } } }
    }
    #[test] fn shipped_wallpapers() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rootfs-overlay/usr/share/wallpapers");
        for (n, dark) in [("magnetite", true), ("verdigris", false), ("hematite", true)] { let t = generate(d.join(format!("{n}.jpg")).to_str().unwrap(), Mode::Auto).unwrap(); println!("{n}: primary {:06x} accent {:06x} surface {:06x} {} us", t.primary, t.accent, t.surface, t.generated_us); assert_eq!(t.dark, dark, "{n}") }
    }
}
