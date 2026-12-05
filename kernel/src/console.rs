use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bootloader_api::info::{FrameBufferInfo, PixelFormat};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU32, Ordering};
use noto_sans_mono_bitmap::{get_raster, get_raster_width, FontWeight, RasterHeight};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

// Macro HARUS didefinisikan sebelum dipakai di file ini (status() di bawah).
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}

pub type Rgb = (u8, u8, u8);

pub const MINT: Rgb = (110, 210, 175);
pub const WHITE: Rgb = (230, 235, 235);
pub const RED: Rgb = (240, 100, 100);
pub const GRAY: Rgb = (130, 140, 140);

const MARGIN: usize = 8;
const FONT_H: usize = 16; // harus sama dengan RasterHeight::Size16
const LINE_H: usize = FONT_H + 2;
/// Jumlah baris riwayat yang disimpan di atas layar.
const SCROLLBACK: usize = 1000;

// ---------- Sel teks: 1 u32 = [karakter ASCII:8][R:8][G:8][B:8] ----------

const fn pack(c: Rgb) -> u32 {
    ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32
}

fn unpack(v: u32) -> Rgb {
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn make_cell(ch: u8, c: Rgb) -> u32 {
    ((ch as u32) << 24) | pack(c)
}

struct Saved {
    cells: Vec<u32>,
    cx: usize,
    cy: usize,
}

pub struct Console {
    buf: &'static mut [u8],
    info: FrameBufferInfo,
    cw: usize,       // lebar satu karakter (monospace)
    cols: usize,
    rows: usize,     // baris layar yang terlihat
    cap: usize,      // rows + SCROLLBACK (ukuran ring)
    cells: Vec<u32>, // ring of lines, tiap baris `cols` sel
    top: usize,      // indeks ring untuk baris layar paling atas
    sb_len: usize,   // jumlah baris riwayat yang valid
    view_off: usize, // 0 = layar live, >0 = sedang scroll ke atas
    cx: usize,
    cy: usize,
    color: Rgb,
    alt: Option<Saved>, // layar tersimpan saat editor aktif
}

static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);
/// Kalau terisi, print!/println! masuk ke sini (bukan ke layar). Dipakai jendela Terminal.
static CAPTURE: Mutex<Option<String>> = Mutex::new(None);

impl Console {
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

    fn live_line(&self, row: usize) -> usize {
        (self.top + row) % self.cap
    }

    /// Gambar satu karakter di sel (col, row) langsung ke framebuffer.
    fn draw_glyph(&mut self, col: usize, row: usize, ch: u8, color: Rgb) {
        let x0 = MARGIN + col * self.cw;
        let y0 = MARGIN + row * LINE_H;
        for yy in 0..LINE_H {
            for xx in 0..self.cw {
                self.put(x0 + xx, y0 + yy, (0, 0, 0));
            }
        }
        if ch <= b' ' {
            return;
        }
        let glyph = get_raster(ch as char, FontWeight::Regular, RasterHeight::Size16)
            .or_else(|| get_raster('?', FontWeight::Regular, RasterHeight::Size16));
        if let Some(g) = glyph {
            for (gy, row_px) in g.raster().iter().enumerate() {
                for (gx, &v) in row_px.iter().enumerate() {
                    let v = v as u16;
                    let c = (
                        (color.0 as u16 * v / 255) as u8,
                        (color.1 as u16 * v / 255) as u8,
                        (color.2 as u16 * v / 255) as u8,
                    );
                    self.put(x0 + gx, y0 + gy, c);
                }
            }
        }
    }

    /// Simpan sel di layar live dan gambar (hanya dipanggil saat view_off == 0).
    fn set_cell(&mut self, col: usize, row: usize, ch: u8, color: Rgb) {
        let idx = self.live_line(row) * self.cols + col;
        self.cells[idx] = make_cell(ch, color);
        self.draw_glyph(col, row, ch, color);
    }

    /// Gambar ulang seluruh layar dari buffer sel (memperhitungkan view_off).
    fn redraw(&mut self) {
        self.buf.fill(0);
        for r in 0..self.rows {
            let line = (self.top + self.cap - self.view_off + r) % self.cap;
            for col in 0..self.cols {
                let v = self.cells[line * self.cols + col];
                let ch = (v >> 24) as u8;
                if ch > b' ' {
                    self.draw_glyph(col, r, ch, unpack(v));
                }
            }
        }
        if self.view_off > 0 {
            let s = format!(" [-{} baris | End: kembali] ", self.view_off);
            let start = self.cols.saturating_sub(s.len());
            for (i, b) in s.bytes().enumerate() {
                self.draw_glyph(start + i, 0, b, MINT);
            }
        }
    }

    /// Kembali ke layar live kalau sedang scroll ke atas.
    fn snap(&mut self) {
        if self.view_off != 0 {
            self.view_off = 0;
            self.redraw();
        }
    }

    fn clear_live(&mut self) {
        self.view_off = 0;
        for r in 0..self.rows {
            let s = self.live_line(r) * self.cols;
            self.cells[s..s + self.cols].fill(0);
        }
        self.buf.fill(0);
        self.cx = 0;
        self.cy = 0;
    }

    fn newline(&mut self) {
        self.cx = 0;
        if self.cy + 1 < self.rows {
            self.cy += 1;
        } else {
            self.scroll();
        }
    }

    /// Geser layar satu baris; baris teratas masuk ke riwayat.
    fn scroll(&mut self) {
        self.top = (self.top + 1) % self.cap;
        let last = self.live_line(self.rows - 1) * self.cols;
        self.cells[last..last + self.cols].fill(0);
        self.sb_len = (self.sb_len + 1).min(SCROLLBACK);

        // Geser piksel (cepat) alih-alih menggambar ulang semua karakter
        let row_bytes = self.info.stride * self.info.bytes_per_pixel;
        let total = self.info.height * row_bytes;
        let shift = LINE_H * row_bytes;
        self.buf.copy_within(shift..total, 0);
        self.buf[total - shift..total].fill(0);
        let y0 = MARGIN + (self.rows - 1) * LINE_H;
        let end = ((y0 + LINE_H) * row_bytes).min(total);
        self.buf[y0 * row_bytes..end].fill(0);
    }

    fn backspace(&mut self) {
        self.snap();
        if self.cx > 0 {
            self.cx -= 1;
            let color = self.color;
            self.set_cell(self.cx, self.cy, b' ', color);
        }
    }

    fn write_char(&mut self, ch: char) {
        self.snap();
        match ch {
            '\n' => self.newline(),
            '\r' => self.cx = 0,
            '\t' => {
                for _ in 0..4 {
                    self.write_char(' ');
                }
            }
            _ => {
                if self.cx >= self.cols {
                    self.newline();
                }
                let b = if ch.is_ascii() && !ch.is_control() { ch as u8 } else { b'?' };
                let color = self.color;
                self.set_cell(self.cx, self.cy, b, color);
                self.cx += 1;
            }
        }
    }

    fn scroll_page(&mut self, up: bool) {
        if self.alt.is_some() {
            return;
        }
        let page = self.rows.saturating_sub(1).max(1);
        let new = if up {
            (self.view_off + page).min(self.sb_len)
        } else {
            self.view_off.saturating_sub(page)
        };
        if new != self.view_off {
            self.view_off = new;
            self.redraw();
        }
    }

    fn enter_alt(&mut self) {
        if self.alt.is_some() {
            return;
        }
        self.snap();
        let mut cells = Vec::with_capacity(self.rows * self.cols);
        for r in 0..self.rows {
            let s = self.live_line(r) * self.cols;
            cells.extend_from_slice(&self.cells[s..s + self.cols]);
        }
        self.alt = Some(Saved { cells, cx: self.cx, cy: self.cy });
        self.clear_live();
    }

    fn leave_alt(&mut self) {
        if let Some(s) = self.alt.take() {
            for r in 0..self.rows {
                let d = self.live_line(r) * self.cols;
                self.cells[d..d + self.cols]
                    .copy_from_slice(&s.cells[r * self.cols..(r + 1) * self.cols]);
            }
            self.cx = s.cx;
            self.cy = s.cy;
            self.view_off = 0;
            self.redraw();
        }
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            self.write_char(ch);
        }
        Ok(())
    }
}

// ---------- API publik ----------

/// Harus dipanggil SETELAH heap aktif (buffer sel dialokasikan di heap).
pub fn init(buf: &'static mut [u8], info: FrameBufferInfo) {
    let cw = get_raster_width(FontWeight::Regular, RasterHeight::Size16);
    let cols = (info.width.saturating_sub(2 * MARGIN) / cw).max(1);
    let rows = (info.height.saturating_sub(2 * MARGIN) / LINE_H).max(1);
    let cap = rows + SCROLLBACK;
    let mut c = Console {
        buf,
        info,
        cw,
        cols,
        rows,
        cap,
        cells: vec![0u32; cap * cols],
        top: 0,
        sb_len: 0,
        view_off: 0,
        cx: 0,
        cy: 0,
        color: WHITE,
        alt: None,
    };
    c.clear_live();
    *CONSOLE.lock() = Some(c);
}

/// Interrupt dimatikan selama lock dipegang, supaya handler tidak deadlock.
pub fn _print(args: fmt::Arguments) {
    without_interrupts(|| {
        if let Some(buf) = CAPTURE.lock().as_mut() {
            let _ = buf.write_fmt(args);
            return;
        }
        if let Some(c) = CONSOLE.lock().as_mut() {
            let _ = c.write_fmt(args);
        }
    });
}

pub fn set_color(color: Rgb) {
    without_interrupts(|| {
        // Saat output ditangkap (Terminal GUI), layar teks sedang dipinjam GUI: jangan
        // sentuh CONSOLE (akan deadlock), dan warna memang tidak berlaku di sana.
        if CAPTURE.lock().is_some() {
            return;
        }
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.color = color;
        }
    });
}

/// Bersihkan layar (riwayat scrollback tetap).
pub fn clear() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.clear_live();
        }
    });
}

pub fn backspace() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.backspace();
        }
    });
}

/// Gambar ulang layar dari buffer teks (setelah `logo`, misalnya).
pub fn redraw() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.redraw();
        }
    });
}

/// Scroll riwayat satu halaman ke atas (true) atau ke bawah (false).
pub fn scroll_page(up: bool) {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.scroll_page(up);
        }
    });
}

/// Lompat kembali ke layar live.
pub fn scroll_bottom() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.snap();
        }
    });
}

/// Mulai layar sementara (editor): isi layar sekarang disimpan.
pub fn enter_alt() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.enter_alt();
        }
    });
}

/// Akhiri layar sementara: isi layar semula dipulihkan.
pub fn leave_alt() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.leave_alt();
        }
    });
}

/// Ukuran layar dalam sel karakter: (kolom, baris).
pub fn dims() -> Option<(usize, usize)> {
    without_interrupts(|| CONSOLE.lock().as_ref().map(|c| (c.cols, c.rows)))
}

/// Pindahkan posisi cetak ke sel (kolom, baris).
pub fn goto(col: usize, row: usize) {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            c.snap();
            c.cx = col.min(c.cols - 1);
            c.cy = row.min(c.rows - 1);
        }
    });
}

/// Garis bawah tebal 2 piksel di sel tertentu (kursor editor, tidak disimpan di buffer).
pub fn mark_cell(col: usize, row: usize, color: Rgb) {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            let x0 = MARGIN + col * c.cw;
            let y0 = MARGIN + row * LINE_H;
            for yy in LINE_H - 2..LINE_H {
                for xx in 0..c.cw {
                    c.put(x0 + xx, y0 + yy, color);
                }
            }
        }
    });
}

/// Mulai menangkap output print!/println! ke string (bukan ke layar).
pub fn capture_begin() {
    without_interrupts(|| *CAPTURE.lock() = Some(String::new()));
}

/// Hentikan penangkapan dan ambil hasilnya.
pub fn capture_end() -> String {
    without_interrupts(|| CAPTURE.lock().take().unwrap_or_default())
}

/// Dipakai panic handler / exception handler: paksa buka lock dan matikan penangkapan,
/// supaya pesan error pasti tampil di layar.
pub unsafe fn force_unlock() {
    CONSOLE.force_unlock();
    CAPTURE.force_unlock();
    *CAPTURE.lock() = None;
}

// ---------- Tema warna ----------

static THEME: AtomicU32 = AtomicU32::new(pack(WHITE));

/// Kembalikan warna teks ke warna tema.
pub fn reset_color() {
    set_color(unpack(THEME.load(Ordering::Relaxed)));
}

/// Ganti warna tema (perintah `color`).
pub fn set_theme(c: Rgb) {
    THEME.store(pack(c), Ordering::Relaxed);
    reset_color();
}

/// Pinjamkan framebuffer ke kode lain (splash) selama console terkunci.
/// Interrupt tetap hidup, jadi `timer::sleep_ms` boleh dipakai di dalam `f`.
/// Jangan memanggil `print!` di dalam `f` (deadlock). Setelah selesai,
/// panggil `redraw()` untuk memulihkan isi layar.
pub fn with_framebuffer<R>(f: impl FnOnce(&mut [u8], FrameBufferInfo) -> R) -> Option<R> {
    let mut guard = CONSOLE.lock();
    let c = guard.as_mut()?;
    let info = c.info;
    Some(f(&mut *c.buf, info))
}

/// Cetak baris status gaya "[ OK ] pesan".
pub fn status(ok: bool, msg: &str) {
    set_color(GRAY);
    print!("[ ");
    if ok {
        set_color(MINT);
        print!(" OK ");
    } else {
        set_color(RED);
        print!("FAIL");
    }
    set_color(GRAY);
    print!(" ] ");
    reset_color();
    println!("{}", msg);
}
