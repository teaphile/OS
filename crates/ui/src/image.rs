//! Wallpaper/preview loading (JPEG, PNG) and cover-scaling with an area filter.
use std::path::Path;
#[derive(Clone, Default)]
pub struct Image { pub w: i32, pub h: i32, pub px: Vec<u32> }
impl Image {
    pub fn load(p: impl AsRef<Path>) -> Result<Image, String> {
        let b = std::fs::read(p.as_ref()).map_err(|e| e.to_string())?; let rgb = |w: usize, h: usize, d: &[u8], n: usize| { if w * h > 100_000_000 || d.len() < w * h * n { return Err("bad image".to_string()) } Ok(Image { w: w as i32, h: h as i32, px: d.chunks_exact(n).take(w * h).map(|c| match n { 1 | 2 => 0xff000000 | c[0] as u32 * 0x10101, 4 => crate::canvas::scale(0xff000000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32, c[3] as u32), _ => 0xff000000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32 }).collect() }) };
        if b.starts_with(&[0xff, 0xd8]) { let mut d = jpeg_decoder::Decoder::new(&b[..]); let v = d.decode().map_err(|e| e.to_string())?; let i = d.info().ok_or("no info")?; rgb(i.width.into(), i.height.into(), &v, match i.pixel_format { jpeg_decoder::PixelFormat::L8 => 1, jpeg_decoder::PixelFormat::RGB24 => 3, _ => return Err("unsupported JPEG colour format".into()) }) }
        else { let mut d = png::Decoder::new(std::io::Cursor::new(&b[..])); d.set_transformations(png::Transformations::normalize_to_color8()); let mut r = d.read_info().map_err(|e| e.to_string())?; let mut v = vec![0; r.output_buffer_size().ok_or("too large")?]; let i = r.next_frame(&mut v).map_err(|e| e.to_string())?; rgb(i.width as usize, i.height as usize, &v, i.color_type.samples()) }
    }
    /// Scale to fill w x h, cropping the overflow evenly.
    pub fn cover(&self, w: i32, h: i32) -> Image {
        if (self.w, self.h) == (w, h) || self.w < 1 || self.h < 1 || w < 1 || h < 1 { return self.clone() }
        let k = (self.w as f32 / w as f32).min(self.h as f32 / h as f32); let (ox, oy) = ((self.w as f32 - w as f32 * k) / 2., (self.h as f32 - h as f32 * k) / 2.); let mut px = Vec::with_capacity((w * h) as usize);
        let n = (k.ceil() as i32).clamp(2, 6); // samples per axis
        for y in 0..h { for x in 0..w { let mut s = [0f32; 3]; for j in 0..n { for i in 0..n {
            let fx = (ox + (x as f32 + (i as f32 + 0.5) / n as f32) * k - 0.5).clamp(0., self.w as f32 - 1.); let fy = (oy + (y as f32 + (j as f32 + 0.5) / n as f32) * k - 0.5).clamp(0., self.h as f32 - 1.);
            let p = if k > 1. { self.px[fy as usize * self.w as usize + fx as usize] } else { self.lerp(fx, fy) }; s[0] += (p >> 16 & 255) as f32; s[1] += (p >> 8 & 255) as f32; s[2] += (p & 255) as f32 } }
            let m = (n * n) as f32; px.push(0xff000000 | ((s[0] / m) as u32) << 16 | ((s[1] / m) as u32) << 8 | (s[2] / m) as u32) } }
        Image { w, h, px }
    }
    fn lerp(&self, x: f32, y: f32) -> u32 { let (x0, y0) = (x as usize, y as usize); let (x1, y1) = ((x0 + 1).min(self.w as usize - 1), (y0 + 1).min(self.h as usize - 1)); let (a, b) = (((x.fract()) * 255.) as u32, ((y.fract()) * 255.) as u32); let w = self.w as usize; use crate::canvas::scale as s; let r = |y: usize| s(self.px[y * w + x0], 255 - a) + s(self.px[y * w + x1], a); s(r(y0), 255 - b) + s(r(y1), b) }
    /// Three box blurs, good enough for lock screen backdrops.
    pub fn blur(&mut self, r: i32) { for _ in 0..3 { self.boxh(r); self.transpose(); self.boxh(r); self.transpose() } }
    fn boxh(&mut self, r: i32) { let w = self.w as usize; let n = (2 * r + 1) as u32; for row in self.px.chunks_exact_mut(w) { let src = row.to_vec(); let at = |i: i32| src[i.clamp(0, w as i32 - 1) as usize]; let mut s = [0u32; 3]; let f = |p: u32, k: usize| p >> (16 - 8 * k) & 255; for i in -r..=r { for (k, v) in s.iter_mut().enumerate() { *v += f(at(i), k) } } for x in 0..w as i32 { row[x as usize] = 0xff000000 | (s[0] / n) << 16 | (s[1] / n) << 8 | (s[2] / n); let (a, b) = (at(x + r + 1), at(x - r)); for (k, v) in s.iter_mut().enumerate() { *v = *v + f(a, k) - f(b, k) } } } }
    fn transpose(&mut self) { let (w, h) = (self.w as usize, self.h as usize); let mut o = vec![0; w * h]; for y in 0..h { for x in 0..w { o[x * h + y] = self.px[y * w + x] } } self.px = o; std::mem::swap(&mut self.w, &mut self.h) }
    pub fn save_png(p: impl AsRef<Path>, w: i32, h: i32, px: &[u32]) -> Result<(), String> { let mut o = vec![]; { let mut e = png::Encoder::new(&mut o, w as u32, h as u32); e.set_color(png::ColorType::Rgb); e.set_compression(png::Compression::Fast); let d: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect(); e.write_header().and_then(|mut w| w.write_image_data(&d)).map_err(|e| e.to_string())? } std::fs::write(p, o).map_err(|e| e.to_string()) }
}
