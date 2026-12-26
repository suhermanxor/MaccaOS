//! Klien HTTP/1.1 sederhana di atas TCP, `http://` dan `https://` (lihat tls.rs). Mendukung
//! GET, pengalihan (301/302/303/307/308), Content-Length, dan Transfer-Encoding: chunked.
//! Perintah: `curl`, `wget`, dan `web` (penjelajah teks dengan tautan bernomor).

use crate::html;
use crate::css::Look;
use crate::{cookies, gzip};
use crate::net::{self, TcpRead};
use crate::tls::Tls;
use crate::image::{self, Image};
use alloc::boxed::Box;
use crate::{sched, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

pub struct Url {
    pub tls: bool, // https://
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Url {
    pub fn display(&self) -> String {
        format!("{}{}", self.origin(), self.path)
    }

    fn scheme(&self) -> &'static str {
        if self.tls { "https" } else { "http" }
    }

    fn default_port(&self) -> u16 {
        if self.tls { 443 } else { 80 }
    }

    /// Nama host, ditambah port kalau bukan port bawaan.
    fn authority(&self) -> String {
        if self.port == self.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn origin(&self) -> String {
        format!("{}://{}", self.scheme(), self.authority())
    }
}

pub fn parse_url(s: &str) -> Result<Url, &'static str> {
    let s = s.trim();
    let (tls, rest) = if let Some(r) = s.strip_prefix("http://") {
        (false, r)
    } else if let Some(r) = s.strip_prefix("https://") {
        (true, r)
    } else if s.contains("://") {
        return Err("skema URL tidak didukung (hanya http:// dan https://)");
    } else {
        (false, s)
    };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = path.split('#').next().unwrap_or("/");
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| "nomor port tidak valid")?),
        None => (hostport, if tls { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err("host kosong");
    }
    Ok(Url { tls, host: String::from(host), port, path: String::from(path) })
}

/// Gabungkan `href` (absolut, `//host`, `/path`, atau relatif) dengan URL dasar. None untuk tautan
/// yang bukan halaman (anchor, mailto:, javascript:, ...).
pub fn join_url(base: &Url, href: &str) -> Option<String> {
    let h = href.trim();
    if h.is_empty() || h.starts_with('#') || ["mailto:", "javascript:", "tel:", "data:"].iter().any(|p| h.starts_with(p)) {
        return None;
    }
    let h = h.split('#').next().unwrap_or(h);
    if h.starts_with("http://") || h.starts_with("https://") {
        return Some(String::from(h));
    }
    if let Some(rest) = h.strip_prefix("//") {
        return Some(format!("{}://{}", base.scheme(), rest));
    }
    if h.starts_with('/') {
        return Some(format!("{}{}", base.origin(), h));
    }
    let base_path = base.path.split('?').next().unwrap_or("/");
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..=i],
        None => "/",
    };
    let (hp, q) = match h.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (h, None),
    };
    let combined = format!("{}{}", dir, hp);
    let trailing = combined.ends_with('/') || combined.ends_with("/.") || combined.ends_with("/..");
    let mut out: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut p = String::from("/");
    p.push_str(&out.join("/"));
    if trailing && !p.ends_with('/') {
        p.push('/');
    }
    if let Some(q) = q {
        p.push('?');
        p.push_str(q);
    }
    Some(format!("{}{}", base.origin(), p))
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub url: String,
    pub truncated: bool,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn parse_head(head: &[u8]) -> Option<(u16, Vec<(String, String)>)> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let mut parts = lines.next()?.split_whitespace();
    if !parts.next()?.starts_with("HTTP/") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    let mut headers = Vec::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), String::from(v.trim())));
        }
    }
    Some((status, headers))
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// Susun ulang badan "chunked" (ukuran heksadesimal + data, diakhiri chunk berukuran 0).
fn dechunk(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let Some(p) = find(&raw[i..], b"\r\n") else { break };
        let line = String::from_utf8_lossy(&raw[i..i + p]);
        let size = match usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16) {
            Ok(n) => n,
            Err(_) => break,
        };
        i += p + 2;
        if size == 0 {
            break;
        }
        if i + size > raw.len() {
            out.extend_from_slice(&raw[i..]); // terpotong: ambil yang ada
            break;
        }
        out.extend_from_slice(&raw[i..i + size]);
        i += size + 2; // lewati CRLF penutup chunk
    }
    out
}

/// Koneksi ke server: TCP polos atau TLS di atasnya.
enum Conn {
    Plain(u32),
    Secure(u32, Box<Tls>),
}

impl Conn {
    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Conn::Plain(id) => net::tcp_write(*id, data).map_err(String::from),
            Conn::Secure(_, t) => t.write(data),
        }
    }

    fn read(&mut self, out: &mut Vec<u8>, timeout_ms: u64) -> TcpRead {
        match self {
            Conn::Plain(id) => net::tcp_read(*id, out, timeout_ms),
            Conn::Secure(_, t) => t.read(out, timeout_ms),
        }
    }

    fn close(self) {
        match self {
            Conn::Plain(id) | Conn::Secure(id, _) => net::tcp_close(id),
        }
    }
}

fn fetch(method: &str, u: &Url, ip: [u8; 4], body: Option<&[u8]>, max_body: usize) -> Result<Response, String> {
    let id = net::tcp_connect(ip, u.port, 8000).map_err(String::from)?;
    let mut conn = if u.tls {
        match Tls::connect(id, &u.host) {
            Ok(t) => Conn::Secure(id, Box::new(t)),
            Err(e) => {
                net::tcp_close(id);
                return Err(e);
            }
        }
    } else {
        Conn::Plain(id)
    };
    let host_hdr = u.authority();
    let mut req = format!("{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MaccaOS/0.1\r\nAccept: */*\r\nAccept-Encoding: gzip\r\nConnection: close\r\n", method, u.path, host_hdr).into_bytes();
    if let Some(c) = cookies::header(&u.host, &u.path, u.tls) {
        req.extend_from_slice(format!("Cookie: {}\r\n", c).as_bytes());
    }
    if let Some(b) = body {
        req.extend_from_slice(format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", b.len()).as_bytes());
    }
    req.extend_from_slice(b"\r\n");
    if let Some(b) = body {
        req.extend_from_slice(b);
    }
    if let Err(e) = conn.write(&req) {
        conn.close();
        return Err(e);
    }

    let mut raw: Vec<u8> = Vec::new();
    let mut head: Option<(usize, u16, Vec<(String, String)>)> = None;
    let (mut content_len, mut chunked): (Option<usize>, bool) = (None, false);
    let mut err: Option<String> = None;
    let mut cut = false; // koneksi putus sebelum jawaban selesai
    let t_start = timer::ticks();

    loop {
        match conn.read(&mut raw, 6000) {
            TcpRead::Data => {}
            TcpRead::Eof => break,
            TcpRead::Timeout => {
                if head.is_none() {
                    err = Some(String::from("timeout menunggu jawaban server"));
                }
                break;
            }
            TcpRead::Error(e) => {
                if head.is_none() && raw.is_empty() {
                    err = Some(String::from(e));
                }
                cut = true;
                break;
            }
        }
        if head.is_none() {
            if let Some(p) = find(&raw, b"\r\n\r\n") {
                match parse_head(&raw[..p]) {
                    Some((st, h)) => {
                        content_len = header(&h, "content-length").and_then(|v| v.trim().parse::<usize>().ok());
                        chunked = header(&h, "transfer-encoding").map_or(false, |v| v.to_ascii_lowercase().contains("chunked"));
                        head = Some((p + 4, st, h));
                    }
                    None => {
                        err = Some(String::from("jawaban server bukan HTTP"));
                        break;
                    }
                }
            }
        }
        if let Some((he, _, _)) = &head {
            let body_len = raw.len() - *he;
            if content_len.map_or(false, |cl| body_len >= cl) || (chunked && raw.ends_with(b"0\r\n\r\n")) || body_len > max_body + 4096 {
                break;
            }
        }
        if sched::cancelled() {
            err = Some(String::from("dibatalkan"));
            break;
        }
        if timer::ticks().wrapping_sub(t_start) > 6000 {
            err = Some(String::from("waktu unduh habis (60 detik)"));
            break;
        }
    }
    conn.close();
    if let Some(e) = err {
        return Err(e);
    }
    let Some((he, status, headers)) = head else {
        return Err(String::from("tidak ada jawaban dari server"));
    };
    let mut body = raw[he..].to_vec();
    if chunked {
        body = dechunk(&body);
    } else if let Some(cl) = content_len {
        body.truncate(cl);
    }
    for (_, v) in headers.iter().filter(|(k, _)| k == "set-cookie") {
        cookies::set(&u.host, &u.path, u.tls, v);
    }
    let mut cut = cut;
    if header(&headers, "content-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("gzip")) && !body.is_empty() {
        let Some((plain, short)) = gzip::gunzip(&body, max_body) else {
            return Err(String::from("data gzip dari server rusak"));
        };
        body = plain;
        cut |= short;
    }
    let truncated = cut || body.len() > max_body;
    if body.len() > max_body {
        body.truncate(max_body);
    }
    Ok(Response { status, headers, body, url: u.display(), truncated })
}

/// Permintaan HTTP dengan pengalihan otomatis (maks 5). `max_body` = batas ukuran badan jawaban yang disimpan.
/// Perilaku seperti peramban: setelah POST, pengalihan 301/302/303 diikuti dengan GET; 307/308 (yang menuntut
/// POST diulang) TIDAK diikuti otomatis, jawabannya dikembalikan apa adanya.
pub fn request(method: &str, url: &str, body: Option<&[u8]>, max_body: usize) -> Result<Response, String> {
    let mut cur = String::from(url);
    let mut method = String::from(method);
    let mut body: Option<Vec<u8>> = body.map(|b| b.to_vec());
    for hop in 0..6 {
        let u = parse_url(&cur).map_err(String::from)?;
        let ip = net::resolve_host(&u.host).ok_or_else(|| format!("tidak bisa menemukan host {} (cek: dns, ifconfig)", u.host))?;
        let r = fetch(&method, &u, ip, body.as_deref(), max_body)?;
        if matches!(r.status, 301 | 302 | 303 | 307 | 308) {
            if matches!(r.status, 307 | 308) && body.is_some() {
                return Ok(r);
            }
            if let Some(loc) = header(&r.headers, "location") {
                if hop == 5 {
                    return Err(String::from("terlalu banyak pengalihan"));
                }
                match join_url(&u, loc) {
                    Some(next) => {
                        cur = next;
                        if matches!(r.status, 301 | 302 | 303) && method != "GET" && method != "HEAD" {
                            method = String::from("GET");
                            body = None;
                        }
                        continue;
                    }
                    None => return Err(format!("pengalihan ke alamat tidak dikenal: {}", loc)),
                }
            }
        }
        return Ok(r);
    }
    Err(String::from("terlalu banyak pengalihan"))
}

/// GET dengan pengalihan otomatis.
pub fn get(url: &str, max_body: usize) -> Result<Response, String> {
    request("GET", url, None, max_body)
}

/// Ubah byte jadi teks ASCII yang aman ditampilkan (karakter non-ASCII jadi '?').
pub fn to_text(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\n' => out.push('\n'),
            '\r' => {}
            '\t' => out.push_str("    "),
            c if c.is_ascii() && !c.is_control() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

// ============================ perintah ============================

/// `curl [-i] <url>`: tampilkan badan (maks 64 KiB) sebagai teks.
pub fn curl(url: &str, show_headers: bool, data: Option<&str>) {
    let r = match request(if data.is_some() { "POST" } else { "GET" }, url, data.map(|d| d.as_bytes()), 64 * 1024) {
        Ok(r) => r,
        Err(e) => {
            println!("curl: {}", e);
            return;
        }
    };
    println!("HTTP {} ({} byte{})  {}", r.status, r.body.len(), if r.truncated { ", terpotong" } else { "" }, r.url);
    if show_headers {
        for (k, v) in &r.headers {
            println!("{}: {}", k, v);
        }
        println!();
    }
    let t = to_text(&r.body);
    print!("{}", t);
    if !t.ends_with('\n') {
        println!();
    }
}

fn default_name(url: &str) -> String {
    let path = url.trim_start_matches("http://").split('?').next().unwrap_or("");
    let seg = path.split_once('/').map_or("", |(_, p)| p).rsplit('/').next().unwrap_or("");
    if seg.is_empty() || !crate::fs::valid_name(seg) {
        String::from("index.html")
    } else {
        String::from(seg)
    }
}

/// `wget <url> [nama-berkas]`: unduh (maks 400 KiB) dan simpan ke RAM disk.
pub fn wget(url: &str, name: Option<&str>, cwd: &str) {
    println!("Mengunduh {} ...", url);
    let r = match get(url, 400 * 1024) {
        Ok(r) => r,
        Err(e) => {
            println!("wget: {}", e);
            return;
        }
    };
    if r.status != 200 {
        println!("wget: server menjawab HTTP {}", r.status);
        return;
    }
    let fname = name.map(String::from).unwrap_or_else(|| default_name(&r.url));
    let path = match crate::fs::resolve(cwd, &fname) {
        Ok(p) => p,
        Err(e) => {
            println!("wget: nama berkas: {}", e.msg());
            return;
        }
    };
    let res = crate::fs::FS.lock().write(&path, &r.body); // lock dipegang sebentar, setelah unduhan selesai
    match res {
        Ok(()) => println!("Tersimpan {} byte ke {}{}", r.body.len(), path, if r.truncated { " (terpotong di 400 KiB)" } else { "" }),
        Err(e) => println!("wget: gagal menyimpan: {}", e.msg()),
    }
}

/// Tautan dari halaman terakhir yang dibuka dengan `web`.
static LAST_LINKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Alamat tautan bernomor `n` (mulai dari 1) dari halaman `web` terakhir.
pub fn link(n: usize) -> Option<String> {
    LAST_LINKS.lock().get(n.wrapping_sub(1)).cloned()
}

/// `web <url>`: ambil halaman dan tampilkan sebagai teks dengan tautan bernomor.
pub fn browse(url: &str) {
    let r = match get(url, 160 * 1024) {
        Ok(r) => r,
        Err(e) => {
            println!("web: {}", e);
            return;
        }
    };
    let ctype = header(&r.headers, "content-type").unwrap_or("");
    let text = to_text(&r.body);
    let is_html = ctype.contains("html") || text.trim_start().starts_with('<');
    println!("[HTTP {}] {}{}", r.status, r.url, if r.truncated { "  (terpotong)" } else { "" });
    if !is_html {
        LAST_LINKS.lock().clear();
        println!("{}", text);
        return;
    }
    let base = match parse_url(&r.url) {
        Ok(b) => b,
        Err(_) => return,
    };
    let page = html::render(&text, &base, false, &[]);
    println!("== {} ==", if page.title.is_empty() { r.url.as_str() } else { page.title.as_str() });
    println!("{}", page.text);
    if !page.links.is_empty() {
        println!("\nTautan (buka dengan: web <nomor>):");
        for (i, l) in page.links.iter().enumerate() {
            println!("[{}] {}", i + 1, l);
        }
    }
    *LAST_LINKS.lock() = page.links;
}

// ============================ untuk peramban GUI ============================

/// Hasil pemuatan satu halaman oleh tugas pemuat (teks sudah memuat penanda tautan/judul).
pub struct PageResult {
    pub url: String,
    pub status: u16,
    pub title: String,
    pub text: String,
    pub links: Vec<String>,
    pub error: Option<String>,
    pub truncated: bool,
    pub forms: Vec<html::FormDef>,
    pub fields: Vec<html::FieldDef>,
    pub images: Vec<(String, String)>, // (alamat, alt), dimuat sesudah teks tampil
    pub look: Look,
}

static RESULTS: Mutex<Vec<(u32, PageResult)>> = Mutex::new(Vec::new());

/// Ambil isi lembar gaya; paling banyak 4 file eksternal, masing-masing 256 KB.
fn load_sheets(sources: Vec<html::CssSource>) -> Vec<String> {
    let mut left = 4;
    sources
        .into_iter()
        .filter_map(|s| match s {
            html::CssSource::Inline(css) => Some(css),
            html::CssSource::Link(url) => {
                if left == 0 || sched::cancelled() {
                    return None;
                }
                left -= 1;
                let r = get(&url, 256 * 1024).ok().filter(|r| r.status == 200)?;
                Some(String::from_utf8_lossy(&r.body).into_owned())
            }
        })
        .collect()
}

/// Gambar yang sudah selesai: (tugas, nomor gambar, isi).
static IMAGES: Mutex<Vec<(u32, usize, Image)>> = Mutex::new(Vec::new());

/// Unduh dan dekode gambar satu per satu (dipanggil dari tugas latar belakang).
pub fn load_images(sources: Vec<String>) {
    for (n, src) in sources.iter().enumerate() {
        if sched::cancelled() {
            return;
        }
        let img = get(src, 512 * 1024)
            .ok()
            .filter(|r| r.status == 200 && !r.truncated)
            .and_then(|r| image::decode(&r.body, (8, 30, 33))); // latar tema Macca
        if let Some(img) = img {
            if !sched::cancelled() {
                IMAGES.lock().push((sched::current_id(), n, img));
            }
        }
    }
}

/// Ambil gambar yang sudah siap milik tugas `id`.
pub fn take_images(id: u32) -> Vec<(usize, Image)> {
    let mut all = IMAGES.lock();
    let mut mine = Vec::new();
    let mut i = 0;
    while i < all.len() {
        if all[i].0 == id {
            let (_, n, img) = all.remove(i);
            mine.push((n, img));
        } else {
            i += 1;
        }
    }
    mine
}

/// Muat `url` (GET, atau POST bila `body` ada) dan susun halamannya (dipanggil dari tugas latar belakang).
pub fn fetch_page_req(method: &str, url: &str, body: Option<&[u8]>) -> PageResult {
    let mut res = PageResult {
        url: String::from(url),
        status: 0,
        title: String::new(),
        text: String::new(),
        links: Vec::new(),
        error: None,
        truncated: false,
        images: Vec::new(),
        look: Look::default(),
        forms: Vec::new(),
        fields: Vec::new(),
    };
    let r = match request(method, url, body, 160 * 1024) {
        Ok(r) => r,
        Err(e) => {
            res.error = Some(e);
            return res;
        }
    };
    res.url = r.url.clone();
    res.status = r.status;
    res.truncated = r.truncated;
    let ctype = header(&r.headers, "content-type").unwrap_or("").to_ascii_lowercase();
    let text = to_text(&r.body);
    let textual = ctype.is_empty() || ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") || ctype.contains("javascript");
    if !textual {
        res.text = format!("[Tipe konten {} tidak bisa ditampilkan di peramban. Unduh dengan: wget {}]", ctype, r.url);
        return res;
    }
    if ctype.contains("html") || text.trim_start().starts_with('<') {
        match parse_url(&r.url) {
            Ok(base) => {
                let sheets = load_sheets(html::css_sources(&text, &base));
                let p = html::render(&text, &base, true, &sheets);
                res.title = p.title;
                res.text = p.text;
                res.links = p.links;
                res.forms = p.forms;
                res.fields = p.fields;
                res.images = p.images;
                res.look = p.look;
            }
            Err(_) => res.text = text,
        }
    } else {
        res.text = text;
    }
    res
}

/// Simpan hasil untuk tugas yang sedang berjalan (maks 4 hasil tersimpan; yang terlama dibuang).
pub fn store_result(r: PageResult) {
    let mut g = RESULTS.lock();
    if g.len() >= 4 {
        g.remove(0);
    }
    g.push((sched::current_id(), r));
}

pub fn take_result(id: u32) -> Option<PageResult> {
    let mut g = RESULTS.lock();
    let i = g.iter().position(|(k, _)| *k == id)?;
    Some(g.remove(i).1)
}
