//! Desktop MaccaOS: wallpaper logo + ikon, banyak jendela (fokus, urutan tumpukan,
//! minimize), taskbar dengan jam, menu mulai, dan aplikasi (lihat apps.rs).
//! Digambar ke back buffer; hanya bagian yang berubah (dirty rectangle) disalin ke layar.

use crate::allocator::ALLOCATOR;
use crate::apps::{self, Browser, EditorApp, Files, TasksApp, Terminal};
use crate::console::{self, Rgb, MINT, WHITE};
use crate::cursor::Cursor;
use crate::fs::FS;
use crate::gfx::{char_w, Surface};
use crate::splash::{LOGO, LOGO_H, LOGO_W};
use crate::{i2c_hid, input, mouse, net, persist, power, rtc, sched, settings, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bootloader_api::info::FrameBufferInfo;
use core::sync::atomic::{AtomicU32, Ordering};
use spin::Mutex;

pub const BODY_BG: Rgb = (14, 24, 26);
const BG: Rgb = (6, 14, 15);
const TASKBAR: Rgb = (14, 26, 28);
const GRAY: Rgb = (130, 140, 140);
pub const TB_H: i32 = 32;
pub const TITLE_H: i32 = 26;

// ---------- warna aksen (bisa diganti di Pengaturan) ----------

static ACCENT: AtomicU32 = AtomicU32::new(0x6E_D2_AF); // mint (110, 210, 175)

pub fn accent() -> Rgb {
    let v = ACCENT.load(Ordering::Relaxed);
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn set_accent(c: Rgb) {
    ACCENT.store(((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32, Ordering::Relaxed);
}

// ---------- clipboard (dipakai bersama oleh semua jendela) ----------

static CLIP: Mutex<String> = Mutex::new(String::new());

pub fn clip_set(s: String) {
    *CLIP.lock() = s;
}

pub fn clip_get() -> String {
    CLIP.lock().clone()
}

/// Gelapkan warna: n/255 dari terang aslinya.
pub fn scale(c: Rgb, n: u16) -> Rgb {
    (
        ((c.0 as u16 * n) / 255) as u8,
        ((c.1 as u16 * n) / 255) as u8,
        ((c.2 as u16 * n) / 255) as u8,
    )
}

/// Potong teks ke `n` karakter (diakhiri "~" kalau terpotong).
pub fn trunc(t: &str, n: usize) -> String {
    if t.chars().count() <= n {
        String::from(t)
    } else {
        let head: String = t.chars().take(n.saturating_sub(1)).collect();
        format!("{}~", head)
    }
}

// ---------- persegi + dirty rectangle ----------

#[derive(Clone, Copy)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32, // eksklusif
    pub y1: i32, // eksklusif
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x0: x, y0: y, x1: x + w, y1: y + h }
    }
    pub fn w(&self) -> i32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> i32 {
        self.y1 - self.y0
    }
    fn union(self, o: Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    fn intersect(self, o: Rect) -> Option<Rect> {
        let r = Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) };
        if r.x0 < r.x1 && r.y0 < r.y1 { Some(r) } else { None }
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

fn mark(dirty: &mut Option<Rect>, r: Rect) {
    *dirty = Some(match *dirty {
        Some(o) => o.union(r),
        None => r,
    });
}

// ---------- tipe utama ----------

#[derive(Clone, Copy, PartialEq)]
pub enum Exit {
    Shell,
    Reboot,
    Poweroff,
}

/// Hasil dari aplikasi untuk ditindaklanjuti GUI.
pub enum Act {
    None,
    Redraw,
    Close,
    Saved,
    Open(String),
    Notice(String),
    Accent(Rgb),
    Tz(usize),
    Exit(Exit),
}

pub enum App {
    Info,
    Files(Files),
    Editor(EditorApp),
    Terminal(Terminal),
    Tasks(TasksApp),
    Browser(Browser),
    Settings,
}

pub struct Window {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub minimized: bool,
    /// ukuran sebelum dimaksimalkan (Some = sedang maksimal)
    pub restore: Option<Rect>,
    pub app: App,
}

impl Window {
    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }
    fn title_rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w - 80, TITLE_H)
    }
    fn max_rect(&self) -> Rect {
        Rect::new(self.x + self.w - 74, self.y + 4, 20, 18)
    }
    fn grip_rect(&self) -> Rect {
        Rect::new(self.x + self.w - 16, self.y + self.h - 16, 16, 16)
    }
    fn min_rect(&self) -> Rect {
        Rect::new(self.x + self.w - 50, self.y + 4, 20, 18)
    }
    fn close_rect(&self) -> Rect {
        Rect::new(self.x + self.w - 26, self.y + 4, 20, 18)
    }
    fn body_rect(&self) -> Rect {
        Rect::new(self.x + 1, self.y + TITLE_H, self.w - 2, self.h - TITLE_H - 1)
    }
    pub fn title(&self) -> String {
        match &self.app {
            App::Info => String::from("Info Sistem"),
            App::Files(f) => format!("Berkas  {}", f.path),
            App::Editor(e) => format!("{}{}", e.path, if e.buf.dirty { " *" } else { "" }),
            App::Terminal(t) => format!("Terminal  {}", t.cwd),
            App::Tasks(_) => String::from("Monitor Tugas"),
            App::Browser(b) => b.title_text(),
            App::Settings => String::from("Pengaturan"),
        }
    }
}

pub struct Ui {
    pub w: i32,
    pub h: i32,
    pub windows: Vec<Window>, // urutan tumpukan: elemen terakhir = paling depan
    next_id: u32,
    spawn: i32,
    pub clock: String,
    pub uptime: u64,
    pub ram_mib: u64,
    pub mouse_ok: bool,
    menu_open: bool,
    menu_hover: Option<usize>,
    icon_sel: Option<usize>,
    notice: Option<(String, u64)>,
    last_click: Option<(u64, u32, i32, i32)>, // (tick, id jendela/0=desktop, x, y)
}

impl Ui {
    fn focus_index(&self) -> Option<usize> {
        self.windows.iter().rposition(|w| !w.minimized)
    }
    fn has_dirty_editor(&self) -> bool {
        self.windows.iter().any(|w| matches!(&w.app, App::Editor(e) if e.buf.dirty))
    }
    fn start_button(&self) -> Rect {
        Rect::new(4, self.h - TB_H + 4, 110, TB_H - 8)
    }
    fn clock_rect(&self) -> Rect {
        Rect::new(self.w - 200, self.h - TB_H, 200, TB_H)
    }
    fn taskbar_rect(&self) -> Rect {
        Rect::new(0, self.h - TB_H, self.w, TB_H)
    }
}

#[derive(Clone, Copy)]
struct Drag {
    id: u32,
    ox: i32,
    oy: i32,
    resize: bool,
    select: bool,
    w0: i32,
    h0: i32,
    mx0: i32,
    my0: i32,
}

/// Ukuran minimum jendela menurut aplikasinya.
fn min_size(app: &App) -> (i32, i32) {
    match app {
        App::Info => (320, 200),
        App::Files(_) => (380, 260),
        App::Editor(_) => (320, 200),
        App::Terminal(_) => (320, 160),
        App::Tasks(_) => (380, 200),
        App::Browser(_) => (420, 260),
        App::Settings => (360, 262),
    }
}

fn clock_string() -> String {
    let mut t = rtc::now();
    t.add_hours(rtc::tz_offset());
    format!("{:02}:{:02}:{:02} {}", t.hour, t.minute, t.second, rtc::tz_name())
}

// ---------- menu mulai + ikon desktop ----------

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Files,
    Editor,
    Terminal,
    Browser,
    Tasks,
    Info,
    Settings,
    Shell,
    Reboot,
    Poweroff,
}

const MENU: [Option<(&str, Item)>; 11] = [
    Some(("Berkas", Item::Files)),
    Some(("Editor Teks", Item::Editor)),
    Some(("Terminal", Item::Terminal)),
    Some(("Peramban", Item::Browser)),
    Some(("Monitor Tugas", Item::Tasks)),
    Some(("Info Sistem", Item::Info)),
    Some(("Pengaturan", Item::Settings)),
    None,
    Some(("Shell Teks  (Esc)", Item::Shell)),
    Some(("Mulai Ulang", Item::Reboot)),
    Some(("Matikan", Item::Poweroff)),
];
const MENU_HEAD: i32 = 34;
const ITEM_H: i32 = 28;
const SEP_H: i32 = 10;
const MENU_W: i32 = 220;

fn menu_height() -> i32 {
    MENU_HEAD + MENU.iter().map(|m| if m.is_some() { ITEM_H } else { SEP_H }).sum::<i32>() + 4
}

fn menu_rect(ui: &Ui) -> Rect {
    Rect::new(4, ui.h - TB_H - menu_height() - 4, MENU_W, menu_height())
}

fn menu_rows(ui: &Ui) -> Vec<(Rect, Option<(&'static str, Item)>)> {
    let mr = menu_rect(ui);
    let mut y = mr.y0 + MENU_HEAD;
    let mut out = Vec::new();
    for m in MENU.iter() {
        let h = if m.is_some() { ITEM_H } else { SEP_H };
        out.push((Rect::new(mr.x0 + 4, y, MENU_W - 8, h), *m));
        y += h;
    }
    out
}

const ICONS: [(&str, Item); 7] = [
    ("Berkas", Item::Files),
    ("Editor", Item::Editor),
    ("Terminal", Item::Terminal),
    ("Web", Item::Browser),
    ("Tugas", Item::Tasks),
    ("Info", Item::Info),
    ("Pengaturan", Item::Settings),
];

fn icon_rect(i: usize) -> Rect {
    Rect::new(14, 14 + i as i32 * 90, 92, 84)
}

// ---------- menggambar ----------

fn draw_wallpaper(s: &mut Surface, clip: Rect, ui: &Ui) {
    s.fill_i(clip.x0, clip.y0, clip.w(), clip.h(), BG);

    // Logo ditambahkan (additive) ke latar dengan intensitas ~40%, jadi tepinya
    // yang hitam tidak membentuk kotak.
    let (lw, lh) = (LOGO_W as i32, LOGO_H as i32);
    let lx = (ui.w - lw) / 2;
    let ly = (ui.h - TB_H - lh) / 2;
    let Some(r) = clip.intersect(Rect::new(lx, ly, lw, lh)) else { return };
    let add = |bg: u8, l: u8| (bg as u16 + ((l as u16 * 100) >> 8)).min(255) as u8;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let i = (((y - ly) * lw + (x - lx)) * 3) as usize;
            s.put(x as usize, y as usize, (add(BG.0, LOGO[i]), add(BG.1, LOGO[i + 1]), add(BG.2, LOGO[i + 2])));
        }
    }
}

fn draw_icon(s: &mut Surface, i: usize, selected: bool) {
    let r = icon_rect(i);
    let acc = accent();
    let bg = if selected { scale(acc, 50) } else { BG };
    if selected {
        s.fill_i(r.x0, r.y0, r.w(), r.h(), bg);
    }
    let (cx, cy) = (r.x0 + 22, r.y0 + 6); // kotak gambar 48x48
    match ICONS[i].1 {
        Item::Files => {
            s.fill_i(cx + 2, cy + 8, 20, 8, (200, 165, 70));
            s.fill_i(cx + 2, cy + 14, 44, 30, (230, 190, 80));
            s.fill_i(cx + 2, cy + 22, 44, 22, (240, 205, 100));
        }
        Item::Editor => {
            s.fill_i(cx + 8, cy + 2, 32, 44, (235, 240, 240));
            s.fill_i(cx + 8, cy + 2, 32, 6, acc);
            for k in 0..4 {
                s.fill_i(cx + 13, cy + 14 + k * 8, 22, 2, (120, 130, 130));
            }
        }
        Item::Terminal => {
            s.fill_i(cx + 2, cy + 6, 44, 36, scale(acc, 150));
            s.fill_i(cx + 4, cy + 8, 40, 32, (10, 16, 18));
            s.text_i(cx + 9, cy + 16, ">_", acc, (10, 16, 18));
        }
        Item::Browser => {
            s.fill_i(cx + 2, cy + 6, 44, 36, scale(acc, 150));
            s.fill_i(cx + 4, cy + 12, 40, 28, (10, 16, 18));
            s.fill_i(cx + 4, cy + 8, 40, 4, scale(acc, 90));
            s.text_i(cx + 8, cy + 18, "www", acc, (10, 16, 18));
        }
        Item::Tasks => {
            s.fill_i(cx + 2, cy + 6, 44, 36, scale(acc, 150));
            s.fill_i(cx + 4, cy + 8, 40, 32, (10, 16, 18));
            for (k, h) in [14, 24, 8, 18].iter().enumerate() {
                s.fill_i(cx + 8 + k as i32 * 9, cy + 38 - h, 6, *h, acc);
            }
        }
        Item::Info => {
            s.fill_i(cx + 4, cy + 4, 40, 40, scale(acc, 150));
            s.fill_i(cx + 21, cy + 10, 6, 6, WHITE);
            s.fill_i(cx + 21, cy + 20, 6, 18, WHITE);
        }
        Item::Settings => {
            for k in 0..3 {
                s.fill_i(cx + 4, cy + 10 + k * 14, 40, 4, (120, 135, 135));
                s.fill_i(cx + 10 + k * 12, cy + 6 + k * 14, 8, 12, acc);
            }
        }
        _ => {}
    }
    let label = ICONS[i].0;
    let tx = r.x0 + (r.w() - label.len() as i32 * char_w() as i32) / 2;
    s.text_i(tx, r.y0 + 58, label, WHITE, bg);
}

fn draw_frame(s: &mut Surface, w: &Window, active: bool) {
    let acc = accent();
    let (border, title_bg) = if active { (scale(acc, 150), scale(acc, 62)) } else { ((60, 76, 76), (28, 40, 40)) };
    s.fill_i(w.x, w.y, w.w, w.h, border);
    s.fill_i(w.x + 1, w.y + 1, w.w - 2, TITLE_H - 1, title_bg);
    s.fill_i(w.x + 1, w.y + TITLE_H, w.w - 2, w.h - TITLE_H - 1, BODY_BG);

    let maxc = ((w.w - 70) / char_w() as i32).max(3) as usize;
    let tcol = if active { WHITE } else { (170, 180, 180) };
    s.text_i(w.x + 10, w.y + 5, &trunc(&w.title(), maxc), tcol, title_bg);

    let m = w.min_rect();
    s.fill_i(m.x0, m.y0, m.w(), m.h(), (70, 86, 86));
    s.text_i(m.x0 + 6, m.y0 - 1, "_", WHITE, (70, 86, 86));
    let mx = w.max_rect();
    s.fill_i(mx.x0, mx.y0, mx.w(), mx.h(), (70, 86, 86));
    let (sx, sy) = (mx.x0 + 5, mx.y0 + 4);
    s.fill_i(sx, sy, 10, 1, WHITE);
    s.fill_i(sx, sy + 7, 10, 1, WHITE);
    s.fill_i(sx, sy, 1, 8, WHITE);
    s.fill_i(sx + 9, sy, 1, 8, WHITE);
    if w.restore.is_none() {
        // pegangan ubah-ukuran di pojok kanan-bawah
        for (dx, dy) in [(5, 5), (9, 5), (5, 9)] {
            s.fill_i(w.x + w.w - dx, w.y + w.h - dy, 2, 2, (170, 180, 180));
        }
    }
    let c = w.close_rect();
    s.fill_i(c.x0, c.y0, c.w(), c.h(), (150, 60, 60));
    s.text_i(c.x0 + 6, c.y0 + 1, "x", WHITE, (150, 60, 60));
}

/// Indeks jendela untuk tombol taskbar, berurutan menurut id (stabil, tidak ikut urutan tumpukan).
fn task_buttons(ui: &Ui) -> Vec<(Rect, usize)> {
    let mut idxs: Vec<usize> = (0..ui.windows.len()).collect();
    idxs.sort_by_key(|&i| ui.windows[i].id);
    let (bw, gap) = (150, 4);
    let max = (((ui.w - 124 - 210) / (bw + gap)).max(0)) as usize;
    idxs.into_iter()
        .take(max)
        .enumerate()
        .map(|(n, i)| (Rect::new(124 + n as i32 * (bw + gap), ui.h - TB_H + 4, bw, TB_H - 8), i))
        .collect()
}

fn draw_taskbar(s: &mut Surface, ui: &Ui) {
    let acc = accent();
    let y = ui.h - TB_H;
    s.fill_i(0, y, ui.w, TB_H, TASKBAR);
    s.fill_i(0, y, ui.w, 1, scale(acc, 150));

    let b = ui.start_button();
    let bg = if ui.menu_open { scale(acc, 70) } else { (20, 36, 38) };
    s.fill_i(b.x0, b.y0, b.w(), b.h(), bg);
    s.text_i(b.x0 + 14, b.y0 + 4, "MaccaOS", acc, bg);

    let focus = ui.focus_index();
    for (r, i) in task_buttons(ui) {
        let w = &ui.windows[i];
        let bg = if Some(i) == focus {
            scale(acc, 70)
        } else if w.minimized {
            (16, 28, 30)
        } else {
            (26, 44, 46)
        };
        s.fill_i(r.x0, r.y0, r.w(), r.h(), bg);
        let col = if w.minimized { GRAY } else { WHITE };
        s.text_i(r.x0 + 8, r.y0 + 4, &trunc(&w.title(), 15), col, bg);
    }

    let cw = char_w() as i32;
    let cx = ui.w - ui.clock.len() as i32 * cw - 12;
    s.text_i(cx, y + 8, &ui.clock, WHITE, TASKBAR);
    if let Some((msg, _)) = &ui.notice {
        let nx = cx - 24 - msg.chars().count() as i32 * cw;
        s.text_i(nx, y + 8, msg, acc, TASKBAR);
    }
}

fn draw_menu(s: &mut Surface, ui: &Ui) {
    let acc = accent();
    let r = menu_rect(ui);
    s.fill_i(r.x0 - 1, r.y0 - 1, r.w() + 2, r.h() + 2, scale(acc, 150));
    s.fill_i(r.x0, r.y0, r.w(), r.h(), (16, 28, 30));
    s.text_i(r.x0 + 14, r.y0 + 9, "MaccaOS", acc, (16, 28, 30));
    s.fill_i(r.x0 + 8, r.y0 + MENU_HEAD - 6, r.w() - 16, 1, scale(acc, 90));
    for (k, (ir, item)) in menu_rows(ui).iter().enumerate() {
        match item {
            Some((label, _)) => {
                let hot = ui.menu_hover == Some(k);
                let bg = if hot { scale(acc, 70) } else { (16, 28, 30) };
                s.fill_i(ir.x0, ir.y0, ir.w(), ir.h(), bg);
                s.text_i(ir.x0 + 12, ir.y0 + 6, label, WHITE, bg);
            }
            None => s.fill_i(ir.x0 + 8, ir.y0 + ir.h() / 2, ir.w() - 16, 1, (60, 76, 76)),
        }
    }
}

fn render(s: &mut Surface, clip: Rect, ui: &Ui) {
    s.set_clip(clip.x0 as usize, clip.y0 as usize, clip.x1 as usize, clip.y1 as usize);
    draw_wallpaper(s, clip, ui);
    for i in 0..ICONS.len() {
        if icon_rect(i).intersect(clip).is_some() {
            draw_icon(s, i, ui.icon_sel == Some(i));
        }
    }
    let focus = ui.focus_index();
    for (i, w) in ui.windows.iter().enumerate() {
        if !w.minimized && w.rect().intersect(clip).is_some() {
            draw_frame(s, w, Some(i) == focus);
            apps::draw_body(s, ui, w);
        }
    }
    draw_taskbar(s, ui);
    if ui.menu_open {
        draw_menu(s, ui);
    }
}

/// Salin satu persegi dari back buffer ke layar.
fn blit(front: &mut [u8], back: &[u8], info: &FrameBufferInfo, r: Rect) {
    let bpp = info.bytes_per_pixel;
    let row = info.stride * bpp;
    for y in r.y0..r.y1 {
        let a = y as usize * row + r.x0 as usize * bpp;
        let b = y as usize * row + r.x1 as usize * bpp;
        front[a..b].copy_from_slice(&back[a..b]);
    }
}

// ---------- operasi jendela ----------

fn mark_taskbar(ui: &Ui, d: &mut Option<Rect>) {
    mark(d, ui.taskbar_rect());
}

fn mark_focus(ui: &Ui, d: &mut Option<Rect>) {
    if let Some(k) = ui.focus_index() {
        mark(d, ui.windows[k].rect());
    }
}

fn set_notice(ui: &mut Ui, msg: String, d: &mut Option<Rect>) {
    ui.notice = Some((msg, ui.uptime + 4));
    mark_taskbar(ui, d);
}

fn close_menu(ui: &mut Ui, d: &mut Option<Rect>) {
    if ui.menu_open {
        mark(d, menu_rect(ui));
        ui.menu_open = false;
        ui.menu_hover = None;
        mark_taskbar(ui, d);
    }
}

/// Bawa jendela ke depan dan pulihkan kalau terminimalkan.
fn raise(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    let old_top = ui.focus_index().map(|k| ui.windows[k].rect());
    let mut w = ui.windows.remove(i);
    w.minimized = false;
    mark(d, w.rect());
    if let Some(r) = old_top {
        mark(d, r);
    }
    ui.windows.push(w);
    mark_taskbar(ui, d);
}

fn show(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    if i + 1 != ui.windows.len() || ui.windows[i].minimized {
        raise(ui, i, d);
    }
}

fn minimize(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    ui.windows[i].minimized = true;
    mark(d, ui.windows[i].rect());
    mark_focus(ui, d);
    mark_taskbar(ui, d);
}

/// Maksimalkan jendela (isi layar di atas taskbar) atau kembalikan ke ukuran semula.
fn toggle_max(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    let old = ui.windows[i].rect();
    let (fw, fh) = (ui.w, ui.h - TB_H);
    {
        let w = &mut ui.windows[i];
        if let Some(r) = w.restore.take() {
            w.x = r.x0;
            w.y = r.y0;
            w.w = r.w();
            w.h = r.h();
        } else {
            w.restore = Some(old);
            w.x = 0;
            w.y = 0;
            w.w = fw;
            w.h = fh;
        }
        apps::fit(w);
    }
    mark(d, old);
    mark(d, ui.windows[i].rect());
}

fn close_window(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    let r = ui.windows[i].rect();
    if let App::Editor(e) = &mut ui.windows[i].app {
        if e.buf.dirty && !e.armed {
            e.armed = true;
            e.msg = String::from("Belum disimpan! Tutup lagi untuk membuang perubahan");
            mark(d, r);
            return;
        }
    }
    apps::on_close(&ui.windows[i]); // Terminal: batalkan tugas yang masih berjalan
    ui.windows.remove(i);
    mark(d, r);
    mark_focus(ui, d);
    mark_taskbar(ui, d);
}

fn spawn(ui: &mut Ui, w: i32, h: i32, app: App, d: &mut Option<Rect>) {
    let old_top = ui.focus_index().map(|k| ui.windows[k].rect());
    let n = ui.spawn;
    ui.spawn = (ui.spawn + 1) % 6;
    let x = (140 + n * 30).min((ui.w - w).max(0));
    let y = (30 + n * 30).min((ui.h - TB_H - h).max(0));
    let id = ui.next_id;
    ui.next_id += 1;
    ui.windows.push(Window { id, x, y, w, h, minimized: false, restore: None, app });
    if let Some(r) = old_top {
        mark(d, r);
    }
    mark(d, Rect::new(x, y, w, h));
    mark_taskbar(ui, d);
}

fn open_editor(ui: &mut Ui, path: &str, d: &mut Option<Rect>) {
    if let Some(i) = ui.windows.iter().position(|w| matches!(&w.app, App::Editor(e) if e.path == path)) {
        show(ui, i, d);
        return;
    }
    let opened = {
        let fs = FS.lock();
        EditorApp::open(&fs, path)
    };
    match opened {
        Ok(e) => spawn(ui, 520, 380, App::Editor(e), d),
        Err(m) => set_notice(ui, String::from(m), d),
    }
}

fn open_kind(ui: &mut Ui, item: Item, d: &mut Option<Rect>) {
    match item {
        Item::Files => spawn(ui, 480, 360, App::Files(Files::new("/")), d),
        Item::Editor => open_editor(ui, "/home/catatan.txt", d),
        Item::Browser => {
            // Server lokal (hanya komputer ini) dinyalakan supaya halaman awal langsung bisa dibuka
            if let Err(e) = crate::httpd::ensure_started_local() {
                set_notice(ui, format!("Web server lokal gagal: {}", e), d);
            }
            let mut b = Browser::new("http://localhost:8080/");
            b.go("http://localhost:8080/", false);
            spawn(ui, 660, 460, App::Browser(b), d)
        }
        Item::Tasks => match ui.windows.iter().position(|w| matches!(w.app, App::Tasks(_))) {
            Some(i) => show(ui, i, d),
            None => spawn(ui, 420, 260, App::Tasks(TasksApp::new()), d),
        },
        Item::Terminal => {
            let ram = ui.ram_mib;
            spawn(ui, 560, 360, App::Terminal(Terminal::new(ram)), d)
        }
        Item::Info => match ui.windows.iter().position(|w| matches!(w.app, App::Info)) {
            Some(i) => show(ui, i, d),
            None => spawn(ui, 380, 216, App::Info, d),
        },
        Item::Settings => match ui.windows.iter().position(|w| matches!(w.app, App::Settings)) {
            Some(i) => show(ui, i, d),
            None => spawn(ui, 360, 262, App::Settings, d),
        },
        _ => {}
    }
}

fn apply(ui: &mut Ui, idx: usize, act: Act, d: &mut Option<Rect>) -> Option<Exit> {
    match act {
        Act::None => {}
        Act::Redraw => {
            mark(d, ui.windows[idx].rect());
            mark_taskbar(ui, d); // judul bisa berubah
        }
        Act::Saved => {
            // daftar berkas di semua jendela Berkas ikut diperbarui
            for w in ui.windows.iter_mut() {
                if let App::Files(f) = &mut w.app {
                    f.refresh();
                    mark(d, w.rect());
                }
            }
            mark(d, ui.windows[idx].rect());
            mark_taskbar(ui, d);
        }
        Act::Close => close_window(ui, idx, d),
        Act::Open(p) => open_editor(ui, &p, d),
        Act::Notice(m) => set_notice(ui, m, d),
        Act::Accent(c) => {
            set_accent(c);
            settings::save();
            mark(d, Rect::new(0, 0, ui.w, ui.h));
        }
        Act::Tz(i) => {
            rtc::set_tz(i);
            settings::save();
            ui.clock = clock_string();
            mark(d, ui.clock_rect());
            mark(d, ui.windows[idx].rect());
        }
        Act::Exit(e) => return try_exit(ui, e, d),
    }
    None
}

fn try_exit(ui: &mut Ui, e: Exit, d: &mut Option<Rect>) -> Option<Exit> {
    if ui.has_dirty_editor() {
        set_notice(ui, String::from("Simpan dulu editor yang belum disimpan"), d);
        None
    } else {
        Some(e)
    }
}

fn do_item(ui: &mut Ui, item: Item, d: &mut Option<Rect>) -> Option<Exit> {
    match item {
        Item::Shell => try_exit(ui, Exit::Shell, d),
        Item::Reboot => try_exit(ui, Exit::Reboot, d),
        Item::Poweroff => try_exit(ui, Exit::Poweroff, d),
        other => {
            open_kind(ui, other, d);
            None
        }
    }
}

fn taskbar_click(ui: &mut Ui, i: usize, d: &mut Option<Rect>) {
    if ui.windows[i].minimized {
        raise(ui, i, d);
    } else if ui.focus_index() == Some(i) {
        minimize(ui, i, d);
    } else {
        raise(ui, i, d);
    }
}

fn window_at(ui: &Ui, x: i32, y: i32) -> Option<usize> {
    ui.windows.iter().rposition(|w| !w.minimized && w.rect().contains(x, y))
}

fn is_double(ui: &mut Ui, id: u32, x: i32, y: i32, now: u64) -> bool {
    let dbl = matches!(
        ui.last_click,
        Some((t, i, px, py)) if i == id && now.wrapping_sub(t) <= 40 && (px - x).abs() <= 6 && (py - y).abs() <= 6
    );
    ui.last_click = if dbl { None } else { Some((now, id, x, y)) };
    dbl
}

// ---------- penanganan input ----------

fn handle_key(ui: &mut Ui, k: char, d: &mut Option<Rect>) -> Option<Exit> {
    if k == '\u{1b}' {
        if ui.menu_open {
            close_menu(ui, d);
            return None;
        }
        // Di editor, Esc tidak keluar dari GUI (Ctrl+Q menutup editor)
        let in_editor = ui.focus_index().map_or(false, |i| matches!(ui.windows[i].app, App::Editor(_) | App::Browser(_)));
        if !in_editor {
            return try_exit(ui, Exit::Shell, d);
        }
        return None;
    }
    if ui.menu_open {
        return None;
    }
    if let Some(fi) = ui.focus_index() {
        let act = apps::key(&mut ui.windows[fi], k);
        return apply(ui, fi, act, d);
    }
    None
}

fn on_press(ui: &mut Ui, x: i32, y: i32, now: u64, drag: &mut Option<Drag>, d: &mut Option<Rect>) -> Option<Exit> {
    // 1. menu mulai
    if ui.menu_open {
        if menu_rect(ui).contains(x, y) {
            let hit = menu_rows(ui)
                .into_iter()
                .find(|(r, it)| it.is_some() && r.contains(x, y))
                .and_then(|(_, it)| it);
            if let Some((_, item)) = hit {
                close_menu(ui, d);
                return do_item(ui, item, d);
            }
            return None;
        }
        close_menu(ui, d);
        if ui.start_button().contains(x, y) {
            return None; // klik tombol mulai saat menu terbuka = menutup menu
        }
    }

    // 2. taskbar
    if y >= ui.h - TB_H {
        if ui.start_button().contains(x, y) {
            ui.menu_open = true;
            ui.menu_hover = None;
            mark(d, menu_rect(ui));
            mark_taskbar(ui, d);
            return None;
        }
        for (r, i) in task_buttons(ui) {
            if r.contains(x, y) {
                taskbar_click(ui, i, d);
                break;
            }
        }
        return None;
    }

    // 3. jendela (dari yang paling depan)
    if let Some(i) = window_at(ui, x, y) {
        if i + 1 != ui.windows.len() {
            raise(ui, i, d);
        }
        let i = ui.windows.len() - 1;
        let (close, maxb, min, grip, title, body, id, wx, wy, ww, wh, maxed) = {
            let w = &ui.windows[i];
            (
                w.close_rect().contains(x, y),
                w.max_rect().contains(x, y),
                w.min_rect().contains(x, y),
                w.grip_rect().contains(x, y),
                w.title_rect().contains(x, y),
                w.body_rect(),
                w.id,
                w.x,
                w.y,
                w.w,
                w.h,
                w.restore.is_some(),
            )
        };
        if close {
            close_window(ui, i, d);
        } else if maxb {
            toggle_max(ui, i, d);
        } else if min {
            minimize(ui, i, d);
        } else if grip && !maxed {
            *drag = Some(Drag { id, ox: 0, oy: 0, resize: true, select: false, w0: ww, h0: wh, mx0: x, my0: y });
        } else if title {
            if is_double(ui, id, x, y, now) {
                toggle_max(ui, i, d); // klik dua kali judul = maksimalkan / kembalikan
            } else if !maxed {
                *drag = Some(Drag { id, ox: x - wx, oy: y - wy, resize: false, select: false, w0: ww, h0: wh, mx0: x, my0: y });
            }
        } else if body.contains(x, y) {
            let dbl = is_double(ui, id, x, y, now);
            let act = apps::click(&mut ui.windows[i], x - body.x0, y - body.y0, dbl);
            if apps::selectable(&ui.windows[i]) {
                // tombol ditahan setelah klik = seleksi teks
                *drag = Some(Drag { id, ox: 0, oy: 0, resize: false, select: true, w0: ww, h0: wh, mx0: x, my0: y });
            }
            return apply(ui, i, act, d);
        }
        return None;
    }

    // 4. ikon desktop
    match (0..ICONS.len()).find(|&i| icon_rect(i).contains(x, y)) {
        Some(i) => {
            let dbl = is_double(ui, 0, x, y, now);
            if ui.icon_sel != Some(i) {
                if let Some(o) = ui.icon_sel {
                    mark(d, icon_rect(o));
                }
                ui.icon_sel = Some(i);
                mark(d, icon_rect(i));
            }
            if dbl {
                open_kind(ui, ICONS[i].1, d);
            }
        }
        None => {
            if let Some(o) = ui.icon_sel.take() {
                mark(d, icon_rect(o));
            }
        }
    }
    None
}

// ---------- loop utama ----------

fn run_inner(front_buf: &mut [u8], info: FrameBufferInfo, ram_mib: u64) -> Result<Exit, &'static str> {
    let need = info.stride * info.height * info.bytes_per_pixel;
    if front_buf.len() < need {
        return Err("framebuffer tidak valid");
    }
    if need + (1 << 20) > ALLOCATOR.lock().free() {
        return Err("heap tidak cukup untuk back buffer layar");
    }

    let mut back_mem = vec![0u8; need];
    let mut back = Surface::new(&mut back_mem, info);
    let mut front = Surface::new(front_buf, info);
    mouse::set_bounds(info.width, info.height);

    let (sw, sh) = (info.width as i32, info.height as i32);
    let screen = Rect::new(0, 0, sw, sh);
    let mut ui = Ui {
        w: sw,
        h: sh,
        windows: Vec::new(),
        next_id: 1,
        spawn: 0,
        clock: clock_string(),
        uptime: timer::ticks() / timer::HZ,
        ram_mib,
        mouse_ok: mouse::available(),
        menu_open: false,
        menu_hover: None,
        icon_sel: None,
        notice: None,
        last_click: None,
    };

    // Desktop kosong saat pertama tampil (tanpa jendela default)
    let mut dirty: Option<Rect> = Some(screen);
    if persist::needs_format() {
        set_notice(&mut ui, String::from("Disk data belum diformat: ketik 'format yes' di Terminal"), &mut dirty);
    }

    let mut cursor = Cursor::new();
    let mut first = true;
    let mut last_sec = ui.uptime;
    let mut drag: Option<Drag> = None;
    let mut m = mouse::snapshot();
    let mut last_seq = m.seq;
    let mut prev_buttons = m.buttons;

    while input::pop().is_some() {} // buang sisa ketikan

    loop {
        // keyboard
        while let Some(k) = input::pop() {
            if let Some(e) = handle_key(&mut ui, k, &mut dirty) {
                cursor.hide(&mut front);
                return Ok(e);
            }
        }

        let now = timer::ticks();
        let mut moved = false;

        // jam, uptime, dan masa tampil pemberitahuan: sekali per detik
        let sec = now / timer::HZ;
        if sec != last_sec {
            last_sec = sec;
            ui.uptime = sec;
            ui.clock = clock_string();
            mark(&mut dirty, ui.clock_rect());
            for w in &ui.windows {
                if !w.minimized && matches!(w.app, App::Info | App::Tasks(_)) {
                    mark(&mut dirty, w.rect());
                }
            }
            if matches!(&ui.notice, Some((_, exp)) if sec >= *exp) {
                ui.notice = None;
                mark(&mut dirty, ui.taskbar_rect());
            }
        }

        // output tugas Terminal yang sedang berjalan
        for w in ui.windows.iter_mut() {
            if apps::poll(w) {
                mark(&mut dirty, w.rect());
            }
        }

        // mouse
        i2c_hid::poll();
        m = mouse::snapshot();
        if m.seq != last_seq {
            last_seq = m.seq;
            moved = true;
            let pressed = m.buttons & 1 != 0;
            let was_pressed = prev_buttons & 1 != 0;

            if pressed && !was_pressed {
                if let Some(e) = on_press(&mut ui, m.x, m.y, now, &mut drag, &mut dirty) {
                    cursor.hide(&mut front);
                    return Ok(e);
                }
            }

            if pressed {
                if let Some(dr) = drag {
                    if let Some(i) = ui.windows.iter().position(|w| w.id == dr.id) {
                        if dr.select {
                            let b = ui.windows[i].body_rect();
                            let act = apps::drag(&mut ui.windows[i], m.x - b.x0, m.y - b.y0);
                            let _ = apply(&mut ui, i, act, &mut dirty);
                        } else if dr.resize {
                            let (minw, minh) = min_size(&ui.windows[i].app);
                            let (wx, wy) = (ui.windows[i].x, ui.windows[i].y);
                            let nw = (dr.w0 + m.x - dr.mx0).clamp(minw, (sw - wx).max(minw));
                            let nh = (dr.h0 + m.y - dr.my0).clamp(minh, (sh - TB_H - wy).max(minh));
                            if nw != ui.windows[i].w || nh != ui.windows[i].h {
                                mark(&mut dirty, ui.windows[i].rect());
                                ui.windows[i].w = nw;
                                ui.windows[i].h = nh;
                                apps::fit(&mut ui.windows[i]);
                                mark(&mut dirty, ui.windows[i].rect());
                            }
                        } else {
                            let ww = ui.windows[i].w;
                            let nx = (m.x - dr.ox).clamp(-(ww - 80), sw - 80);
                            let ny = (m.y - dr.oy).clamp(0, sh - TB_H - TITLE_H);
                            if nx != ui.windows[i].x || ny != ui.windows[i].y {
                                mark(&mut dirty, ui.windows[i].rect());
                                ui.windows[i].x = nx;
                                ui.windows[i].y = ny;
                                mark(&mut dirty, ui.windows[i].rect());
                            }
                        }
                    }
                }
            } else {
                if let Some(dr) = drag {
                    if dr.select {
                        if let Some(i) = ui.windows.iter().position(|w| w.id == dr.id) {
                            let act = apps::release(&mut ui.windows[i]);
                            let _ = apply(&mut ui, i, act, &mut dirty);
                        }
                    }
                }
                drag = None;
            }

            if ui.menu_open {
                let hv = menu_rows(&ui).iter().position(|(r, it)| it.is_some() && r.contains(m.x, m.y));
                if hv != ui.menu_hover {
                    ui.menu_hover = hv;
                    mark(&mut dirty, menu_rect(&ui));
                }
            }
            prev_buttons = m.buttons;
        }

        // gambar ulang bagian yang berubah, lalu kursor
        if dirty.is_some() || moved || first {
            first = false;
            cursor.hide(&mut front);
            if let Some(r) = dirty.take().and_then(|r| r.intersect(screen)) {
                render(&mut back, r, &ui);
                blit(&mut *front.buf, &*back.buf, &info, r);
            }
            cursor.show(&mut front, m.x, m.y);
        }

        persist::autosave_tick(); // simpan perubahan berkas ke disk
        net::poll(); // proses paket jaringan yang masuk
        sched::idle(); // beri giliran ke tugas lain, atau tidur sampai interrupt
    }
}

/// Jalankan desktop sampai pengguna memilih keluar, lalu lakukan aksi yang diminta
/// (kembali ke shell, reboot, atau matikan). Jangan memanggil ini sambil memegang `FS`.
pub fn launch(ram_mib: u64) {
    let r = console::with_framebuffer(|buf, info| run_inner(buf, info, ram_mib)).unwrap_or(Err("console belum aktif"));
    console::redraw(); // isi layar teks dipulihkan
    console::reset_color();
    match r {
        Ok(Exit::Shell) => {}
        Ok(Exit::Reboot) => {
            persist::flush();
            println!("Mereset sistem...");
            power::reboot();
        }
        Ok(Exit::Poweroff) => {
            persist::flush();
            println!("Mematikan sistem...");
            if !power::poweroff() {
                console::set_color(console::RED);
                println!("poweroff tidak didukung di perangkat ini");
                console::reset_color();
            }
        }
        Err(e) => {
            console::set_color(console::RED);
            println!("gui gagal: {}", e);
            console::reset_color();
        }
    }
}