//! Driver ATA PIO (IDE legacy), LBA28. Cukup untuk QEMU (`-drive ...,if=ide`) dan
//! PC yang disknya dalam mode IDE/compat. Tidak mendukung AHCI/NVMe/USB.

use alloc::string::String;
use alloc::vec::Vec;
use x86_64::instructions::port::Port;

#[derive(Debug)]
pub enum AtaError {
    Timeout,
    Device,
    Bounds,
}

impl AtaError {
    pub fn msg(&self) -> &'static str {
        match self {
            AtaError::Timeout => "disk tidak merespons (timeout)",
            AtaError::Device => "disk melaporkan error",
            AtaError::Bounds => "sektor di luar jangkauan disk",
        }
    }
}

const BSY: u8 = 0x80;
const DF: u8 = 0x20;
const DRQ: u8 = 0x08;
const ERR: u8 = 0x01;

fn inb(p: u16) -> u8 {
    unsafe { Port::<u8>::new(p).read() }
}
fn outb(p: u16, v: u8) {
    unsafe { Port::<u8>::new(p).write(v) }
}
fn inw(p: u16) -> u16 {
    unsafe { Port::<u16>::new(p).read() }
}
fn outw(p: u16, v: u16) {
    unsafe { Port::<u16>::new(p).write(v) }
}

#[derive(Clone)]
pub struct Drive {
    io: u16,
    ctrl: u16,
    slave: bool,
    pub sectors: u32,
    pub model: String,
    pub name: &'static str,
}

impl Drive {
    fn status(&self) -> u8 {
        inb(self.io + 7)
    }

    /// ~400ns: baca alternate status 4 kali (tidak menghapus interrupt pending).
    fn delay(&self) {
        for _ in 0..4 {
            inb(self.ctrl);
        }
    }

    fn select(&self, lba_hi: u8) {
        outb(self.io + 6, 0xE0 | ((self.slave as u8) << 4) | (lba_hi & 0x0F));
        self.delay();
    }

    fn wait_not_busy(&self) -> Result<u8, AtaError> {
        for _ in 0..2_000_000 {
            let s = self.status();
            if s & BSY == 0 {
                return Ok(s);
            }
        }
        Err(AtaError::Timeout)
    }

    fn wait_drq(&self) -> Result<(), AtaError> {
        for _ in 0..2_000_000 {
            let s = self.status();
            if s & BSY != 0 {
                continue;
            }
            if s & (ERR | DF) != 0 {
                return Err(AtaError::Device);
            }
            if s & DRQ != 0 {
                return Ok(());
            }
        }
        Err(AtaError::Timeout)
    }

    fn setup(&self, lba: u32, count: u8, cmd: u8) -> Result<(), AtaError> {
        self.wait_not_busy()?;
        self.select((lba >> 24) as u8);
        outb(self.io + 2, count);
        outb(self.io + 3, lba as u8);
        outb(self.io + 4, (lba >> 8) as u8);
        outb(self.io + 5, (lba >> 16) as u8);
        outb(self.io + 7, cmd);
        Ok(())
    }

    /// Baca sektor mulai `lba`. `buf.len()` harus kelipatan 512.
    pub fn read(&self, lba: u32, buf: &mut [u8]) -> Result<(), AtaError> {
        let n = buf.len() / 512;
        if n == 0 || buf.len() % 512 != 0 || lba as u64 + n as u64 > self.sectors as u64 {
            return Err(AtaError::Bounds);
        }
        let mut done = 0usize;
        while done < n {
            let chunk = (n - done).min(128);
            self.setup(lba + done as u32, chunk as u8, 0x20)?;
            for s in 0..chunk {
                self.wait_drq()?;
                let off = (done + s) * 512;
                for i in 0..256 {
                    let w = inw(self.io);
                    buf[off + 2 * i] = w as u8;
                    buf[off + 2 * i + 1] = (w >> 8) as u8;
                }
            }
            done += chunk;
        }
        Ok(())
    }

    /// Tulis sektor mulai `lba`, lalu flush cache disk. `buf.len()` kelipatan 512.
    pub fn write(&self, lba: u32, buf: &[u8]) -> Result<(), AtaError> {
        let n = buf.len() / 512;
        if n == 0 || buf.len() % 512 != 0 || lba as u64 + n as u64 > self.sectors as u64 {
            return Err(AtaError::Bounds);
        }
        let mut done = 0usize;
        while done < n {
            let chunk = (n - done).min(128);
            self.setup(lba + done as u32, chunk as u8, 0x30)?;
            for s in 0..chunk {
                self.wait_drq()?;
                let off = (done + s) * 512;
                for i in 0..256 {
                    let w = buf[off + 2 * i] as u16 | ((buf[off + 2 * i + 1] as u16) << 8);
                    outw(self.io, w);
                }
            }
            let st = self.wait_not_busy()?;
            if st & (ERR | DF) != 0 {
                return Err(AtaError::Device);
            }
            done += chunk;
        }
        // flush cache
        outb(self.io + 7, 0xE7);
        let st = self.wait_not_busy()?;
        if st & (ERR | DF) != 0 {
            return Err(AtaError::Device);
        }
        Ok(())
    }
}

fn identify(io: u16, ctrl: u16, slave: bool, name: &'static str) -> Result<Drive, &'static str> {
    let mut d = Drive { io, ctrl, slave, sectors: 0, model: String::new(), name };
    outb(ctrl, 0x02); // nIEN: tanpa interrupt (kita polling)
    outb(io + 6, 0xA0 | ((slave as u8) << 4));
    d.delay();
    if d.status() == 0xFF {
        return Err("bus kosong (status 0xFF)");
    }
    for r in 2..=5 {
        outb(io + r, 0);
    }
    outb(io + 7, 0xEC); // IDENTIFY
    if d.status() == 0 {
        return Err("tidak ada perangkat");
    }
    d.wait_not_busy().map_err(|_| "timeout menunggu perangkat siap")?;
    if inb(io + 4) != 0 || inb(io + 5) != 0 {
        return Err("bukan disk ATA biasa (ATAPI/SATA)");
    }
    d.wait_drq().map_err(|_| "IDENTIFY gagal")?;
    let mut w = [0u16; 256];
    for x in w.iter_mut() {
        *x = inw(io);
    }
    let sectors = ((w[61] as u32) << 16) | w[60] as u32;
    if sectors == 0 {
        return Err("ukuran disk 0");
    }
    let mut model = String::new();
    for word in &w[27..47] {
        for b in [(word >> 8) as u8, *word as u8] {
            if (0x20..0x7F).contains(&b) {
                model.push(b as char);
            }
        }
    }
    d.sectors = sectors;
    d.model = String::from(model.trim());
    Ok(d)
}

const BUSES: [(u16, u16, [&str; 2]); 2] = [
    (0x1F0, 0x3F6, ["primary master", "primary slave"]),
    (0x170, 0x376, ["secondary master", "secondary slave"]),
];

/// Cari semua drive ATA (primary/secondary, master/slave).
pub fn detect() -> Vec<Drive> {
    let mut out = Vec::new();
    for (io, ctrl, names) in BUSES.iter() {
        for (i, name) in names.iter().enumerate() {
            if let Ok(d) = identify(*io, *ctrl, i == 1, *name) {
                out.push(d);
            }
        }
    }
    out
}

/// Laporan diagnosis: hasil probe tiap posisi ATA beserta alasannya.
pub fn probe_report() -> String {
    let mut out = String::new();
    for (io, ctrl, names) in BUSES.iter() {
        for (i, name) in names.iter().enumerate() {
            let line = match identify(*io, *ctrl, i == 1, *name) {
                Ok(d) => alloc::format!("ATA {} ({} MiB)", d.model, d.sectors / 2048),
                Err(e) => String::from(e),
            };
            out.push_str(&alloc::format!("  {:<17}: {}\n", name, line));
        }
    }
    out
}
