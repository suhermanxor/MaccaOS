//! Penyimpanan permanen RAM disk ke disk (ATA/IDE atau SATA/AHCI).
//!
//! Layout "MaccaFS" (relatif terhadap `base`, yaitu awal partisi MaccaOS atau sektor 0 disk):
//!   base                      : superblock  ("MACCAFS1", versi, ukuran slot)
//!   base + 1 ..               : slot A  = [header 1 sektor][payload]
//!   base + 1 + SLOT_SECTORS.. : slot B
//! Setiap simpan menulis ke slot yang BERGANTIAN (payload dulu, header terakhir), jadi
//! kalau listrik mati di tengah penulisan, slot lama tetap utuh dan dipakai saat boot.
//!
//! Lokasi yang dipakai, berurutan:
//!   1. disk/partisi yang sudah bertanda MaccaFS,
//!   2. partisi bertipe MaccaOS (MBR 0xDA / GPT GUID khusus) yang area MaccaFS-nya kosong,
//!   3. disk TANPA tabel partisi yang seluruh area MaccaFS-nya kosong total.
//! Keselamatan: partisi/disk lain (Windows, Linux, data apa pun, boot sector 0x55AA)
//! TIDAK PERNAH ditulis. Format selalu butuh perintah eksplisit `format yes`.

use crate::disk::{self, Drive};
use crate::fs::{self, RamFs, FS};
use crate::part::{self, PartKind};
use crate::timer;
use crate::{ahci, ata, pci, usb};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use spin::Mutex;

const SB_MAGIC: &[u8; 8] = b"MACCAFS1";
const SLOT_MAGIC: &[u8; 4] = b"MSLT";
pub const PAYLOAD_MAX: usize = 1024 * 1024;
const SLOT_SECTORS: u32 = 1 + (PAYLOAD_MAX / 512) as u32;
const MIN_SECTORS: u64 = 1 + 2 * SLOT_SECTORS as u64;
/// Jeda (tick, 100 Hz) setelah perubahan terakhir sebelum disimpan otomatis.
const AUTOSAVE_DELAY: u64 = 200;

struct Disk {
    drive: Drive,
    /// sektor awal area MaccaFS (0 = seluruh disk)
    base: u32,
    formatted: bool,
    seq: u64,
    last_sync: u64,
    last_err: Option<String>,
}

static DISK: Mutex<Option<Disk>> = Mutex::new(None);
/// Catatan keputusan deteksi saat boot (untuk `disk scan`).
static BOOT_LOG: Mutex<String> = Mutex::new(String::new());

fn log(line: &str) {
    let mut g = BOOT_LOG.lock();
    g.push_str(line);
    g.push('\n');
}

/// `true` hanya kalau SELURUH area yang bisa ditulis MaccaFS (`MIN_SECTORS` sektor mulai `base`)
/// berisi nol. Sektor 0 saja tidak cukup: ext4 tanpa tabel partisi, misalnya, membiarkannya kosong.
/// Gagal membaca dianggap "tidak kosong".
fn area_is_zero(d: &Drive, base: u32) -> bool {
    let mut buf = vec![0u8; 8 * 512];
    let total = MIN_SECTORS as u32;
    let mut done = 0u32;
    while done < total {
        let n = (total - done).min(8);
        let chunk = &mut buf[..n as usize * 512];
        let Some(lba) = base.checked_add(done) else { return false };
        if d.read(lba, chunk).is_err() || chunk.iter().any(|&b| b != 0) {
            return false;
        }
        done += n;
    }
    true
}

fn fnv1a(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in data {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn read_slot(d: &Drive, base: u32, idx: u32) -> Option<(u64, Vec<u8>)> {
    let start = base + 1 + idx * SLOT_SECTORS;
    let mut hdr = [0u8; 512];
    d.read(start, &mut hdr).ok()?;
    if &hdr[0..4] != SLOT_MAGIC {
        return None;
    }
    let seq = u64::from_le_bytes(hdr[4..12].try_into().ok()?);
    let len = u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize;
    let sum = u32::from_le_bytes(hdr[16..20].try_into().ok()?);
    if len > PAYLOAD_MAX {
        return None;
    }
    let secs = (len + 511) / 512;
    let mut buf = vec![0u8; secs * 512];
    if secs > 0 {
        d.read(start + 1, &mut buf).ok()?;
    }
    buf.truncate(len);
    if fnv1a(&buf) != sum {
        return None;
    }
    Some((seq, buf))
}

fn write_slot(d: &Drive, base: u32, idx: u32, seq: u64, payload: &[u8]) -> Result<(), &'static str> {
    let start = base + 1 + idx * SLOT_SECTORS;
    let secs = (payload.len() + 511) / 512;
    if secs > 0 {
        let mut buf = vec![0u8; secs * 512];
        buf[..payload.len()].copy_from_slice(payload);
        d.write(start + 1, &buf).map_err(|e| e.msg())?; // payload dulu...
    }
    let mut hdr = [0u8; 512];
    hdr[0..4].copy_from_slice(SLOT_MAGIC);
    hdr[4..12].copy_from_slice(&seq.to_le_bytes());
    hdr[12..16].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    hdr[16..20].copy_from_slice(&fnv1a(payload).to_le_bytes());
    d.write(start, &hdr).map_err(|e| e.msg()) // ...header terakhir = "commit"
}

/// Pasang area MaccaFS yang sudah ada: muat isinya ke RAM disk.
fn mount(d: Drive, base: u32, desc: &str) -> (bool, String, Option<RamFs>) {
    let a = read_slot(&d, base, 0);
    let b = read_slot(&d, base, 1);
    let best = match (a, b) {
        (Some(x), Some(y)) => Some(if x.0 >= y.0 { x } else { y }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    };
    let (seq, restored) = match best {
        Some((s, data)) => (s, RamFs::restore(&data)),
        None => (0, None),
    };
    let place = if base > 0 { ", partisi" } else { "" };
    let msg = match &restored {
        Some(new_fs) => {
            let files = new_fs.file_count();
            format!("Disk data ({}, {} MiB{}): {} file dimuat (simpanan #{})", d.name, d.sectors / 2048, place, files, seq)
        }
        None => format!("Disk data ({}) terformat tapi kosong/rusak; RAM disk baru dipakai", d.name),
    };
    log(&format!("  {}: MaccaFS{}, dipakai", desc, if base > 0 { " di dalam partisi" } else { "" }));
    let ok = msg.contains("dimuat");
    *DISK.lock() = Some(Disk { drive: d, base, formatted: true, seq, last_sync: 0, last_err: None });
    (ok, msg, restored)
}

/// Pilih lokasi data dari daftar disk. Mengembalikan (ok, pesan, isi RAM disk yang dimuat).
fn scan(drives: Vec<Drive>) -> (bool, String, Option<RamFs>) {
    log(&format!("Disk terdeteksi: {}", drives.len()));
    let total = drives.len();
    let mut blank: Option<(Drive, u32)> = None;

    for d in drives {
        let desc = format!("{} ({}, {} MiB)", d.name, d.model, d.sectors / 2048);
        let mut sb = [0u8; 512];
        if let Err(e) = d.read(0, &mut sb) {
            log(&format!("  {}: gagal membaca sektor 0: {}", desc, e.msg()));
            continue;
        }

        // 1. MaccaFS di seluruh disk
        if &sb[0..8] == SB_MAGIC {
            if d.sectors < MIN_SECTORS {
                log(&format!("  {}: bertanda MaccaFS tapi disk terlalu kecil", desc));
                continue;
            }
            return mount(d, 0, &desc);
        }

        // 2. Partisi bertipe MaccaOS
        let parts = part::parse(&d, &sb);
        let mut cand: Option<u32> = None;
        if !parts.is_empty() {
            log(&format!("  {}: tabel partisi {}, {} partisi", desc, parts[0].scheme, parts.len()));
        }
        for p in &parts {
            let ours = p.kind == PartKind::Macca;
            log(&format!(
                "    partisi {}: mulai sektor {}, {} MiB, {} {}",
                p.num,
                p.start,
                p.sectors / 2048,
                p.desc,
                if ours { "-> kandidat MaccaOS" } else { "-> DIABAIKAN (aman)" }
            ));
            if !ours || p.start > u32::MAX as u64 || p.sectors < MIN_SECTORS {
                continue;
            }
            let mut psb = [0u8; 512];
            if d.read(p.start as u32, &mut psb).is_err() {
                continue;
            }
            if &psb[0..8] == SB_MAGIC {
                return mount(d, p.start as u32, &desc);
            }
            if area_is_zero(&d, p.start as u32) {
                if cand.is_none() {
                    cand = Some(p.start as u32);
                }
            } else {
                log("      area partisi berisi data lain atau tidak terbaca: DIABAIKAN (aman)");
            }
        }

        // 3. Disk tanpa tabel partisi dan kosong total
        if parts.is_empty() {
            let has_mbr = sb[510] == 0x55 && sb[511] == 0xAA;
            let big_enough = d.sectors >= MIN_SECTORS;
            let empty = !has_mbr && big_enough && area_is_zero(&d, 0);
            let verdict = if has_mbr {
                "punya boot sector/tabel partisi: DIABAIKAN (aman)"
            } else if !big_enough {
                "terlalu kecil (minimal sekitar 2 MiB)"
            } else if !empty {
                "berisi data lain atau tidak terbaca: DIABAIKAN (aman)"
            } else {
                "KOSONG (tanpa partisi): kandidat disk data"
            };
            log(&format!("  {}: {}", desc, verdict));
            if empty {
                cand = Some(0);
            }
        } else if cand.is_none() {
            log("    tidak ada partisi MaccaOS yang bisa dipakai di disk ini");
        }

        if let Some(base) = cand {
            if blank.is_none() {
                blank = Some((d, base));
            }
        }
    }

    if let Some((d, base)) = blank {
        let place = if base > 0 { ", partisi" } else { "" };
        let msg = format!("Disk data ({}, {} MiB{}) belum diformat. Ketik: format yes", d.name, d.sectors / 2048, place);
        *DISK.lock() = Some(Disk { drive: d, base, formatted: false, seq: 0, last_sync: 0, last_err: None });
        return (false, msg, None);
    }
    if total == 0 {
        (true, String::from("Disk data: tidak ada disk terdeteksi (RAM disk sementara). Detail: disk scan"), None)
    } else {
        (
            true,
            format!("Disk data: {} disk terdeteksi tapi tidak ada yang bisa dipakai (aman diabaikan). Detail: disk scan", total),
            None,
        )
    }
}

/// Cari lokasi data di disk ATA/IDE dan SATA/AHCI, lalu muat isinya ke RAM disk.
/// Panggil sekali saat boot, setelah `fs::seed()`. Mengembalikan (ok, pesan) untuk ditampilkan.
pub fn init() -> (bool, String) {
    BOOT_LOG.lock().clear();
    let (ok, msg, new_fs) = scan(disk::detect());
    if let Some(f) = new_fs {
        *FS.lock() = f;
        fs::DIRTY.store(false, Ordering::Relaxed);
    }
    (ok, msg)
}

/// Aktifkan USB (xHCI), cari disk USB, dan pakai sebagai disk data kalau memenuhi syarat.
/// `fs` = RAM disk yang sedang dipegang pemanggil (diganti kalau data dimuat dari disk).
/// Dilewati kalau sudah ada disk data aktif.
pub fn init_usb_with(fs: &mut RamFs) -> (bool, String) {
    if DISK.lock().is_some() {
        return (true, String::from("Sudah ada disk data aktif; USB tidak dipakai untuk penyimpanan."));
    }
    log("-- setelah mengaktifkan USB --");
    let (ok, msg, new_fs) = scan(disk::detect_usb());
    if let Some(f) = new_fs {
        *fs = f;
        fs::DIRTY.store(false, Ordering::Relaxed);
    }
    (ok, msg)
}

pub fn has_disk() -> bool {
    DISK.lock().is_some()
}

/// Laporan diagnosis lengkap untuk perintah `disk scan`.
pub fn scan_report() -> String {
    let mut s = String::from("== Keputusan saat boot ==\n");
    s.push_str(&BOOT_LOG.lock());
    s.push_str("\n== ATA/IDE ==\n");
    s.push_str(&ata::probe_report());
    s.push_str("\n== Perangkat penyimpanan di PCI ==\n");
    let mut any = false;
    for i in pci::scan_all() {
        let kind = match (i.class, i.sub, i.prog) {
            (0x01, 0x01, _) => "IDE",
            (0x01, 0x04, _) => "RAID (belum didukung)",
            (0x01, 0x06, 0x01) => "SATA AHCI",
            (0x01, 0x06, _) => "SATA (bukan AHCI)",
            (0x01, 0x08, _) => "NVMe (belum didukung)",
            (0x01, _, _) => "penyimpanan lain",
            (0x0C, 0x03, _) => "controller USB (driver USB belum ada)",
            _ => continue,
        };
        any = true;
        s.push_str(&format!(
            "  {:02x}:{:02x}.{}  {:04x}:{:04x}  {}\n",
            i.dev.bus, i.dev.dev, i.dev.func, i.vendor, i.device, kind
        ));
    }
    if !any {
        s.push_str("  (tidak ada)\n");
    }
    s.push_str("\n== AHCI ==\n");
    s.push_str(&ahci::probe_report());
    s.push_str("\n== USB (hanya terisi setelah: usb on yes) ==\n");
    s.push_str(&usb::status());
    s
}

pub fn needs_format() -> bool {
    matches!(DISK.lock().as_ref(), Some(d) if !d.formatted)
}

/// Simpan `fs` ke disk. Mengembalikan jumlah byte data yang ditulis.
pub fn sync_with(fs: &RamFs) -> Result<usize, &'static str> {
    let mut g = DISK.lock();
    let disk = g.as_mut().ok_or("tidak ada disk data")?;
    if !disk.formatted {
        return Err("disk belum diformat (ketik: format yes)");
    }
    let data = fs.snapshot();
    if data.len() > PAYLOAD_MAX {
        return Err("data terlalu besar untuk disk");
    }
    let seq = disk.seq + 1;
    match write_slot(&disk.drive, disk.base, (seq & 1) as u32, seq, &data) {
        Ok(()) => {
            disk.seq = seq;
            disk.last_sync = timer::ticks();
            disk.last_err = None;
            fs::DIRTY.store(false, Ordering::Relaxed);
            Ok(data.len())
        }
        Err(e) => {
            disk.last_err = Some(String::from(e));
            Err(e)
        }
    }
}

/// Seperti `sync_with`, tapi mengambil lock RAM disk sendiri.
pub fn sync() -> Result<usize, &'static str> {
    let fs = FS.try_lock().ok_or("RAM disk sedang dipakai")?;
    sync_with(&fs)
}

/// Simpan hanya kalau ada perubahan yang belum tertulis (dipakai sebelum reboot/poweroff).
pub fn flush_with(fs: &RamFs) {
    if fs::DIRTY.load(Ordering::Relaxed) {
        let _ = sync_with(fs);
    }
}

pub fn flush() {
    if fs::DIRTY.load(Ordering::Relaxed) {
        let _ = sync();
    }
}

/// Dipanggil berkala dari loop idle shell dan GUI: simpan otomatis setelah ~2 detik tenang.
pub fn autosave_tick() {
    if !fs::DIRTY.load(Ordering::Relaxed) {
        return;
    }
    if timer::ticks().wrapping_sub(fs::LAST_CHANGE.load(Ordering::Relaxed)) < AUTOSAVE_DELAY {
        return;
    }
    if !matches!(DISK.lock().as_ref(), Some(d) if d.formatted) {
        return;
    }
    if sync().is_err() {
        // tunda percobaan berikutnya supaya tidak mengulang tiap iterasi
        fs::LAST_CHANGE.store(timer::ticks(), Ordering::Relaxed);
    }
}

/// Tulis superblock MaccaFS ke lokasi yang dipilih, lalu simpan isi RAM disk.
pub fn format_with(fs: &RamFs) -> Result<(), &'static str> {
    {
        let mut g = DISK.lock();
        let disk = g
            .as_mut()
            .ok_or("tidak ada disk/partisi data yang aman untuk diformat (ketik: disk scan)")?;
        let base = disk.base;
        let mut sb = [0u8; 512];
        disk.drive.read(base, &mut sb).map_err(|e| e.msg())?;
        if base == 0 && sb[510] == 0x55 && sb[511] == 0xAA {
            return Err("sektor 0 berisi tabel partisi/boot: menolak memformat");
        }
        // Periksa lagi tepat sebelum menulis. Memformat ulang MaccaFS tetap diizinkan.
        if &sb[0..8] != SB_MAGIC && !area_is_zero(&disk.drive, base) {
            return Err("area data tidak kosong: menolak memformat");
        }
        let mut s0 = [0u8; 512];
        s0[0..8].copy_from_slice(SB_MAGIC);
        s0[8..12].copy_from_slice(&1u32.to_le_bytes());
        s0[12..16].copy_from_slice(&SLOT_SECTORS.to_le_bytes());
        disk.drive.write(base, &s0).map_err(|e| e.msg())?;
        let zero = [0u8; 512];
        disk.drive.write(base + 1, &zero).map_err(|e| e.msg())?;
        disk.drive.write(base + 1 + SLOT_SECTORS, &zero).map_err(|e| e.msg())?;
        disk.formatted = true;
        disk.seq = 0;
    }
    sync_with(fs).map(|_| ())
}

/// Ringkasan untuk perintah `disk`.
pub fn status() -> String {
    let g = DISK.lock();
    match g.as_ref() {
        None => String::from("Tidak ada disk data yang bisa dipakai. RAM disk bersifat sementara. (disk scan = diagnosis)"),
        Some(d) => {
            let mut s = format!(
                "Disk   : {} ({}), {} MiB\nLokasi : {}\nStatus : {}",
                d.drive.name,
                d.drive.model,
                d.drive.sectors / 2048,
                if d.base == 0 { String::from("seluruh disk") } else { format!("partisi MaccaOS, mulai sektor {}", d.base) },
                if d.formatted { "MaccaFS terformat" } else { "BELUM diformat (ketik: format yes)" }
            );
            if d.formatted {
                if d.seq > 0 {
                    let ago = timer::ticks().saturating_sub(d.last_sync) / timer::HZ;
                    s.push_str(&format!(
                        "\nSimpan : #{}{}",
                        d.seq,
                        if d.last_sync > 0 { format!(", {} detik lalu", ago) } else { String::new() }
                    ));
                }
                let pending = if fs::DIRTY.load(Ordering::Relaxed) { "ada perubahan, menunggu simpan otomatis" } else { "semua tersimpan" };
                s.push_str(&format!("\nData   : {}", pending));
            }
            if let Some(e) = &d.last_err {
                s.push_str(&format!("\nError  : {}", e));
            }
            s
        }
    }
}
