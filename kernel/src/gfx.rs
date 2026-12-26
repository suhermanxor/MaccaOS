//! Primitif gambar ke framebuffer atau back buffer (dipakai kursor, mousetest, GUI).

use crate::console::Rgb;
use bootloader_api::info::{FrameBufferInfo, PixelFormat};
use noto_sans_mono_bitmap::{get_raster, get_raster_width, FontWeight, RasterHeight};

/// Lebar satu karakter font (monospace).
pub fn char_w() -> usize {
    get_raster_width(FontWeight::Regular, RasterHeight::Size16)
}

/// Urutan byte satu piksel sesuai format framebuffer.
fn encode(format: PixelFormat, c: Rgb) -> [u8; 4] {
    match format {
        PixelFormat::Rgb => [c.0, c.1, c.2, 0],
        PixelFormat::Bgr => [c.2, c.1, c.0, 0],
        PixelFormat::U8 => [((c.0 as u16 + c.1 as u16 + c.2 as u16) / 3) as u8, 0, 0, 0],
        _ => [0; 4],
    }
}

pub struct Surface<'a> {
    pub buf: &'a mut [u8],
    pub info: FrameBufferInfo,
    /// area gambar yang diizinkan: (x0, y0, x1, y1), x1/y1 eksklusif
    clip: (usize, usize, usize, usize),
}

impl<'a> Surface<'a> {
    pub fn new(buf: &'a mut [u8], info: FrameBufferInfo) -> Self {
        Self { buf, info, clip: (0, 0, info.width, info.height) }
    }

    pub fn width(&self) -> usize {
        self.info.width
    }

    pub fn height(&self) -> usize {
        self.info.height
    }

    /// Batasi semua gambar (put, fill_rect, text) ke persegi ini.
    pub fn set_clip(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        self.clip = (
            x0.min(self.info.width),
            y0.min(self.info.height),
            x1.min(self.info.width),
            y1.min(self.info.height),
        );
    }

    fn offset(&self, x: usize, y: usize) -> usize {
        (y * self.info.stride + x) * self.info.bytes_per_pixel
    }

    fn pixel_bytes(&self, c: Rgb) -> [u8; 4] {
        encode(self.info.pixel_format, c)
    }

    pub fn put(&mut self, x: usize, y: usize, c: Rgb) {
        if x < self.clip.0 || y < self.clip.1 || x >= self.clip.2 || y >= self.clip.3 {
            return;
        }
        let d = self.offset(x, y);
        match self.info.pixel_format {
            PixelFormat::Rgb => {
                self.buf[d] = c.0;
                self.buf[d + 1] = c.1;
                self.buf[d + 2] = c.2;
            }
            PixelFormat::Bgr => {
                self.buf[d] = c.2;
                self.buf[d + 1] = c.1;
                self.buf[d + 2] = c.0;
            }
            PixelFormat::U8 => {
                self.buf[d] = ((c.0 as u16 + c.1 as u16 + c.2 as u16) / 3) as u8;
            }
            _ => {}
        }
    }

    /// Seperti `put`, tapi menerima koordinat bertanda (negatif diabaikan).
    pub fn put_i(&mut self, x: i32, y: i32, c: Rgb) {
        if x >= 0 && y >= 0 {
            self.put(x as usize, y as usize, c);
        }
    }

    /// Salin blok piksel RGB (3 byte per piksel, `stride` byte per baris), dipotong oleh clip.
    pub fn blit_rgb(&mut self, x: i32, y: i32, w: usize, h: usize, rgb: &[u8], stride: usize) {
        let bpp = self.info.bytes_per_pixel;
        let n = bpp.min(4);
        let format = self.info.pixel_format;
        let x0 = (x.max(0) as usize).max(self.clip.0);
        let y0 = (y.max(0) as usize).max(self.clip.1);
        let x1 = ((x + w as i32).max(0) as usize).min(self.clip.2);
        let y1 = ((y + h as i32).max(0) as usize).min(self.clip.3);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for yy in y0..y1 {
            let src = (yy as i32 - y) as usize * stride + (x0 as i32 - x) as usize * 3;
            let d = self.offset(x0, yy);
            let row = &mut self.buf[d..d + (x1 - x0) * bpp];
            for (out, p) in row.chunks_exact_mut(bpp).zip(rgb[src..].chunks_exact(3)) {
                out[..n].copy_from_slice(&encode(format, (p[0], p[1], p[2]))[..n]);
            }
        }
    }

    /// Isi persegi (dipotong oleh clip). Lebih cepat daripada put per piksel.
    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        let x0 = x.max(self.clip.0);
        let y0 = y.max(self.clip.1);
        let x1 = (x + w).min(self.clip.2);
        let y1 = (y + h).min(self.clip.3);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let px = self.pixel_bytes(c);
        let bpp = self.info.bytes_per_pixel.min(4);
        for yy in y0..y1 {
            let d = self.offset(x0, yy);
            let row = &mut self.buf[d..d + (x1 - x0) * self.info.bytes_per_pixel];
            for chunk in row.chunks_exact_mut(self.info.bytes_per_pixel) {
                chunk[..bpp].copy_from_slice(&px[..bpp]);
            }
        }
    }

    /// Baca byte mentah satu piksel (untuk menyimpan latar di bawah kursor).
    pub fn raw(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x as usize >= self.info.width || y as usize >= self.info.height {
            return None;
        }
        let d = self.offset(x as usize, y as usize);
        let n = self.info.bytes_per_pixel.min(4);
        let mut out = [0u8; 4];
        out[..n].copy_from_slice(&self.buf[d..d + n]);
        Some(out)
    }

    pub fn set_raw(&mut self, x: i32, y: i32, raw: [u8; 4]) {
        if x < 0 || y < 0 || x as usize >= self.info.width || y as usize >= self.info.height {
            return;
        }
        let d = self.offset(x as usize, y as usize);
        let n = self.info.bytes_per_pixel.min(4);
        self.buf[d..d + n].copy_from_slice(&raw[..n]);
    }

    /// Apakah persegi ini menyentuh area clip? (untuk melewati gambar yang tidak perlu)
    pub fn visible(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        x < self.clip.2 as i32 && y < self.clip.3 as i32 && x + w > self.clip.0 as i32 && y + h > self.clip.1 as i32
    }

    /// `fill_rect` dengan koordinat bertanda (bagian negatif dipotong).
    pub fn fill_i(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgb) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = (x + w, y + h);
        if x1 <= x0 || y1 <= y0 || !self.visible(x0, y0, x1 - x0, y1 - y0) {
            return;
        }
        self.fill_rect(x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize, c);
    }

    /// `text` dengan koordinat bertanda; karakter yang berada di luar layar dilewati.
    pub fn text_i(&mut self, x: i32, y: i32, t: &str, fg: Rgb, bg: Rgb) {
        self.text_weight_i(x, y, t, fg, bg, FontWeight::Regular);
    }

    pub fn text_bold_i(&mut self, x: i32, y: i32, t: &str, fg: Rgb, bg: Rgb) {
        self.text_weight_i(x, y, t, fg, bg, FontWeight::Bold);
    }

    fn text_weight_i(&mut self, x: i32, y: i32, t: &str, fg: Rgb, bg: Rgb, weight: FontWeight) {
        let cw = char_w() as i32;
        if y < 0 || !self.visible(x, y, t.chars().count() as i32 * cw, 16) {
            return;
        }
        for (i, ch) in t.chars().enumerate() {
            let cx = x + i as i32 * cw;
            if cx < 0 || !self.visible(cx, y, cw, 16) {
                continue;
            }
            let mut b = [0u8; 4];
            let st = ch.encode_utf8(&mut b);
            self.text_weight(cx as usize, y as usize, st, fg, bg, weight);
        }
    }

    /// Teks dengan warna latar `bg` (anti-aliasing dicampur ke `bg`).
    pub fn text(&mut self, x: usize, y: usize, s: &str, fg: Rgb, bg: Rgb) {
        self.text_weight(x, y, s, fg, bg, FontWeight::Regular);
    }

    fn text_weight(&mut self, x: usize, y: usize, s: &str, fg: Rgb, bg: Rgb, weight: FontWeight) {
        let cw = char_w();
        for (i, ch) in s.chars().enumerate() {
            let Some(g) = get_raster(ch, weight, RasterHeight::Size16) else {
                continue;
            };
            for (gy, row) in g.raster().iter().enumerate() {
                for (gx, &v) in row.iter().enumerate() {
                    let v = v as u16;
                    let mix = |f: u8, b: u8| ((f as u16 * v + b as u16 * (255 - v)) / 255) as u8;
                    self.put(
                        x + i * cw + gx,
                        y + gy,
                        (mix(fg.0, bg.0), mix(fg.1, bg.1), mix(fg.2, bg.2)),
                    );
                }
            }
        }
    }
}
