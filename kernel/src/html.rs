//! Penyaji HTML ke teks biasa: buang <script>/<style>/komentar, ubah tag blok jadi baris baru,
//! daftar jadi "* ", tautan jadi "teks[n]" (alamat dikumpulkan), gambar jadi "[gambar: alt]",
//! dan entitas (&amp; &#8217; ...) diterjemahkan ke ASCII. Masukan harus sudah ASCII (lihat `http::to_text`).

use crate::http::{join_url, Url};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub struct Page {
    pub title: String,
    pub text: String,
    pub links: Vec<String>,
}

const MAX_LINKS: usize = 60;

/// Terjemahkan satu entitas (tanpa & dan ;) ke teks ASCII; None kalau tidak dikenal.
fn entity(name: &str) -> Option<String> {
    if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            num.parse::<u32>().ok()
        };
        return code.map(|c| match c {
            160 => String::from(" "),
            169 => String::from("(c)"),
            8211 | 8212 => String::from("-"),
            8216 | 8217 => String::from("'"),
            8220 | 8221 => String::from("\""),
            8226 => String::from("*"),
            8230 => String::from("..."),
            32..=126 => String::from(c as u8 as char),
            _ => String::from("?"),
        });
    }
    let r = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "copy" => "(c)",
        "reg" => "(R)",
        "mdash" | "ndash" => "-",
        "hellip" => "...",
        "laquo" => "<<",
        "raquo" => ">>",
        "bull" | "middot" => "*",
        "lsquo" | "rsquo" => "'",
        "ldquo" | "rdquo" => "\"",
        _ => return None,
    };
    Some(String::from(r))
}

fn decode_entities(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'&' {
            if let Some(end) = s[i..].find(';').filter(|&e| e > 1 && e <= 9) {
                if let Some(r) = entity(&s[i + 1..i + end]) {
                    out.push_str(&r);
                    i += end + 1;
                    continue;
                }
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let pat = format!("{}=", name);
    let mut from = 0;
    loop {
        let p = lower[from..].find(&pat)? + from;
        if p == 0 || lower.as_bytes()[p - 1].is_ascii_whitespace() {
            let v = tag[p + pat.len()..].trim_start();
            return Some(match v.chars().next()? {
                q @ ('"' | '\'') => {
                    let inner = &v[1..];
                    String::from(&inner[..inner.find(q).unwrap_or(inner.len())])
                }
                _ => String::from(&v[..v.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(v.len())]),
            });
        }
        from = p + 1;
    }
}

fn newline(out: &mut String, n: usize) {
    if out.is_empty() {
        return;
    }
    let have = out.bytes().rev().take_while(|&c| c == b'\n').count();
    for _ in have..n {
        out.push('\n');
    }
}

fn append_collapsed(out: &mut String, s: &str) {
    for c in s.chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
}

pub fn render(html: &str, base: &Url) -> Page {
    let lower = html.to_ascii_lowercase();
    let n = html.len();
    let mut out = String::new();
    let mut title = String::new();
    let mut links: Vec<String> = Vec::new();
    let mut open_links: Vec<usize> = Vec::new(); // nomor tautan untuk tiap <a> yang terbuka (0 = tanpa nomor)
    let (mut in_pre, mut in_title) = (false, false);
    let mut i = 0;

    while i < n {
        if html.as_bytes()[i] == b'<' {
            if lower[i..].starts_with("<!--") {
                i = lower[i..].find("-->").map_or(n, |p| i + p + 3);
                continue;
            }
            let Some(rel) = lower[i..].find('>') else { break };
            let end = i + rel;
            let tag_raw = &html[i + 1..end];
            let tag_lower = &lower[i + 1..end];
            i = end + 1;
            let closing = tag_lower.starts_with('/');
            let name: String = tag_lower.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            match name.as_str() {
                "script" | "style" if !closing => {
                    let close = format!("</{}", name);
                    i = lower[i..].find(&close).map_or(n, |p| {
                        let from = i + p;
                        lower[from..].find('>').map_or(n, |q| from + q + 1)
                    });
                }
                "title" => in_title = !closing,
                "br" => out.push('\n'),
                "p" | "table" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" => newline(&mut out, 2),
                "div" | "tr" | "ul" | "ol" | "section" | "article" | "header" | "footer" | "nav" | "form" | "main" | "dl" | "dt" | "dd" => {
                    newline(&mut out, 1)
                }
                "li" if !closing => {
                    newline(&mut out, 1);
                    out.push_str("* ");
                }
                "hr" => {
                    newline(&mut out, 1);
                    out.push_str("--------------------\n");
                }
                "pre" => {
                    in_pre = !closing;
                    newline(&mut out, 1);
                }
                "td" | "th" if !closing => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push_str(" | ");
                    }
                }
                "a" => {
                    if !closing {
                        let num = match attr(tag_raw, "href").and_then(|h| join_url(base, &decode_entities(&h))) {
                            Some(u) if links.len() < MAX_LINKS => {
                                links.push(u);
                                links.len()
                            }
                            _ => 0,
                        };
                        open_links.push(num);
                    } else if let Some(k) = open_links.pop() {
                        if k > 0 {
                            out.push_str(&format!("[{}]", k));
                        }
                    }
                }
                "img" => {
                    if let Some(alt) = attr(tag_raw, "alt").filter(|a| !a.is_empty()) {
                        out.push_str(&format!("[gambar: {}]", decode_entities(&alt)));
                    }
                }
                _ => {}
            }
        } else {
            let j = html[i..].find('<').map_or(n, |p| i + p);
            let chunk = decode_entities(&html[i..j]);
            if in_title {
                append_collapsed(&mut title, &chunk);
            } else if in_pre {
                out.push_str(&chunk);
            } else {
                append_collapsed(&mut out, &chunk);
            }
            i = j;
        }
    }

    // rapikan: maksimal satu baris kosong berturut-turut, buang spasi di ujung baris
    let mut text = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.split('\n') {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(l);
        text.push('\n');
    }
    Page { title: String::from(title.trim()), text: String::from(text.trim_matches('\n')), links }
}
