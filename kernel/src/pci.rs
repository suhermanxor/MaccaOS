//! Akses PCI configuration space lewat port 0xCF8/0xCFC (mekanisme #1).

use alloc::vec::Vec;
use x86_64::instructions::port::Port;

#[derive(Clone, Copy)]
pub struct PciDev {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

fn cfg_addr(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    0x8000_0000 | ((bus as u32) << 16) | ((dev as u32) << 11) | ((func as u32) << 8) | (off as u32 & 0xFC)
}

pub fn read32(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
    unsafe {
        Port::<u32>::new(0xCF8).write(cfg_addr(bus, dev, func, off));
        Port::<u32>::new(0xCFC).read()
    }
}

pub fn write32(bus: u8, dev: u8, func: u8, off: u8, val: u32) {
    unsafe {
        Port::<u32>::new(0xCF8).write(cfg_addr(bus, dev, func, off));
        Port::<u32>::new(0xCFC).write(val);
    }
}

pub struct PciInfo {
    pub dev: PciDev,
    pub class: u8,
    pub sub: u8,
    pub prog: u8,
    pub vendor: u16,
    pub device: u16,
}

/// Daftar semua perangkat PCI.
pub fn scan_all() -> Vec<PciInfo> {
    let mut out = Vec::new();
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            if read32(bus, dev, 0, 0) & 0xFFFF == 0xFFFF {
                continue; // tidak ada perangkat
            }
            let header = (read32(bus, dev, 0, 0x0C) >> 16) as u8;
            let funcs = if header & 0x80 != 0 { 8 } else { 1 };
            for func in 0..funcs {
                let id = read32(bus, dev, func, 0);
                if id & 0xFFFF == 0xFFFF {
                    continue;
                }
                let cc = read32(bus, dev, func, 0x08);
                out.push(PciInfo {
                    dev: PciDev { bus, dev, func },
                    class: (cc >> 24) as u8,
                    sub: (cc >> 16) as u8,
                    prog: (cc >> 8) as u8,
                    vendor: id as u16,
                    device: (id >> 16) as u16,
                });
            }
        }
    }
    out
}

/// Cari semua perangkat dengan class/subclass/prog-if tertentu.
pub fn find_class(class: u8, sub: u8, prog: u8) -> Vec<PciDev> {
    scan_all()
        .into_iter()
        .filter(|i| i.class == class && i.sub == sub && i.prog == prog)
        .map(|i| i.dev)
        .collect()
}
