//! Perintah `mousetest`: kanvas coret-coret untuk mengetes mouse.
//! Klik kiri = gambar, klik kanan = hapus, Esc/q = keluar.

use crate::console::{self, MINT, WHITE};
use crate::cursor::Cursor;
use crate::gfx::Surface;
use crate::{i2c_hid, input, mouse};
use alloc::format;

const BG: (u8, u8, u8) = (12, 18, 20);

fn draw_ui(s: &mut Surface) {
    let (w, h) = (s.width(), s.height());
    s.fill_rect(0, 0, w, h, BG);
    s.text(16, 16, "MaccaOS - tes mouse", MINT, BG);
    s.text(
        16,
        40,
        "Tahan klik kiri = gambar | klik kanan = hapus | Esc atau q = keluar",
        WHITE,
        BG,
    );
}

fn dot(s: &mut Surface, x: i32, y: i32) {
    for dy in -1..=1 {
        for dx in -1..=1 {
            s.put_i(x + dx, y + dy, MINT);
        }
    }
}

fn line(s: &mut Surface, x0: i32, y0: i32, x1: i32, y1: i32) {
    let n = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for i in 0..=n {
        dot(s, x0 + (x1 - x0) * i / n, y0 + (y1 - y0) * i / n);
    }
}

fn onoff(b: bool) -> &'static str {
    if b { "ON " } else { "off" }
}

pub fn run() {
    console::with_framebuffer(|buf, info| {
        let mut s = Surface::new(buf, info);
        mouse::set_bounds(info.width, info.height);
        draw_ui(&mut s);

        let m = mouse::snapshot();
        let mut last_seq = m.seq;
        let mut pen: Option<(i32, i32)> = None;
        let mut cur = Cursor::new();
        cur.show(&mut s, m.x, m.y);

        while input::pop().is_some() {} // buang sisa ketikan

        loop {
            while let Some(c) = input::pop() {
                if c == '\u{1b}' || c == 'q' {
                    cur.hide(&mut s);
                    return;
                }
            }

            i2c_hid::poll();
            let m = mouse::snapshot();
            if m.seq != last_seq {
                last_seq = m.seq;
                cur.hide(&mut s);

                if m.buttons & 0b10 != 0 {
                    draw_ui(&mut s);
                    pen = None;
                } else if m.buttons & 0b01 != 0 {
                    let (px, py) = pen.unwrap_or((m.x, m.y));
                    line(&mut s, px, py, m.x, m.y);
                    pen = Some((m.x, m.y));
                } else {
                    pen = None;
                }

                let h = s.height();
                s.fill_rect(16, h.saturating_sub(32), 640, 20, BG);
                let st = format!(
                    "x={:>4} y={:>4}   kiri:{} kanan:{} tengah:{}",
                    m.x,
                    m.y,
                    onoff(m.buttons & 1 != 0),
                    onoff(m.buttons & 2 != 0),
                    onoff(m.buttons & 4 != 0)
                );
                s.text(16, h.saturating_sub(32), &st, WHITE, BG);

                cur.show(&mut s, m.x, m.y);
            }

            x86_64::instructions::hlt();
        }
    });
}