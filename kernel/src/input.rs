use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

// Tombol khusus dikodekan sebagai karakter private-use
pub const UP: char = '\u{E000}';
pub const DOWN: char = '\u{E001}';
pub const LEFT: char = '\u{E002}';
pub const RIGHT: char = '\u{E003}';
pub const HOME: char = '\u{E004}';
pub const END: char = '\u{E005}';
pub const PGUP: char = '\u{E006}';
pub const PGDN: char = '\u{E007}';

const N: usize = 64;

struct Ring {
    buf: [char; N],
    head: usize,
    tail: usize,
}

static RING: Mutex<Ring> = Mutex::new(Ring { buf: ['\0'; N], head: 0, tail: 0 });

/// Dipanggil dari interrupt handler.
pub fn push(c: char) {
    let mut r = RING.lock();
    let h = r.head;
    let next = (h + 1) % N;
    if next != r.tail {
        r.buf[h] = c;
        r.head = next;
    }
}

/// Dipanggil dari kode biasa (bukan interrupt handler), mis. driver keyboard USB.
pub fn push_safe(c: char) {
    without_interrupts(|| push(c));
}

/// Dipanggil dari kode biasa. Kalau antrean kosong, sekalian memeriksa keyboard/mouse USB.
pub fn pop() -> Option<char> {
    if let Some(c) = pop_raw() {
        return Some(c);
    }
    crate::usb::poll();
    pop_raw()
}

fn pop_raw() -> Option<char> {
    without_interrupts(|| {
        let mut r = RING.lock();
        if r.head == r.tail {
            return None;
        }
        let t = r.tail;
        let c = r.buf[t];
        r.tail = (t + 1) % N;
        Some(c)
    })
}
