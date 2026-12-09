//! Pengaturan yang disimpan di RAM disk (`/settings.cfg`), jadi ikut tersimpan permanen ke disk data:
//! warna aksen GUI dan zona waktu.

use crate::fs::{RamFs, FS};
use crate::{gui, rtc};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const PATH: &str = "/settings.cfg";

fn apply(text: &str) {
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "accent" => {
                let p: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if p.len() == 3 {
                    gui::set_accent((p[0], p[1], p[2]));
                }
            }
            "tz" => {
                if let Ok(i) = v.trim().parse::<usize>() {
                    rtc::set_tz(i);
                }
            }
            _ => {}
        }
    }
}

/// Muat pengaturan dari RAM disk (kalau berkasnya ada). Panggil setelah RAM disk dimuat dari disk.
pub fn load() {
    let fs = FS.lock();
    if let Ok(data) = fs.read(PATH) {
        if let Ok(t) = core::str::from_utf8(data) {
            apply(t);
        }
    }
}

fn text() -> String {
    let a = gui::accent();
    format!("accent={},{},{}\ntz={}\n", a.0, a.1, a.2, rtc::tz_index())
}

/// Simpan ke `fs` yang sedang dipegang pemanggil (mis. dari perintah shell `tz`).
pub fn save_into(fs: &mut RamFs) {
    let _ = fs.write(PATH, text().as_bytes());
}

/// Simpan dengan mengambil lock RAM disk sendiri (dari GUI).
pub fn save() {
    let mut fs = FS.lock();
    save_into(&mut fs);
}
