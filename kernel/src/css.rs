//! CSS warna sederhana: `color` dan `background`, selektor tunggal (tag, .kelas, #id),
//! atribut `style`, dan variabel dari `:root`. Blok `@media` dan selektor majemuk diabaikan.

use alloc::string::String;
use alloc::vec::Vec;

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Colors {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
}

impl Colors {
    /// Nilai di `top` menimpa milik `self`.
    pub fn over(self, top: Colors) -> Colors {
        Colors { fg: top.fg.or(self.fg), bg: top.bg.or(self.bg) }
    }
}

/// Warna satu halaman; `list[0]` = tanpa warna khusus.
#[derive(Clone, Default)]
pub struct Look {
    pub styled: bool,
    pub page: Colors,
    pub list: Vec<Colors>,
}

#[derive(Default)]
pub struct Sheet {
    vars: Vec<(String, String)>,
    rules: Vec<(String, String)>, // (selektor, deklarasi)
}

impl Sheet {
    pub fn add(&mut self, css: &str) {
        // buang komentar
        let mut clean = String::new();
        let mut rest = css;
        while let Some(a) = rest.find("/*") {
            clean.push_str(&rest[..a]);
            rest = rest[a + 2..].find("*/").map_or("", |b| &rest[a + 2 + b + 2..]);
        }
        clean.push_str(rest);

        let (mut depth, mut start, mut selector) = (0usize, 0usize, "");
        for (i, c) in clean.char_indices() {
            match c {
                '{' => {
                    if depth == 0 {
                        selector = clean[start..i].rsplit(';').next().unwrap_or("").trim();
                        start = i + 1;
                    }
                    depth += 1;
                }
                '}' if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        if !selector.starts_with('@') && self.rules.len() < 400 {
                            let body = &clean[start..i];
                            for s in selector.split(',').map(str::trim) {
                                if s == ":root" || s == "html" || s == "*" {
                                    for (k, v) in declarations(body).filter(|(k, _)| k.starts_with("--")) {
                                        self.vars.push((String::from(k), String::from(v)));
                                    }
                                }
                                self.rules.push((String::from(s), String::from(body)));
                            }
                        }
                        start = i + 1;
                    }
                }
                _ => {}
            }
        }
    }

    fn apply(&self, body: &str, out: &mut Colors) {
        for (k, v) in declarations(body) {
            let v = v.trim_end_matches("!important").trim();
            let v = v
                .strip_prefix("var(")
                .and_then(|x| x.strip_suffix(')'))
                .and_then(|name| self.vars.iter().rev().find(|(k, _)| k == name.trim()))
                .map_or(v, |(_, value)| value.as_str());
            match k.to_ascii_lowercase().as_str() {
                "color" => out.fg = parse_color(v).or(out.fg),
                "background" | "background-color" => {
                    out.bg = v.split_whitespace().find_map(parse_color).or_else(|| parse_color(v)).or(out.bg)
                }
                _ => {}
            }
        }
    }

    /// Warna elemen; urutan menang: tag, lalu .kelas, lalu #id, lalu atribut style.
    pub fn colors(&self, tag: &str, class: &str, id: &str, style: &str) -> Colors {
        let mut out = Colors::default();
        for level in 0..3 {
            for (sel, body) in &self.rules {
                let hit = match level {
                    0 => sel == tag,
                    1 => sel.strip_prefix('.').is_some_and(|s| class.split_whitespace().any(|c| c == s)),
                    _ => sel.strip_prefix('#').is_some_and(|s| s == id),
                };
                if hit {
                    self.apply(body, &mut out);
                }
            }
        }
        self.apply(style, &mut out);
        out
    }
}

fn declarations(body: &str) -> impl Iterator<Item = (&str, &str)> {
    body.split(';').filter_map(|d| d.split_once(':')).map(|(k, v)| (k.trim(), v.trim()))
}

pub fn parse_color(v: &str) -> Option<Rgb> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            3 => Some(((n >> 8 & 15) as u8 * 17, (n >> 4 & 15) as u8 * 17, (n & 15) as u8 * 17)),
            6 => Some(((n >> 16) as u8, (n >> 8) as u8, n as u8)),
            _ => None,
        };
    }
    if let Some(args) = v.strip_prefix("rgb(").or_else(|| v.strip_prefix("rgba(")) {
        let mut it = args.trim_end_matches(')').split([',', ' ']).filter(|x| !x.is_empty());
        let mut next = || it.next()?.trim().parse::<u8>().ok();
        return Some((next()?, next()?, next()?));
    }
    Some(match v.as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "orange" => (255, 165, 0),
        "purple" => (128, 0, 128),
        "teal" => (0, 128, 128),
        "navy" => (0, 0, 128),
        "maroon" => (128, 0, 0),
        "gold" => (255, 215, 0),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        _ => return None,
    })
}
