//! Gambar untuk peramban: PNG dan JPEG. Data berasal dari internet, jadi ukurannya dibatasi ketat.

use alloc::string::String;
use alloc::vec::Vec;
use zune_jpeg::JpegDecoder;
use zune_png::zune_core::bytestream::ZCursor;
use zune_png::zune_core::colorspace::ColorSpace;
use zune_png::zune_core::options::DecoderOptions;
use zune_png::PngDecoder;

/// Ukuran tampil maksimum (gambar lebih besar diperkecil).
const MAX_W: usize = 560;
const MAX_H: usize = 330;
/// Ukuran sumber maksimum, supaya heap tidak habis.
const MAX_PIXELS: usize = 2_000_000;

pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>, // 3 byte per piksel
}

/// Satu <img> di halaman; `img` kosong kalau gagal dimuat.
pub struct Picture {
    pub alt: String,
    pub img: Option<Image>,
}

/// Dekode PNG atau JPEG; bagian transparan dicampur dengan warna `bg`.
pub fn decode(data: &[u8], bg: (u8, u8, u8)) -> Option<Image> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(data, bg)
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        decode_jpeg(data, bg)
    } else {
        None
    }
}

fn size_ok(w: usize, h: usize) -> bool {
    w > 0 && h > 0 && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS)
}

fn decode_jpeg(data: &[u8], bg: (u8, u8, u8)) -> Option<Image> {
    let opts = DecoderOptions::new_fast()
        .set_max_width(4096)
        .set_max_height(4096)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut dec = JpegDecoder::new_with_options(ZCursor::new(data), opts);
    // baca header dulu supaya ukuran diperiksa sebelum mengalokasikan piksel
    dec.decode_headers().ok()?;
    let (sw, sh) = dec.dimensions()?;
    if !size_ok(sw, sh) {
        return None;
    }
    let pixels = dec.decode().ok()?;
    scale(&pixels, sw, sh, 3, bg)
}

/// Dekode PNG; bagian transparan dicampur dengan warna `bg`.
fn decode_png(data: &[u8], bg: (u8, u8, u8)) -> Option<Image> {
    // Periksa ukuran di header IHDR sebelum mengalokasikan apa pun
    if data.len() < 24 {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
    let (sw, sh) = (be(16), be(20));
    if !size_ok(sw, sh) {
        return None;
    }
    let opts = DecoderOptions::new_fast()
        .set_max_width(4096)
        .set_max_height(4096)
        .png_set_strip_to_8bit(true);
    let mut dec = PngDecoder::new_with_options(ZCursor::new(data), opts);
    let pixels = dec.decode().ok()?.u8()?;
    let n = match dec.colorspace()? {
        ColorSpace::Luma => 1,
        ColorSpace::LumaA => 2,
        ColorSpace::RGB => 3,
        ColorSpace::RGBA => 4,
        _ => return None,
    };
    scale(&pixels, sw, sh, n, bg)
}

/// Perkecil bila perlu (perbandingan sisi tetap) dan ubah ke RGB. `n` = byte per piksel sumber.
fn scale(pixels: &[u8], sw: usize, sh: usize, n: usize, bg: (u8, u8, u8)) -> Option<Image> {
    if pixels.len() < sw * sh * n {
        return None;
    }

    let (mut w, mut h) = (sw, sh);
    if w > MAX_W {
        h = (h * MAX_W / w).max(1);
        w = MAX_W;
    }
    if h > MAX_H {
        w = (w * MAX_H / h).max(1);
        h = MAX_H;
    }
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let p = &pixels[(y * sh / h * sw + x * sw / w) * n..][..n];
            let (c, a) = match n {
                1 => ([p[0]; 3], 255),
                2 => ([p[0]; 3], p[1]),
                3 => ([p[0], p[1], p[2]], 255),
                _ => ([p[0], p[1], p[2]], p[3]),
            };
            for (fg, bg) in c.iter().zip([bg.0, bg.1, bg.2]) {
                rgb.push(((*fg as u32 * a as u32 + bg as u32 * (255 - a as u32)) / 255) as u8);
            }
        }
    }
    Some(Image { w, h, rgb })
}
