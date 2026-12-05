use core::sync::atomic::{AtomicU64, Ordering};
use x86_64::instructions::port::Port;

pub const HZ: u64 = 100;
static TICKS: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    let divisor = (1_193_182 / HZ) as u16;
    unsafe {
        Port::<u8>::new(0x43).write(0x36); // channel 0, lobyte/hibyte, mode 3
        let mut ch0 = Port::<u8>::new(0x40);
        ch0.write((divisor & 0xFF) as u8);
        ch0.write((divisor >> 8) as u8);
    }
}

pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn sleep_ms(ms: u64) {
    let target = ticks() + (ms * HZ / 1000).max(1);
    while ticks() < target {
        x86_64::instructions::hlt();
    }
}
