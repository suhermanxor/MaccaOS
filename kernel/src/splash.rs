use crate::console::{Rgb, MINT, WHITE};
use crate::{input, timer};
use bootloader_api::info::{FrameBufferInfo, PixelFormat};
use core::sync::atomic::{AtomicUsize, Ordering};
use noto_sans_mono_bitmap::{get_raster, get_raster_width, FontWeight, RasterHeight};

pub static LOGO: &[u8] = include_bytes!("../assets/logo.raw");
pub const LOGO_W: usize = 400;
pub const LOGO_H: usize = 400;

struct Screen<'a> {
    buf: &'a mut [u8],
    info: FrameBufferInfo,
}

impl<'a> Screen<'a> {
    fn put(&mut self, x: usize, y: usize, c: Rgb) {
        if x >= self.info.width || y >= self.info.height {
            return;
        }
        let d = (y * self.info.stride + x) * self.info.bytes_per_pixel;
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

    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, c);
            }
        }
    }

    /// brightness 0..=255 untuk efek fade
    fn draw_logo(&mut self, x0: usize, y0: usize, brightness: u16) {
        for y in 0..LOGO_H {
            for x in 0..LOGO_W {
                let s = (y * LOGO_W + x) * 3;
                let c = (
                    (LOGO[s] as u16 * brightness / 255) as u8,
                    (LOGO[s + 1] as u16 * brightness / 255) as u8,
                    (LOGO[s + 2] as u16 * brightness / 255) as u8,
                );
                self.put(x0 + x, y0 + y, c);
            }
        }
    }

    fn draw_text_centered(&mut self, y: usize, text: &str, c: Rgb) {
        let cw = get_raster_width(FontWeight::Regular, RasterHeight::Size16);
        let x = self.info.width.saturating_sub(text.len() * cw) / 2;
        for (i, ch) in text.chars().enumerate() {
            let Some(glyph) = get_raster(ch, FontWeight::Regular, RasterHeight::Size16) else {
                continue;
            };
            for (gy, row) in glyph.raster().iter().enumerate() {
                for (gx, &v) in row.iter().enumerate() {
                    let v = v as u16;
                    self.put(
                        x + i * cw + gx,
                        y + gy,
                        (
                            (c.0 as u16 * v / 255) as u8,
                            (c.1 as u16 * v / 255) as u8,
                            (c.2 as u16 * v / 255) as u8,
                        ),
                    );
                }
            }
        }
    }

    fn draw_progress(&mut self, x: usize, y: usize, w: usize, percent: usize) {
        self.fill_rect(x, y, w, 4, (20, 40, 35));
        self.fill_rect(x, y, w * percent.min(100) / 100, 4, MINT);
    }
}

const BAR_W: usize = 360;

/// Posisi bar saat ini (0..=100).
static PERCENT: AtomicUsize = AtomicUsize::new(0);

/// Layar boot: hanya logo dan bar loading. Panggil setelah timer dan interrupt aktif.
pub fn start(buf: &mut [u8], info: FrameBufferInfo) {
    let mut scr = Screen { buf, info };
    scr.buf.fill(0);

    let x0 = info.width.saturating_sub(LOGO_W) / 2;
    let y0 = info.height.saturating_sub(LOGO_H) / 2;

    for b in (0..=255u16).step_by(15) {
        scr.draw_logo(x0, y0, b);
        timer::sleep_ms(30);
    }
}

/// Gerakkan bar sampai `target` persen. Panggil di antara tahap inisialisasi.
pub fn progress(buf: &mut [u8], info: FrameBufferInfo, target: usize) {
    let mut scr = Screen { buf, info };
    let x = info.width.saturating_sub(BAR_W) / 2;
    // di bawah logo, tetapi tidak keluar layar pada resolusi kecil
    let y = (info.height.saturating_sub(LOGO_H) / 2 + LOGO_H + 40).min(info.height.saturating_sub(8));
    for p in PERCENT.load(Ordering::Relaxed)..=target.min(100) {
        scr.draw_progress(x, y, BAR_W, p);
        PERCENT.store(p, Ordering::Relaxed);
        timer::sleep_ms(5);
    }
}

/// Tampilkan logo dengan fade-in, tunggu satu tombol ditekan (perintah `logo`).
pub fn show_logo(buf: &mut [u8], info: FrameBufferInfo) {
    let mut scr = Screen { buf, info };
    scr.buf.fill(0);

    let x0 = info.width.saturating_sub(LOGO_W) / 2;
    let y0 = info.height.saturating_sub(LOGO_H) / 2;

    for b in (0..=255u16).step_by(15) {
        scr.draw_logo(x0, y0, b);
        timer::sleep_ms(30);
    }
    scr.draw_text_centered(y0 + LOGO_H + 16, "Tekan tombol apa saja untuk kembali", WHITE);

    while input::pop().is_some() {} // buang sisa ketikan
    while input::pop().is_none() {
        x86_64::instructions::hlt();
    }
}
