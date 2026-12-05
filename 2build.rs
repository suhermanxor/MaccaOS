use std::path::PathBuf;
use bootloader::BootConfig;

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let kernel = PathBuf::from(std::env::var_os("CARGO_BIN_FILE_KERNEL_kernel").unwrap());

    let mut boot_config = BootConfig::default();
    boot_config.frame_buffer_logging = false; // layar bersih di laptop
    boot_config.serial_logging = true;        // debug di QEMU tetap jalan

    let uefi = out_dir.join("maccaos-uefi.img");
    bootloader::UefiBoot::new(&kernel)
    .set_boot_config(&boot_config)
        .create_disk_image(&uefi)
        .expect("gagal membuat image UEFI");

    let bios = out_dir.join("maccaos-bios.img");
    bootloader::BiosBoot::new(&kernel)
    .set_boot_config(&boot_config)
        .create_disk_image(&bios)
        .expect("gagal membuat image BIOS");

    println!("cargo:rustc-env=UEFI_PATH={}", uefi.display());
    println!("cargo:rustc-env=BIOS_PATH={}", bios.display());
}
