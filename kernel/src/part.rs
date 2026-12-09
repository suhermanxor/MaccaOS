//! Membaca tabel partisi (MBR dan GPT) dari sebuah disk. Hanya membaca, tidak pernah menulis.
//! Partisi MaccaOS dikenali dari tipenya: MBR 0xDA, atau GPT dengan GUID khusus di bawah.

use crate::disk::Drive;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Tipe partisi MBR untuk data MaccaOS ("non-FS data").
pub const MBR_TYPE: u8 = 0xDA;

/// GUID tipe partisi GPT untuk MaccaOS: 4D616363-614F-5300-A1B2-4D4143434653
/// (urutan byte di disk: tiga field pertama little-endian).
pub const GPT_TYPE_GUID: [u8; 16] = [
    0x63, 0x63, 0x61, 0x4D, 0x4F, 0x61, 0x00, 0x53, 0xA1, 0xB2, 0x4D, 0x41, 0x43, 0x43, 0x46, 0x53,
];

#[derive(Clone, Copy, PartialEq)]
pub enum PartKind {
    Macca,
    Other,
}

pub struct PartInfo {
    pub num: u32,
    pub start: u64,
    pub sectors: u64,
    pub kind: PartKind,
    pub scheme: &'static str,
    pub desc: String,
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Daftar partisi dari sektor 0 (`sb`). Kosong kalau tidak ada tabel partisi yang valid.
pub fn parse(d: &Drive, sb: &[u8; 512]) -> Vec<PartInfo> {
    if sb[510] != 0x55 || sb[511] != 0xAA {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut protective = false;
    for i in 0..4usize {
        let o = 446 + i * 16;
        let ty = sb[o + 4];
        let start = le32(&sb[o + 8..o + 12]) as u64;
        let len = le32(&sb[o + 12..o + 16]) as u64;
        if ty == 0 || len == 0 {
            continue;
        }
        if ty == 0xEE {
            protective = true; // MBR pelindung: tabel sebenarnya ada di GPT
            continue;
        }
        out.push(PartInfo {
            num: i as u32 + 1,
            start,
            sectors: len,
            kind: if ty == MBR_TYPE { PartKind::Macca } else { PartKind::Other },
            scheme: "MBR",
            desc: format!("tipe {:#04x}", ty),
        });
    }
    if protective {
        return parse_gpt(d).unwrap_or_default();
    }
    out
}

fn parse_gpt(d: &Drive) -> Option<Vec<PartInfo>> {
    let mut h = [0u8; 512];
    d.read(1, &mut h).ok()?;
    if &h[0..8] != b"EFI PART" {
        return None;
    }
    let entries_lba = le64(&h[72..80]);
    let n = le32(&h[80..84]) as usize;
    let esz = le32(&h[84..88]) as usize;
    if esz < 128 || esz > 512 || n == 0 || n > 128 || entries_lba == 0 || entries_lba > u32::MAX as u64 {
        return None;
    }
    let secs = (n * esz + 511) / 512;
    let mut buf = vec![0u8; secs * 512];
    d.read(entries_lba as u32, &mut buf).ok()?;

    let mut out = Vec::new();
    for i in 0..n {
        let e = &buf[i * esz..(i + 1) * esz];
        if e[0..16].iter().all(|&b| b == 0) {
            continue; // entri tidak dipakai
        }
        let first = le64(&e[32..40]);
        let last = le64(&e[40..48]);
        if last < first {
            continue;
        }
        let ours = e[0..16] == GPT_TYPE_GUID[..];
        out.push(PartInfo {
            num: i as u32 + 1,
            start: first,
            sectors: last - first + 1,
            kind: if ours { PartKind::Macca } else { PartKind::Other },
            scheme: "GPT",
            desc: String::from(if ours { "tipe MaccaOS" } else { "tipe lain" }),
        });
    }
    Some(out)
}
