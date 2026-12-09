//! Tumpukan jaringan minimal di atas e1000: Ethernet, ARP, IPv4, ICMP echo (ping).
//! Konfigurasi statis (default untuk jaringan bawaan QEMU: 10.0.2.15, gateway 10.0.2.2).
//! Belum ada DHCP, UDP, TCP, atau DNS.

use crate::e1000::E1000;
use crate::{sched, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

struct Reply {
    id: u16,
    seq: u16,
    ttl: u8,
    tsc: u64,
}

struct Net {
    nic: E1000,
    ip: [u8; 4],
    mask: [u8; 4],
    gw: [u8; 4],
    arp: Vec<([u8; 4], [u8; 6])>,
    replies: Vec<Reply>,
    rx: u64,
    tx: u64,
    ip_id: u16,
}

static NET: Mutex<Option<Net>> = Mutex::new(None);
static TSC_PER_US: AtomicU64 = AtomicU64::new(0);

const BROADCAST: [u8; 6] = [0xFF; 6];

fn tsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Kalibrasi TSC terhadap timer 100 Hz (sekali, ~50 ms).
fn calibrate_tsc() {
    if TSC_PER_US.load(Ordering::Relaxed) != 0 {
        return;
    }
    let t0 = timer::ticks();
    while timer::ticks() == t0 {
        core::hint::spin_loop();
    }
    let (a, t1) = (tsc(), timer::ticks());
    while timer::ticks().wrapping_sub(t1) < 5 {
        core::hint::spin_loop();
    }
    let per_us = (tsc() - a) / (5 * 1_000_000 / timer::HZ);
    TSC_PER_US.store(per_us.max(1), Ordering::Relaxed);
}

pub fn fmt_ip(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

fn fmt_mac(m: [u8; 6]) -> String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut it = s.split('.');
    for o in out.iter_mut() {
        *o = it.next()?.parse().ok()?;
    }
    if it.next().is_some() {
        return None;
    }
    Some(out)
}

fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn eth(dst: [u8; 6], src: [u8; 6], ty: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(14 + payload.len());
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&ty.to_be_bytes());
    f.extend_from_slice(payload);
    f
}

impl Net {
    fn ipv4(&mut self, dst: [u8; 4], proto: u8, payload: &[u8]) -> Vec<u8> {
        let mut h = [0u8; 20];
        h[0] = 0x45;
        h[2..4].copy_from_slice(&((20 + payload.len()) as u16).to_be_bytes());
        self.ip_id = self.ip_id.wrapping_add(1);
        h[4..6].copy_from_slice(&self.ip_id.to_be_bytes());
        h[6] = 0x40; // Don't Fragment
        h[8] = 64;
        h[9] = proto;
        h[12..16].copy_from_slice(&self.ip);
        h[16..20].copy_from_slice(&dst);
        let c = checksum(&h);
        h[10..12].copy_from_slice(&c.to_be_bytes());
        let mut v = h.to_vec();
        v.extend_from_slice(payload);
        v
    }

    fn send(&mut self, frame: &[u8]) {
        if self.nic.send(frame).is_ok() {
            self.tx += 1;
        }
    }

    fn arp_packet(&self, op: u16, target_mac: [u8; 6], target_ip: [u8; 4]) -> Vec<u8> {
        let mut p = Vec::with_capacity(28);
        p.extend_from_slice(&1u16.to_be_bytes()); // Ethernet
        p.extend_from_slice(&0x0800u16.to_be_bytes()); // IPv4
        p.push(6);
        p.push(4);
        p.extend_from_slice(&op.to_be_bytes());
        p.extend_from_slice(&self.nic.mac);
        p.extend_from_slice(&self.ip);
        p.extend_from_slice(&target_mac);
        p.extend_from_slice(&target_ip);
        p
    }

    fn learn(&mut self, ip: [u8; 4], mac: [u8; 6]) {
        if let Some(e) = self.arp.iter_mut().find(|e| e.0 == ip) {
            e.1 = mac;
        } else if self.arp.len() < 32 {
            self.arp.push((ip, mac));
        }
    }

    fn handle(&mut self, f: &[u8]) {
        if f.len() < 14 {
            return;
        }
        self.rx += 1;
        let ty = u16::from_be_bytes([f[12], f[13]]);
        match ty {
            0x0806 if f.len() >= 42 => {
                let op = u16::from_be_bytes([f[20], f[21]]);
                let smac = [f[22], f[23], f[24], f[25], f[26], f[27]];
                let sip = [f[28], f[29], f[30], f[31]];
                let tip = [f[38], f[39], f[40], f[41]];
                self.learn(sip, smac);
                if op == 1 && tip == self.ip {
                    let reply = self.arp_packet(2, smac, sip);
                    let frame = eth(smac, self.nic.mac, 0x0806, &reply);
                    self.send(&frame);
                }
            }
            0x0800 if f.len() >= 34 => {
                let ihl = (f[14] & 0x0F) as usize * 4;
                let (src, dst) = ([f[26], f[27], f[28], f[29]], [f[30], f[31], f[32], f[33]]);
                if f[23] != 1 || ihl < 20 || f.len() < 14 + ihl + 8 || (dst != self.ip && dst != [255; 4]) {
                    return;
                }
                let icmp = &f[14 + ihl..];
                match icmp[0] {
                    8 => {
                        // echo request -> balas
                        let mut r = icmp.to_vec();
                        r[0] = 0;
                        r[2] = 0;
                        r[3] = 0;
                        let c = checksum(&r);
                        r[2..4].copy_from_slice(&c.to_be_bytes());
                        let smac = [f[6], f[7], f[8], f[9], f[10], f[11]];
                        self.learn(src, smac);
                        let ip = self.ipv4(src, 1, &r);
                        let frame = eth(smac, self.nic.mac, 0x0800, &ip);
                        self.send(&frame);
                    }
                    0 => {
                        if self.replies.len() < 16 {
                            self.replies.push(Reply {
                                id: u16::from_be_bytes([icmp[4], icmp[5]]),
                                seq: u16::from_be_bytes([icmp[6], icmp[7]]),
                                ttl: f[22],
                                tsc: tsc(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn next_hop(&self, dst: [u8; 4]) -> [u8; 4] {
        let same = (0..4).all(|i| dst[i] & self.mask[i] == self.ip[i] & self.mask[i]);
        if same { dst } else { self.gw }
    }
}

/// Inisialisasi kartu jaringan. Mengembalikan (ok, pesan) untuk ditampilkan saat boot.
pub fn init() -> (bool, String) {
    match E1000::init() {
        Some(nic) => {
            let msg = format!("Jaringan: {} MAC {}, IP 10.0.2.15 (statis)", nic.name, fmt_mac(nic.mac));
            *NET.lock() = Some(Net {
                nic,
                ip: [10, 0, 2, 15],
                mask: [255, 255, 255, 0],
                gw: [10, 0, 2, 2],
                arp: Vec::new(),
                replies: Vec::new(),
                rx: 0,
                tx: 0,
                ip_id: 1,
            });
            (true, msg)
        }
        None => (true, String::from("Jaringan: tidak ada kartu e1000 (jaringan nonaktif)")),
    }
}

/// Proses frame yang masuk (ARP, ping). Dipanggil dari loop utama dan dari `ping`.
pub fn poll() {
    let Some(mut g) = NET.try_lock() else { return };
    let Some(n) = g.as_mut() else { return };
    for _ in 0..16 {
        match n.nic.recv() {
            Some(f) => n.handle(&f),
            None => break,
        }
    }
}

pub fn status() -> String {
    let g = NET.lock();
    match g.as_ref() {
        None => String::from("Tidak ada antarmuka jaringan."),
        Some(n) => format!(
            "eth0: {}  MAC {}\n  link {}\n  IP {}  mask {}  gateway {}\n  paket diterima {}, dikirim {}",
            n.nic.name,
            fmt_mac(n.nic.mac),
            if n.nic.link_up() { "naik" } else { "turun" },
            fmt_ip(n.ip),
            fmt_ip(n.mask),
            fmt_ip(n.gw),
            n.rx,
            n.tx
        ),
    }
}

pub fn arp_table() -> String {
    let g = NET.lock();
    match g.as_ref() {
        None => String::from("Tidak ada antarmuka jaringan."),
        Some(n) if n.arp.is_empty() => String::from("Tabel ARP kosong."),
        Some(n) => n.arp.iter().map(|(ip, mac)| format!("{:<16} {}\n", fmt_ip(*ip), fmt_mac(*mac))).collect(),
    }
}

/// Atur alamat IP (dan gateway, mask opsional).
pub fn set_addr(ip: [u8; 4], gw: Option<[u8; 4]>, mask: Option<[u8; 4]>) -> bool {
    let mut g = NET.lock();
    match g.as_mut() {
        Some(n) => {
            n.ip = ip;
            if let Some(gw) = gw {
                n.gw = gw;
            }
            if let Some(m) = mask {
                n.mask = m;
            }
            n.arp.clear();
            true
        }
        None => false,
    }
}

fn with_net<R>(f: impl FnOnce(&mut Net) -> R) -> Option<R> {
    let mut g = NET.lock();
    g.as_mut().map(f)
}

/// Cari MAC dari `ip` lewat tabel ARP; kalau belum ada, kirim permintaan ARP (3 kali).
fn resolve(ip: [u8; 4]) -> Option<[u8; 6]> {
    for _ in 0..3 {
        if let Some(Some(m)) = with_net(|n| n.arp.iter().find(|e| e.0 == ip).map(|e| e.1)) {
            return Some(m);
        }
        with_net(|n| {
            let p = n.arp_packet(1, [0; 6], ip);
            let f = eth(BROADCAST, n.nic.mac, 0x0806, &p);
            n.send(&f);
        })?;
        let t0 = timer::ticks();
        while timer::ticks().wrapping_sub(t0) < 50 {
            poll();
            if sched::cancelled() {
                return None;
            }
            sched::sleep_ms(2);
        }
    }
    with_net(|n| n.arp.iter().find(|e| e.0 == ip).map(|e| e.1)).flatten()
}

/// Perintah `ping`: kirim `count` echo request ke `dst` dan tampilkan hasilnya.
/// Boleh berjalan di tugas latar belakang (memakai `sleep_ms` yang kooperatif).
pub fn ping(dst: [u8; 4], count: u32) {
    if NET.lock().is_none() {
        println!("Tidak ada antarmuka jaringan.");
        return;
    }
    calibrate_tsc();
    let per_us = TSC_PER_US.load(Ordering::Relaxed).max(1);
    let hop = with_net(|n| n.next_hop(dst)).unwrap_or(dst);
    println!("Ping {} dengan 32 byte data:", fmt_ip(dst));
    let Some(mac) = resolve(hop) else {
        println!("Tidak ada balasan ARP dari {} (cek kabel/konfigurasi: ifconfig).", fmt_ip(hop));
        return;
    };
    let id = (timer::ticks() & 0xFFFF) as u16;
    let (mut sent, mut got) = (0u32, 0u32);
    let mut total_us = 0u64;

    for seq in 0..count {
        if sched::cancelled() {
            println!("Dibatalkan.");
            break;
        }
        let mut payload = [0u8; 40];
        payload[0] = 8; // echo request
        payload[4..6].copy_from_slice(&id.to_be_bytes());
        payload[6..8].copy_from_slice(&(seq as u16).to_be_bytes());
        for (i, b) in payload[8..].iter_mut().enumerate() {
            *b = b'a' + (i % 23) as u8;
        }
        let c = checksum(&payload);
        payload[2..4].copy_from_slice(&c.to_be_bytes());

        let t0 = tsc();
        with_net(|n| {
            let ip = n.ipv4(dst, 1, &payload);
            let f = eth(mac, n.nic.mac, 0x0800, &ip);
            n.send(&f);
        });
        sent += 1;

        let deadline = timer::ticks() + timer::HZ; // tunggu maks 1 detik
        let spin_until = t0 + 20_000 * per_us; // 20 ms pertama: polling rapat supaya waktu akurat
        let mut reply = None;
        loop {
            poll();
            reply = with_net(|n| {
                n.replies.iter().position(|r| r.id == id && r.seq == seq as u16).map(|i| n.replies.remove(i))
            })
            .flatten();
            if reply.is_some() || sched::cancelled() {
                break;
            }
            if tsc() < spin_until {
                core::hint::spin_loop();
                continue;
            }
            if timer::ticks() >= deadline {
                break;
            }
            sched::sleep_ms(1);
        }
        match reply {
            Some(r) => {
                let us = r.tsc.saturating_sub(t0) / per_us;
                got += 1;
                total_us += us;
                println!("Balasan dari {}: byte=32 waktu={}.{}ms TTL={}", fmt_ip(dst), us / 1000, (us % 1000) / 100, r.ttl);
            }
            None => println!("Permintaan habis waktu."),
        }
        if seq + 1 < count {
            sched::sleep_ms(1000);
        }
    }
    println!("Terkirim = {}, diterima = {}, hilang = {}", sent, got, sent - got);
    if got > 0 {
        let avg = total_us / got as u64;
        println!("Rata-rata waktu: {}.{}ms", avg / 1000, (avg % 1000) / 100);
    }
}
