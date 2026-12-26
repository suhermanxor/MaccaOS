use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let kernel = PathBuf::from(std::env::var_os("CARGO_BIN_FILE_KERNEL_kernel").unwrap());

    // Sembunyikan log bootloader di layar (tetap keluar lewat serial)
    let mut config = bootloader::BootConfig::default();
    config.frame_buffer_logging = false;

    let uefi = out_dir.join("maccaos-uefi.img");
    bootloader::UefiBoot::new(&kernel)
        .set_boot_config(&config)
        .create_disk_image(&uefi)
        .expect("gagal membuat image UEFI");

    let bios = out_dir.join("maccaos-bios.img");
    bootloader::BiosBoot::new(&kernel)
        .set_boot_config(&config)
        .create_disk_image(&bios)
        .expect("gagal membuat image BIOS");

    println!("cargo:rustc-env=UEFI_PATH={}", uefi.display());
    println!("cargo:rustc-env=BIOS_PATH={}", bios.display());
}
