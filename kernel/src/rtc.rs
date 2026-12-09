use core::sync::atomic::{AtomicU8, Ordering};
use x86_64::instructions::port::Port;

/// Zona waktu Indonesia: (nama, selisih jam dari UTC).
pub const ZONES: [(&str, u8); 3] = [("WIB", 7), ("WITA", 8), ("WIT", 9)];

/// Zona aktif (indeks ke ZONES). Default WITA; diganti lewat Pengaturan atau perintah `tz`.
static TZ_INDEX: AtomicU8 = AtomicU8::new(1);

pub fn tz_index() -> usize {
    (TZ_INDEX.load(Ordering::Relaxed) as usize).min(ZONES.len() - 1)
}

pub fn set_tz(i: usize) {
    TZ_INDEX.store(i.min(ZONES.len() - 1) as u8, Ordering::Relaxed);
}

pub fn tz_offset() -> u8 {
    ZONES[tz_index()].1
}

pub fn tz_name() -> &'static str {
    ZONES[tz_index()].0
}

pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn read_reg(reg: u8) -> u8 {
    unsafe {
        Port::<u8>::new(0x70).write(reg);
        Port::<u8>::new(0x71).read()
    }
}

fn updating() -> bool {
    read_reg(0x0A) & 0x80 != 0
}

fn raw() -> [u8; 6] {
    [
        read_reg(0x00), // detik
        read_reg(0x02), // menit
        read_reg(0x04), // jam
        read_reg(0x07), // tanggal
        read_reg(0x08), // bulan
        read_reg(0x09), // tahun (2 digit)
    ]
}

fn bcd(v: u8) -> u8 {
    (v & 0x0F) + (v >> 4) * 10
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

impl DateTime {
    /// Tambah jam (0..=23), dengan limpahan ke hari/bulan/tahun.
    pub fn add_hours(&mut self, h: u8) {
        self.hour += h;
        if self.hour >= 24 {
            self.hour -= 24;
            self.day += 1;
            if self.day > days_in_month(self.year, self.month) {
                self.day = 1;
                self.month += 1;
                if self.month > 12 {
                    self.month = 1;
                    self.year += 1;
                }
            }
        }
    }
}

pub fn now() -> DateTime {
    // Baca dua kali sampai hasilnya sama, supaya tidak terbaca saat RTC sedang update
    let r = loop {
        while updating() {}
        let a = raw();
        while updating() {}
        if raw() == a {
            break a;
        }
    };

    let reg_b = read_reg(0x0B);
    let binary = reg_b & 0x04 != 0;
    let h24 = reg_b & 0x02 != 0;

    let pm = r[2] & 0x80 != 0;
    let conv = |v: u8| if binary { v } else { bcd(v) };

    let mut hour = conv(r[2] & 0x7F);
    if !h24 {
        hour = hour % 12 + if pm { 12 } else { 0 };
    }

    DateTime {
        year: 2000 + conv(r[5]) as u16,
        month: conv(r[4]),
        day: conv(r[3]),
        hour,
        minute: conv(r[1]),
        second: conv(r[0]),
    }
}
