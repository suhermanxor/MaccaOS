//! Web server HTTP/1.1 sederhana buatan sendiri (tanpa TLS) di atas TCP sisi server.
//!
//! Melayani berkas dari RAM disk di `/www` (GET dan HEAD), indeks direktori otomatis, dan halaman
//! dinamis `/status`. Berjalan sebagai tugas latar belakang (kooperatif); satu koneksi sekali waktu.
//! Karena peramban dan server sama-sama milik sendiri, tidak ada pihak ketiga dan tidak perlu sertifikat;
//! lalu lintasnya TIDAK terenkripsi (cocok untuk localhost dan jaringan sendiri, bukan untuk data rahasia).

use crate::fs::{join, Kind, FS};
use crate::net::{self, TcpRead};
use crate::{sched, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

pub const DEFAULT_PORT: u16 = 8080;
const ROOT: &str = "/www";
const MAX_BODY: usize = 4096; // badan permintaan maksimum (formulir kecil)
const BUKU: &str = "/www/data/bukutamu.txt";

struct Info {
    task: u32,
    port: u16,
    local_only: bool,
}

static SERVER: Mutex<Option<Info>> = Mutex::new(None);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HITS: AtomicU64 = AtomicU64::new(0);

const INDEX_HTML: &str = "<html><head><title>MaccaOS - Beranda</title></head><body>\n\
<h1>MaccaOS: Intelligence your way</h1>\n\
<p>Sistem operasi hobi untuk PC x86_64, ditulis dengan <b>Rust</b>. Halaman ini dilayani oleh server dan dibuka oleh peramban buatan sendiri.</p>\n\
<hr>\n\
<h2>Apa yang sudah ada</h2>\n\
<ul>\n\
<li><b>Desktop</b>: jendela, berkas, editor, terminal</li>\n\
<li><b>Penyimpanan</b>: MaccaFS di disk ATA, SATA, atau USB</li>\n\
<li><b>Jaringan</b>: ping, DHCP, DNS, TCP</li>\n\
<li><b>Web</b>: peramban dan server HTTP (belum HTTPS)</li>\n\
</ul>\n\
<h2>Menuju microkernel</h2>\n\
<p>Sekarang masih monolitik. Tujuannya memisahkan driver agar satu kerusakan tidak menjatuhkan seluruh sistem.</p>\n\
<hr>\n\
<h2>Coba</h2>\n\
<ul>\n\
<li><a href=\"/tentang.html\">Tentang MaccaOS</a></li>\n\
<li><a href=\"/status\">Status sistem</a></li>\n\
<li><a href=\"/bukutamu\">Buku tamu</a></li>\n\
<li><a href=\"/catatan.txt\">Berkas teks</a></li>\n\
</ul>\n\
<p>Ubah halaman ini di <code>/www/index.html</code>.</p>\n\
</body></html>\n\
";

const TENTANG_HTML: &str = "<html><head><title>Tentang</title></head><body>\n\
<h1>Tentang MaccaOS</h1>\n\
<p>MaccaOS adalah sistem operasi mainan yang ditulis dengan Rust: kernel, driver, jaringan, GUI,\n\
peramban, dan web server ini.</p>\n\
<p><a href=\"/\">Kembali ke beranda</a></p>\n\
</body></html>\n";

const CATATAN_TXT: &str = "Ini berkas teks biasa di /www/catatan.txt.\nSemua berkas di /www dilayani oleh httpd.\n";

/// Buat situs contoh di /www kalau belum ada.
fn ensure_site() {
    let mut fs = FS.lock();
    if fs.kind(ROOT).is_none() {
        let _ = fs.mkdir(ROOT);
    }
    for (name, body) in [("index.html", INDEX_HTML), ("tentang.html", TENTANG_HTML), ("catatan.txt", CATATAN_TXT)] {
        let p = join(ROOT, name);
        if fs.kind(&p).is_none() {
            let _ = fs.write(&p, body.as_bytes());
        }
    }
}

fn log(line: String) {
    let mut l = LOG.lock();
    if l.len() >= 40 {
        l.remove(0);
    }
    l.push(line);
}

pub fn is_running() -> bool {
    SERVER.lock().is_some()
}

/// Jalankan web server di `port`. `local_only`: hanya terima koneksi dari komputer ini.
pub fn start(port: u16, local_only: bool) -> Result<String, String> {
    if SERVER.lock().is_some() {
        return Err(String::from("web server sudah berjalan (httpd stop untuk menghentikan)"));
    }
    if !net::tcp_listen(port, local_only) {
        return Err(format!("port {} sudah dipakai", port));
    }
    ensure_site();
    let task = sched::spawn("httpd", move || serve(port));
    *SERVER.lock() = Some(Info { task, port, local_only });
    Ok(format!(
        "Web server berjalan di port {} ({}). Berkas: {}  |  Buka: http://localhost:{}/",
        port,
        if local_only { "hanya komputer ini" } else { "semua alamat" },
        ROOT,
        port
    ))
}

/// Dipakai Peramban: pastikan server lokal (hanya komputer ini) berjalan.
pub fn ensure_started_local() -> Result<(), String> {
    if is_running() {
        Ok(())
    } else {
        start(DEFAULT_PORT, true).map(|_| ())
    }
}

pub fn stop() -> String {
    let Some(info) = SERVER.lock().take() else {
        return String::from("Web server tidak berjalan.");
    };
    sched::kill(info.task);
    net::tcp_unlisten(info.port);
    String::from("Web server dihentikan.")
}

pub fn status() -> String {
    match SERVER.lock().as_ref() {
        None => String::from("Web server tidak berjalan. Mulai: httpd start [port] [lokal]"),
        Some(i) => format!(
            "Web server berjalan: port {} ({}), tugas #{}\nPermintaan dilayani: {}   koneksi TCP aktif: {}\nBerkas: {}",
            i.port,
            if i.local_only { "hanya komputer ini" } else { "semua alamat" },
            i.task,
            HITS.load(Ordering::Relaxed),
            net::tcp_count(),
            ROOT
        ),
    }
}

pub fn log_text() -> String {
    let l = LOG.lock();
    if l.is_empty() {
        String::from("(log kosong)")
    } else {
        l.join("\n")
    }
}

fn serve(port: u16) {
    while !sched::cancelled() {
        if let Some(id) = net::tcp_accept(port, 400) {
            handle(id);
        }
    }
    net::tcp_unlisten(port);
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn handle(id: u32) {
    let peer = net::tcp_peer(id).map(net::fmt_ip).unwrap_or_default();
    let mut raw: Vec<u8> = Vec::new();
    let t0 = timer::ticks();
    loop {
        if !matches!(net::tcp_read(id, &mut raw, 1500), TcpRead::Data) {
            break;
        }
        if let Some(p) = find(&raw, b"\r\n\r\n") {
            let want = content_length(&raw[..p]).unwrap_or(0).min(MAX_BODY);
            if raw.len() >= p + 4 + want {
                break; // header dan seluruh badan sudah tiba
            }
        } else if raw.len() > 8192 {
            break;
        }
        if timer::ticks().wrapping_sub(t0) > 500 {
            break;
        }
    }
    let (resp, line, code) = respond(&raw);
    log(format!("{}s {} \"{}\" -> {}", timer::ticks() / timer::HZ, peer, line, code));
    let _ = net::tcp_write(id, &resp);
    net::tcp_close(id);
}

/// Nilai header Content-Length dari blok header (tanpa badan).
fn content_length(head: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(head);
    for l in text.lines().skip(1) {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                return v.trim().parse().ok();
            }
        }
    }
    None
}

fn hexval(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => c - b'A' + 10,
    }
}

/// Dekode application/x-www-form-urlencoded: '+' jadi spasi, %XX jadi byte (hanya heksadesimal sah).
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                out.push((hexval(b[i + 1]) << 4) | hexval(b[i + 2]));
                i += 3;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Pecah badan formulir "a=1&b=dua" menjadi pasangan (nama, nilai) yang sudah didekode.
pub fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

/// Escape HTML supaya masukan pengguna tampil sebagai teks, bukan sebagai tag.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// Bersihkan teks masukan: ASCII tercetak saja (tab/baris baru jadi spasi, lainnya '?'), dipangkas ke `max` karakter.
fn clean_text(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| match c {
            '\t' | '\n' | '\r' => ' ',
            c if c.is_ascii() && !c.is_control() => c,
            _ => '?',
        })
        .take(max)
        .collect();
    String::from(t.trim())
}

/// Tambahkan satu entri ke isi berkas buku tamu (satu baris "nama<TAB>pesan"). Menyimpan maksimal 100 entri dan 16 KiB.
fn add_entry(existing: &str, nama: &str, pesan: &str) -> String {
    let n = clean_text(nama, 30);
    let m = clean_text(pesan, 200);
    if n.is_empty() && m.is_empty() {
        return String::from(existing);
    }
    let n = if n.is_empty() { String::from("Anonim") } else { n };
    let new_line = format!("{}\t{}", n, m);
    let mut lines: Vec<&str> = existing.lines().filter(|l| !l.is_empty()).collect();
    lines.push(&new_line);
    while lines.len() > 100 {
        lines.remove(0);
    }
    while lines.len() > 1 && lines.iter().map(|l| l.len() + 1).sum::<usize>() > 16 * 1024 {
        lines.remove(0);
    }
    let mut out = String::new();
    for l in lines {
        out.push_str(l);
        out.push('\n');
    }
    out
}

fn bukutamu_page() -> String {
    let data = {
        let fs = FS.lock();
        fs.read(BUKU).map(|d| String::from_utf8_lossy(d).into_owned()).unwrap_or_default()
    };
    let mut body = String::from(
        "<html><head><title>Buku Tamu</title></head><body><h1>Buku Tamu</h1>\n\
<p>Isi formulir ini, lalu tekan Kirim. Data dikirim ke server dengan metode <b>POST</b>.</p>\n\
<form method=\"post\" action=\"/bukutamu\">\n\
<p>Nama: <input type=\"text\" name=\"nama\" size=\"24\"></p>\n\
<p>Pesan: <textarea name=\"pesan\" cols=\"44\"></textarea></p>\n\
<p><input type=\"submit\" value=\"Kirim\"></p>\n</form>\n<h2>Pesan masuk</h2>\n",
    );
    let mut any = false;
    for l in data.lines().rev() {
        let (n, m) = l.split_once('\t').unwrap_or((l, ""));
        body.push_str(&format!("<p><b>{}</b>: {}</p>\n", esc(n), esc(m)));
        any = true;
    }
    if !any {
        body.push_str("<p>(belum ada pesan)</p>\n");
    }
    body.push_str("<p><a href=\"/\">Beranda</a></p></body></html>\n");
    body
}

/// Simpan kiriman formulir buku tamu ke RAM disk.
fn bukutamu_post(body: &str) {
    let form = parse_form(body);
    let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("");
    let (nama, pesan) = (get("nama"), get("pesan"));
    let mut fs = FS.lock();
    if fs.kind("/www/data").is_none() {
        let _ = fs.mkdir("/www/data");
    }
    let old = fs.read(BUKU).map(|d| String::from_utf8_lossy(d).into_owned()).unwrap_or_default();
    let new = add_entry(&old, nama, pesan);
    if new != old {
        let _ = fs.write(BUKU, new.as_bytes());
    }
}

/// Bersihkan target permintaan: buang query/fragment, dekode %XX, tolak ".." dan "\\".
pub fn clean_path(target: &str) -> Option<String> {
    let t = target.split('#').next()?.split('?').next()?;
    if !t.starts_with('/') {
        return None;
    }
    let b = t.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = t.get(i + 1..i + 3)?;
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None; // from_str_radix menerima "+1"; kita hanya mau digit heksadesimal murni
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    if s.contains('\0') || s.contains('\\') || s.split('/').any(|seg| seg == "..") {
        return None;
    }
    Some(s)
}

fn ctype(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" | "md" | "log" | "cfg" | "rs" | "toml" => "text/plain; charset=utf-8",
        "css" => "text/css",
        "js" => "application/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

fn build(code: u16, ct: &str, body: &[u8], head_only: bool, extra: &str) -> Vec<u8> {
    let reason = match code {
        200 => "OK",
        301 => "Moved Permanently",
        303 => "See Other",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let mut v = format!(
        "HTTP/1.1 {} {}\r\nServer: MaccaOS-httpd/0.1\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
        code,
        reason,
        ct,
        body.len(),
        extra
    )
    .into_bytes();
    if !head_only {
        v.extend_from_slice(body);
    }
    v
}

fn error_page(code: u16, msg: &str, head_only: bool, extra: &str) -> Vec<u8> {
    let body = format!(
        "<html><head><title>{c}</title></head><body><h1>{c}</h1><p>{m}</p><p><a href=\"/\">Beranda</a></p></body></html>\n",
        c = code,
        m = msg
    );
    build(code, "text/html; charset=utf-8", body.as_bytes(), head_only, extra)
}

fn status_page() -> String {
    let up = timer::ticks() / timer::HZ;
    let (files, dirs, used) = {
        let fs = FS.lock();
        (fs.file_count(), fs.dir_count(), fs.used())
    };
    let free_kib = crate::allocator::ALLOCATOR.lock().free() / 1024;
    let mut tasks = String::new();
    for t in sched::list() {
        tasks.push_str(&format!("<li>#{} {} ({})</li>\n", t.id, t.name, t.state));
    }
    format!(
        "<html><head><title>Status MaccaOS</title></head><body><h1>Status sistem</h1>\n\
<p>Uptime: {}m {}s</p>\n<p>Alamat IP: {}</p>\n<p>Permintaan dilayani httpd: {}</p>\n\
<p>RAM disk: {} berkas, {} folder, {} byte terpakai</p>\n<p>Heap bebas: {} KiB</p>\n\
<h2>Tugas</h2>\n<ul>\n{}</ul>\n<p><a href=\"/\">Beranda</a></p></body></html>\n",
        up / 60,
        up % 60,
        net::fmt_ip(net::my_ip()),
        HITS.load(Ordering::Relaxed),
        files,
        dirs,
        used,
        free_kib,
        tasks
    )
}

fn listing(path: &str, fs_dir: &str) -> Option<String> {
    let fs = FS.lock();
    let entries = fs.list(fs_dir).ok()?;
    let mut body = format!("<html><head><title>Indeks {p}</title></head><body><h1>Indeks {p}</h1><ul>\n", p = path);
    if path != "/" {
        body.push_str("<li><a href=\"../\">../</a></li>\n");
    }
    for e in entries {
        let slash = if e.is_dir { "/" } else { "" };
        body.push_str(&format!(
            "<li><a href=\"{n}{s}\">{n}{s}</a> {z}</li>\n",
            n = e.name,
            s = slash,
            z = if e.is_dir { String::new() } else { format!("({} byte)", e.size) }
        ));
    }
    body.push_str("</ul></body></html>\n");
    Some(body)
}

/// Susun jawaban untuk satu permintaan. Mengembalikan (byte jawaban, baris permintaan, kode status).
fn respond(raw: &[u8]) -> (Vec<u8>, String, u16) {
    HITS.fetch_add(1, Ordering::Relaxed);
    let split = find(raw, b"\r\n\r\n");
    let (head_bytes, body_bytes) = match split {
        Some(p) => (&raw[..p], &raw[p + 4..]),
        None => (raw, &raw[raw.len()..]),
    };
    let head = String::from_utf8_lossy(head_bytes);
    let line = String::from(head.lines().next().unwrap_or("").trim());
    let mut parts = line.split_whitespace();
    let (method, target, ver) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let shown: String = line.chars().take(60).collect();

    if method.is_empty() || target.is_empty() || !ver.starts_with("HTTP/") {
        return (error_page(400, "Permintaan tidak valid.", false, ""), shown, 400);
    }
    if method != "GET" && method != "HEAD" && method != "POST" {
        return (error_page(405, "Metode tidak didukung.", false, "Allow: GET, HEAD, POST\r\n"), shown, 405);
    }
    let head_only = method == "HEAD";
    let Some(path) = clean_path(target) else {
        return (error_page(400, "Alamat tidak valid.", head_only, ""), shown, 400);
    };

    if method == "POST" {
        if path != "/bukutamu" {
            return (error_page(405, "POST hanya diterima di /bukutamu.", false, "Allow: GET, HEAD\r\n"), shown, 405);
        }
        // badan = tepat sebanyak Content-Length (maks MAX_BODY); byte ekstra setelahnya diabaikan
        let want = content_length(head_bytes).unwrap_or(0).min(MAX_BODY);
        let body = String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(want)]).into_owned();
        bukutamu_post(&body);
        // Post/Redirect/Get: setelah POST, peramban memuat ulang halaman dengan GET (tidak terkirim dobel saat dimuat ulang)
        return (build(303, "text/html; charset=utf-8", b"", false, "Location: /bukutamu\r\n"), shown, 303);
    }
    if path == "/bukutamu" {
        return (build(200, "text/html; charset=utf-8", bukutamu_page().as_bytes(), head_only, ""), shown, 200);
    }

    if path == "/status" {
        return (build(200, "text/html; charset=utf-8", status_page().as_bytes(), head_only, ""), shown, 200);
    }

    let fs_path = if path == "/" { String::from("/www/index.html") } else { format!("{}{}", ROOT, path.trim_end_matches('/')) };
    // Ambil isi berkas dengan lock singkat (lock tidak dipegang saat menulis ke jaringan)
    let found = {
        let fs = FS.lock();
        match fs.kind(&fs_path) {
            Some(Kind::File) => fs.read(&fs_path).ok().map(|d| (d.to_vec(), true)),
            Some(Kind::Dir) => Some((Vec::new(), false)),
            None => None,
        }
    };
    match found {
        Some((data, true)) => (build(200, ctype(&fs_path), &data, head_only, ""), shown, 200),
        Some((_, false)) => {
            if !path.ends_with('/') {
                let extra = format!("Location: {}/\r\n", path);
                return (build(301, "text/html; charset=utf-8", b"", head_only, &extra), shown, 301);
            }
            let index = join(&fs_path, "index.html");
            let idx = {
                let fs = FS.lock();
                if fs.kind(&index) == Some(Kind::File) { fs.read(&index).ok().map(|d| d.to_vec()) } else { None }
            };
            if let Some(d) = idx {
                return (build(200, "text/html; charset=utf-8", &d, head_only, ""), shown, 200);
            }
            match listing(&path, &fs_path) {
                Some(b) => (build(200, "text/html; charset=utf-8", b.as_bytes(), head_only, ""), shown, 200),
                None => (error_page(404, "Folder tidak bisa dibaca.", head_only, ""), shown, 404),
            }
        }
        None => (error_page(404, "Halaman tidak ditemukan.", head_only, ""), shown, 404),
    }
}
