#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;
use alloc::format;

// console harus dideklarasikan pertama: macro print!/println! dipakai modul lain
#[macro_use]
mod console;
mod allocator;
mod ahci;
mod apps;
mod ata;
mod bookmarks;
mod cookies;
mod css;
mod cursor;
mod disk;
mod e1000;
mod editor;
mod fs;
mod gdt;
mod gfx;
mod gui;
mod gzip;
mod html;
mod http;
mod httpd;
mod i2c_hid;
mod image;
mod input;
mod interrupts;
mod memory;
mod mouse;
mod mousetest;
mod net;
mod part;
mod persist;
mod pci;
mod power;
mod rtc;
mod sched;
mod settings;
mod shell;
mod splash;
mod timer;
mod tls;
mod usb;
mod xhci;

use bootloader_api::{
    config::Mapping,
    entry_point,
    info::{MemoryRegionKind, MemoryRegions},
    BootInfo, BootloaderConfig,
};
use console::{MINT, RED};

/// Langsung masuk desktop setelah boot (butuh mouse PS/2). Esc atau menu "Shell Teks" membuka shell teks.
const GUI_AUTOSTART: bool = true;

/// Aktifkan USB (flashdisk data, keyboard, mouse) otomatis saat boot. Default mati karena driver USB
/// belum teruji di semua PC. Cara aman: ketik `usb on yes` dulu; kalau keyboard/mouse USB tetap
/// berfungsi sesudahnya, baru ubah ini jadi true.
const USB_AUTOINIT: bool = false;

/// Minta alamat IP lewat DHCP otomatis saat boot (butuh server DHCP; menunggu beberapa detik kalau tidak ada).
/// Default mati: konfigurasi awal statis cocok untuk QEMU. Alternatifnya, ketik `dhcp` kapan saja.
const NET_DHCP: bool = false;
use x86_64::structures::paging::FrameAllocator;
use x86_64::VirtAddr;

pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config.kernel_stack_size = 512 * 1024; // handshake TLS butuh stack besar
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
    // Sisihkan frame bawah (di bawah 4 GiB) untuk DMA; heap mengambil frame sesudahnya
    for _ in 0..allocator::LOW_FRAMES {
        frames.allocate_frame().expect("RAM terlalu kecil");
    }
    let heap = allocator::init(&mut mapper, &mut frames, usable).expect("inisialisasi heap gagal");
    let low = memory::BootFrameAllocator::limited(regions, allocator::LOW_FRAMES);
    memory::install(mapper, low, phys_offset); // dipakai driver disk (DMA + MMIO)
    sched::init(); // tugas 0 = konteks boot ini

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
    console::with_framebuffer(|buf, info| splash::start(buf, info));
    console::with_framebuffer(|buf, info| splash::progress(buf, info, 15));
    let (touchpad_ok, touchpad_msg) = i2c_hid::start(); // touchpad I2C-HID (kalau ada)

    console::with_framebuffer(|buf, info| splash::progress(buf, info, 35));
    fs::seed(); // isi awal RAM disk (dipakai shell dan aplikasi GUI)
    // Cari disk data; kalau ada MaccaFS, isi RAM disk diganti dengan isi disk
    let (mut disk_ok, mut disk_msg) = persist::init();
    if USB_AUTOINIT && !persist::has_disk() {
        let mut f = fs::FS.lock();
        let r = persist::init_usb_with(&mut f);
        disk_ok = r.0;
        disk_msg = r.1;
    }
    console::with_framebuffer(|buf, info| splash::progress(buf, info, 60));
    settings::load(); // zona waktu + warna aksen yang tersimpan
    let (net_ok, net_msg) = net::init(); // kartu jaringan e1000 (kalau ada)
    let net_msg = if NET_DHCP && net::available() {
        let r = net::dhcp();
        format!("{} | {}", net_msg, r.lines().next().unwrap_or(""))
    } else {
        net_msg
    };

    console::with_framebuffer(|buf, info| splash::progress(buf, info, 100));
    timer::sleep_ms(300);
    console::clear();

    // Desktop jadi tampilan default; shell teks muncul setelah keluar dari desktop.
    // Kalau mouse tidak ada, langsung ke shell teks.
    if GUI_AUTOSTART && (mouse_ok || touchpad_ok) {
        gui::launch(ram_mib);
        console::clear();
    }

    console::set_color(MINT);
    println!("MaccaOS v0.1.0");
    console::reset_color();
    println!("Layar: {}x{} ({:?})", info.width, info.height, info.pixel_format);
    println!();

    console::status(true, &format!("Paging + heap {} MiB aktif", heap / 1024 / 1024));
    console::status(true, "Console + scrollback 1000 baris aktif");
    console::status(true, "GDT + TSS dimuat");
    console::status(true, "IDT dimuat");
    console::status(true, "PIC + timer 100 Hz aktif");
    console::status(true, "Keyboard PS/2 aktif");
    console::status(mouse_ok, "Mouse PS/2 aktif");
    console::status(touchpad_ok, &touchpad_msg);
    console::status(usable > 0, "Deteksi memori");
    console::status(disk_ok, &disk_msg);
    console::status(net_ok, &net_msg);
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