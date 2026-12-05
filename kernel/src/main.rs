#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

// console harus dideklarasikan pertama: macro print!/println! dipakai modul lain
#[macro_use]
mod console;
mod allocator;
mod apps;
mod cursor;
mod editor;
mod fs;
mod gdt;
mod gfx;
mod gui;
mod input;
mod interrupts;
mod memory;
mod mouse;
mod mousetest;
mod power;
mod rtc;
mod shell;
mod splash;
mod timer;

use bootloader_api::{
    config::Mapping,
    entry_point,
    info::{MemoryRegionKind, MemoryRegions},
    BootInfo, BootloaderConfig,
};
use console::{MINT, RED};

/// Langsung masuk desktop setelah boot (butuh mouse PS/2). Esc atau menu "Shell Teks" membuka shell teks.
const GUI_AUTOSTART: bool = true;
use x86_64::VirtAddr;

pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    let usable: u64 = boot_info
        .memory_regions
        .iter()
        .filter(|r| r.kind == MemoryRegionKind::Usable)
        .map(|r| r.end - r.start)
        .sum();
    let ram_mib = usable / 1024 / 1024;

    let phys_offset = VirtAddr::new(
        boot_info
            .physical_memory_offset
            .into_option()
            .expect("memori fisik tidak dipetakan"),
    );
    let regions: &'static MemoryRegions = &boot_info.memory_regions;
    power::init(boot_info.rsdp_addr.into_option(), phys_offset);

    // Heap dulu (console butuh heap untuk buffer teks + scrollback)
    let mut mapper = unsafe { memory::init_mapper(phys_offset) };
    let mut frames = memory::BootFrameAllocator::new(regions);
    allocator::init(&mut mapper, &mut frames).expect("inisialisasi heap gagal");

    // Pemakaian terakhir framebuffer -> buffer boleh 'static
    let fb = boot_info.framebuffer.as_mut().expect("tidak ada framebuffer");
    let info = fb.info();
    console::init(fb.buffer_mut(), info);

    // Inisialisasi inti (diam-diam), lalu splash dengan timer sungguhan
    gdt::init();
    interrupts::init();
    interrupts::init_pics();
    timer::init();
    // Mouse diinisialisasi dengan polling, jadi HARUS sebelum interrupt dinyalakan
    let mouse_ok = mouse::init(info.width, info.height);
    x86_64::instructions::interrupts::enable();

    fs::seed(); // isi awal RAM disk (dipakai shell dan aplikasi GUI)

    console::with_framebuffer(|buf, info| splash::run(buf, info));
    console::clear();

    // Desktop jadi tampilan default; shell teks muncul setelah keluar dari desktop.
    // Kalau mouse tidak ada, langsung ke shell teks.
    if GUI_AUTOSTART && mouse_ok {
        gui::launch(ram_mib);
        console::clear();
    }

    console::set_color(MINT);
    println!("MaccaOS v0.1.0");
    console::reset_color();
    println!("Layar: {}x{} ({:?})", info.width, info.height, info.pixel_format);
    println!();

    console::status(true, "Paging + heap 64 MiB aktif");
    console::status(true, "Console + scrollback 1000 baris aktif");
    console::status(true, "GDT + TSS dimuat");
    console::status(true, "IDT dimuat");
    console::status(true, "PIC + timer 100 Hz aktif");
    console::status(true, "Keyboard PS/2 aktif");
    console::status(mouse_ok, "Mouse PS/2 aktif");
    console::status(usable > 0, "Deteksi memori");
    println!("         RAM usable: {} MiB", ram_mib);
    println!();

    console::set_color(MINT);
    println!("Halo dari MaccaOS! Ketik 'help' untuk daftar perintah.\n");
    console::reset_color();

    shell::run(ram_mib)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    unsafe { console::force_unlock() };
    console::set_color(RED);
    println!("\n*** KERNEL PANIC ***");
    println!("{}", info);
    interrupts::hlt_loop()
}
