use bootloader_api::info::{MemoryRegionKind, MemoryRegions};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{FrameAllocator, OffsetPageTable, PageTable, PhysFrame, Size4KiB};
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
}

impl BootFrameAllocator {
    pub fn new(regions: &'static MemoryRegions) -> Self {
        Self { regions, region: 0, next: None }
    }
}

unsafe impl FrameAllocator<Size4KiB> for BootFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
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
            return Some(PhysFrame::containing_address(PhysAddr::new(addr)));
        }
    }
}
