//! Aplikasi di dalam jendela GUI: Info Sistem, Berkas (file manager), Editor Teks, Pengaturan.
//! Koordinat klik yang diterima fungsi `click` relatif terhadap pojok kiri-atas isi jendela.

use crate::console::{self, Rgb, MINT, WHITE};
use crate::editor::{Buffer, Edit};
use crate::fs::{join, resolve, Entry, RamFs, FS};
use crate::gfx::{char_w, Surface};
use crate::gui::{accent, clip_get, clip_set, scale, trunc, Act, App, Exit, Ui, Window, BODY_BG, TITLE_H};
use crate::input;
use crate::rtc;
use crate::sched;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const GRAY: Rgb = (130, 140, 140);
const LH: i32 = 18; // tinggi baris editor
const ROW_H: i32 = 20; // tinggi baris daftar berkas
const LIST_Y: i32 = 56; // awal daftar berkas

/// Kolom [c0, c1) yang terseleksi pada baris `idx` (panjang `len`), untuk seleksi (awal, akhir).
fn sel_cols(sel: Option<((usize, usize), (usize, usize))>, idx: usize, len: usize) -> Option<(usize, usize)> {
    let (a, b) = sel?;
    let (s, e) = if a <= b { (a, b) } else { (b, a) };
    if s == e || idx < s.0 || idx > e.0 {
        return None;
    }
    let c0 = if idx == s.0 { s.1 } else { 0 };
    let c1 = if idx == e.0 { e.1 } else { len };
    if c1 > c0 { Some((c0, c1)) } else { None }
}

/// Gambar satu baris teks; kolom `sel` (relatif terhadap teks) disorot dengan `selbg`.
fn draw_line(s: &mut Surface, x: i32, y: i32, text: &str, sel: Option<(usize, usize)>, selbg: Rgb) {
    let cw = char_w() as i32;
    match sel {
        Some((a, b)) if text.is_ascii() => {
            let n = text.len();
            let (a, b) = (a.min(n), b.min(n));
            if a > 0 {
                s.text_i(x, y, &text[..a], WHITE, BODY_BG);
            }
            if b > a {
                s.fill_i(x + a as i32 * cw, y - 1, (b - a) as i32 * cw, LH, selbg);
                s.text_i(x + a as i32 * cw, y, &text[a..b], WHITE, selbg);
            }
            if b < n {
                s.text_i(x + b as i32 * cw, y, &text[b..], WHITE, BODY_BG);
            }
        }
        _ => s.text_i(x, y, text, WHITE, BODY_BG),
    }
}

fn body_dims(w: &Window) -> (i32, i32) {
    (w.w - 2, w.h - TITLE_H - 1)
}

// ============================ Berkas ============================

pub struct Files {
    pub path: String,
    entries: Vec<Entry>,
    sel: Option<usize>,
    top: usize,
    msg: String,
}

impl Files {
    pub fn new(path: &str) -> Self {
        let mut f = Files { path: String::from(path), entries: Vec::new(), sel: None, top: 0, msg: String::new() };
        f.refresh();
        f
    }

    pub fn refresh(&mut self) {
        {
            let fs = FS.lock();
            match fs.list(&self.path) {
                Ok(mut v) => {
                    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
                    self.entries = v;
                    self.msg.clear();
                }
                Err(e) => {
                    self.entries.clear();
                    self.msg = String::from(e.msg());
                }
            }
        }
        if let Some(s) = self.sel {
            if s >= self.entries.len() {
                self.sel = None;
            }
        }
        if self.top >= self.entries.len() {
            self.top = 0;
        }
    }

    fn rows(bh: i32) -> usize {
        (((bh - LIST_Y - 24) / ROW_H).max(1)) as usize
    }

    fn ensure_visible(&mut self, rows: usize) {
        if let Some(s) = self.sel {
            if s < self.top {
                self.top = s;
            } else if s >= self.top + rows {
                self.top = s + 1 - rows;
            }
        }
    }

    fn activate(&mut self, i: usize) -> Act {
        let p = join(&self.path, &self.entries[i].name);
        if self.entries[i].is_dir {
            self.path = p;
            self.sel = None;
            self.top = 0;
            self.refresh();
            Act::Redraw
        } else {
            Act::Open(p)
        }
    }

    fn go_up(&mut self) -> Act {
        if self.path == "/" {
            return Act::None;
        }
        self.path = resolve(&self.path, "..").unwrap_or_else(|_| String::from("/"));
        self.sel = None;
        self.top = 0;
        self.refresh();
        Act::Redraw
    }

    fn free_name(&self, base: &str, ext: &str) -> Option<String> {
        let fs = FS.lock();
        for n in 1..1000 {
            let p = join(&self.path, &format!("{}{}{}", base, n, ext));
            if fs.kind(&p).is_none() {
                return Some(p);
            }
        }
        None
    }

    fn new_file(&mut self) -> Act {
        let Some(p) = self.free_name("baru", ".txt") else {
            return Act::Notice(String::from("Terlalu banyak file baru"));
        };
        let r = FS.lock().touch(&p);
        match r {
            Ok(()) => {
                self.refresh();
                Act::Open(p)
            }
            Err(e) => Act::Notice(String::from(e.msg())),
        }
    }

    fn new_folder(&mut self) -> Act {
        let Some(p) = self.free_name("folder", "") else {
            return Act::Notice(String::from("Terlalu banyak folder baru"));
        };
        let r = FS.lock().mkdir(&p);
        match r {
            Ok(()) => {
                self.refresh();
                let name = p.rsplit('/').next().unwrap_or("");
                self.sel = self.entries.iter().position(|e| e.name == name);
                Act::Redraw
            }
            Err(e) => Act::Notice(String::from(e.msg())),
        }
    }

    fn delete(&mut self) -> Act {
        let Some(i) = self.sel else {
            return Act::Notice(String::from("Pilih item dulu"));
        };
        let p = join(&self.path, &self.entries[i].name);
        let r = FS.lock().remove(&p, false);
        match r {
            Ok(()) => {
                self.sel = None;
                self.refresh();
                Act::Redraw
            }
            Err(e) => Act::Notice(String::from(e.msg())),
        }
    }

    fn key(&mut self, k: char, bh: i32) -> Act {
        let rows = Self::rows(bh);
        let n = self.entries.len();
        match k {
            '\u{3}' => match self.sel {
                Some(i) => {
                    clip_set(join(&self.path, &self.entries[i].name));
                    Act::Notice(String::from("Path disalin"))
                }
                None => Act::None,
            },
            input::UP => {
                if n > 0 {
                    self.sel = Some(match self.sel {
                        Some(s) if s > 0 => s - 1,
                        _ => 0,
                    });
                    self.ensure_visible(rows);
                }
                Act::Redraw
            }
            input::DOWN => {
                if n > 0 {
                    self.sel = Some(match self.sel {
                        Some(s) => (s + 1).min(n - 1),
                        None => 0,
                    });
                    self.ensure_visible(rows);
                }
                Act::Redraw
            }
            input::PGUP => {
                if n > 0 {
                    self.sel = Some(self.sel.unwrap_or(0).saturating_sub(rows));
                    self.ensure_visible(rows);
                }
                Act::Redraw
            }
            input::PGDN => {
                if n > 0 {
                    self.sel = Some((self.sel.unwrap_or(0) + rows).min(n - 1));
                    self.ensure_visible(rows);
                }
                Act::Redraw
            }
            '\n' => match self.sel {
                Some(i) => self.activate(i),
                None => Act::None,
            },
            '\u{8}' => self.go_up(),
            '\u{7f}' => self.delete(),
            _ => Act::None,
        }
    }

    fn click(&mut self, bh: i32, x: i32, y: i32, double: bool) -> Act {
        if (6..28).contains(&y) {
            if (8..40).contains(&x) {
                return self.go_up();
            }
            if (46..110).contains(&x) {
                return self.new_file();
            }
            if (116..188).contains(&x) {
                return self.new_folder();
            }
            if (194..254).contains(&x) {
                return self.delete();
            }
            return Act::None;
        }
        let rows = Self::rows(bh);
        if y >= LIST_Y && y < LIST_Y + rows as i32 * ROW_H {
            let idx = self.top + ((y - LIST_Y) / ROW_H) as usize;
            if idx < self.entries.len() {
                self.sel = Some(idx);
                if double {
                    return self.activate(idx);
                }
                return Act::Redraw;
            }
        }
        Act::None
    }
}

fn button(s: &mut Surface, ox: i32, oy: i32, x: i32, wd: i32, label: &str) {
    let bg: Rgb = (28, 46, 46);
    s.fill_i(ox + x, oy + 6, wd, 22, bg);
    s.text_i(ox + x + 6, oy + 9, label, WHITE, bg);
}

fn draw_files(s: &mut Surface, w: &Window, f: &Files) {
    let (bw, bh) = body_dims(w);
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let cw = char_w() as i32;
    let acc = accent();

    button(s, ox, oy, 8, 32, "..");
    button(s, ox, oy, 46, 64, "File+");
    button(s, ox, oy, 116, 72, "Folder+");
    button(s, ox, oy, 194, 60, "Hapus");

    let maxc = ((bw - 16) / cw).max(4) as usize;
    s.text_i(ox + 8, oy + 34, &trunc(&f.path, maxc), acc, BODY_BG);

    let rows = Files::rows(bh);
    if f.entries.is_empty() {
        s.text_i(ox + 12, oy + LIST_Y + 4, "(kosong)", GRAY, BODY_BG);
    }
    for r in 0..rows {
        let idx = f.top + r;
        if idx >= f.entries.len() {
            break;
        }
        let e = &f.entries[idx];
        let y = oy + LIST_Y + r as i32 * ROW_H;
        let bg = if f.sel == Some(idx) { scale(acc, 62) } else { BODY_BG };
        s.fill_i(ox + 4, y, bw - 8, ROW_H, bg);
        if e.is_dir {
            s.fill_i(ox + 10, y + 5, 16, 11, (230, 190, 80));
            s.fill_i(ox + 10, y + 3, 7, 3, (200, 165, 70));
        } else {
            s.fill_i(ox + 12, y + 3, 11, 14, (220, 226, 226));
        }
        let size_txt = if e.is_dir { String::from("<dir>") } else { format!("{} B", e.size) };
        let size_w = size_txt.len() as i32 * cw;
        let name_max = ((bw - 44 - size_w - 16) / cw).max(3) as usize;
        s.text_i(ox + 34, y + 2, &trunc(&e.name, name_max), WHITE, bg);
        s.text_i(ox + bw - 10 - size_w, y + 2, &size_txt, GRAY, bg);
    }

    let st = format!("{} item   {}", f.entries.len(), f.msg);
    s.text_i(ox + 8, oy + bh - 20, &trunc(&st, maxc), GRAY, BODY_BG);
}

// ============================ Editor ============================

pub struct EditorApp {
    pub buf: Buffer,
    pub path: String,
    top: usize,
    left: usize,
    pub msg: String,
    pub armed: bool,
    sel: Option<(usize, usize)>, // jangkar seleksi (baris, kolom); ujung lainnya = kursor
}

impl EditorApp {
    pub fn open(fs: &RamFs, path: &str) -> Result<EditorApp, &'static str> {
        let buf = Buffer::open(fs, path)?;
        Ok(EditorApp { buf, path: String::from(path), top: 0, left: 0, msg: String::new(), armed: false, sel: None })
    }

    fn geom(bw: i32, bh: i32) -> (usize, usize) {
        let cols = ((bw - 16) / char_w() as i32).max(1) as usize;
        let rows = ((bh - 16 - 26) / LH).max(1) as usize;
        (cols, rows)
    }

    fn ensure_visible(&mut self, cols: usize, rows: usize) {
        if self.buf.cy < self.top {
            self.top = self.buf.cy;
        }
        if self.buf.cy >= self.top + rows {
            self.top = self.buf.cy + 1 - rows;
        }
        if self.buf.cx < self.left {
            self.left = self.buf.cx;
        }
        if self.buf.cx >= self.left + cols {
            self.left = self.buf.cx + 1 - cols;
        }
    }

    fn key(&mut self, k: char, bw: i32, bh: i32) -> Act {
        let (cols, rows) = Self::geom(bw, bh);
        if k != '\u{11}' {
            self.armed = false;
        }
        self.msg.clear();
        if self.sel.is_some() && self.sel_range().is_none() {
            self.sel = None; // seleksi kosong (jangkar = kursor): buang supaya tidak salah dianggap terpilih
        }
        let range = self.sel_range();
        match k {
            '\u{3}' => {
                let t = match range {
                    Some((a, b)) => self.buf.text_range(a, b),
                    None => self.buf.line_text(),
                };
                clip_set(t);
                return Act::Notice(String::from(if range.is_some() { "Teks disalin" } else { "Baris disalin" }));
            }
            '\u{18}' => {
                match range {
                    Some((a, b)) => {
                        clip_set(self.buf.text_range(a, b));
                        self.buf.delete_range(a, b);
                    }
                    None => clip_set(self.buf.cut_line()),
                }
                self.sel = None;
                self.ensure_visible(cols, rows);
                return Act::Redraw;
            }
            '\u{16}' => {
                if let Some((a, b)) = range {
                    self.buf.delete_range(a, b);
                }
                self.sel = None;
                let t = clip_get();
                self.buf.insert_text(&t);
                self.ensure_visible(cols, rows);
                return Act::Redraw;
            }
            '\u{8}' | '\u{7f}' if range.is_some() => {
                if let Some((a, b)) = range {
                    self.buf.delete_range(a, b);
                }
                self.sel = None;
                self.ensure_visible(cols, rows);
                return Act::Redraw;
            }
            input::LEFT | input::RIGHT | input::UP | input::DOWN | input::HOME | input::END | input::PGUP | input::PGDN => {
                self.sel = None;
            }
            c if range.is_some() && (c == '\n' || c == '\t' || (c.is_ascii() && !c.is_control())) => {
                // mengetik menggantikan teks terpilih
                if let Some((a, b)) = range {
                    self.buf.delete_range(a, b);
                }
                self.sel = None;
            }
            _ => {}
        }
        match self.buf.key(k, rows) {
            Edit::Save => {
                let text = self.buf.to_text();
                let r = FS.lock().write(&self.path, text.as_bytes());
                match r {
                    Ok(()) => {
                        self.buf.dirty = false;
                        self.msg = format!("Tersimpan ({} byte)", text.len());
                        self.ensure_visible(cols, rows);
                        return Act::Saved;
                    }
                    Err(e) => self.msg = format!("GAGAL: {}", e.msg()),
                }
            }
            Edit::Quit => return Act::Close,
            Edit::None => {}
        }
        self.ensure_visible(cols, rows);
        Act::Redraw
    }

    fn click(&mut self, bw: i32, bh: i32, x: i32, y: i32) -> Act {
        let (_, rows) = Self::geom(bw, bh);
        if x >= 8 && y >= 8 && y < 8 + rows as i32 * LH {
            let row = self.top + ((y - 8) / LH) as usize;
            let col = self.left + ((x - 8) / char_w() as i32) as usize;
            self.buf.cy = row.min(self.buf.lines.len() - 1);
            self.buf.cx = col.min(self.buf.cur_len());
            self.sel = Some((self.buf.cy, self.buf.cx)); // awal seleksi (kosong sampai digeser)
            return Act::Redraw;
        }
        Act::None
    }

    /// Posisi seleksi terurut (awal, akhir), atau None kalau tidak ada yang terpilih.
    fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.sel?;
        let c = (self.buf.cy, self.buf.cx);
        if a == c {
            None
        } else if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    /// Geser mouse dengan tombol ditahan: perluas seleksi (menggulir kalau di luar area teks).
    fn drag(&mut self, bw: i32, bh: i32, x: i32, y: i32) -> Act {
        if self.sel.is_none() {
            return Act::None;
        }
        let (cols, rows) = Self::geom(bw, bh);
        let last = self.buf.lines.len() - 1;
        let row = if y < 8 {
            self.top.saturating_sub(1)
        } else if y >= 8 + rows as i32 * LH {
            (self.top + rows).min(last)
        } else {
            self.top + ((y - 8) / LH) as usize
        };
        let col = self.left + ((x - 8).max(0) / char_w() as i32) as usize;
        self.buf.cy = row.min(last);
        self.buf.cx = col.min(self.buf.cur_len());
        self.ensure_visible(cols, rows);
        Act::Redraw
    }

    fn release(&mut self) -> Act {
        if self.sel == Some((self.buf.cy, self.buf.cx)) {
            self.sel = None;
        }
        Act::Redraw
    }
}

fn draw_editor(s: &mut Surface, w: &Window, e: &EditorApp) {
    let (bw, bh) = body_dims(w);
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let (cols, rows) = EditorApp::geom(bw, bh);
    let cw = char_w() as i32;
    let acc = accent();

    for r in 0..rows {
        let idx = e.top + r;
        if idx >= e.buf.lines.len() {
            break;
        }
        let l = &e.buf.lines[idx];
        if l.len() > e.left {
            let end = l.len().min(e.left + cols);
            let sel = e
                .sel_range()
                .and_then(|(a, b)| sel_cols(Some((a, b)), idx, l.len()))
                .map(|(c0, c1)| (c0.saturating_sub(e.left), c1.saturating_sub(e.left)));
            draw_line(s, ox + 8, oy + 8 + r as i32 * LH, &l[e.left..end], sel, scale(acc, 80)); // ASCII saja
        }
    }

    // kursor: garis bawah tebal 2 piksel
    if e.buf.cy >= e.top && e.buf.cx >= e.left {
        let (cx, cy) = (e.buf.cx - e.left, e.buf.cy - e.top);
        if cy < rows && cx < cols {
            s.fill_i(ox + 8 + cx as i32 * cw, oy + 8 + cy as i32 * LH + LH - 3, cw, 2, acc);
        }
    }

    // baris status
    s.fill_i(ox + 4, oy + bh - 24, bw - 8, 1, scale(acc, 90));
    let st = format!(
        "Ln {}, Kol {}{} {}",
        e.buf.cy + 1,
        e.buf.cx + 1,
        if e.buf.dirty { " [diubah]" } else { "" },
        if e.msg.is_empty() { "Ctrl+S simpan | Ctrl+C/X/V salin-potong-tempel baris | Ctrl+Q tutup" } else { e.msg.as_str() }
    );
    s.text_i(ox + 8, oy + bh - 20, &trunc(&st, cols), GRAY, BODY_BG);
}

// ============================ Pengaturan ============================

pub const SWATCHES: [(&str, Rgb); 6] = [
    ("Mint", (110, 210, 175)),
    ("Biru", (120, 170, 240)),
    ("Ungu", (190, 140, 240)),
    ("Oranye", (240, 160, 90)),
    ("Kuning", (240, 220, 120)),
    ("Merah muda", (240, 130, 160)),
];

fn draw_settings(s: &mut Surface, w: &Window) {
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let acc = accent();
    s.text_i(ox + 16, oy + 12, "Warna aksen", MINT, BODY_BG);
    for (i, (_, c)) in SWATCHES.iter().enumerate() {
        let x = ox + 16 + i as i32 * 54;
        let y = oy + 36;
        if *c == acc {
            s.fill_i(x - 3, y - 3, 50, 50, WHITE);
        }
        s.fill_i(x, y, 44, 44, *c);
    }

    s.text_i(ox + 16, oy + 96, "Zona waktu", MINT, BODY_BG);
    for (i, (name, off)) in rtc::ZONES.iter().enumerate() {
        let x = ox + 16 + i as i32 * 104;
        let on = i == rtc::tz_index();
        let bg = if on { scale(acc, 90) } else { (28, 46, 46) };
        s.fill_i(x, oy + 118, 96, 26, bg);
        s.text_i(x + 8, oy + 123, &format!("{} (+{})", name, off), WHITE, bg);
    }

    s.text_i(ox + 16, oy + 160, "Klik untuk mengganti. Tersimpan otomatis.", GRAY, BODY_BG);
    s.text_i(ox + 16, oy + 196, "MaccaOS v0.1.0", MINT, BODY_BG);
    s.text_i(ox + 16, oy + 216, "Kernel Rust buatan sendiri", WHITE, BODY_BG);
}

fn click_settings(x: i32, y: i32) -> Act {
    if (36..80).contains(&y) {
        for (i, (_, c)) in SWATCHES.iter().enumerate() {
            let sx = 16 + i as i32 * 54;
            if x >= sx && x < sx + 44 {
                return Act::Accent(*c);
            }
        }
    }
    if (118..144).contains(&y) {
        for i in 0..rtc::ZONES.len() {
            let sx = 16 + i as i32 * 104;
            if x >= sx && x < sx + 96 {
                return Act::Tz(i);
            }
        }
    }
    Act::None
}

// ============================ Monitor Tugas ============================

const TASK_ROWS_Y: i32 = 50;

pub struct TasksApp {
    sel: Option<usize>,
}

impl TasksApp {
    pub fn new() -> Self {
        TasksApp { sel: None }
    }

    fn kill_selected(&mut self) -> Act {
        let list = sched::list();
        match self.sel.and_then(|i| list.get(i)) {
            Some(t) if t.id != 0 => {
                if sched::kill(t.id) {
                    Act::Notice(format!("Permintaan berhenti dikirim ke tugas {}", t.id))
                } else {
                    Act::Notice(String::from("Tugas tidak ditemukan"))
                }
            }
            Some(_) => Act::Notice(String::from("Tugas kernel tidak bisa dihentikan")),
            None => Act::Notice(String::from("Pilih tugas dulu")),
        }
    }

    fn key(&mut self, k: char) -> Act {
        let n = sched::list().len();
        match k {
            input::UP => {
                self.sel = Some(self.sel.map_or(0, |s| s.saturating_sub(1)));
                Act::Redraw
            }
            input::DOWN => {
                if n > 0 {
                    self.sel = Some(self.sel.map_or(0, |s| (s + 1).min(n - 1)));
                }
                Act::Redraw
            }
            '\u{7f}' => self.kill_selected(),
            _ => Act::None,
        }
    }

    fn click(&mut self, x: i32, y: i32) -> Act {
        if (6..28).contains(&y) && (8..100).contains(&x) {
            return self.kill_selected();
        }
        if y >= TASK_ROWS_Y {
            let i = ((y - TASK_ROWS_Y) / ROW_H) as usize;
            if i < sched::list().len() {
                self.sel = Some(i);
                return Act::Redraw;
            }
        }
        Act::None
    }
}

fn draw_tasks(s: &mut Surface, w: &Window, t: &TasksApp) {
    let (bw, bh) = body_dims(w);
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let acc = accent();
    button(s, ox, oy, 8, 92, "Matikan");
    s.text_i(ox + 112, oy + 9, "atau tekan Delete", GRAY, BODY_BG);
    s.text_i(ox + 12, oy + 30, "ID   NAMA           STATUS", MINT, BODY_BG);
    let list = sched::list();
    let rows = (((bh - TASK_ROWS_Y - 26) / ROW_H).max(1)) as usize;
    for (i, task) in list.iter().enumerate().take(rows) {
        let y = oy + TASK_ROWS_Y + i as i32 * ROW_H;
        let bg = if t.sel == Some(i) { scale(acc, 62) } else { BODY_BG };
        s.fill_i(ox + 4, y, bw - 8, ROW_H, bg);
        let line = format!("{:<4} {:<14} {}", task.id, trunc(&task.name, 14), task.state);
        s.text_i(ox + 12, y + 2, &line, WHITE, bg);
    }
    let note = "Kooperatif: tugas berhenti setelah memeriksa permintaan batal.";
    s.text_i(ox + 8, oy + bh - 20, &trunc(note, ((bw - 16) / char_w() as i32).max(8) as usize), GRAY, BODY_BG);
}

// ============================ Info ============================

fn draw_info(s: &mut Surface, w: &Window, ui: &Ui) {
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let up = ui.uptime;
    let mouse_txt = if ui.mouse_ok { "PS/2 aktif" } else { "tidak terdeteksi" };
    let lines: [(String, Rgb); 8] = [
        (String::from("MaccaOS v0.1.0"), MINT),
        (format!("Layar  : {}x{}", ui.w, ui.h), WHITE),
        (format!("RAM    : {} MiB", ui.ram_mib), WHITE),
        (format!("Uptime : {}m {}s", up / 60, up % 60), WHITE),
        (format!("Mouse  : {}", mouse_txt), WHITE),
        (String::new(), WHITE),
        (String::from("Seret judul untuk menggeser jendela."), WHITE),
        (String::from("Esc = kembali ke shell teks"), GRAY),
    ];
    for (i, (t, col)) in lines.iter().enumerate() {
        s.text_i(ox + 14, oy + 12 + i as i32 * 20, t, *col, BODY_BG);
    }
}

// ============================ Terminal ============================

const TERM_MAX_LINES: usize = 500;

/// Shell di dalam jendela. Perintah dijalankan oleh `shell::execute`; outputnya
/// ditangkap lewat `console::capture_*` lalu ditampilkan di jendela ini.
pub struct Terminal {
    lines: Vec<String>,
    input: String,
    pub cwd: String,
    history: Vec<String>,
    hpos: usize,
    scroll: usize,
    ram_mib: u64,
    job: Option<u32>, // tugas yang sedang menjalankan perintah
    sel: Option<((usize, usize), (usize, usize))>, // seleksi output: (jangkar, ujung) = (baris, kolom)
}

impl Terminal {
    pub fn new(ram_mib: u64) -> Self {
        let mut t = Terminal {
            lines: Vec::new(),
            input: String::new(),
            cwd: String::from("/"),
            history: Vec::new(),
            hpos: 0,
            scroll: 0,
            ram_mib,
            job: None,
            sel: None,
        };
        t.lines.push(String::from("Terminal MaccaOS. Ketik 'help' untuk daftar perintah."));
        t
    }

    fn rows(bh: i32) -> usize {
        (((bh - 16) / LH).max(2)) as usize
    }

    fn push_text(&mut self, text: &str, cols: usize) {
        for l in text.lines() {
            if l.is_empty() {
                self.lines.push(String::new());
                continue;
            }
            let chars: Vec<char> = l.chars().collect();
            for chunk in chars.chunks(cols.max(1)) {
                self.lines.push(chunk.iter().collect());
            }
        }
        let n = self.lines.len();
        if n > TERM_MAX_LINES {
            self.lines.drain(0..n - TERM_MAX_LINES);
            self.sel = None;
        }
    }

    fn run(&mut self, cols: usize) -> Act {
        if self.job.is_some() {
            return Act::Notice(String::from("Perintah sebelumnya masih berjalan (Ctrl+C = batal)"));
        }
        let cmd = String::from(self.input.trim());
        self.input.clear();
        let echo = format!("{}> {}", self.cwd, cmd);
        self.push_text(&echo, cols);
        if cmd.is_empty() {
            return Act::Redraw;
        }
        if self.history.last() != Some(&cmd) {
            self.history.push(cmd.clone());
        }
        self.hpos = self.history.len();

        let mut parts = cmd.split_whitespace();
        let name = parts.next().unwrap_or("");
        let arg = parts.next();
        match name {
            "clear" => {
                self.lines.clear();
                self.sel = None;
            }
            "exit" => return Act::Close,
            "edit" => match arg {
                Some(a) => match resolve(&self.cwd, a) {
                    Ok(p) => return Act::Open(p), // dibuka sebagai jendela Editor
                    Err(e) => self.push_text(e.msg(), cols),
                },
                None => self.push_text("pakai: edit <file>", cols),
            },
            "reboot" => return Act::Exit(Exit::Reboot),
            "poweroff" | "shutdown" => return Act::Exit(Exit::Poweroff),
            "gui" | "logo" | "mousetest" | "color" | "panic" => {
                self.push_text("perintah ini hanya tersedia di shell teks", cols)
            }
            _ => {
                // Jalankan di tugas sendiri: GUI tetap responsif dan beberapa terminal bisa berjalan bersamaan.
                let (c, h, ram, cwd0) = (cmd.clone(), self.history.clone(), self.ram_mib, self.cwd.clone());
                let id = sched::spawn_owned("terminal", move || {
                    sched::capture_enable();
                    let mut cwd = cwd0;
                    crate::shell::run_task_command(&c, ram, &h, &mut cwd);
                    sched::set_result(cwd);
                });
                self.job = Some(id);
            }
        }
        Act::Redraw
    }

    fn key(&mut self, k: char, bw: i32, bh: i32) -> Act {
        let cols = ((bw - 16) / char_w() as i32).max(8) as usize;
        let rows = Self::rows(bh);
        match k {
            '\n' => {
                self.scroll = 0;
                return self.run(cols);
            }
            '\u{3}' => {
                if let Some(id) = self.job {
                    sched::kill(id);
                    return Act::Notice(String::from("Permintaan batal dikirim"));
                }
                if let Some(t) = self.selected_text() {
                    clip_set(t);
                    return Act::Notice(String::from("Teks disalin"));
                }
                if self.input.is_empty() {
                    return Act::None;
                }
                clip_set(self.input.clone());
                return Act::Notice(String::from("Teks disalin"));
            }
            '\u{16}' => {
                let t = clip_get();
                for c in t.lines().next().unwrap_or("").chars() {
                    if c.is_ascii() && !c.is_control() && self.input.len() < 120 {
                        self.input.push(c);
                    }
                }
                self.scroll = 0;
            }
            '\u{8}' => {
                self.input.pop();
            }
            input::UP => {
                if self.hpos > 0 {
                    self.hpos -= 1;
                    self.input = self.history[self.hpos].clone();
                }
            }
            input::DOWN => {
                if self.hpos < self.history.len() {
                    self.hpos += 1;
                    self.input = if self.hpos == self.history.len() {
                        String::new()
                    } else {
                        self.history[self.hpos].clone()
                    };
                }
            }
            input::PGUP => self.scroll = (self.scroll + rows / 2).min(self.lines.len()),
            input::PGDN => self.scroll = self.scroll.saturating_sub(rows / 2),
            c if c.is_ascii() && !c.is_control() => {
                if self.input.len() < 120 {
                    self.input.push(c);
                    self.scroll = 0;
                }
            }
            _ => return Act::None,
        }
        Act::Redraw
    }

    /// Ambil output baru dari tugas yang berjalan. Mengembalikan true kalau tampilan berubah.
    fn poll(&mut self, cols: usize) -> bool {
        let Some(id) = self.job else { return false };
        let Some((out, done, res)) = sched::drain(id) else {
            self.job = None;
            return true;
        };
        let mut changed = false;
        if !out.is_empty() {
            self.push_text(&out, cols);
            changed = true;
        }
        if done {
            if let Some(c) = res {
                self.cwd = c;
            }
            sched::release(id);
            self.job = None;
            changed = true;
        }
        changed
    }

    /// Dipanggil saat jendela ditutup: batalkan tugas dan lepaskan kepemilikan.
    fn cancel(&self) {
        if let Some(id) = self.job {
            sched::kill(id);
            sched::detach(id);
        }
    }

    fn range_text(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        let mut out = String::new();
        for y in s.0..=e.0.min(self.lines.len().saturating_sub(1)) {
            let l = &self.lines[y];
            let chars: Vec<char> = l.chars().collect();
            let from = if y == s.0 { s.1.min(chars.len()) } else { 0 };
            let to = if y == e.0 { e.1.min(chars.len()) } else { chars.len() };
            out.extend(&chars[from..to.max(from)]);
            if y != e.0 {
                out.push('\n');
            }
        }
        out
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        if a == b { None } else { Some(self.range_text(a, b)) }
    }

    /// Posisi (baris output, kolom) di bawah titik (x, y). `strict` = harus tepat di atas baris output.
    fn pos_at(&self, bh: i32, x: i32, y: i32, strict: bool) -> Option<(usize, usize)> {
        let avail = Self::rows(bh) - 1;
        let end = self.lines.len().saturating_sub(self.scroll);
        let start = end.saturating_sub(avail);
        let shown = end - start;
        if shown == 0 {
            return None;
        }
        let row = ((y - 8).max(0) / LH) as usize;
        if strict && (y < 8 || row >= shown) {
            return None;
        }
        let idx = start + row.min(shown - 1);
        let col = ((x - 8).max(0) / char_w() as i32) as usize;
        Some((idx, col.min(self.lines[idx].chars().count())))
    }

    /// Mulai seleksi di output.
    fn click(&mut self, bh: i32, x: i32, y: i32) -> Act {
        match self.pos_at(bh, x, y, true) {
            Some(p) => {
                self.sel = Some((p, p));
                Act::Redraw
            }
            None => {
                self.sel = None;
                Act::Redraw
            }
        }
    }

    fn drag(&mut self, bh: i32, x: i32, y: i32) -> Act {
        if let Some((a, _)) = self.sel {
            if let Some(p) = self.pos_at(bh, x, y, false) {
                self.sel = Some((a, p));
                return Act::Redraw;
            }
        }
        Act::None
    }

    /// Lepas tombol mouse: salin seleksi; klik tanpa geser = salin seluruh baris itu.
    fn release(&mut self) -> Act {
        let Some((a, b)) = self.sel else { return Act::None };
        let text = if a == b { self.lines.get(a.0).cloned().unwrap_or_default() } else { self.range_text(a, b) };
        if text.is_empty() {
            return Act::Redraw;
        }
        clip_set(text);
        if a == b {
            self.sel = None;
        }
        Act::Notice(String::from("Disalin"))
    }
}

fn draw_terminal(s: &mut Surface, w: &Window, t: &Terminal) {
    let (bw, bh) = body_dims(w);
    let (ox, oy) = (w.x + 1, w.y + TITLE_H);
    let cw = char_w() as i32;
    let cols = ((bw - 16) / cw).max(8) as usize;
    let rows = Terminal::rows(bh);
    let acc = accent();
    let avail = rows - 1; // baris terakhir untuk input

    let end = t.lines.len().saturating_sub(t.scroll);
    let start = end.saturating_sub(avail);
    let shown = &t.lines[start..end];
    for (i, l) in shown.iter().enumerate() {
        draw_line(s, ox + 8, oy + 8 + i as i32 * LH, l, sel_cols(t.sel, start + i, l.chars().count()), scale(acc, 80));
    }

    // baris input: "folder> teks_yang_diketik"
    let y = oy + 8 + shown.len() as i32 * LH;
    if t.job.is_some() {
        s.text_i(ox + 8, y, "(berjalan... Ctrl+C = batal)", GRAY, BODY_BG);
        return;
    }
    let prompt = format!("{}> ", t.cwd);
    let n = prompt.chars().count() + t.input.chars().count();
    let col;
    if n <= cols {
        s.text_i(ox + 8, y, &prompt, acc, BODY_BG);
        s.text_i(ox + 8 + prompt.chars().count() as i32 * cw, y, &t.input, WHITE, BODY_BG);
        col = n;
    } else {
        // terlalu panjang: tampilkan ekornya saja
        let full = format!("{}{}", prompt, t.input);
        let tail: String = full.chars().skip(n - cols).collect();
        s.text_i(ox + 8, y, &tail, WHITE, BODY_BG);
        col = cols;
    }
    let cx = (col.min(cols.saturating_sub(1))) as i32;
    s.fill_i(ox + 8 + cx * cw, y + LH - 3, cw, 2, acc);

    if t.scroll > 0 {
        let tag = format!("[-{}]", t.scroll);
        s.text_i(ox + bw - 10 - tag.len() as i32 * cw, oy + 4, &tag, acc, BODY_BG);
    }
}

// ============================ penghubung ============================

pub fn draw_body(s: &mut Surface, ui: &Ui, w: &Window) {
    match &w.app {
        App::Info => draw_info(s, w, ui),
        App::Files(f) => draw_files(s, w, f),
        App::Editor(e) => draw_editor(s, w, e),
        App::Settings => draw_settings(s, w),
        App::Terminal(t) => draw_terminal(s, w, t),
        App::Tasks(t) => draw_tasks(s, w, t),
    }
}

/// Sesuaikan isi aplikasi setelah ukuran jendela berubah (mis. posisi gulir editor).
pub fn fit(w: &mut Window) {
    let (bw, bh) = body_dims(w);
    match &mut w.app {
        App::Editor(e) => {
            let (cols, rows) = EditorApp::geom(bw, bh);
            e.ensure_visible(cols, rows);
        }
        App::Files(f) => f.ensure_visible(Files::rows(bh)),
        _ => {}
    }
}

/// Apakah isi jendela ini mendukung seleksi teks dengan mouse?
pub fn selectable(w: &Window) -> bool {
    matches!(w.app, App::Editor(_) | App::Terminal(_))
}

/// Mouse digeser dengan tombol ditahan (setelah `click`): perluas seleksi. (x, y) relatif ke isi jendela.
pub fn drag(w: &mut Window, x: i32, y: i32) -> Act {
    let (bw, bh) = body_dims(w);
    match &mut w.app {
        App::Editor(e) => e.drag(bw, bh, x, y),
        App::Terminal(t) => t.drag(bh, x, y),
        _ => Act::None,
    }
}

/// Tombol mouse dilepas setelah seleksi.
pub fn release(w: &mut Window) -> Act {
    match &mut w.app {
        App::Editor(e) => e.release(),
        App::Terminal(t) => t.release(),
        _ => Act::None,
    }
}

/// Periksa output tugas (Terminal). Mengembalikan true kalau jendela perlu digambar ulang.
pub fn poll(w: &mut Window) -> bool {
    let (bw, _) = body_dims(w);
    let cols = ((bw - 16) / char_w() as i32).max(8) as usize;
    match &mut w.app {
        App::Terminal(t) => t.poll(cols),
        _ => false,
    }
}

/// Dipanggil saat jendela ditutup.
pub fn on_close(w: &Window) {
    if let App::Terminal(t) = &w.app {
        t.cancel();
    }
}

/// Tombol keyboard untuk jendela yang sedang fokus.
pub fn key(w: &mut Window, k: char) -> Act {
    let (bw, bh) = body_dims(w);
    match &mut w.app {
        App::Files(f) => f.key(k, bh),
        App::Editor(e) => e.key(k, bw, bh),
        App::Terminal(t) => t.key(k, bw, bh),
        App::Tasks(t) => t.key(k),
        _ => Act::None,
    }
}

/// Klik di isi jendela; (x, y) relatif terhadap pojok kiri-atas isi.
pub fn click(w: &mut Window, x: i32, y: i32, double: bool) -> Act {
    let (bw, bh) = body_dims(w);
    match &mut w.app {
        App::Files(f) => f.click(bh, x, y, double),
        App::Editor(e) => e.click(bw, bh, x, y),
        App::Settings => click_settings(x, y),
        App::Terminal(t) => t.click(bh, x, y),
        App::Tasks(t) => t.click(x, y),
        App::Info => Act::None,
    }
}
