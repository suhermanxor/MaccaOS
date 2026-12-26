//! Driver I2C-HID minimal (polling) untuk pengontrol Intel LPSS (Synopsys DesignWare).
//! BELUM diuji di perangkat keras.

use crate::{memory, mouse, pci, timer};
use alloc::format;
use alloc::string::String;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

const CON: usize = 0x00;
const TAR: usize = 0x04;
const DATA_CMD: usize = 0x10;
const SS_HCNT: usize = 0x14;
const SS_LCNT: usize = 0x18;
const INTR_MASK: usize = 0x30;
const RAW_INTR: usize = 0x34;
const CLR_INTR: usize = 0x40;
const ENABLE: usize = 0x6C;
const STATUS: usize = 0x70;
const SDA_HOLD: usize = 0x7C;
const ABRT_SOURCE: usize = 0x80;
const ENABLE_STATUS: usize = 0x9C;
const COMP_PARAM_1: usize = 0xF4;
const COMP_TYPE: usize = 0xFC;
const LPSS_RESETS: usize = 0x204;

const CMD_READ: u32 = 1 << 8;
const CMD_STOP: u32 = 1 << 9;
const CMD_RESTART: u32 = 1 << 10;

/// Panjang laporan input terbesar yang didukung.
const MAX_INPUT: usize = 64;

#[derive(Debug, Clone, Copy)]
pub enum Error {
    NotDesignWare(u32),
    Abort(u32), // isi IC_TX_ABRT_SOURCE; bit 0 = alamat tidak menjawab
    Timeout,
    BadDescriptor,
}

pub struct I2c {
    base: usize,
    delay_us: fn(u32),
    fifo: usize,
}

impl I2c {
    /// # Safety
    /// `base` harus alamat virtual BAR0 pengontrol I2C, dipetakan uncached,
    /// dan perangkat PCI-nya sudah di D0 dengan Memory Space aktif.
    pub unsafe fn new(base: usize, delay_us: fn(u32)) -> Result<I2c, Error> {
        let mut bus = I2c { base, delay_us, fifo: 1 };
        bus.wr(LPSS_RESETS, 0);
        delay_us(10);
        bus.wr(LPSS_RESETS, 0x7); // lepaskan reset
        delay_us(10);

        let kind = bus.rd(COMP_TYPE);
        if kind != 0x4457_0140 {
            return Err(Error::NotDesignWare(kind));
        }
        let p = bus.rd(COMP_PARAM_1);
        let rx = ((p >> 8) & 0xFF) as usize + 1;
        let tx = ((p >> 16) & 0xFF) as usize + 1;
        bus.fifo = rx.min(tx);

        bus.set_enabled(false)?;
        bus.wr(CON, 0x63); // master, 100 kHz, restart aktif, slave mati
        // Nilai aman (lambat) untuk clock masukan sampai 216 MHz.
        bus.wr(SS_HCNT, 1015);
        bus.wr(SS_LCNT, 1190);
        bus.wr(SDA_HOLD, 64);
        bus.wr(INTR_MASK, 0);
        Ok(bus)
    }

    fn rd(&self, off: usize) -> u32 {
        unsafe { read_volatile((self.base + off) as *const u32) }
    }

    fn wr(&self, off: usize, v: u32) {
        unsafe { write_volatile((self.base + off) as *mut u32, v) }
    }

    fn set_enabled(&self, on: bool) -> Result<(), Error> {
        self.wr(ENABLE, on as u32);
        for _ in 0..1000 {
            if self.rd(ENABLE_STATUS) & 1 == on as u32 {
                return Ok(());
            }
            (self.delay_us)(10);
        }
        Err(Error::Timeout)
    }

    /// Tulis `out`, lalu (dengan repeated start) baca `inp`. Salah satunya boleh kosong.
    pub fn transfer(&mut self, addr: u8, out: &[u8], inp: &mut [u8]) -> Result<(), Error> {
        self.set_enabled(false)?;
        self.wr(TAR, addr as u32);
        self.set_enabled(true)?;
        let _ = self.rd(CLR_INTR);

        let total = out.len() + inp.len();
        let (mut sent, mut got) = (0, 0);
        let mut idle = 0u32;
        while sent < total || got < inp.len() || self.rd(STATUS) & (1 << 5) != 0 {
            if self.rd(RAW_INTR) & (1 << 6) != 0 {
                let why = self.rd(ABRT_SOURCE);
                let _ = self.rd(CLR_INTR);
                return Err(Error::Abort(why));
            }
            let in_flight = sent.saturating_sub(out.len()) - got;
            let can_send = sent < total
                && self.rd(STATUS) & (1 << 1) != 0
                && (sent < out.len() || in_flight < self.fifo);
            if can_send {
                let mut cmd = if sent < out.len() { out[sent] as u32 } else { CMD_READ };
                if sent == out.len() && !out.is_empty() && !inp.is_empty() {
                    cmd |= CMD_RESTART;
                }
                if sent + 1 == total {
                    cmd |= CMD_STOP;
                }
                self.wr(DATA_CMD, cmd);
                sent += 1;
            }
            let can_read = got < inp.len() && self.rd(STATUS) & (1 << 3) != 0;
            if can_read {
                inp[got] = self.rd(DATA_CMD) as u8;
                got += 1;
            }
            if can_send || can_read {
                idle = 0;
            } else {
                idle += 1;
                if idle > 10_000 {
                    let _ = self.set_enabled(false);
                    return Err(Error::Timeout);
                }
                (self.delay_us)(10);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Mouse {
    pub dx: i32,
    pub dy: i32,
    pub left: bool,
    pub right: bool,
}

pub struct Touchpad {
    bus: I2c,
    addr: u8,
    input_reg: u16,
    cmd_reg: u16,
    max_input: usize,
}

impl Touchpad {
    /// `addr` dan `desc_reg` berasal dari tabel ACPI laptop Anda.
    pub fn init(mut bus: I2c, addr: u8, desc_reg: u16) -> Result<Touchpad, Error> {
        let mut d = [0u8; 30];
        bus.transfer(addr, &desc_reg.to_le_bytes(), &mut d)?;
        let word = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let max_input = word(10) as usize;
        if word(0) != 30 || word(2) != 0x0100 || max_input < 2 || max_input > MAX_INPUT {
            return Err(Error::BadDescriptor);
        }
        let (rd_len, rd_reg) = (word(4) as usize, word(6));
        let mut tp = Touchpad { bus, addr, input_reg: word(8), cmd_reg: word(16), max_input };
        // Pastikan ini mouse/touchpad (bukan layar sentuh atau perangkat lain).
        if rd_len == 0 || rd_len > 4096 {
            return Err(Error::BadDescriptor);
        }
        let mut rd = alloc::vec![0u8; rd_len];
        tp.bus.transfer(addr, &rd_reg.to_le_bytes(), &mut rd)?;
        let id = mouse_report_id(&rd).ok_or(Error::BadDescriptor)?;

        tp.command(0x00, 0x08)?; // SET_POWER: nyala
        (tp.bus.delay_us)(60_000);
        tp.command(0x00, 0x01)?; // RESET
        (tp.bus.delay_us)(100_000);
        let mut ack = [0u8; 2];
        tp.bus.transfer(tp.addr, &[], &mut ack)?; // ambil jawaban reset (0x0000)
        MOUSE_ID.store(id, Ordering::Relaxed);
        Ok(tp)
    }

    fn command(&mut self, arg: u8, opcode: u8) -> Result<(), Error> {
        let r = self.cmd_reg.to_le_bytes();
        self.bus.transfer(self.addr, &[r[0], r[1], arg, opcode], &mut [])
    }

    pub fn input_register(&self) -> u16 {
        self.input_reg
    }

    /// Laporan mentah (tanpa 2 byte panjang). `None` kalau tidak ada data.
    pub fn read_raw<'a>(&mut self, buf: &'a mut [u8; MAX_INPUT]) -> Result<Option<&'a [u8]>, Error> {
        let n = self.max_input;
        self.bus.transfer(self.addr, &[], &mut buf[..n])?;
        let len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        if len <= 2 || len > n {
            return Ok(None);
        }
        Ok(Some(&buf[2..len]))
    }

    /// Mode mouse bawaan: [report_id, tombol, dx, dy, ...].
    /// Cocokkan `mouse_id` dan susunannya dengan keluaran `read_raw` di perangkat Anda.
    pub fn poll(&mut self, mouse_id: u8) -> Result<Option<Mouse>, Error> {
        let mut buf = [0u8; MAX_INPUT];
        Ok(match self.read_raw(&mut buf)? {
            Some(r) if r.len() >= 4 && r[0] == mouse_id => Some(Mouse {
                left: r[1] & 1 != 0,
                right: r[1] & 2 != 0,
                dx: r[2] as i8 as i32,
                dy: r[3] as i8 as i32,
            }),
            _ => None,
        })
    }
}

// ===== Sambungan ke kernel =====

// Deteksi otomatis tanpa ACPI: coba alamat yang umum dipakai touchpad.
// Perangkat di alamat atau register lain tidak akan ditemukan.
const ADDRS: [u8; 3] = [0x15, 0x2C, 0x20];
const DESC_REGS: [u16; 3] = [0x0001, 0x0020, 0x0030];
/// Report ID mouse hasil deteksi.
static MOUSE_ID: AtomicU8 = AtomicU8::new(0);

/// Cari report ID milik koleksi Mouse (usage page 0x01, usage 0x02) di report descriptor.
/// `None` berarti bukan perangkat mouse, atau laporannya tidak memakai ID.
fn mouse_report_id(desc: &[u8]) -> Option<u8> {
    let (mut page, mut usage, mut depth, mut mouse_at) = (0u32, 0u32, 0u32, None::<u32>);
    let mut i = 0;
    while i < desc.len() {
        let head = desc[i];
        if head == 0xFE {
            // item panjang: lewati
            i += 3 + *desc.get(i + 1)? as usize;
            continue;
        }
        let size = [0, 1, 2, 4][(head & 3) as usize];
        let data = desc.get(i + 1..i + 1 + size)?;
        let value = data.iter().rev().fold(0u32, |v, &b| (v << 8) | b as u32);
        match head & 0xFC {
            0x04 => page = value,
            0x08 => usage = value,
            0x84 if mouse_at.is_some() => return u8::try_from(value).ok(),
            0xA0 => {
                depth = depth.saturating_add(1);
                if value == 1 && page == 1 && usage == 2 {
                    mouse_at = Some(depth);
                }
                usage = 0;
            }
            0xC0 => {
                if mouse_at == Some(depth) {
                    mouse_at = None;
                }
                depth = depth.saturating_sub(1);
            }
            0x80 | 0x90 | 0xB0 => usage = 0, // item utama menghabiskan usage
            _ => {}
        }
        i += 1 + size;
    }
    None
}

static TOUCHPAD: spin::Mutex<Option<Touchpad>> = spin::Mutex::new(None);

/// Satu tulisan ke port 0x80 memakan waktu kira-kira 1 mikrodetik.
fn delay_us(us: u32) {
    let mut port = x86_64::instructions::port::Port::<u8>::new(0x80);
    for _ in 0..us {
        unsafe { port.write(0) };
    }
}

/// Nyalakan satu perangkat PCI (D0 + Memory Space) lalu petakan BAR0-nya.
fn map_bar0(d: pci::PciDev) -> Option<usize> {
    let rd = |off| pci::read32(d.bus, d.dev, d.func, off);
    let wr = |off, v| pci::write32(d.bus, d.dev, d.func, off, v);

    // cari capability Power Management (ID 0x01), lalu set D0
    if rd(0x04) & (1 << 20) != 0 {
        let mut cap = rd(0x34) as u8 & 0xFC;
        for _ in 0..48 {
            if cap == 0 {
                break;
            }
            let head = rd(cap);
            if head & 0xFF == 0x01 {
                wr(cap + 4, rd(cap + 4) & !0x3);
                delay_us(10_000);
                break;
            }
            cap = (head >> 8) as u8 & 0xFC;
        }
    }
    wr(0x04, (rd(0x04) & 0xFFFF) | 0x6); // Memory Space + Bus Master

    let low = rd(0x10);
    if low & 1 != 0 {
        return None; // BAR I/O, bukan MMIO
    }
    let high = if low & 0x6 == 0x4 { rd(0x14) } else { 0 };
    let phys = ((high as u64) << 32) | (low & !0xF) as u64;
    if phys == 0 {
        return None; // BIOS tidak memberi alamat
    }
    memory::map_mmio(phys, 0x1000).map(|v| v as usize)
}

/// Dipanggil sekali saat boot. Mengembalikan (siap, pesan status).
pub fn start() -> (bool, String) {
    let mut log = String::from("Touchpad I2C:");
    // Pengontrol LPSS Intel: class 0x0C80 (baru) atau 0x1180 (lama), di device 0x15 atau 0x19
    let found = pci::scan_all().into_iter().filter(|i| {
        i.vendor == 0x8086
            && matches!((i.class, i.sub), (0x0C, 0x80) | (0x11, 0x80))
            && matches!(i.dev.dev, 0x15 | 0x19)
    });
    for i in found {
        let at = format!(" [00:{:02x}.{} {:04x}", i.dev.dev, i.dev.func, i.device);
        log.push_str(&at);
        let Some(base) = map_bar0(i.dev) else {
            log.push_str(" BAR gagal]");
            continue;
        };
        for addr in ADDRS {
            for reg in DESC_REGS {
                let tp = unsafe { I2c::new(base, delay_us) }.and_then(|bus| Touchpad::init(bus, addr, reg));
                if let Ok(tp) = tp {
                    *TOUCHPAD.lock() = Some(tp);
                    mouse::set_available();
                    log.push_str(&format!(" OK addr={addr:02x} desc={reg:04x}]"));
                    return (true, log);
                }
            }
        }
        log.push_str(" tidak ditemukan]");
    }
    (false, log)
}

/// Panggil di loop mana pun yang memakai mouse. Membaca paling banyak sekali per tick,
/// lalu meneruskan gerakan ke `mouse::feed` (posisi kursor sama dengan PS/2 dan USB).
pub fn poll() {
    static LAST_TICK: AtomicU64 = AtomicU64::new(0);
    static LAST_BUTTONS: AtomicU8 = AtomicU8::new(0);

    let now = timer::ticks() as u64;
    if LAST_TICK.swap(now, Ordering::Relaxed) == now {
        return;
    }
    let report = TOUCHPAD.lock().as_mut().and_then(|tp| tp.poll(MOUSE_ID.load(Ordering::Relaxed)).ok().flatten());
    if let Some(m) = report {
        let buttons = (m.left as u8) | ((m.right as u8) << 1);
        let changed = LAST_BUTTONS.swap(buttons, Ordering::Relaxed) != buttons;
        if changed || m.dx != 0 || m.dy != 0 {
            mouse::feed(m.dx, m.dy, buttons);
        }
    }
}