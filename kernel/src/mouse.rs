//! Driver mouse PS/2 (lewat controller 8042, IRQ12).
//! Paket 3 byte: [tombol/tanda][dx][dy]. Tanpa scroll wheel (belum).

use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::instructions::port::Port;

static AVAILABLE: AtomicBool = AtomicBool::new(false);

struct State {
    packet: [u8; 3],
    idx: usize,
    x: i32,
    y: i32,
    max_x: i32,
    max_y: i32,
    buttons: u8,
    seq: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    packet: [0; 3],
    idx: 0,
    x: 0,
    y: 0,
    max_x: 0,
    max_y: 0,
    buttons: 0,
    seq: 0,
});

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub x: i32,
    pub y: i32,
    /// bit0 = kiri, bit1 = kanan, bit2 = tengah
    pub buttons: u8,
    /// bertambah setiap ada paket baru; bandingkan untuk tahu ada perubahan
    pub seq: u32,
}

// ---------- akses controller 8042 (dengan batas waktu supaya tidak hang) ----------

fn status() -> u8 {
    unsafe { Port::<u8>::new(0x64).read() }
}

fn wait_write() -> bool {
    for _ in 0..100_000 {
        if status() & 0x02 == 0 {
            return true;
        }
    }
    false
}

fn wait_read() -> bool {
    for _ in 0..100_000 {
        if status() & 0x01 != 0 {
            return true;
        }
    }
    false
}

fn write_cmd(c: u8) -> bool {
    if !wait_write() {
        return false;
    }
    unsafe { Port::<u8>::new(0x64).write(c) };
    true
}

fn write_data(d: u8) -> bool {
    if !wait_write() {
        return false;
    }
    unsafe { Port::<u8>::new(0x60).write(d) };
    true
}

fn read_data() -> Option<u8> {
    if wait_read() {
        Some(unsafe { Port::<u8>::new(0x60).read() })
    } else {
        None
    }
}

/// Kirim perintah ke mouse (bukan keyboard) dan tunggu ACK (0xFA).
fn mouse_cmd(c: u8) -> bool {
    write_cmd(0xD4) && write_data(c) && read_data() == Some(0xFA)
}

// ---------- API ----------

/// Harus dipanggil SEBELUM interrupt dinyalakan (kita membaca ACK dengan polling).
/// Mengembalikan false kalau mouse tidak merespons.
pub fn init(width: usize, height: usize) -> bool {
    // Kosongkan sisa data di buffer controller
    for _ in 0..16 {
        if status() & 0x01 != 0 {
            let _ = unsafe { Port::<u8>::new(0x60).read() };
        } else {
            break;
        }
    }

    if !write_cmd(0xA8) {
        return false; // aktifkan port aux (mouse)
    }
    if !write_cmd(0x20) {
        return false; // baca byte konfigurasi
    }
    let Some(mut cfg) = read_data() else { return false };
    cfg |= 0b0000_0010; // aktifkan IRQ12
    cfg &= !0b0010_0000; // aktifkan clock port mouse
    if !write_cmd(0x60) || !write_data(cfg) {
        return false;
    }

    if !mouse_cmd(0xF6) {
        return false; // setelan default
    }
    if !mouse_cmd(0xF4) {
        return false; // mulai kirim data
    }

    set_bounds(width, height);
    let mut s = STATE.lock();
    s.x = s.max_x / 2;
    s.y = s.max_y / 2;
    drop(s);
    AVAILABLE.store(true, Ordering::Relaxed);
    true
}

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

pub fn set_bounds(width: usize, height: usize) {
    without_interrupts(|| {
        let mut s = STATE.lock();
        s.max_x = width.saturating_sub(1) as i32;
        s.max_y = height.saturating_sub(1) as i32;
        s.x = s.x.clamp(0, s.max_x);
        s.y = s.y.clamp(0, s.max_y);
    });
}

pub fn snapshot() -> Snapshot {
    without_interrupts(|| {
        let s = STATE.lock();
        Snapshot { x: s.x, y: s.y, buttons: s.buttons, seq: s.seq }
    })
}

/// Dipanggil dari interrupt handler IRQ12 untuk setiap byte yang diterima.
pub fn handle_byte(b: u8) {
    let mut guard = STATE.lock();
    let s = &mut *guard;

    // Byte pertama paket selalu punya bit 3 = 1; kalau tidak, kita belum sinkron
    if s.idx == 0 && b & 0x08 == 0 {
        return;
    }
    s.packet[s.idx] = b;
    s.idx += 1;
    if s.idx < 3 {
        return;
    }
    s.idx = 0;

    let [b0, b1, b2] = s.packet;
    s.buttons = b0 & 0b111;
    if b0 & 0xC0 == 0 {
        // bit 6/7 = overflow, gerakan dibuang
        let dx = b1 as i32 - (((b0 as i32) << 4) & 0x100);
        let dy = b2 as i32 - (((b0 as i32) << 3) & 0x100);
        s.x = (s.x + dx).clamp(0, s.max_x);
        s.y = (s.y - dy).clamp(0, s.max_y); // sumbu Y mouse terbalik
    }
    s.seq = s.seq.wrapping_add(1);
}

/// Masukkan gerakan relatif dari sumber lain (mouse USB). Y positif = ke bawah.
pub fn feed(dx: i32, dy: i32, buttons: u8) {
    without_interrupts(|| {
        let mut s = STATE.lock();
        s.x = (s.x + dx).clamp(0, s.max_x);
        s.y = (s.y + dy).clamp(0, s.max_y);
        s.buttons = buttons & 0b111;
        s.seq = s.seq.wrapping_add(1);
    });
}

/// Tandai ada mouse (mis. mouse USB ditemukan).
pub fn set_available() {
    AVAILABLE.store(true, Ordering::Relaxed);
}
