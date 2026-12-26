use bootloader_api::info::{MemoryRegionKind, MemoryRegions};
use x86_64::registers::control::Cr3;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};

/// Bangun mapper dari page table aktif.
/// Unsafe: `offset` harus alamat awal pemetaan seluruh RAM fisik; panggil sekali saja.
pub unsafe fn init_mapper(offset: VirtAddr) -> OffsetPageTable<'static> {
    let (frame, _) = Cr3::read();
    let virt = offset + frame.start_address().as_u64();
    let table = &mut *virt.as_mut_ptr::<PageTable>();
    OffsetPageTable::new(table, offset)
}

/// Frame allocator sederhana: membagikan frame `Usable` berurutan (tanpa free).
/// Frame di bawah 1 MiB dilewati.
pub struct BootFrameAllocator {
    regions: &'static MemoryRegions,
    region: usize,
    next: Option<u64>,
    left: usize, // sisa frame yang boleh dibagikan
}

impl BootFrameAllocator {
    pub fn new(regions: &'static MemoryRegions) -> Self {
        Self { regions, region: 0, next: None, left: usize::MAX }
    }

    /// Hanya membagikan `count` frame pertama.
    pub fn limited(regions: &'static MemoryRegions, count: usize) -> Self {
        Self { left: count, ..Self::new(regions) }
    }
}

unsafe impl FrameAllocator<Size4KiB> for BootFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        if self.left == 0 {
            return None;
        }
        loop {
            let r = self.regions.get(self.region)?;
            if r.kind != MemoryRegionKind::Usable {
                self.region += 1;
                self.next = None;
                continue;
            }
            let start = (r.start.max(0x10_0000) + 4095) & !4095;
            let addr = self.next.unwrap_or(start);
            if addr + 4096 > r.end {
                self.region += 1;
                self.next = None;
                continue;
            }
            self.next = Some(addr + 4096);
            self.left -= 1;
            return Some(PhysFrame::containing_address(PhysAddr::new(addr)));
        }
    }
}

// ---------- manajer memori global (untuk driver: DMA dan MMIO) ----------

struct MemoryManager {
    mapper: OffsetPageTable<'static>,
    frames: BootFrameAllocator,
    phys_offset: VirtAddr,
}

// Aman: kernel berjalan satu-thread, dan akses selalu lewat Mutex. Diperlukan karena
// peta memori dari bootloader berisi pointer mentah.
unsafe impl Send for MemoryManager {}

static MM: Mutex<Option<MemoryManager>> = Mutex::new(None);
/// Alamat virtual berikutnya yang bebas untuk memetakan MMIO.
static MMIO_NEXT: AtomicU64 = AtomicU64::new(0x_5555_0000_0000);

/// Simpan mapper dan frame allocator setelah heap aktif, supaya driver bisa memakainya.
pub fn install(mapper: OffsetPageTable<'static>, frames: BootFrameAllocator, phys_offset: VirtAddr) {
    *MM.lock() = Some(MemoryManager { mapper, frames, phys_offset });
}

/// Alamat virtual (lewat pemetaan seluruh RAM fisik) untuk sebuah alamat fisik RAM.
pub fn phys_to_virt(phys: u64) -> u64 {
    MM.lock().as_ref().map_or(0, |m| m.phys_offset.as_u64() + phys)
}

/// Ambil satu frame fisik 4 KiB yang sudah dinolkan. Mengembalikan alamat fisiknya.
pub fn alloc_frame() -> Option<u64> {
    let mut g = MM.lock();
    let mm = g.as_mut()?;
    let frame = mm.frames.allocate_frame()?;
    let phys = frame.start_address().as_u64();
    unsafe { core::ptr::write_bytes((mm.phys_offset.as_u64() + phys) as *mut u8, 0, 4096) };
    Some(phys)
}

/// Petakan `bytes` byte MMIO mulai `phys` (harus rata halaman) tanpa cache.
/// Mengembalikan alamat virtualnya.
pub fn map_mmio(phys: u64, bytes: usize) -> Option<u64> {
    let mut g = MM.lock();
    let mm = g.as_mut()?;
    let pages = ((bytes + 4095) / 4096) as u64;
    let base = MMIO_NEXT.fetch_add(pages * 4096, Ordering::Relaxed);
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH;
    for i in 0..pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(base + i * 4096));
        let frame = PhysFrame::containing_address(PhysAddr::new(phys + i * 4096));
        unsafe {
            mm.mapper.map_to(page, frame, flags, &mut mm.frames).ok()?.flush();
        }
    }
    Some(base + (phys & 0xFFF))
}