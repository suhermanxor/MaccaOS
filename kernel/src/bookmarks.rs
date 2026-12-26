//! Bookmark dan riwayat peramban. Disimpan sebagai teks di MaccaFS, satu "url<TAB>judul" per baris.

use crate::fs;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const BOOKMARK: &str = "/home/bookmark.txt";
const RIWAYAT: &str = "/home/riwayat.txt";

fn load(path: &str) -> String {
    fs::FS.lock().read(path).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// Taruh `url` di baris teratas (tanpa duplikat), simpan paling banyak `max` baris.
fn put(path: &str, url: &str, title: &str, max: usize) -> bool {
    let old = load(path);
    let title: String = title.chars().filter(|c| !c.is_control()).take(80).collect();
    let mut out = format!("{}\t{}\n", url, title);
    for line in old.lines().filter(|l| l.split('\t').next() != Some(url)).take(max - 1) {
        out.push_str(line);
        out.push('\n');
    }
    fs::FS.lock().write(path, out.as_bytes()).is_ok()
}

pub fn add(url: &str, title: &str) -> bool {
    put(BOOKMARK, url, title, 100)
}

pub fn visit(url: &str, title: &str) {
    put(RIWAYAT, url, title, 50);
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Halaman HTML untuk `macca:bookmark` atau `macca:riwayat`: (judul, html).
pub fn page(name: &str) -> (&'static str, String) {
    let (title, path) = if name == "macca:riwayat" { ("Riwayat", RIWAYAT) } else { ("Bookmark", BOOKMARK) };
    let text = load(path);
    let items: Vec<String> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(url, t)| {
            let label = if t.is_empty() { url } else { t };
            format!("<li><a href=\"{}\">{}</a></li>", escape(url), escape(label))
        })
        .collect();
    let body = if items.is_empty() { String::from("<p>Masih kosong.</p>") } else { format!("<ul>{}</ul>", items.concat()) };
    (title, format!("<h1>{}</h1>{}<hr><p>Berkas: <code>{}</code></p>", title, body, path))
}
