//! Perintah `devices`: daftar perangkat PCI beserta status drivernya.

use crate::pci::{self, PciInfo};
use alloc::string::String;

/// Nama class/subclass yang mudah dibaca.
fn class_name(class: u8, sub: u8, prog: u8) -> &'static str {
    match (class, sub) {
        (0x00, _) => "Perangkat lama",
        (0x01, 0x00) => "Controller SCSI",
        (0x01, 0x01) => "Controller IDE",
        (0x01, 0x06) if prog == 0x01 => "Controller SATA (AHCI)",
        (0x01, 0x06) => "Controller SATA",
        (0x01, 0x08) => "Controller NVMe",
        (0x01, _) => "Penyimpanan",
        (0x02, 0x00) => "Jaringan Ethernet",
        (0x02, 0x80) => "Jaringan (WiFi/lain)",
        (0x02, _) => "Jaringan",
        (0x03, _) => "Layar / GPU",
        (0x04, 0x01) | (0x04, 0x03) => "Audio",
        (0x04, _) => "Multimedia",
        (0x05, _) => "Memori",
        (0x06, 0x00) => "Host bridge",
        (0x06, 0x01) => "ISA bridge",
        (0x06, 0x04) => "PCI bridge",
        (0x06, _) => "Bridge",
        (0x07, _) => "Serial / Komunikasi",
        (0x08, _) => "Perangkat sistem",
        (0x09, _) => "Input",
        (0x0C, 0x03) => match prog {
            0x00 => "USB UHCI",
            0x10 => "USB OHCI",
            0x20 => "USB EHCI (2.0)",
            0x30 => "USB xHCI (3.x)",
            _ => "Controller USB",
        },
        (0x0C, 0x05) => "SMBus",
        (0x0C, _) => "Bus serial",
        (0x0D, _) => "Nirkabel",
        (0x11, _) => "Sensor / pemrosesan sinyal",
        _ => "Lainnya",
    }
}

fn vendor_name(v: u16) -> &'static str {
    match v {
        0x8086 => "Intel",
        0x1022 => "AMD",
        0x10DE => "NVIDIA",
        0x10EC => "Realtek",
        0x14E4 => "Broadcom",
        0x168C => "Qualcomm Atheros",
        0x1B21 => "ASMedia",
        0x1AF4 => "Red Hat/virtio",
        0x1234 => "QEMU",
        0x15AD => "VMware",
        0x80EE => "VirtualBox",
        0x144D => "Samsung",
        _ => "?",
    }
}

/// Apakah MaccaOS sudah punya driver untuk perangkat ini?
/// Tambahkan baris di sini setiap kali selesai menulis driver baru.
fn driver_for(i: &PciInfo) -> Option<&'static str> {
    match (i.class, i.sub, i.prog) {
        (0x0C, 0x03, 0x30) => Some("xhci (baca saja)"),
        (0x01, 0x06, 0x01) => Some("ahci"),
        (0x01, 0x01, _) => Some("ata (IDE)"),
        _ => None,
    }
}

/// Perangkat infrastruktur yang tidak butuh driver tersendiri.
fn is_infrastructure(i: &PciInfo) -> bool {
    i.class == 0x06 || (i.class == 0x0C && i.sub == 0x05)
}

pub fn report() -> String {
    use core::fmt::Write;
    let mut s = String::new();
    let list = pci::scan_all();
    let mut missing = 0;

    let _ = writeln!(s, "BB:DD.F  ID         Jenis                    Vendor            Driver");
    for i in &list {
        let status = match driver_for(i) {
            Some(d) => String::from(d),
            None if is_infrastructure(i) => String::from("-"),
            None => {
                missing += 1;
                String::from("BELUM ADA")
            }
        };
        let _ = writeln!(
            s,
            "{:02x}:{:02x}.{}  {:04x}:{:04x}  {:<24} {:<17} {}",
            i.dev.bus, i.dev.dev, i.dev.func,
            i.vendor, i.device,
            class_name(i.class, i.sub, i.prog),
            vendor_name(i.vendor),
            status
        );
    }
    let _ = write!(
        s,
        "\n{} perangkat PCI, {} belum punya driver.",
        list.len(),
        missing
    );
    s
}