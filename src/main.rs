//! Runner: membuat image MaccaOS (lewat build.rs) lalu menjalankannya di QEMU.
//!
//! Pemakaian: cargo run -- [--uefi] [--debug] [--export] [--no-run]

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
        cmd.arg("-drive").arg(format!("format=raw,file={uefi_img}"));
    } else {
        cmd.arg("-drive").arg(format!("format=raw,file={bios_img}"));
    }
    cmd.args(["-m", "256M", "-vga", "std"]);
    if has("--debug") {
        cmd.args(["-d", "int,cpu_reset", "-no-reboot"]);
    }

    match cmd.status() {
        Ok(s) => exit(s.code().unwrap_or(0)),
        Err(e) => {
            eprintln!("Gagal menjalankan qemu-system-x86_64: {e}\nPastikan QEMU sudah terpasang dan ada di PATH.");
            exit(1);
        }
    }
}
