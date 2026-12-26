//! Runner: membuat image MaccaOS (lewat build.rs) lalu menjalankannya di QEMU.
//!
//! Pemakaian: cargo run -- [--uefi] [--debug] [--export] [--no-run] [--no-disk] [--reset-disk] [--part] [--ahci] [--usb] [--usbhid] [--no-net] [--web]

use std::path::{Path, PathBuf};
use std::process::{exit, Command};

/// Lokasi firmware UEFI (OVMF / EDK2) yang umum. Di Windows, installer QEMU
/// sudah membawa edk2-x86_64-code.fd di folder share.
const OVMF_PATHS: &[&str] = &[
    r"C:\Program Files\qemu\share\edk2-x86_64-code.fd",
    r"C:\Program Files (x86)\qemu\share\edk2-x86_64-code.fd",
    "/usr/share/OVMF/OVMF_CODE.fd",
    "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "/usr/share/ovmf/OVMF.fd",
    "/usr/share/edk2/ovmf/OVMF_CODE.fd",
    "/usr/share/edk2/x64/OVMF_CODE.fd",
    "/usr/share/edk2-ovmf/x64/OVMF_CODE.fd",
    "/usr/share/qemu/edk2-x86_64-code.fd",
    "/usr/share/qemu/OVMF.fd",
    "/opt/homebrew/share/qemu/edk2-x86_64-code.fd",
];

/// Disk data untuk penyimpanan permanen (dibuat otomatis, dipasang sebagai IDE primary slave).
const DISK_PATH: &str = "disk/maccaos-data.img";
const DISK_MIB: u64 = 64;

fn ensure_disk(reset: bool, partitioned: bool) {
    if reset {
        let _ = std::fs::remove_file(DISK_PATH);
    }
    if !Path::new(DISK_PATH).exists() {
        use std::io::Write;
        std::fs::create_dir_all("disk").expect("gagal membuat folder disk");
        let mut f = std::fs::File::create(DISK_PATH).expect("gagal membuat disk data");
        f.set_len(DISK_MIB * 1024 * 1024).expect("gagal mengatur ukuran disk data");
        if partitioned {
            // MBR dengan satu partisi bertipe 0xDA (MaccaOS) mulai sektor 2048
            let total = (DISK_MIB * 2048) as u32;
            let (start, len) = (2048u32, total - 2048);
            let mut mbr = [0u8; 512];
            mbr[446 + 1..446 + 4].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
            mbr[446 + 4] = 0xDA;
            mbr[446 + 5..446 + 8].copy_from_slice(&[0xFE, 0xFF, 0xFF]);
            mbr[446 + 8..446 + 12].copy_from_slice(&start.to_le_bytes());
            mbr[446 + 12..446 + 16].copy_from_slice(&len.to_le_bytes());
            mbr[510] = 0x55;
            mbr[511] = 0xAA;
            f.write_all(&mbr).expect("gagal menulis MBR");
            println!("Disk data baru dibuat: {DISK_PATH} ({DISK_MIB} MiB) dengan partisi MaccaOS (MBR, tipe 0xDA). Di MaccaOS ketik: format yes");
        } else {
            println!("Disk data baru dibuat: {DISK_PATH} ({DISK_MIB} MiB, tanpa partisi). Di MaccaOS ketik: format yes");
        }
    }
}

const VARS_NAMES: &[&str] = &["edk2-i386-vars.fd", "OVMF_VARS.fd", "OVMF_VARS_4M.fd"];

fn find_ovmf() -> String {
    if let Ok(p) = std::env::var("OVMF_CODE") {
        return p;
    }
    for p in OVMF_PATHS {
        if Path::new(p).exists() {
            return p.to_string();
        }
    }
    eprintln!(
        "Firmware UEFI (OVMF) tidak ditemukan.\n\
         Set env OVMF_CODE ke file firmware, misalnya:\n  \
         PowerShell: $env:OVMF_CODE=\"C:\\Program Files\\qemu\\share\\edk2-x86_64-code.fd\""
    );
    exit(1);
}

/// Firmware "code" butuh pasangan file "vars" yang bisa ditulis (pflash).
/// Kalau vars tidak ketemu, jatuh balik ke -bios.
fn add_firmware(cmd: &mut Command) {
    let code = find_ovmf();
    let dir = Path::new(&code).parent().map(Path::to_path_buf).unwrap_or_default();
    let vars_src: Option<PathBuf> = std::env::var("OVMF_VARS")
        .ok()
        .map(PathBuf::from)
        .or_else(|| VARS_NAMES.iter().map(|n| dir.join(n)).find(|p| p.exists()));
    let code_only = code.to_lowercase().contains("code");

    match (code_only, vars_src) {
        (true, Some(src)) => {
            let _ = std::fs::create_dir_all("target");
            let vars = "target/ovmf_vars.fd";
            if !Path::new(vars).exists() {
                std::fs::copy(&src, vars).expect("gagal menyalin file vars UEFI");
            }
            cmd.arg("-drive")
                .arg(format!("if=pflash,format=raw,unit=0,readonly=on,file={code}"));
            cmd.arg("-drive")
                .arg(format!("if=pflash,format=raw,unit=1,file={vars}"));
        }
        _ => {
            cmd.arg("-bios").arg(code);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);

    let uefi_img = env!("UEFI_PATH");
    let bios_img = env!("BIOS_PATH");

    if has("--export") {
        std::fs::create_dir_all("dist").expect("gagal membuat folder dist");
        std::fs::copy(uefi_img, "dist/maccaos-uefi.img").unwrap();
        std::fs::copy(bios_img, "dist/maccaos-bios.img").unwrap();
        println!("Image disalin ke dist/maccaos-uefi.img dan dist/maccaos-bios.img");
    }
    if has("--no-run") {
        println!("UEFI: {uefi_img}\nBIOS: {bios_img}");
        return;
    }

    let mut cmd = Command::new("qemu-system-x86_64");
    if has("--uefi") {
        add_firmware(&mut cmd);
        cmd.arg("-drive").arg(format!("format=raw,file={uefi_img},if=ide,index=0"));
    } else {
        cmd.arg("-drive").arg(format!("format=raw,file={bios_img},if=ide,index=0"));
    }
    cmd.args(["-m", "256M", "-vga", "std"]);
    cmd.args(["-cpu", "qemu64,+rdrand"]);
    if cfg!(windows) {
    cmd.args(["-accel", "whpx,kernel-irqchip=off", "-accel", "tcg"]);
}
    if !has("--no-net") {
        // Kartu jaringan e1000 dengan jaringan "user" bawaan QEMU (IP tamu 10.0.2.15, gateway 10.0.2.2)
        let nic = if has("--web") {
            // Server MaccaOS di port 8080 bisa dibuka dari peramban host di http://localhost:8080/ (hanya loopback host)
            "user,model=e1000,hostfwd=tcp:127.0.0.1:8080-:8080"
        } else {
            "user,model=e1000"
        };
        cmd.args(["-nic", nic]);
    }
    if !has("--no-disk") {
        ensure_disk(has("--reset-disk"), has("--part"));
        if has("--ahci") {
            // Disk data lewat controller SATA (AHCI), untuk mengetes driver AHCI
            cmd.args(["-device", "ahci,id=ahci0"]);
            cmd.arg("-drive").arg(format!("id=dd0,file={DISK_PATH},if=none,format=raw"));
            cmd.args(["-device", "ide-hd,drive=dd0,bus=ahci0.0"]);
        } else if has("--usb") {
            // Disk data sebagai flashdisk USB (controller xHCI), untuk mengetes driver USB
            cmd.args(["-device", "qemu-xhci,id=xhci"]);
            cmd.arg("-drive").arg(format!("id=usbd,file={DISK_PATH},if=none,format=raw"));
            cmd.args(["-device", "usb-storage,bus=xhci.0,drive=usbd"]);
        } else {
            cmd.arg("-drive").arg(format!("format=raw,file={DISK_PATH},if=ide,index=1"));
        }
    }
    if has("--debug") {
        cmd.args(["-d", "int,cpu_reset", "-no-reboot"]);
    }

    if has("--usbhid") {
        // Keyboard + mouse USB lewat controller xHCI sendiri, untuk mengetes driver HID
        cmd.args(["-device", "qemu-xhci,id=xhci2", "-device", "usb-kbd,bus=xhci2.0", "-device", "usb-mouse,bus=xhci2.0"]);
    }

    match cmd.status() {
        Ok(s) => exit(s.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("Gagal menjalankan qemu-system-x86_64: {e}\nPastikan QEMU sudah terpasang dan ada di PATH.");
            exit(1);
        }
    }
}
