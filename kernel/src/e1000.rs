//! Driver kartu jaringan Intel e1000 (keluarga 8254x, default QEMU). Polling, tanpa interrupt.
//! Ring RX/TX kecil (16 deskriptor, buffer 2 KiB) lewat DMA.

use crate::{memory, pci, timer};
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};

const IDS: [u16; 25] = [
    0x100E, 0x100F, 0x1004, 0x1008, 0x1009, 0x100C, 0x100D, 0x1010, 0x1011, 0x1012, 0x1013, 0x1015, 0x1016,
    0x1017, 0x101E, 0x1026, 0x1027, 0x1028, 0x1075, 0x1076, 0x1077, 0x1078, 0x1079, 0x107A, 0x107B,
];

const CTRL: u64 = 0x0000;
const STATUS: u64 = 0x0008;
const EERD: u64 = 0x0014;
const ICR: u64 = 0x00C0;
const IMC: u64 = 0x00D8;
const RCTL: u64 = 0x0100;
const TCTL: u64 = 0x0400;
const TIPG: u64 = 0x0410;
const RDBAL: u64 = 0x2800;
const RDBAH: u64 = 0x2804;
const RDLEN: u64 = 0x2808;
const RDH: u64 = 0x2810;
const RDT: u64 = 0x2818;
const TDBAL: u64 = 0x3800;
const TDBAH: u64 = 0x3804;
const TDLEN: u64 = 0x3808;
const TDH: u64 = 0x3810;
const TDT: u64 = 0x3818;
const MTA: u64 = 0x5200;
const RAL0: u64 = 0x5400;
const RAH0: u64 = 0x5404;

const RX_N: usize = 64; // ring RX besar: jendela TCP bisa mengirim banyak segmen sekaligus
const TX_N: usize = 16;
const BUF: u64 = 2048;

unsafe fn r(a: u64) -> u32 {
    read_volatile(a as *const u32)
}
unsafe fn w(a: u64, v: u32) {
    write_volatile(a as *mut u32, v)
}

pub struct E1000 {
    mmio: u64,
    rx_ring: u64, // virtual
    tx_ring: u64,
    rx_buf: Vec<u64>, // alamat virtual buffer
    tx_buf: Vec<u64>,
    rx_idx: usize,
    tx_idx: usize,
    pub mac: [u8; 6],
    pub name: &'static str,
}

fn eeprom_read(mmio: u64, addr: u32) -> Option<u16> {
    unsafe {
        w(mmio + EERD, (addr << 8) | 1);
        for _ in 0..100_000 {
            let v = r(mmio + EERD);
            if v & (1 << 4) != 0 {
                return Some((v >> 16) as u16);
            }
        }
    }
    None
}

impl E1000 {
    /// Cari kartu e1000 di PCI dan inisialisasi. None kalau tidak ada / gagal.
    pub fn init() -> Option<E1000> {
        let info = pci::scan_all().into_iter().find(|i| i.vendor == 0x8086 && IDS.contains(&i.device))?;
        let d = info.dev;
        let bar0 = pci::read32(d.bus, d.dev, d.func, 0x10);
        if bar0 & 1 != 0 {
            return None;
        }
        let mut phys = (bar0 & 0xFFFF_FFF0) as u64;
        if (bar0 >> 1) & 3 == 2 {
            phys |= (pci::read32(d.bus, d.dev, d.func, 0x14) as u64) << 32;
        }
        let c = pci::read32(d.bus, d.dev, d.func, 0x04);
        pci::write32(d.bus, d.dev, d.func, 0x04, (c & 0xFFFF) | 0x06); // memori + bus master
        let mmio = memory::map_mmio(phys, 0x20000)?;
        let voff = memory::phys_to_virt(0);

        unsafe {
            w(mmio + IMC, 0xFFFF_FFFF);
            w(mmio + CTRL, r(mmio + CTRL) | (1 << 26)); // reset
            let t0 = timer::ticks();
            while r(mmio + CTRL) & (1 << 26) != 0 {
                if timer::ticks().wrapping_sub(t0) > 50 {
                    return None;
                }
            }
            timer::sleep_ms(10);
            w(mmio + IMC, 0xFFFF_FFFF);
            let _ = r(mmio + ICR);
            let mut ctrl = r(mmio + CTRL);
            ctrl |= (1 << 6) | (1 << 5); // SLU + ASDE
            ctrl &= !((1 << 3) | (1 << 30) | (1 << 31)); // LRST, VME, PHY_RST
            w(mmio + CTRL, ctrl);

            // alamat MAC: dari RAL/RAH kalau valid, kalau tidak dari EEPROM
            let (ral, rah) = (r(mmio + RAL0), r(mmio + RAH0));
            let mac: [u8; 6] = if rah & (1 << 31) != 0 {
                [ral as u8, (ral >> 8) as u8, (ral >> 16) as u8, (ral >> 24) as u8, rah as u8, (rah >> 8) as u8]
            } else {
                let mut m = [0u8; 6];
                for i in 0..3u32 {
                    let wd = eeprom_read(mmio, i)?;
                    m[i as usize * 2] = wd as u8;
                    m[i as usize * 2 + 1] = (wd >> 8) as u8;
                }
                m
            };
            w(mmio + RAL0, u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
            w(mmio + RAH0, u32::from_le_bytes([mac[4], mac[5], 0, 0]) | (1 << 31));
            for i in 0..128u64 {
                w(mmio + MTA + i * 4, 0);
            }

            // ---- RX ----
            let rx_phys = memory::alloc_frame()?;
            let mut rx_buf = Vec::new();
            for i in 0..RX_N {
                let frame = if i % 2 == 0 { memory::alloc_frame()? } else { 0 };
                // dua buffer 2 KiB per frame
                let base = if i % 2 == 0 { frame } else { (rx_buf[i - 1] - voff) + BUF };
                rx_buf.push(base + voff);
                let desc = (rx_phys + voff + i as u64 * 16) as *mut u64;
                write_volatile(desc, base);
                write_volatile(desc.add(1), 0);
            }
            w(mmio + RDBAL, rx_phys as u32);
            w(mmio + RDBAH, (rx_phys >> 32) as u32);
            w(mmio + RDLEN, (RX_N * 16) as u32);
            w(mmio + RDH, 0);
            w(mmio + RDT, (RX_N - 1) as u32);
            w(mmio + RCTL, (1 << 1) | (1 << 15) | (1 << 26)); // EN | BAM | SECRC

            // ---- TX ----
            let tx_phys = memory::alloc_frame()?;
            let mut tx_buf = Vec::new();
            for i in 0..TX_N {
                let frame = if i % 2 == 0 { memory::alloc_frame()? } else { 0 };
                let base = if i % 2 == 0 { frame } else { (tx_buf[i - 1] - voff) + BUF };
                tx_buf.push(base + voff);
                let desc = (tx_phys + voff + i as u64 * 16) as *mut u64;
                write_volatile(desc, base);
                write_volatile(desc.add(1), 1 << 32); // status.DD = 1: deskriptor bebas
            }
            w(mmio + TDBAL, tx_phys as u32);
            w(mmio + TDBAH, (tx_phys >> 32) as u32);
            w(mmio + TDLEN, (TX_N * 16) as u32);
            w(mmio + TDH, 0);
            w(mmio + TDT, 0);
            w(mmio + TIPG, 0x0060_200A);
            w(mmio + TCTL, (1 << 1) | (1 << 3) | (0x0F << 4) | (0x40 << 12)); // EN | PSP | CT | COLD

            Some(E1000 { mmio, rx_ring: rx_phys + voff, tx_ring: tx_phys + voff, rx_buf, tx_buf, rx_idx: 0, tx_idx: 0, mac, name: "Intel e1000" })
        }
    }

    pub fn link_up(&self) -> bool {
        unsafe { r(self.mmio + STATUS) & (1 << 1) != 0 }
    }

    /// Kirim satu frame Ethernet (maks 1514 byte).
    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > 1514 {
            return Err("frame terlalu besar");
        }
        unsafe {
            let i = self.tx_idx;
            let desc = (self.tx_ring + i as u64 * 16) as *mut u64;
            let mut ok = false;
            for _ in 0..100_000 {
                if (read_volatile(desc.add(1)) >> 32) & 1 != 0 {
                    ok = true;
                    break;
                }
            }
            if !ok {
                return Err("antrean kirim penuh");
            }
            let len = frame.len().max(60);
            core::ptr::write_bytes(self.tx_buf[i] as *mut u8, 0, len);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), self.tx_buf[i] as *mut u8, frame.len());
            // length (16 bit), cso, cmd = EOP | IFCS | RS, status = 0
            let hi: u64 = (len as u64) | (0x0Bu64 << 24);
            write_volatile(desc.add(1), hi);
            self.tx_idx = (i + 1) % TX_N;
            w(self.mmio + TDT, self.tx_idx as u32);
        }
        Ok(())
    }

    /// Ambil satu frame yang sudah diterima (kalau ada).
    pub fn recv(&mut self) -> Option<Vec<u8>> {
        unsafe {
            let i = self.rx_idx;
            let desc = (self.rx_ring + i as u64 * 16) as *mut u64;
            let hi = read_volatile(desc.add(1));
            if (hi >> 32) & 1 == 0 {
                return None; // DD belum diset
            }
            let len = (hi & 0xFFFF) as usize;
            let mut v = alloc::vec![0u8; len.min(2048)];
            core::ptr::copy_nonoverlapping(self.rx_buf[i] as *const u8, v.as_mut_ptr(), v.len());
            write_volatile(desc.add(1), 0);
            w(self.mmio + RDT, i as u32);
            self.rx_idx = (i + 1) % RX_N;
            Some(v)
        }
    }
}
