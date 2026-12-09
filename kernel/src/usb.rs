//! Lapisan USB di atas xHCI: enumerasi perangkat, driver USB Mass Storage (Bulk-Only
//! Transport + perintah SCSI) dan driver HID boot (keyboard + mouse).
//! Hanya perangkat yang tersambung LANGSUNG ke root port (tanpa hub).

use crate::input;
use crate::xhci::{EpCfg, EpKind, Xhci};
use crate::{memory, mouse, pci, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

static CTRLS: Mutex<Vec<Xhci>> = Mutex::new(Vec::new());
static HIDS: Mutex<Vec<HidDev>> = Mutex::new(Vec::new());
static HID_ACTIVE: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<String> = Mutex::new(String::new());

fn ulog(line: &str) {
    let mut g = LOG.lock();
    g.push_str(line);
    g.push('\n');
}

/// Ringkasan hasil inisialisasi USB terakhir (untuk perintah `usb`).
pub fn status() -> String {
    let g = LOG.lock();
    if g.is_empty() {
        String::from("USB belum diaktifkan. Ketik: usb on")
    } else {
        g.clone()
    }
}

pub struct UsbDrive {
    ctrl: usize,
    slot: usize,
    pub port: u32,
    pub sectors: u64,
    pub model: String,
}

// ============================ Mass Storage (BOT + SCSI) ============================

const CBW_SIG: u32 = 0x4342_5355; // "USBC"
const CSW_SIG: u32 = 0x5342_5355; // "USBS"

/// Jalankan satu perintah SCSI. Data (kalau ada) lewat bounce buffer controller.
fn bot(x: &mut Xhci, si: usize, cdb: &[u8], data_len: u32, data_in: bool) -> Result<(), &'static str> {
    let tag = x.next_tag();
    let (av, ap) = x.aux();
    unsafe {
        core::ptr::write_bytes(av as *mut u8, 0, 64);
        let cbw = av as *mut u8;
        core::ptr::copy_nonoverlapping(CBW_SIG.to_le_bytes().as_ptr(), cbw, 4);
        core::ptr::copy_nonoverlapping(tag.to_le_bytes().as_ptr(), cbw.add(4), 4);
        core::ptr::copy_nonoverlapping(data_len.to_le_bytes().as_ptr(), cbw.add(8), 4);
        *cbw.add(12) = if data_in { 0x80 } else { 0 };
        *cbw.add(13) = 0; // LUN 0
        *cbw.add(14) = cdb.len() as u8;
        core::ptr::copy_nonoverlapping(cdb.as_ptr(), cbw.add(15), cdb.len());
    }
    x.bulk(si, false, ap, 31)?; // CBW
    if data_len > 0 {
        let (_, bp) = x.buf();
        x.bulk(si, data_in, bp, data_len)?; // data
    }
    unsafe { core::ptr::write_bytes((av + 64) as *mut u8, 0, 16) };
    x.bulk(si, true, ap + 64, 13)?; // CSW
    let mut csw = [0u8; 13];
    unsafe { core::ptr::copy_nonoverlapping((av + 64) as *const u8, csw.as_mut_ptr(), 13) };
    let sig = u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]);
    let rtag = u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]);
    if sig != CSW_SIG || rtag != tag {
        return Err("CSW tidak valid");
    }
    match csw[12] {
        0 => Ok(()),
        1 => Err("perintah SCSI gagal"),
        _ => Err("phase error USB"),
    }
}

fn rw10(op: u8, lba: u32, n: u16) -> [u8; 10] {
    let l = lba.to_be_bytes();
    let c = n.to_be_bytes();
    [op, 0, l[0], l[1], l[2], l[3], 0, c[0], c[1], 0]
}

impl UsbDrive {
    fn check(&self, lba: u32, len: usize) -> Result<(), &'static str> {
        let n = (len / 512) as u64;
        if n == 0 || len % 512 != 0 || lba as u64 + n > self.sectors {
            return Err("sektor di luar jangkauan disk");
        }
        Ok(())
    }

    pub fn read(&self, lba: u32, buf: &mut [u8]) -> Result<(), &'static str> {
        self.check(lba, buf.len())?;
        let mut g = CTRLS.lock();
        let x = g.get_mut(self.ctrl).ok_or("controller USB hilang")?;
        let mut cur = lba;
        for chunk in buf.chunks_mut(4096) {
            let n = (chunk.len() / 512) as u16;
            bot(x, self.slot, &rw10(0x28, cur, n), chunk.len() as u32, true)?; // READ(10)
            x.read_buf(0, chunk);
            cur += n as u32;
        }
        Ok(())
    }

    pub fn write(&self, lba: u32, buf: &[u8]) -> Result<(), &'static str> {
        self.check(lba, buf.len())?;
        let mut g = CTRLS.lock();
        let x = g.get_mut(self.ctrl).ok_or("controller USB hilang")?;
        let mut cur = lba;
        for chunk in buf.chunks(4096) {
            let n = (chunk.len() / 512) as u16;
            x.write_buf(0, chunk);
            bot(x, self.slot, &rw10(0x2A, cur, n), chunk.len() as u32, false)?; // WRITE(10)
            cur += n as u32;
        }
        // SYNCHRONIZE CACHE; tidak semua perangkat mendukung, jadi kegagalan diabaikan
        let _ = bot(x, self.slot, &[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0, false);
        Ok(())
    }
}

// ============================ HID boot (keyboard + mouse) ============================

#[derive(Clone, Copy, PartialEq)]
enum HidKind {
    Keyboard,
    Mouse,
}

struct HidDev {
    ctrl: usize,
    slot: usize,
    sid: u8,
    dci: u8,
    kind: HidKind,
    virt: u64,
    phys: u64,
    prev: [u8; 6],
    caps: bool,
    rep: Option<(u8, char, u64)>, // (usage, karakter, tick pengulangan berikutnya)
    fails: u8,
    dead: bool,
}

const SHIFT_NUM: [char; 10] = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];

/// Usage ID keyboard HID -> karakter MaccaOS (layout US).
fn map_key(u: u8, shift: bool, ctrl: bool, caps: bool) -> Option<char> {
    let pick = |a: char, b: char| Some(if shift { b } else { a });
    match u {
        0x04..=0x1D => {
            let n = u - 0x04;
            if ctrl {
                return Some((n + 1) as char); // Ctrl+A = 0x01 ... (Ctrl+S = 0x13, Ctrl+Q = 0x11)
            }
            let c = (b'a' + n) as char;
            Some(if shift ^ caps { c.to_ascii_uppercase() } else { c })
        }
        0x1E..=0x27 => {
            let d = if u == 0x27 { 0 } else { (u - 0x1D) as usize };
            if shift {
                Some(SHIFT_NUM[d])
            } else {
                Some((b'0' + d as u8) as char)
            }
        }
        0x28 => Some('\n'),
        0x29 => Some('\u{1b}'),
        0x2A => Some('\u{8}'),
        0x2B => Some('\t'),
        0x2C => Some(' '),
        0x2D => pick('-', '_'),
        0x2E => pick('=', '+'),
        0x2F => pick('[', '{'),
        0x30 => pick(']', '}'),
        0x31 => pick('\\', '|'),
        0x33 => pick(';', ':'),
        0x34 => pick('\'', '"'),
        0x35 => pick('`', '~'),
        0x36 => pick(',', '<'),
        0x37 => pick('.', '>'),
        0x38 => pick('/', '?'),
        0x4A => Some(input::HOME),
        0x4B => Some(input::PGUP),
        0x4C => Some('\u{7f}'),
        0x4D => Some(input::END),
        0x4E => Some(input::PGDN),
        0x4F => Some(input::RIGHT),
        0x50 => Some(input::LEFT),
        0x51 => Some(input::DOWN),
        0x52 => Some(input::UP),
        _ => None,
    }
}

impl HidDev {
    fn on_report(&mut self, rep: &[u8; 8], now: u64) {
        match self.kind {
            HidKind::Mouse => mouse::feed(rep[1] as i8 as i32, rep[2] as i8 as i32, rep[0] & 7),
            HidKind::Keyboard => {
                let mods = rep[0];
                let (shift, ctrl) = (mods & 0x22 != 0, mods & 0x11 != 0);
                let keys = &rep[2..8];
                for &k in keys {
                    if k < 4 || self.prev.contains(&k) {
                        continue; // kosong, error rollover, atau masih ditahan
                    }
                    if k == 0x39 {
                        self.caps = !self.caps; // Caps Lock
                        continue;
                    }
                    if let Some(c) = map_key(k, shift, ctrl, self.caps) {
                        input::push_safe(c);
                        self.rep = Some((k, c, now + 50)); // pengulangan setelah ~500 ms
                    }
                }
                if let Some((k, _, _)) = self.rep {
                    if !keys.contains(&k) {
                        self.rep = None;
                    }
                }
                self.prev.copy_from_slice(keys);
            }
        }
    }

    fn repeat(&mut self, now: u64) {
        if let Some((k, c, next)) = self.rep {
            if now >= next {
                input::push_safe(c);
                self.rep = Some((k, c, now + 3));
            }
        }
    }
}

/// Periksa laporan keyboard/mouse USB yang masuk. Dipanggil dari `input::pop()`.
pub fn poll() {
    if !HID_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let Some(mut ctrls) = CTRLS.try_lock() else { return };
    let Some(mut hids) = HIDS.try_lock() else { return };
    let now = timer::ticks();

    for ci in 0..ctrls.len() {
        let events = ctrls[ci].poll_events();
        for ev in events {
            let sid = (ev[3] >> 24) as u8;
            let dci = ((ev[3] >> 16) & 0x1F) as u8;
            let code = (ev[2] >> 24) as u8;
            let Some(h) = hids.iter_mut().find(|h| h.ctrl == ci && h.sid == sid && h.dci == dci && !h.dead) else {
                continue;
            };
            if code == 1 || code == 13 {
                let mut rep = [0u8; 8];
                unsafe { core::ptr::copy_nonoverlapping(h.virt as *const u8, rep.as_mut_ptr(), 8) };
                h.on_report(&rep, now);
                h.fails = 0;
            } else {
                h.fails += 1;
                if h.fails > 5 {
                    h.dead = true; // kemungkinan dicabut
                    continue;
                }
                ctrls[ci].reset_stalled(h.slot, h.dci);
            }
            let _ = ctrls[ci].queue_interrupt(h.slot, h.dci, h.phys, 8);
        }
    }
    for h in hids.iter_mut() {
        if h.kind == HidKind::Keyboard && !h.dead {
            h.repeat(now);
        }
    }
}

/// Siapkan satu perangkat HID: pilih boot protocol, lalu mulai menerima laporan.
fn attach_hid(x: &mut Xhci, ci: usize, si: usize, kind: HidKind, iface: u8, ep: (u8, u16, u8)) -> Result<(), &'static str> {
    // SET_PROTOCOL(boot); gagal diabaikan (sebagian perangkat sudah dalam boot protocol)
    let _ = x.control(si, 0x21, 0x0B, 0, iface as u16, 0);
    let phys = memory::alloc_frame().ok_or("memori habis")?;
    let virt = memory::phys_to_virt(phys);
    let dci = (ep.0 & 0x0F) * 2 + 1;
    x.queue_interrupt(si, dci, phys, 8)?;
    HIDS.lock().push(HidDev {
        ctrl: ci,
        slot: si,
        sid: x.slots[si].id,
        dci,
        kind,
        virt,
        phys,
        prev: [0; 6],
        caps: false,
        rep: None,
        fails: 0,
        dead: false,
    });
    HID_ACTIVE.store(true, Ordering::Relaxed);
    if kind == HidKind::Mouse {
        mouse::set_available();
    }
    Ok(())
}

// ============================ enumerasi ============================

struct MsInterface {
    ep_in: (u8, u16),
    ep_out: (u8, u16),
}

struct HidIf {
    iface: u8,
    ep: (u8, u16, u8), // alamat, max packet, interval
}

struct Parsed {
    cfg: u8,
    ms: Option<MsInterface>,
    kbd: Option<HidIf>,
    mouse: Option<HidIf>,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

/// Cari interface yang kita dukung: Mass Storage (8/6/0x50), HID boot keyboard (3/1/1), HID boot mouse (3/1/2).
fn parse_config(d: &[u8]) -> Option<Parsed> {
    if d.len() < 9 {
        return None;
    }
    let cfg = d[5];
    let (mut i, mut cur_if, mut kind) = (0usize, 0u8, 0u8); // kind: 1 = MS, 2 = keyboard, 3 = mouse
    let (mut ein, mut eout) = ((0u8, 0u16), (0u8, 0u16));
    let mut hid_ep: [Option<(u8, u16, u8)>; 2] = [None, None];
    let mut hid_if = [0u8; 2];
    while i + 2 <= d.len() {
        let l = d[i] as usize;
        if l < 2 || i + l > d.len() {
            break;
        }
        match d[i + 1] {
            4 if l >= 9 => {
                cur_if = d[i + 2];
                let (c, s, p) = (d[i + 5], d[i + 6], d[i + 7]);
                kind = if d[i + 3] != 0 {
                    0 // abaikan alternate setting
                } else if c == 8 && s == 6 && p == 0x50 {
                    1
                } else if c == 3 && s == 1 && p == 1 {
                    2
                } else if c == 3 && s == 1 && p == 2 {
                    3
                } else {
                    0
                };
            }
            5 if l >= 7 => {
                let (addr, attr) = (d[i + 2], d[i + 3] & 3);
                let mps = le16(&d[i + 4..i + 6]) & 0x7FF;
                match kind {
                    1 if attr == 2 => {
                        if addr & 0x80 != 0 {
                            if ein.0 == 0 {
                                ein = (addr, mps);
                            }
                        } else if eout.0 == 0 {
                            eout = (addr, mps);
                        }
                    }
                    2 | 3 if attr == 3 && addr & 0x80 != 0 => {
                        let n = (kind - 2) as usize;
                        if hid_ep[n].is_none() {
                            hid_ep[n] = Some((addr, mps, d[i + 6]));
                            hid_if[n] = cur_if;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        i += l;
    }
    let ms = if ein.0 != 0 && eout.0 != 0 { Some(MsInterface { ep_in: ein, ep_out: eout }) } else { None };
    let kbd = hid_ep[0].map(|ep| HidIf { iface: hid_if[0], ep });
    let mouse = hid_ep[1].map(|ep| HidIf { iface: hid_if[1], ep });
    if ms.is_none() && kbd.is_none() && mouse.is_none() {
        None
    } else {
        Some(Parsed { cfg, ms, kbd, mouse })
    }
}

fn speed_name(s: u32) -> &'static str {
    match s {
        1 => "Full-Speed (USB1)",
        2 => "Low-Speed",
        3 => "High-Speed (USB2)",
        4 => "SuperSpeed (USB3)",
        5 => "SuperSpeed+ (USB3.1)",
        _ => "?",
    }
}

fn probe_port(x: &mut Xhci, ci: usize, port: u32) -> Result<Option<UsbDrive>, &'static str> {
    let speed = x.reset_port(port)?;
    ulog(&format!("    kecepatan: {}", speed_name(speed)));
    timer::sleep_ms(50);
    let si = x.setup_device(port, speed)?;

    // 8 byte pertama descriptor perangkat -> max packet size EP0
    x.control(si, 0x80, 6, 0x0100, 0, 8)?;
    let mut d8 = [0u8; 8];
    x.read_buf(0, &mut d8);
    let mps = if speed >= 4 {
        if d8[7] > 10 {
            return Err("descriptor perangkat tidak valid");
        }
        1u16 << d8[7]
    } else {
        d8[7] as u16
    };
    if mps != 0 && mps != x.slots[si].mps0 {
        x.update_ep0_mps(si, mps)?;
    }

    x.control(si, 0x80, 6, 0x0100, 0, 18)?;
    let mut d18 = [0u8; 18];
    x.read_buf(0, &mut d18);
    ulog(&format!("    VID:PID {:04x}:{:04x}, class {:#04x}", le16(&d18[8..10]), le16(&d18[10..12]), d18[4]));

    x.control(si, 0x80, 6, 0x0200, 0, 9)?;
    let mut c9 = [0u8; 9];
    x.read_buf(0, &mut c9);
    let total = (le16(&c9[2..4]) as usize).clamp(9, 1024);
    x.control(si, 0x80, 6, 0x0200, 0, total as u16)?;
    let mut cfg = alloc::vec![0u8; total];
    x.read_buf(0, &mut cfg);

    let Some(p) = parse_config(&cfg) else {
        ulog("    bukan Mass Storage / keyboard / mouse (HID boot): dilewati");
        return Ok(None);
    };
    x.control(si, 0x00, 9, p.cfg as u16, 0, 0)?; // SET_CONFIGURATION

    let mut eps: Vec<EpCfg> = Vec::new();
    if let Some(m) = &p.ms {
        eps.push(EpCfg { addr: m.ep_in.0, kind: EpKind::Bulk, mps: m.ep_in.1, interval: 0 });
        eps.push(EpCfg { addr: m.ep_out.0, kind: EpKind::Bulk, mps: m.ep_out.1, interval: 0 });
    }
    for h in [&p.kbd, &p.mouse].into_iter().flatten() {
        eps.push(EpCfg { addr: h.ep.0, kind: EpKind::Interrupt, mps: h.ep.1, interval: h.ep.2 });
    }
    x.configure_eps(si, &eps)?;

    if let Some(h) = &p.kbd {
        match attach_hid(x, ci, si, HidKind::Keyboard, h.iface, h.ep) {
            Ok(()) => ulog("    keyboard USB (HID boot) aktif"),
            Err(e) => ulog(&format!("    keyboard USB gagal: {}", e)),
        }
    }
    if let Some(h) = &p.mouse {
        match attach_hid(x, ci, si, HidKind::Mouse, h.iface, h.ep) {
            Ok(()) => ulog("    mouse USB (HID boot) aktif"),
            Err(e) => ulog(&format!("    mouse USB gagal: {}", e)),
        }
    }
    if p.ms.is_none() {
        return Ok(None);
    }

    // Tunggu perangkat siap (TEST UNIT READY), bersihkan keadaan dengan REQUEST SENSE
    let mut ready = false;
    for _ in 0..15 {
        if bot(x, si, &[0, 0, 0, 0, 0, 0], 0, false).is_ok() {
            ready = true;
            break;
        }
        let _ = bot(x, si, &[0x03, 0, 0, 0, 18, 0], 18, true);
        timer::sleep_ms(300);
    }
    if !ready {
        return Err("perangkat tidak siap (TEST UNIT READY)");
    }

    bot(x, si, &[0x12, 0, 0, 0, 36, 0], 36, true)?; // INQUIRY
    let mut inq = [0u8; 36];
    x.read_buf(0, &mut inq);
    let model: String = inq[8..32].iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { ' ' }).collect();

    bot(x, si, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8, true)?; // READ CAPACITY(10)
    let mut cap = [0u8; 8];
    x.read_buf(0, &mut cap);
    let last = u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]) as u64;
    let block = u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]);
    if block != 512 {
        ulog(&format!("    ukuran blok {} byte belum didukung (butuh 512): dilewati", block));
        return Ok(None);
    }
    let sectors = last + 1;
    let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
    ulog(&format!("    USB Mass Storage: {} ({} MiB)", model, sectors / 2048));
    Ok(Some(UsbDrive { ctrl: ci, slot: si, port, sectors, model }))
}

fn enumerate(x: &mut Xhci, ci: usize) -> Vec<UsbDrive> {
    let mut out = Vec::new();
    // Beri waktu perangkat (terutama USB3) untuk terdeteksi setelah reset controller
    let mut waited = 0;
    while waited < 1500 && !(1..=x.ports()).any(|p| x.port_connected(p)) {
        timer::sleep_ms(100);
        waited += 100;
    }
    for p in 1..=x.ports() {
        if !x.port_connected(p) {
            continue;
        }
        ulog(&format!("  port {}: perangkat terhubung", p));
        match probe_port(x, ci, p) {
            Ok(Some(d)) => out.push(d),
            Ok(None) => {}
            Err(e) => ulog(&format!("    gagal: {}", e)),
        }
    }
    out
}

/// Aktifkan semua controller xHCI: kenali flashdisk (dikembalikan), keyboard dan mouse (langsung aktif).
/// PERINGATAN: mengambil alih controller dari BIOS. Keyboard/mouse USB tetap berfungsi
/// hanya kalau berupa perangkat HID boot yang tersambung langsung ke port komputer.
pub fn detect() -> Vec<UsbDrive> {
    LOG.lock().clear();
    let ctrls = pci::find_class(0x0C, 0x03, 0x30);
    if ctrls.is_empty() {
        ulog("Tidak ada controller xHCI (USB 3) di PCI.");
        return Vec::new();
    }
    let mut drives = Vec::new();
    for dev in ctrls {
        ulog(&format!("xHCI {:02x}:{:02x}.{}", dev.bus, dev.dev, dev.func));
        let mut x = match Xhci::new(dev) {
            Ok(x) => x,
            Err(e) => {
                ulog(&format!("  gagal inisialisasi: {}", e));
                continue;
            }
        };
        ulog(&format!("  {} port root", x.ports()));
        let ci = CTRLS.lock().len();
        let found = enumerate(&mut x, ci);
        CTRLS.lock().push(x);
        drives.extend(found);
    }
    if drives.is_empty() {
        ulog("Tidak ada flashdisk/disk USB yang bisa dipakai. (Hub USB belum didukung: colok langsung ke port komputer.)");
    }
    drives
}
