//! Membuka `Content-Encoding: gzip`, dengan batas ukuran hasil (cegah "bom" kompresi).

use alloc::vec::Vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// Hasil: (data, terpotong). None kalau bukan gzip yang sah.
pub fn gunzip(data: &[u8], max: usize) -> Option<(Vec<u8>, bool)> {
    if data.len() < 10 || data[..3] != [0x1F, 0x8B, 8] {
        return None;
    }
    let flags = data[3];
    let mut pos = 10;
    if flags & 4 != 0 {
        // kolom tambahan
        let len = u16::from_le_bytes([*data.get(pos)?, *data.get(pos + 1)?]) as usize;
        pos += 2 + len;
    }
    for bit in [8, 16] {
        // nama berkas dan komentar, diakhiri nol
        if flags & bit != 0 {
            pos += data.get(pos..)?.iter().position(|&b| b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        pos += 2;
    }
    match decompress_to_vec_with_limit(data.get(pos..)?, max) {
        Ok(out) => Some((out, false)),
        Err(e) if !e.output.is_empty() => Some((e.output, true)),
        Err(_) => None,
    }
}
