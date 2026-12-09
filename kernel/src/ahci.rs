//! Driver AHCI (SATA) sederhana: satu command slot, DMA lewat satu halaman bounce,
//! semua dengan polling (tanpa interrupt). Dipakai untuk membaca/menulis disk data.
//!
//! Alur: cari controller AHCI di PCI -> petakan ABAR (MMIO) -> aktifkan AHCI ->
//! tiap port yang berisi disk SATA: hentikan engine, pasang command list / FIS /
//! command table (satu halaman fisik), jalankan engine, IDENTIFY.

use crate::{memory, pci, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

// Register HBA (offset dari ABAR)
const CAP: u64 = 0x00;
const GHC: u64 = 0x04;
const PI: u64 = 0x0C;
// Register port (offset dari 0x100 + port * 0x80)
const P_CLB: u64 = 0x00;
const P_CLBU: u64 = 0x04;
const P_FB: u64 = 0x08;
const P_FBU: u64 = 0x0C;
const P_IS: u64 = 0x10;
const P_CMD: u64 = 0x18;
const P_TFD: u64 = 0x20;
const P_SIG: u64 = 0x24;
const P_SSTS: u64 = 0x28;
const P_SERR: u64 = 0x30;
const P_CI: u64 = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_BSY: u32 = 0x80;
const TFD_DRQ: u32 = 0x08;
const IS_TFES: u32 = 1 << 30;

unsafe fn rd(a: u64) -> u32 {
    read_volatile(a as *const u32)
}
unsafe fn wr(a: u64, v: u32) {
    write_volatile(a as *mut u32, v)
}

/// Tunggu sampai `f()` benar, maksimal `ms` milidetik (memakai timer 100 Hz).
fn wait(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let t0 = timer::ticks();
    let limit = (ms * timer::HZ / 1000).max(1) + 1;
    loop {
        if f() {
            return true;
        }
        if timer::ticks().wrapping_sub(t0) > limit {
            return false;
        }
        core::hint::spin_loop();
    }
}

pub struct AhciDrive {
    pb: u64,          // alamat virtual register port
    clb: u64,         // command list (virtual)
    ct: u64,          // command table (virtual)
    ct_phys: u64,
    bounce: u64,      // halaman bounce 4 KiB (virtual)
    bounce_phys: u64,
    pub sectors: u64,
    pub model: String,
    pub port: usize,
}

impl AhciDrive {
    /// Jalankan satu perintah ATA lewat command slot 0. `bytes == 0` = tanpa transfer data.
    fn exec(&self, cmd: u8, dev: u8, lba: u64, count: u16, write: bool, bytes: u32) -> Result<(), &'static str> {
        unsafe {
            let pb = self.pb;
            if !wait(1000, || rd(pb + P_TFD) & (TFD_BSY | TFD_DRQ) == 0) {
                return Err("disk sibuk");
            }

            // command header (slot 0)
            let hdr = self.clb as *mut u32;
            let prdtl: u32 = if bytes > 0 { 1 } else { 0 };
            write_volatile(hdr, 5 | ((write as u32) << 6) | (prdtl << 16));
            write_volatile(hdr.add(1), 0);
            write_volatile(hdr.add(2), self.ct_phys as u32);
            write_volatile(hdr.add(3), (self.ct_phys >> 32) as u32);

            // command table: CFIS (register host-to-device) + PRDT
            let ct = self.ct as *mut u8;
            core::ptr::write_bytes(ct, 0, 256);
            let fis: [u8; 16] = [
                0x27, 0x80, cmd, 0,
                lba as u8, (lba >> 8) as u8, (lba >> 16) as u8, dev,
                (lba >> 24) as u8, (lba >> 32) as u8, (lba >> 40) as u8, 0,
                count as u8, (count >> 8) as u8, 0, 0,
            ];
            core::ptr::copy_nonoverlapping(fis.as_ptr(), ct, 16);
            if bytes > 0 {
                let prd = ct.add(128) as *mut u32;
                write_volatile(prd, self.bounce_phys as u32);
                write_volatile(prd.add(1), (self.bounce_phys >> 32) as u32);
                write_volatile(prd.add(2), 0);
                write_volatile(prd.add(3), bytes - 1);
            }

            fence(Ordering::SeqCst);
            wr(pb + P_IS, 0xFFFF_FFFF);
            wr(pb + P_CI, 1);

            let mut failed = false;
            let done = wait(5000, || {
                if rd(pb + P_IS) & IS_TFES != 0 {
                    failed = true;
                    return true;
                }
                rd(pb + P_CI) & 1 == 0
            });
            if failed || rd(pb + P_IS) & IS_TFES != 0 {
                return Err("disk melaporkan error");
            }
            if !done {
                return Err("disk tidak merespons (timeout)");
            }
        }
        Ok(())
    }

    fn check(&self, lba: u32, len: usize) -> Result<(), &'static str> {
        let n = (len / 512) as u64;
        if n == 0 || len % 512 != 0 || lba as u64 + n > self.sectors {
            return Err("sektor di luar jangkauan disk");
        }
        Ok(())
    }

    pub fn read(&self, lba: u32, buf: &mut [u8]) -> Result<(), &'static str> {
        self.check(lba, buf.len())?;
        let mut cur = lba as u64;
        for chunk in buf.chunks_mut(4096) {
            let n = (chunk.len() / 512) as u16;
            self.exec(0x25, 0x40, cur, n, false, chunk.len() as u32)?; // READ DMA EXT
            unsafe { core::ptr::copy_nonoverlapping(self.bounce as *const u8, chunk.as_mut_ptr(), chunk.len()) };
            cur += n as u64;
        }
        Ok(())
    }

    pub fn write(&self, lba: u32, buf: &[u8]) -> Result<(), &'static str> {
        self.check(lba, buf.len())?;
        let mut cur = lba as u64;
        for chunk in buf.chunks(4096) {
            let n = (chunk.len() / 512) as u16;
            unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), self.bounce as *mut u8, chunk.len()) };
            self.exec(0x35, 0x40, cur, n, true, chunk.len() as u32)?; // WRITE DMA EXT
            cur += n as u64;
        }
        self.exec(0xEA, 0x40, 0, 0, false, 0) // FLUSH CACHE EXT
    }
}

fn init_port(hba: u64, n: u32, s64: bool) -> Option<AhciDrive> {
    unsafe {
        let pb = hba + 0x100 + n as u64 * 0x80;

        // Ada disk SATA aktif di port ini?
        let ssts = rd(pb + P_SSTS);
        if ssts & 0xF != 3 || (ssts >> 8) & 0xF != 1 {
            return None;
        }
        if rd(pb + P_SIG) != 0x0000_0101 {
            return None; // ATAPI / port multiplier / SEMB: bukan disk biasa
        }

        // Hentikan engine kalau sedang jalan
        let cmd = rd(pb + P_CMD);
        if cmd & (CMD_ST | CMD_CR | CMD_FR | CMD_FRE) != 0 {
            wr(pb + P_CMD, cmd & !(CMD_ST | CMD_FRE));
            if !wait(500, || rd(pb + P_CMD) & (CMD_FR | CMD_CR) == 0) {
                return None;
            }
        }

        // Memori DMA: satu halaman = [command list 1 KiB][FIS 256 B][command table], satu halaman bounce
        let page = memory::alloc_frame()?;
        let bounce_phys = memory::alloc_frame()?;
        if !s64 && (page >= 1 << 32 || bounce_phys >= 1 << 32) {
            return None;
        }
        let vpage = memory::phys_to_virt(page);
        let bounce = memory::phys_to_virt(bounce_phys);
        let fis_phys = page + 1024;
        let ct_phys = page + 1280;

        wr(pb + P_CLB, page as u32);
        wr(pb + P_CLBU, (page >> 32) as u32);
        wr(pb + P_FB, fis_phys as u32);
        wr(pb + P_FBU, (fis_phys >> 32) as u32);
        wr(pb + P_SERR, 0xFFFF_FFFF);
        wr(pb + P_IS, 0xFFFF_FFFF);

        // Jalankan engine
        if !wait(1000, || rd(pb + P_TFD) & (TFD_BSY | TFD_DRQ) == 0) {
            return None;
        }
        let cmd = rd(pb + P_CMD);
        wr(pb + P_CMD, cmd | CMD_SUD | CMD_FRE);
        wr(pb + P_CMD, rd(pb + P_CMD) | CMD_ST);

        let mut d = AhciDrive {
            pb,
            clb: vpage,
            ct: vpage + 1280,
            ct_phys,
            bounce,
            bounce_phys,
            sectors: 0,
            model: String::new(),
            port: n as usize,
        };

        // IDENTIFY DEVICE
        d.exec(0xEC, 0, 0, 0, false, 512).ok()?;
        let words = core::slice::from_raw_parts(bounce as *const u16, 256);
        if words[106] & 0x4000 != 0 && words[106] & 0x1000 != 0 {
            return None; // sektor logis > 512 byte: belum didukung
        }
        let lba28 = ((words[61] as u64) << 16) | words[60] as u64;
        let lba48 = (words[100] as u64)
            | ((words[101] as u64) << 16)
            | ((words[102] as u64) << 32)
            | ((words[103] as u64) << 48);
        d.sectors = if words[83] & (1 << 10) != 0 && lba48 != 0 { lba48 } else { lba28 };
        if d.sectors == 0 {
            return None;
        }
        let mut model = String::new();
        for w in &words[27..47] {
            for b in [(w >> 8) as u8, *w as u8] {
                if (0x20..0x7F).contains(&b) {
                    model.push(b as char);
                }
            }
        }
        d.model = String::from(model.trim());
        Some(d)
    }
}

/// Cari semua disk SATA di semua controller AHCI.
pub fn detect() -> Vec<AhciDrive> {
    let mut out = Vec::new();
    for dev in pci::find_class(0x01, 0x06, 0x01) {
        let bar5 = pci::read32(dev.bus, dev.dev, dev.func, 0x24);
        if bar5 & 1 != 0 {
            continue; // BAR I/O, bukan ABAR
        }
        let phys = (bar5 & 0xFFFF_E000) as u64;
        if phys == 0 {
            continue;
        }
        // aktifkan akses memori + bus mastering (DMA)
        let c = pci::read32(dev.bus, dev.dev, dev.func, 0x04);
        pci::write32(dev.bus, dev.dev, dev.func, 0x04, c | 0x06);

        let Some(hba) = memory::map_mmio(phys, 0x2000) else { continue };
        unsafe {
            wr(hba + GHC, rd(hba + GHC) | (1 << 31)); // AHCI enable
            let s64 = rd(hba + CAP) & (1 << 31) != 0;
            let pi = rd(hba + PI);
            for n in 0..32u32 {
                if pi & (1 << n) != 0 {
                    if let Some(d) = init_port(hba, n, s64) {
                        out.push(d);
                    }
                }
            }
        }
    }
    out
}

/// Laporan diagnosis AHCI: hanya membaca register (tidak mengubah state controller).
pub fn probe_report() -> String {
    let ctrls = pci::find_class(0x01, 0x06, 0x01);
    if ctrls.is_empty() {
        return String::from("  tidak ada controller AHCI di PCI\n");
    }
    let mut s = String::new();
    for dev in ctrls {
        let bar5 = pci::read32(dev.bus, dev.dev, dev.func, 0x24);
        s.push_str(&format!("  controller {:02x}:{:02x}.{}  BAR5={:#x}\n", dev.bus, dev.dev, dev.func, bar5));
        if bar5 & 1 != 0 || bar5 & 0xFFFF_E000 == 0 {
            s.push_str("    BAR5 bukan MMIO yang valid\n");
            continue;
        }
        let Some(hba) = memory::map_mmio((bar5 & 0xFFFF_E000) as u64, 0x2000) else {
            s.push_str("    gagal memetakan MMIO\n");
            continue;
        };
        unsafe {
            let (ghc, pi) = (rd(hba + GHC), rd(hba + PI));
            s.push_str(&format!("    GHC={:#x} PI={:#x} (port aktif: bitmask)\n", ghc, pi));
            for n in 0..32u32 {
                if pi & (1 << n) == 0 {
                    continue;
                }
                let pb = hba + 0x100 + n as u64 * 0x80;
                let (ssts, sig) = (rd(pb + P_SSTS), rd(pb + P_SIG));
                let what = if ssts & 0xF != 3 {
                    "tidak ada disk"
                } else if sig == 0x0000_0101 {
                    "disk SATA"
                } else if sig == 0xEB14_0101 {
                    "ATAPI (CD/DVD)"
                } else {
                    "perangkat lain"
                };
                s.push_str(&format!("    port {}: SSTS={:#x} SIG={:#x} -> {}\n", n, ssts, sig, what));
            }
        }
    }
    s
}
