use linked_list_allocator::LockedHeap;
use x86_64::structures::paging::{
    mapper::MapToError, FrameAllocator, Mapper, Page, PageTableFlags, Size4KiB,
};
use x86_64::VirtAddr;

#[global_allocator]
pub static ALLOCATOR: LockedHeap = LockedHeap::empty();

pub const HEAP_START: usize = 0x_4444_4444_0000;
const MIB: u64 = 1024 * 1024;
const MIN_HEAP: u64 = 64 * MIB;

/// Frame 4 KiB di bagian bawah RAM yang disisihkan untuk driver (DMA, tabel halaman MMIO).
pub const LOW_FRAMES: usize = 8192; // 32 MiB

/// Heap = RAM usable dikurangi cadangan (64 MiB + 1/256 RAM untuk tabel halaman heap).
fn heap_size(usable: u64) -> usize {
    let reserve = 64 * MIB + usable / 256;
    (usable.saturating_sub(reserve).max(MIN_HEAP) & !4095) as usize
}

pub fn init(
    mapper: &mut impl Mapper<Size4KiB>,
    frames: &mut impl FrameAllocator<Size4KiB>,
    usable: u64,
) -> Result<usize, MapToError<Size4KiB>> {
    let size = heap_size(usable);
    let start = VirtAddr::new(HEAP_START as u64);
    let end = start + size as u64 - 1u64;
    let pages = Page::range_inclusive(Page::containing_address(start), Page::containing_address(end));

    for page in pages {
        let frame = frames.allocate_frame().ok_or(MapToError::FrameAllocationFailed)?;
        let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE;
        unsafe { mapper.map_to(page, frame, flags, frames)?.flush() };
    }

    unsafe { ALLOCATOR.lock().init(HEAP_START as *mut u8, size) };
    Ok(size)
}