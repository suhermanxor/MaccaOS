//! CSS sederhana: warna, `text-align`, `margin`, `padding`; selektor tunggal (tag, .kelas, #id),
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

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Perataan dan jarak satu elemen blok, dalam piksel.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Boxing {
    pub align: Option<Align>,
    pub margin: [u16; 4], // atas, kanan, bawah, kiri
    pub padding: [u16; 4],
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
                        if !selector.starts_with('@') && self.rules.len() < 2000 {
                            let body = &clean[start..i];
                            for s in selector.split(',').map(str::trim).filter(|s| is_simple(s)) {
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

    /// Deklarasi yang berlaku, urutan menang: tag, lalu .kelas, lalu #id, lalu atribut style.
    fn matching(&self, tag: &str, class: &str, id: &str, mut f: impl FnMut(&str)) {
        for level in 0..3 {
            for (sel, body) in &self.rules {
                let hit = match level {
                    0 => sel == tag,
                    1 => sel.strip_prefix('.').is_some_and(|s| class.split_whitespace().any(|c| c == s)),
                    _ => sel.strip_prefix('#').is_some_and(|s| s == id),
                };
                if hit {
                    f(body);
                }
            }
        }
    }

    pub fn colors(&self, tag: &str, class: &str, id: &str, style: &str) -> Colors {
        let mut out = Colors::default();
        self.matching(tag, class, id, |body| self.apply(body, &mut out));
        self.apply(style, &mut out);
        out
    }

    pub fn boxing(&self, tag: &str, class: &str, id: &str, style: &str) -> Boxing {
        let mut out = Boxing::default();
        self.matching(tag, class, id, |body| apply_box(body, &mut out));
        apply_box(style, &mut out);
        out
    }
}

/// Hanya `tag`, `.kelas`, `#id`, dan `:root` yang dipakai.
fn is_simple(s: &str) -> bool {
    let name = s.strip_prefix(['.', '#']).unwrap_or(s);
    s == ":root" || s == "*" || (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// `12px`, `1.5em`, `2rem`, atau `0`. Nilai lain (auto, %) dianggap 0.
fn length(v: &str) -> u16 {
    let (number, scale) = if let Some(n) = v.strip_suffix("px") {
        (n, 1)
    } else if let Some(n) = v.strip_suffix("rem").or_else(|| v.strip_suffix("em")) {
        (n, 16)
    } else {
        (v, 1)
    };
    // bilangan desimal tanpa float
    let (int, frac) = number.split_once('.').unwrap_or((number, ""));
    let int: u32 = if int.is_empty() { 0 } else { int.parse().unwrap_or(0) };
    let tenth = frac.bytes().next().filter(u8::is_ascii_digit).map_or(0, |b| (b - b'0') as u32);
    ((int.min(1000) * 10 + tenth) * scale / 10).min(1000) as u16
}

/// Singkatan 1 sampai 4 nilai: atas, kanan, bawah, kiri.
fn sides(v: &str) -> [u16; 4] {
    let mut n = [0u16; 4];
    let mut count = 0;
    for part in v.split_whitespace().take(4) {
        n[count] = length(part);
        count += 1;
    }
    match count {
        1 => [n[0]; 4],
        2 => [n[0], n[1], n[0], n[1]],
        3 => [n[0], n[1], n[2], n[1]],
        _ => n,
    }
}

fn apply_box(body: &str, out: &mut Boxing) {
    for (k, v) in declarations(body) {
        let v = v.trim_end_matches("!important").trim();
        let k = k.to_ascii_lowercase();
        if k == "text-align" {
            out.align = match v {
                "center" => Some(Align::Center),
                "right" | "end" => Some(Align::Right),
                "left" | "start" | "justify" => Some(Align::Left),
                _ => out.align,
            };
            continue;
        }
        let (target, side) = if let Some(rest) = k.strip_prefix("margin") {
            (&mut out.margin, rest)
        } else if let Some(rest) = k.strip_prefix("padding") {
            (&mut out.padding, rest)
        } else {
            continue;
        };
        match side {
            "" => *target = sides(v),
            "-top" => target[0] = length(v),
            "-right" => target[1] = length(v),
            "-bottom" => target[2] = length(v),
            "-left" => target[3] = length(v),
            _ => {}
        }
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
