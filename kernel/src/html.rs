//! Penyaji HTML ke teks biasa: buang <script>/<style>/komentar, ubah tag blok jadi baris baru,
//! daftar jadi "* ", tautan jadi "teks[n]" (alamat dikumpulkan), gambar jadi "[gambar: alt]",
//! dan entitas (&amp; &#8217; ...) diterjemahkan ke ASCII. Masukan harus sudah ASCII (lihat `http::to_text`).

use crate::http::{join_url, Url};
use crate::css::{Align, Colors, Look, Sheet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub struct Page {
    pub title: String,
    pub text: String,
    pub links: Vec<String>,
    pub forms: Vec<FormDef>,
    pub fields: Vec<FieldDef>,
    /// (alamat, teks alt) tiap gambar, hanya untuk peramban GUI
    pub images: Vec<(String, String)>,
    pub look: Look,
}

/// Satu <form>: alamat tujuan (sudah mutlak) dan metode.
pub struct FormDef {
    pub action: String,
    pub post: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum FieldKind {
    Text,
    Password,
    Hidden,
    Submit,
}

/// Satu kolom/tombol formulir. Untuk Submit: `label` = teks tombol, `value` = nilai yang dikirim.
/// Mode rich menandai posisinya di teks dengan \u{6}<indeks>\u{7}.
pub struct FieldDef {
    pub form: usize,
    pub name: String,
    pub kind: FieldKind,
    pub value: String,
    pub label: String,
    pub size: usize,
}

const MAX_LINKS: usize = 60;
const MAX_FORMS: usize = 8;
const MAX_FIELDS: usize = 40;

fn clean_ctl(s: String) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// Buang tag dari potongan HTML (untuk teks di dalam <button>), rapikan spasi.
fn strip_tags(s: &str) -> String {
    let mut o = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => o.push(c),
            _ => {}
        }
    }
    let d = decode_entities(&o);
    let mut r = String::new();
    for w in d.split_whitespace() {
        if !r.is_empty() {
            r.push(' ');
        }
        r.push_str(w);
    }
    r
}

/// Daftarkan kolom/tombol dan tulis penandanya ke teks (atau "[kolom: x]" di mode teks).
fn add_field(out: &mut String, fields: &mut Vec<FieldDef>, f: FieldDef, rich: bool) {
    let idx = fields.len();
    let (kind, label, name) = (f.kind, f.label.clone(), f.name.clone());
    fields.push(f);
    if kind == FieldKind::Hidden {
        return;
    }
    append_collapsed(out, " ");
    if rich {
        out.push('\u{6}');
        out.push_str(&format!("{}", idx));
        out.push('\u{7}');
    } else if kind == FieldKind::Submit {
        out.push_str(&format!("[tombol: {}]", label));
    } else {
        out.push_str(&format!("[kolom: {}]", name));
    }
    append_collapsed(out, " ");
}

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

struct Open {
    tag: String,
    color: usize,
    layout: Layout,
    bottom: u8, // baris kosong sesudah elemen ditutup
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Layout {
    align: Align,
    left: u8,
    right: u8,
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li" | "section" | "article" | "header"
            | "footer" | "nav" | "main" | "aside" | "blockquote" | "table" | "tr" | "form" | "center" | "pre"
    )
}

/// Baris kosong yang tidak dirapikan: penanda \u{1c} membuat barisnya dianggap berisi.
fn blank_lines(out: &mut String, n: u8) {
    for _ in 0..n {
        out.push_str("\n\u{1c}\n");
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

pub enum CssSource {
    Inline(String),
    Link(String),
}

/// Lembar gaya halaman, sesuai urutan di dokumen (`<style>` dan `<link rel=stylesheet>`).
pub fn css_sources(html: &str, base: &Url) -> Vec<CssSource> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(p) = lower[i..].find('<') {
        let start = i + p;
        if lower[start..].starts_with("<!--") {
            i = lower[start..].find("-->").map_or(html.len(), |e| start + e + 3);
            continue;
        }
        let Some(e) = lower[start..].find('>') else { break };
        let tag = &html[start + 1..start + e];
        i = start + e + 1;
        if lower[start..].starts_with("<style") {
            let end = lower[i..].find("</style").map_or(html.len(), |p| i + p);
            out.push(CssSource::Inline(String::from(&html[i..end])));
            i = end;
        } else if lower[start..].starts_with("<script") {
            i = lower[i..].find("</script").map_or(html.len(), |p| i + p);
        } else if lower[start..].starts_with("<link")
            && attr(tag, "rel").is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"))
            && !attr(tag, "media").is_some_and(|m| m.contains("print"))
        {
            if let Some(url) = attr(tag, "href").and_then(|h| join_url(base, &decode_entities(&h))) {
                out.push(CssSource::Link(url));
            }
        }
    }
    out
}

/// `rich` = false: tautan jadi "teks[n]" (untuk perintah `web`).
/// `rich` = true: tautan dan judul diberi penanda kontrol untuk peramban GUI:
///   \u{1}<n>\u{2} teks tautan \u{3}   dan   \u{4} judul \u{5}
pub fn render(html: &str, base: &Url, rich: bool, sheets: &[String]) -> Page {
    let lower = html.to_ascii_lowercase();
    let mut images: Vec<(String, String)> = Vec::new();
    let n = html.len();
    let mut out = String::new();
    let mut title = String::new();
    let mut links: Vec<String> = Vec::new();
    let mut open_links: Vec<usize> = Vec::new(); // nomor tautan untuk tiap <a> yang terbuka (0 = tanpa nomor)
    let mut forms: Vec<FormDef> = Vec::new();
    let mut fields: Vec<FieldDef> = Vec::new();
    let mut cur_form: Option<usize> = None;
    let (mut in_pre, mut in_title) = (false, false);
    let mut i = 0;

    // Warna CSS: kumpulkan semua <style> dulu, lalu lacak elemen yang sedang terbuka
    let mut sheet = Sheet::default();
    let mut styled = false;
    if rich {
        for css in sheets {
            sheet.add(css);
            styled = true;
        }
    }
    let mut look = Look { styled: false, page: Colors::default(), list: alloc::vec![Colors::default()] };
    let mut open: Vec<Open> = Vec::new();
    let mut root = Layout::default(); // bawaan dari <body>
    let mut layout_shown = Layout::default();
    let mut shown = 0; // nomor warna yang terakhir ditulis ke `out`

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
            if rich && closing {
                if let Some(p) = open.iter().rposition(|o| o.tag == name) {
                    let space: u8 = open[p..].iter().map(|o| o.bottom).max().unwrap_or(0);
                    open.truncate(p);
                    blank_lines(&mut out, space);
                }
            } else if rich && !matches!(name.as_str(), "" | "br" | "hr" | "img" | "input" | "meta" | "link" | "script" | "style") {
                let get = |k| attr(tag_raw, k).unwrap_or_default();
                let style = get("style");
                styled |= !style.is_empty();
                let (class, id) = (get("class"), get("id"));
                let own = sheet.colors(&name, &class, &id, &style);
                let mut boxing = sheet.boxing(&name, &class, &id, &style);
                if name == "center" || get("align").eq_ignore_ascii_case("center") {
                    boxing.align = boxing.align.or(Some(Align::Center));
                }
                if name == "html" || name == "body" {
                    look.page = look.page.over(own);
                    root.align = boxing.align.unwrap_or(root.align);
                } else {
                    // <p> dan <li> sering tidak ditutup
                    if matches!(name.as_str(), "p" | "li") && open.last().is_some_and(|o| o.tag == name) {
                        open.pop();
                    }
                    let parent = open.last().map_or(0, |o| o.color);
                    let mut layout = open.last().map_or(root, |o| o.layout);
                    let mut bottom = 0;
                    if is_block(&name) {
                        layout.align = boxing.align.unwrap_or(layout.align);
                        // 8 piksel = satu kolom teks
                        let cols = |side: usize| ((boxing.margin[side] + boxing.padding[side]) / 8).min(16) as u8;
                        layout.left = layout.left.saturating_add(cols(3)).min(24);
                        layout.right = layout.right.saturating_add(cols(1)).min(24);
                        let lines = |side: usize| ((boxing.margin[side] + boxing.padding[side] + 11) / 22).min(3) as u8;
                        blank_lines(&mut out, lines(0));
                        bottom = lines(2);
                    }
                    let mut idx = parent;
                    if own != Colors::default() && look.list.len() < 4000 {
                        let merged = look.list[parent].over(own);
                        idx = look.list.iter().position(|c| *c == merged).unwrap_or_else(|| {
                            look.list.push(merged);
                            look.list.len() - 1
                        });
                    }
                    if open.len() < 256 {
                        open.push(Open { tag: name.clone(), color: idx, layout, bottom });
                    }
                }
            }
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
                "b" | "strong" if rich => out.push(if closing { '\u{f}' } else { '\u{e}' }),
                "code" if rich => out.push(if closing { '\u{11}' } else { '\u{10}' }),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    newline(&mut out, 2);
                    if rich {
                        // h1 punya penanda sendiri; semua judul ditutup dengan \u{5}
                        out.push(match (closing, name.as_str()) {
                            (true, _) => '\u{5}',
                            (false, "h1") => '\u{12}',
                            _ => '\u{4}',
                        });
                    }
                }
                "p" | "table" | "blockquote" => newline(&mut out, 2),
                "div" | "tr" | "ul" | "ol" | "section" | "article" | "header" | "footer" | "nav" | "main" | "dl" | "dt" | "dd" => {
                    newline(&mut out, 1)
                }
                "form" => {
                    newline(&mut out, 1);
                    if !closing {
                        if forms.len() < MAX_FORMS {
                            // tanpa action: kirim ke alamat dokumen ini
                            let action = attr(tag_raw, "action")
                                .filter(|a| !a.trim().is_empty())
                                .and_then(|a| join_url(base, &decode_entities(&a)))
                                .or_else(|| join_url(base, &base.path))
                                .unwrap_or_default();
                            let post = attr(tag_raw, "method").map_or(false, |m| m.trim().eq_ignore_ascii_case("post"));
                            forms.push(FormDef { action, post });
                            cur_form = Some(forms.len() - 1);
                        }
                    } else {
                        cur_form = None;
                    }
                }
                "input" => {
                    let ty = attr(tag_raw, "type").map(|t| t.trim().to_ascii_lowercase()).unwrap_or_default();
                    let kind = match ty.as_str() {
                        "hidden" => Some(FieldKind::Hidden),
                        "submit" => Some(FieldKind::Submit),
                        "password" => Some(FieldKind::Password),
                        "" | "text" | "search" | "email" | "url" | "tel" | "number" => Some(FieldKind::Text),
                        _ => None,
                    };
                    match (kind, cur_form) {
                        (Some(k), Some(f)) if fields.len() < MAX_FIELDS => {
                            let name = clean_ctl(attr(tag_raw, "name").map(|v| decode_entities(&v)).unwrap_or_default());
                            let value = clean_ctl(attr(tag_raw, "value").map(|v| decode_entities(&v)).unwrap_or_default());
                            let size = attr(tag_raw, "size").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(20).clamp(4, 60);
                            let (value, label) = if k == FieldKind::Submit {
                                let v = if value.is_empty() { String::from("Kirim") } else { value };
                                (v.clone(), v)
                            } else {
                                (value, String::new())
                            };
                            add_field(&mut out, &mut fields, FieldDef { form: f, name, kind: k, value, label, size }, rich);
                        }
                        (None, _) if ty != "button" && ty != "reset" && ty != "image" => {
                            out.push_str(&format!("[kolom {} belum didukung]", ty));
                        }
                        _ => {}
                    }
                }
                "textarea" if !closing => {
                    // isi awal = teks sampai </textarea>; ditampilkan sebagai kolom satu baris
                    let close = lower[i..].find("</textarea").map_or(n, |p| i + p);
                    let initial = clean_ctl(decode_entities(&html[i..close]));
                    i = lower[close..].find('>').map_or(n, |q| close + q + 1);
                    if let (Some(f), true) = (cur_form, fields.len() < MAX_FIELDS) {
                        let name = clean_ctl(attr(tag_raw, "name").map(|v| decode_entities(&v)).unwrap_or_default());
                        let size = attr(tag_raw, "cols").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(40).clamp(8, 60);
                        let value = String::from(initial.trim());
                        add_field(&mut out, &mut fields, FieldDef { form: f, name, kind: FieldKind::Text, value, label: String::new(), size }, rich);
                    }
                }
                "button" if !closing => {
                    let close = lower[i..].find("</button").map_or(n, |p| i + p);
                    let inner = strip_tags(&html[i..close]);
                    i = lower[close..].find('>').map_or(n, |q| close + q + 1);
                    let ty = attr(tag_raw, "type").map(|t| t.trim().to_ascii_lowercase()).unwrap_or_else(|| String::from("submit"));
                    if ty == "submit" {
                        if let (Some(f), true) = (cur_form, fields.len() < MAX_FIELDS) {
                            let label = if inner.is_empty() { String::from("Kirim") } else { inner };
                            let value = clean_ctl(attr(tag_raw, "value").map(|v| decode_entities(&v)).unwrap_or_else(|| label.clone()));
                            let name = clean_ctl(attr(tag_raw, "name").map(|v| decode_entities(&v)).unwrap_or_default());
                            add_field(&mut out, &mut fields, FieldDef { form: f, name, kind: FieldKind::Submit, value, label, size: 0 }, rich);
                        }
                    }
                }
                "select" if !closing => {
                    let close = lower[i..].find("</select").map_or(n, |p| i + p);
                    i = lower[close..].find('>').map_or(n, |q| close + q + 1);
                    out.push_str("[pilihan belum didukung]");
                }
                "li" if !closing => {
                    newline(&mut out, 1);
                    out.push_str(if rich { "\u{14} " } else { "* " });
                }
                "hr" => {
                    newline(&mut out, 1);
                    out.push_str(if rich { "\u{13}\n" } else { "--------------------\n" });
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
                        if rich && num > 0 {
                            out.push('\u{1}');
                            out.push_str(&format!("{}", num));
                            out.push('\u{2}');
                        }
                    } else if let Some(k) = open_links.pop() {
                        if k > 0 {
                            if rich {
                                out.push('\u{3}');
                            } else {
                                out.push_str(&format!("[{}]", k));
                            }
                        }
                    }
                }
                "img" => {
                    let alt = attr(tag_raw, "alt").map(|a| decode_entities(&a)).unwrap_or_default();
                    let src = attr(tag_raw, "src").and_then(|s| join_url(base, &decode_entities(&s)));
                    match src {
                        // penanda \u{15}n\u{16}; maksimal 6 gambar per halaman
                        Some(src) if rich && images.len() < 6 => {
                            out.push_str(&format!("\u{15}{}\u{16}", images.len()));
                            images.push((src, alt));
                        }
                        _ if !alt.is_empty() => out.push_str(&format!("[gambar: {}]", alt)),
                        _ => {}
                    }
                }
                _ => {}
            }
        } else {
            let j = html[i..].find('<').map_or(n, |p| i + p);
            let chunk = decode_entities(&html[i..j]);
            let visible = rich && !in_title && !chunk.trim().is_empty();
            let layout = open.last().map_or(root, |o| o.layout);
            if visible && layout != layout_shown {
                out.push_str(&format!("\u{1a}{},{},{}\u{1b}", layout.align as u8, layout.left, layout.right));
                layout_shown = layout;
            }
            let want = open.last().map_or(0, |o| o.color);
            if rich && !in_title && want != shown && !chunk.trim().is_empty() {
                out.push_str(&format!("\u{17}{}\u{18}", want));
                shown = want;
            }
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
    Page { title: String::from(title.trim()), text: String::from(text.trim_matches('\n')), links, forms, fields, images, look: Look { styled, ..look } }
}
