//! Kursor panah dengan "save-under": latar di bawah kursor disimpan,
//! lalu dipulihkan saat kursor pindah.

use crate::console::Rgb;
use crate::gfx::Surface;

pub const W: usize = 12;
pub const H: usize = 17;

// X = garis tepi, . = isi, spasi = transparan
const SPRITE: [&str; H] = [
    "X           ",
    "XX          ",
    "X.X         ",
    "X..X        ",
    "X...X       ",
    "X....X      ",
    "X.....X     ",
    "X......X    ",
    "X.......X   ",
    "X........X  ",
    "X.....XXXXX ",
    "X..X..X     ",
    "X.X X..X    ",
    "XX  X..X    ",
    "X    X..X   ",
    "     X..X   ",
    "      XX    ",
];

const OUTLINE: Rgb = (10, 10, 10);
const FILL: Rgb = (245, 248, 248);

pub struct Cursor {
    x: i32,
    y: i32,
    visible: bool,
    saved: [[u8; 4]; W * H],
}

impl Cursor {
    pub fn new() -> Self {
        Self { x: 0, y: 0, visible: false, saved: [[0; 4]; W * H] }
    }

    /// Pulihkan latar di bawah kursor. Panggil SEBELUM menggambar hal lain.
    pub fn hide(&mut self, s: &mut Surface) {
        if !self.visible {
            return;
        }
        for row in 0..H {
            for col in 0..W {
                if SPRITE[row].as_bytes()[col] != b' ' {
                    s.set_raw(self.x + col as i32, self.y + row as i32, self.saved[row * W + col]);
                }
            }
        }
        self.visible = false;
    }

    /// Simpan latar lalu gambar kursor di (x, y). Panggil SETELAH menggambar hal lain.
    pub fn show(&mut self, s: &mut Surface, x: i32, y: i32) {
        self.x = x;
        self.y = y;
        for row in 0..H {
            for col in 0..W {
                let ch = SPRITE[row].as_bytes()[col];
                if ch == b' ' {
                    continue;
                }
                let (px, py) = (x + col as i32, y + row as i32);
                if let Some(raw) = s.raw(px, py) {
                    self.saved[row * W + col] = raw;
                }
                s.put_i(px, py, if ch == b'X' { OUTLINE } else { FILL });
            }
        }
        self.visible = true;
    }
}
