//! Buffer teks (dipakai editor mode teks dan jendela editor GUI) + editor layar penuh `edit`.

use crate::fs::{FsError, Kind, RamFs};
use crate::{console, input};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const MAX_LINE: usize = 200;
const MAX_LINES: usize = 1000;

pub enum Edit {
    None,
    Save, // Ctrl+S
    Quit, // Ctrl+Q
}

pub struct Buffer {
    pub lines: Vec<String>,
    pub cx: usize,
    pub cy: usize,
    pub dirty: bool,
}

/// Baca file jadi daftar baris. Karakter non-ASCII diganti '?', tab jadi spasi.
fn load(fs: &RamFs, name: &str) -> Result<Vec<String>, &'static str> {
    match fs.read(name) {
        Ok(data) => {
            let text = core::str::from_utf8(data).map_err(|_| "file biner, tidak bisa diedit")?;
            let mut lines: Vec<String> = text
                .split('\n')
                .map(|l| {
                    l.chars()
                        .map(|c| match c {
                            '\t' => ' ',
                            c if c.is_ascii() && !c.is_control() => c,
                            _ => '?',
                        })
                        .collect()
                })
                .collect();
            // "a\n" menghasilkan ["a", ""]: baris kosong terakhir bukan baris sungguhan
            if lines.len() > 1 && lines.last().map_or(false, |l| l.is_empty()) {
                lines.pop();
            }
            Ok(lines)
        }
        Err(FsError::NotFound) => Ok(alloc::vec![String::new()]), // file baru
        Err(e) => Err(e.msg()),
    }
}

impl Buffer {
    pub fn open(fs: &RamFs, path: &str) -> Result<Buffer, &'static str> {
        Ok(Buffer { lines: load(fs, path)?, cx: 0, cy: 0, dirty: false })
    }

    pub fn cur_len(&self) -> usize {
        self.lines[self.cy].len()
    }

    fn insert(&mut self, c: char) {
        if self.cur_len() < MAX_LINE {
            self.lines[self.cy].insert(self.cx, c);
            self.cx += 1;
            self.dirty = true;
        }
    }

    fn enter(&mut self) {
        if self.lines.len() < MAX_LINES {
            let rest = self.lines[self.cy].split_off(self.cx);
            self.cy += 1;
            self.cx = 0;
            self.lines.insert(self.cy, rest);
            self.dirty = true;
        }
    }

    fn backspace(&mut self) {
        if self.cx > 0 {
            self.lines[self.cy].remove(self.cx - 1);
            self.cx -= 1;
            self.dirty = true;
        } else if self.cy > 0 {
            let cur = self.lines.remove(self.cy);
            self.cy -= 1;
            self.cx = self.cur_len();
            self.lines[self.cy].push_str(&cur);
            self.dirty = true;
        }
    }

    fn delete(&mut self) {
        if self.cx < self.cur_len() {
            self.lines[self.cy].remove(self.cx);
            self.dirty = true;
        } else if self.cy + 1 < self.lines.len() {
            let next = self.lines.remove(self.cy + 1);
            self.lines[self.cy].push_str(&next);
            self.dirty = true;
        }
    }

    fn clamp_x(&mut self) {
        self.cx = self.cx.min(self.cur_len());
    }

    /// Teks antara dua posisi (baris, kolom), a <= b. (Semua ASCII, jadi indeks byte = kolom.)
    pub fn text_range(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let mut out = String::new();
        for y in a.0..=b.0.min(self.lines.len() - 1) {
            let l = &self.lines[y];
            let from = if y == a.0 { a.1.min(l.len()) } else { 0 };
            let to = if y == b.0 { b.1.min(l.len()) } else { l.len() };
            out.push_str(&l[from..to.max(from)]);
            if y != b.0 {
                out.push('\n');
            }
        }
        out
    }

    /// Hapus teks antara dua posisi (a <= b); kursor pindah ke `a`.
    pub fn delete_range(&mut self, a: (usize, usize), b: (usize, usize)) {
        let last = self.lines.len() - 1;
        let (a, b) = ((a.0.min(last), a.1), (b.0.min(last), b.1));
        if a.0 == b.0 {
            let l = &mut self.lines[a.0];
            let (s, e) = (a.1.min(l.len()), b.1.min(l.len()));
            if e > s {
                l.replace_range(s..e, "");
            }
        } else {
            let tail = {
                let l = &self.lines[b.0];
                String::from(&l[b.1.min(l.len())..])
            };
            let head = &mut self.lines[a.0];
            head.truncate(a.1.min(head.len()));
            head.push_str(&tail);
            self.lines.drain(a.0 + 1..=b.0);
        }
        self.cy = a.0;
        self.cx = a.1.min(self.cur_len());
        self.dirty = true;
    }

    /// Teks baris kursor (untuk disalin), diakhiri baris baru.
    pub fn line_text(&self) -> String {
        format!("{}\n", self.lines[self.cy])
    }

    /// Hapus baris kursor dan kembalikan teksnya (untuk dipotong).
    pub fn cut_line(&mut self) -> String {
        let t = self.line_text();
        if self.lines.len() == 1 {
            self.lines[0].clear();
        } else {
            self.lines.remove(self.cy);
            if self.cy >= self.lines.len() {
                self.cy = self.lines.len() - 1;
            }
        }
        self.clamp_x();
        self.dirty = true;
        t
    }

    /// Sisipkan teks (boleh banyak baris) di posisi kursor.
    pub fn insert_text(&mut self, t: &str) {
        for ch in t.chars() {
            match ch {
                '\n' => self.enter(),
                '\t' => {
                    for _ in 0..4 {
                        self.insert(' ');
                    }
                }
                c if c.is_ascii() && !c.is_control() => self.insert(c),
                _ => {}
            }
        }
    }

    pub fn to_text(&self) -> String {
        let mut data = String::new();
        if self.lines.len() == 1 && self.lines[0].is_empty() {
            return data; // file kosong tetap kosong
        }
        for l in &self.lines {
            data.push_str(l);
            data.push('\n');
        }
        data
    }

    /// Proses satu tombol. `page` = jumlah baris untuk PgUp/PgDn.
    pub fn key(&mut self, key: char, page: usize) -> Edit {
        match key {
            '\u{13}' => return Edit::Save,
            '\u{11}' => return Edit::Quit,
            '\n' => self.enter(),
            '\u{8}' => self.backspace(),
            '\u{7f}' => self.delete(),
            '\t' => {
                for _ in 0..4 {
                    self.insert(' ');
                }
            }
            input::LEFT => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cur_len();
                }
            }
            input::RIGHT => {
                if self.cx < self.cur_len() {
                    self.cx += 1;
                } else if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.cx = 0;
                }
            }
            input::UP => {
                if self.cy > 0 {
                    self.cy -= 1;
                    self.clamp_x();
                }
            }
            input::DOWN => {
                if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.clamp_x();
                }
            }
            input::HOME => self.cx = 0,
            input::END => self.cx = self.cur_len(),
            input::PGUP => {
                self.cy = self.cy.saturating_sub(page);
                self.clamp_x();
            }
            input::PGDN => {
                self.cy = (self.cy + page).min(self.lines.len() - 1);
                self.clamp_x();
            }
            c if c.is_ascii() && !c.is_control() => self.insert(c),
            _ => {}
        }
        Edit::None
    }
}

// ---------- editor layar penuh (perintah `edit`) ----------

fn draw_text(buf: &Buffer, name: &str, top: &mut usize, left: &mut usize, msg: &str, cols: usize, rows: usize) {
    let text_rows = rows - 1;

    // Atur scroll supaya kursor selalu terlihat
    if buf.cy < *top {
        *top = buf.cy;
    }
    if buf.cy >= *top + text_rows {
        *top = buf.cy + 1 - text_rows;
    }
    if buf.cx < *left {
        *left = buf.cx;
    }
    if buf.cx >= *left + cols {
        *left = buf.cx + 1 - cols;
    }

    console::clear();
    console::reset_color();

    for r in 0..text_rows {
        console::goto(0, r);
        let idx = *top + r;
        if idx < buf.lines.len() {
            let l = &buf.lines[idx];
            if l.len() > *left {
                let end = l.len().min(*left + cols);
                print!("{}", &l[*left..end]); // semua ASCII, aman dipotong per byte
            }
        } else {
            console::set_color(console::GRAY);
            print!("~");
            console::reset_color();
        }
    }

    let status = format!(
        " {}{} | Ln {}, Kol {} | {}",
        name,
        if buf.dirty { " [diubah]" } else { "" },
        buf.cy + 1,
        buf.cx + 1,
        msg
    );
    let status: String = status.chars().take(cols).collect();
    console::goto(0, rows - 1);
    console::set_color(console::MINT);
    print!("{}", status);
    console::reset_color();

    console::mark_cell(buf.cx - *left, buf.cy - *top, console::MINT);
}

pub fn run(fs: &mut RamFs, name: &str) {
    match fs.kind(name) {
        Some(Kind::Dir) => {
            println!("error: {} adalah direktori", name);
            return;
        }
        Some(Kind::File) => {}
        None => {
            if !fs.parent_is_dir(name) {
                println!("error: direktori induk tidak ada");
                return;
            }
        }
    }
    let mut buf = match Buffer::open(fs, name) {
        Ok(b) => b,
        Err(e) => {
            println!("error: {}", e);
            return;
        }
    };

    let (cols, rows) = console::dims().unwrap_or((80, 25));
    let (cols, rows) = (cols.max(20), rows.max(3));
    let text_rows = rows - 1;

    let (mut top, mut left) = (0usize, 0usize);
    let mut msg = String::from("Ctrl+S simpan | Ctrl+Q keluar");
    let mut quit_armed = false;

    console::enter_alt(); // simpan isi layar shell
    while input::pop().is_some() {} // buang sisa ketikan
    draw_text(&buf, name, &mut top, &mut left, &msg, cols, rows);

    loop {
        let Some(key) = input::pop() else {
            x86_64::instructions::hlt();
            continue;
        };

        msg.clear();
        if key != '\u{11}' {
            quit_armed = false;
        }

        match buf.key(key, text_rows) {
            Edit::Save => {
                let data = buf.to_text();
                match fs.write(name, data.as_bytes()) {
                    Ok(()) => {
                        buf.dirty = false;
                        msg = format!("Tersimpan ({} byte)", data.len());
                    }
                    Err(e) => msg = format!("GAGAL: {}", e.msg()),
                }
            }
            Edit::Quit => {
                if buf.dirty && !quit_armed {
                    quit_armed = true;
                    msg = String::from("Belum disimpan! Ctrl+Q lagi untuk keluar");
                } else {
                    break;
                }
            }
            Edit::None => {}
        }

        draw_text(&buf, name, &mut top, &mut left, &msg, cols, rows);
    }

    console::leave_alt(); // pulihkan isi layar shell
    console::reset_color();
}
