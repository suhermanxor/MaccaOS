//! Penyatu driver disk: ATA/IDE (PIO) dan AHCI (SATA). Persist hanya melihat `Drive`.

use crate::{ahci, ata, usb};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub enum DiskError {
    Ata(ata::AtaError),
    Ahci(&'static str),
    Usb(&'static str),
}

impl DiskError {
    pub fn msg(&self) -> &'static str {
        match self {
            DiskError::Ata(e) => e.msg(),
            DiskError::Ahci(m) => m,
            DiskError::Usb(m) => m,
        }
    }
}

enum Backend {
    Ata(ata::Drive),
    Ahci(ahci::AhciDrive),
    Usb(usb::UsbDrive),
}

pub struct Drive {
    backend: Backend,
    pub sectors: u64,
    pub model: String,
    pub name: String,
}

impl Drive {
    pub fn read(&self, lba: u32, buf: &mut [u8]) -> Result<(), DiskError> {
        match &self.backend {
            Backend::Ata(d) => d.read(lba, buf).map_err(DiskError::Ata),
            Backend::Ahci(d) => d.read(lba, buf).map_err(DiskError::Ahci),
            Backend::Usb(d) => d.read(lba, buf).map_err(DiskError::Usb),
        }
    }

    pub fn write(&self, lba: u32, buf: &[u8]) -> Result<(), DiskError> {
        match &self.backend {
            Backend::Ata(d) => d.write(lba, buf).map_err(DiskError::Ata),
            Backend::Ahci(d) => d.write(lba, buf).map_err(DiskError::Ahci),
            Backend::Usb(d) => d.write(lba, buf).map_err(DiskError::Usb),
        }
    }
}

/// Semua disk yang terdeteksi: ATA/IDE dulu, lalu SATA (AHCI).
pub fn detect() -> Vec<Drive> {
    let mut v = Vec::new();
    for d in ata::detect() {
        v.push(Drive {
            sectors: d.sectors as u64,
            model: d.model.clone(),
            name: String::from(d.name),
            backend: Backend::Ata(d),
        });
    }
    for d in ahci::detect() {
        v.push(Drive {
            sectors: d.sectors,
            model: d.model.clone(),
            name: format!("SATA port {}", d.port),
            backend: Backend::Ahci(d),
        });
    }
    v
}

/// Aktifkan controller USB (xHCI) dan kembalikan disk USB yang ditemukan.
/// Hanya dipanggil atas permintaan eksplisit (`usb on yes`): mengambil alih controller dari BIOS.
pub fn detect_usb() -> Vec<Drive> {
    let mut v = Vec::new();
    for d in usb::detect() {
        v.push(Drive {
            sectors: d.sectors,
            model: d.model.clone(),
            name: format!("USB port {}", d.port),
            backend: Backend::Usb(d),
        });
    }
    v
}
