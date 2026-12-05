//! Reboot dan poweroff yang andal di PC asli.
//!
//! Reboot, urutan metode (sama seperti Linux), lanjut ke berikutnya kalau belum reset:
//!   1. ACPI reset register (dari tabel FADT), cara resmi di PC modern
//!   2. Controller keyboard 8042 (pulse reset line)
//!   3. Port 0xCF9 (reset chipset Intel/AMD)
//!   4. Triple fault (CPU dipaksa reset; hampir selalu berhasil)
//!
//! Poweroff: ACPI S5 (PM1a/PM1b + SLP_TYP dari objek _S5 di DSDT), lalu port khusus
//! emulator (QEMU, Bochs, VirtualBox) sebagai cadangan.

use core::ptr::read_unaligned;
use core::sync::atomic::{AtomicU64, Ordering};
use x86_64::instructions::port::Port;
use x86_64::instructions::tables::lidt;
use x86_64::structures::DescriptorTablePointer;
use x86_64::VirtAddr;

static RSDP: AtomicU64 = AtomicU64::new(0);
static PHYS_OFFSET: AtomicU64 = AtomicU64::new(0);

/// Simpan alamat RSDP (dari bootloader) dan offset pemetaan memori fisik.
/// Tabel ACPI baru dibaca saat dibutuhkan (reboot/poweroff), bukan saat boot.
pub fn init(rsdp: Option<u64>, phys_offset: VirtAddr) {
    RSDP.store(rsdp.unwrap_or(0), Ordering::Relaxed);
    PHYS_OFFSET.store(phys_offset.as_u64(), Ordering::Relaxed);
}

// ---------- baca memori fisik lewat pemetaan bootloader ----------

fn ptr<T>(phys: u64) -> *const T {
    (PHYS_OFFSET.load(Ordering::Relaxed) + phys) as *const T
}

unsafe fn rd8(p: u64) -> u8 {
    read_unaligned(ptr::<u8>(p))
}
unsafe fn rd32(p: u64) -> u32 {
    read_unaligned(ptr::<u32>(p))
}
unsafe fn rd64(p: u64) -> u64 {
    read_unaligned(ptr::<u64>(p))
}

unsafe fn sig4(p: u64) -> [u8; 4] {
    [rd8(p), rd8(p + 1), rd8(p + 2), rd8(p + 3)]
}

/// Cari alamat fisik tabel FADT ("FACP"): RSDP -> XSDT/RSDT -> FADT.
fn find_fadt() -> Option<u64> {
    let rsdp = RSDP.load(Ordering::Relaxed);
    if rsdp == 0 {
        return None;
    }
    unsafe {
        let sig: [u8; 8] = [
            rd8(rsdp), rd8(rsdp + 1), rd8(rsdp + 2), rd8(rsdp + 3),
            rd8(rsdp + 4), rd8(rsdp + 5), rd8(rsdp + 6), rd8(rsdp + 7),
        ];
        if &sig != b"RSD PTR " {
            return None;
        }
        let revision = rd8(rsdp + 15);
        let (table, entry) = if revision >= 2 && rd64(rsdp + 24) != 0 {
            (rd64(rsdp + 24), 8u64) // XSDT
        } else {
            (rd32(rsdp + 16) as u64, 4u64) // RSDT
        };
        if table == 0 {
            return None;
        }
        let len = rd32(table + 4) as u64;
        if len < 36 || len > 0x10_0000 {
            return None;
        }
        let count = ((len - 36) / entry).min(256);
        for i in 0..count {
            let at = table + 36 + i * entry;
            let e = if entry == 8 { rd64(at) } else { rd32(at) as u64 };
            if e != 0 && &sig4(e) == b"FACP" {
                return Some(e);
            }
        }
    }
    None
}

// ---------- reboot ----------

struct ResetReg {
    space: u8, // 0 = memori, 1 = port I/O, 2 = PCI config
    addr: u64,
    value: u8,
}

fn find_reset_reg() -> Option<ResetReg> {
    let f = find_fadt()?;
    unsafe {
        if rd32(f + 4) < 129 {
            return None; // FADT terlalu pendek, tidak punya RESET_REG
        }
        if rd32(f + 112) & (1 << 10) == 0 {
            return None; // flag RESET_REG_SUP tidak aktif
        }
        Some(ResetReg { space: rd8(f + 116), addr: rd64(f + 120), value: rd8(f + 128) })
    }
}

/// Beri waktu hardware untuk benar-benar bereaksi sebelum mencoba metode lain.
fn settle() {
    for _ in 0..3_000_000u32 {
        core::hint::spin_loop();
    }
}

fn kbd_wait_ready() {
    for _ in 0..100_000 {
        if unsafe { Port::<u8>::new(0x64).read() } & 0x02 == 0 {
            return;
        }
    }
}

fn reset_via_acpi() {
    if let Some(r) = find_reset_reg() {
        // Hanya ruang port I/O yang didukung (umumnya 0xCF9)
        if r.space == 1 && r.addr <= 0xFFFF {
            unsafe { Port::<u8>::new(r.addr as u16).write(r.value) };
            settle();
        }
    }
}

fn reset_via_8042() {
    kbd_wait_ready();
    unsafe { Port::<u8>::new(0x64).write(0xFE) };
    settle();
}

fn reset_via_cf9() {
    unsafe {
        let mut p = Port::<u8>::new(0xCF9);
        p.write(0x02);
        settle();
        p.write(0x06); // hard reset: SYS_RST + RST_CPU
        settle();
        p.write(0x0E); // + FULL_RST
        settle();
    }
}

/// IDT kosong + exception = double fault gagal = triple fault = CPU reset.
fn reset_via_triple_fault() -> ! {
    let empty = DescriptorTablePointer { limit: 0, base: VirtAddr::new(0) };
    unsafe {
        lidt(&empty);
        core::arch::asm!("int3");
    }
    loop {
        x86_64::instructions::hlt();
    }
}

pub fn reboot() -> ! {
    x86_64::instructions::interrupts::disable();
    reset_via_acpi();
    reset_via_8042();
    reset_via_cf9();
    reset_via_triple_fault()
}

// ---------- poweroff ----------

/// Cari nilai SLP_TYPa/SLP_TYPb dari objek `_S5_` di DSDT.
/// Pola AML: NameOp(0x08) "_S5_" PackageOp(0x12) PkgLength NumElements elemen...
unsafe fn find_s5(dsdt: u64) -> Option<(u16, u16)> {
    if &sig4(dsdt) != b"DSDT" {
        return None;
    }
    let len = rd32(dsdt + 4) as u64;
    if len < 44 || len > 0x40_0000 {
        return None;
    }
    let mut i = 36u64;
    while i + 12 < len {
        if &sig4(dsdt + i) == b"_S5_" {
            let p1 = rd8(dsdt + i - 1);
            let p2 = rd8(dsdt + i - 2);
            if (p1 == 0x08 || (p1 == b'\\' && p2 == 0x08)) && rd8(dsdt + i + 4) == 0x12 {
                let mut a = dsdt + i + 5; // byte pertama PkgLength
                a += (((rd8(a) & 0xC0) >> 6) as u64) + 2; // lewati PkgLength + NumElements
                if rd8(a) == 0x0A {
                    a += 1; // BytePrefix
                }
                let typa = rd8(a) as u16;
                a += 1;
                if rd8(a) == 0x0A {
                    a += 1;
                }
                let typb = rd8(a) as u16;
                return Some((typa << 10, typb << 10));
            }
        }
        i += 1;
    }
    None
}

unsafe fn acpi_poweroff(f: u64) {
    let len = rd32(f + 4);
    if len < 72 {
        return;
    }
    let smi = rd32(f + 48);
    let acpi_enable = rd8(f + 52);
    let pm1a = rd32(f + 64);
    let pm1b = rd32(f + 68);
    let dsdt = if len >= 148 && rd64(f + 140) != 0 { rd64(f + 140) } else { rd32(f + 40) as u64 };
    if pm1a == 0 || pm1a > 0xFFFF || dsdt == 0 {
        return;
    }
    let Some((typa, typb)) = find_s5(dsdt) else { return };

    // Pastikan mode ACPI aktif (SCI_EN = bit 0 di PM1a_CNT)
    let mut cnt = Port::<u16>::new(pm1a as u16);
    if cnt.read() & 1 == 0 && smi != 0 && smi <= 0xFFFF && acpi_enable != 0 {
        Port::<u8>::new(smi as u16).write(acpi_enable);
        for _ in 0..3_000 {
            if cnt.read() & 1 != 0 {
                break;
            }
            settle();
        }
    }

    cnt.write(typa | (1 << 13)); // SLP_EN
    if pm1b != 0 && pm1b <= 0xFFFF {
        Port::<u16>::new(pm1b as u16).write(typb | (1 << 13));
    }
    settle();
}

/// Matikan komputer. Mengembalikan false kalau tidak ada metode yang berhasil.
pub fn poweroff() -> bool {
    x86_64::instructions::interrupts::disable();

    if let Some(f) = find_fadt() {
        unsafe { acpi_poweroff(f) };
    }

    // Cadangan: port khusus emulator
    unsafe {
        Port::<u16>::new(0x604).write(0x2000); // QEMU (q35/i440fx baru)
        settle();
        Port::<u16>::new(0xB004).write(0x2000); // QEMU lama / Bochs
        settle();
        Port::<u16>::new(0x4004).write(0x3400); // VirtualBox
        settle();
    }

    x86_64::instructions::interrupts::enable();
    false
}
