//! Tumpukan jaringan minimal di atas e1000: Ethernet, ARP, IPv4, ICMP echo (ping), UDP,
//! klien DHCP, dan resolver DNS (rekaman A). Konfigurasi awal statis (default jaringan bawaan
//! QEMU: 10.0.2.15, gateway 10.0.2.2, DNS 10.0.2.3); `dhcp` mengambil konfigurasi dari server.
//! Belum ada TCP.

use crate::e1000::E1000;
use crate::{sched, timer};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

struct Reply {
    id: u16,
    seq: u16,
    ttl: u8,
    tsc: u64,
}

/// Socket UDP sederhana: hanya antrean paket masuk untuk satu port.
struct UdpSock {
    port: u16,
    queue: Vec<([u8; 4], u16, Vec<u8>)>, // (IP pengirim, port pengirim, data)
}

// ---------- TCP ----------

const FIN: u8 = 0x01;
const SYN: u8 = 0x02;
const RST: u8 = 0x04;
const PSH: u8 = 0x08;
const ACK: u8 = 0x10;
const MSS: usize = 1400;
const RCV_BUF_MAX: usize = 16384;
const SND_BUF_MAX: usize = 32768;

#[derive(Clone, Copy, PartialEq)]
enum TcpState {
    SynSent,
    SynRcvd,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

/// Satu koneksi TCP (sisi klien). Nomor urut memakai aritmetika melingkar 32 bit.
struct TcpConn {
    id: u32,
    lport: u16,
    rip: [u8; 4],
    rport: u16,
    rmac: [u8; 6],
    state: TcpState,
    iss: u32,
    snd_una: u32, // byte tertua yang belum di-ACK
    snd_nxt: u32, // nomor urut berikutnya yang akan dikirim
    snd_wnd: u32, // jendela yang diiklankan lawan
    rcv_nxt: u32, // nomor urut berikutnya yang kita harapkan
    send_buf: Vec<u8>, // data mulai dari snd_una (yang sudah di-ACK dibuang)
    recv_buf: Vec<u8>,
    mss: usize,
    cwnd: usize, // jendela kemacetan (byte)
    fin_wanted: bool,
    fin_sent: bool,
    fin_acked: bool,
    fin_rcvd: bool,
    rto: u64, // tick (100 Hz)
    deadline: u64, // 0 = pewaktu retransmisi mati
    retries: u8,
    time_wait_until: u64,
    error: Option<&'static str>,
    accepted: bool, // false = koneksi masuk yang belum sampai ke `tcp_accept`
}

/// Hasil `tcp_read`.
#[derive(Clone, Copy)]
pub enum TcpRead {
    Data,
    Eof,
    Timeout,
    Error(&'static str),
}

/// Port yang sedang didengarkan (sisi server). `local_only`: hanya terima koneksi dari komputer ini.
struct Listener {
    port: u16,
    local_only: bool,
    queue: Vec<u32>, // id koneksi yang sudah ESTABLISHED dan menunggu `tcp_accept`
}

struct Net {
    nic: Option<E1000>, // None = hanya loopback (tanpa kartu jaringan yang didukung)
    mac: [u8; 6],
    loopq: Vec<Vec<u8>>, // frame yang ditujukan ke diri sendiri (loopback)
    listeners: Vec<Listener>,
    ip: [u8; 4],
    mask: [u8; 4],
    gw: [u8; 4],
    dns: [u8; 4],
    arp: Vec<([u8; 4], [u8; 6])>,
    replies: Vec<Reply>,
    socks: Vec<UdpSock>,
    tcp: Vec<TcpConn>,
    tcp_next_id: u32,
    tcp_next_port: u16,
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
    fn ipv4(&mut self, src: [u8; 4], dst: [u8; 4], proto: u8, payload: &[u8]) -> Vec<u8> {
        let mut h = [0u8; 20];
        h[0] = 0x45;
        h[2..4].copy_from_slice(&((20 + payload.len()) as u16).to_be_bytes());
        self.ip_id = self.ip_id.wrapping_add(1);
        h[4..6].copy_from_slice(&self.ip_id.to_be_bytes());
        h[6] = 0x40; // Don't Fragment
        h[8] = 64;
        h[9] = proto;
        h[12..16].copy_from_slice(&src);
        h[16..20].copy_from_slice(&dst);
        let c = checksum(&h);
        h[10..12].copy_from_slice(&c.to_be_bytes());
        let mut v = h.to_vec();
        v.extend_from_slice(payload);
        v
    }

    /// Kirim frame. Frame untuk MAC sendiri (loopback) tidak keluar: masuk antrean dan diproses `poll`.
    fn send(&mut self, frame: &[u8]) {
        if frame.len() >= 6 && frame[..6] == self.mac {
            self.loopq.push(frame.to_vec());
            self.tx += 1;
            return;
        }
        if let Some(nic) = self.nic.as_mut() {
            if nic.send(frame).is_ok() {
                self.tx += 1;
            }
        }
    }

    /// Kirim satu datagram UDP (checksum dihitung dengan pseudo-header).
    fn send_udp(&mut self, dst_mac: [u8; 6], src_ip: [u8; 4], dst_ip: [u8; 4], sport: u16, dport: u16, payload: &[u8]) {
        let mut u = Vec::with_capacity(8 + payload.len());
        u.extend_from_slice(&sport.to_be_bytes());
        u.extend_from_slice(&dport.to_be_bytes());
        u.extend_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        u.extend_from_slice(&[0, 0]);
        u.extend_from_slice(payload);

        let mut pseudo = Vec::with_capacity(12 + u.len());
        pseudo.extend_from_slice(&src_ip);
        pseudo.extend_from_slice(&dst_ip);
        pseudo.extend_from_slice(&[0, 17]);
        pseudo.extend_from_slice(&(u.len() as u16).to_be_bytes());
        pseudo.extend_from_slice(&u);
        let mut c = checksum(&pseudo);
        if c == 0 {
            c = 0xFFFF;
        }
        u[6..8].copy_from_slice(&c.to_be_bytes());

        let ip = self.ipv4(src_ip, dst_ip, 17, &u);
        let f = eth(dst_mac, self.mac, 0x0800, &ip);
        self.send(&f);
    }

    fn bind(&mut self, port: u16) {
        if !self.socks.iter().any(|s| s.port == port) {
            self.socks.push(UdpSock { port, queue: Vec::new() });
        }
    }

    fn unbind(&mut self, port: u16) {
        self.socks.retain(|s| s.port != port);
    }

    fn arp_packet(&self, op: u16, target_mac: [u8; 6], target_ip: [u8; 4]) -> Vec<u8> {
        let mut p = Vec::with_capacity(28);
        p.extend_from_slice(&1u16.to_be_bytes()); // Ethernet
        p.extend_from_slice(&0x0800u16.to_be_bytes()); // IPv4
        p.push(6);
        p.push(4);
        p.extend_from_slice(&op.to_be_bytes());
        p.extend_from_slice(&self.mac);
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
                    let frame = eth(smac, self.mac, 0x0806, &reply);
                    self.send(&frame);
                }
            }
            0x0800 if f.len() >= 34 => {
                let ihl = (f[14] & 0x0F) as usize * 4;
                let (src, dst) = ([f[26], f[27], f[28], f[29]], [f[30], f[31], f[32], f[33]]);
                // Terima kalau ditujukan ke kita, broadcast, atau kita belum punya IP (DHCP)
                let for_us = dst == self.ip || dst == [255; 4] || self.ip == [0; 4];
                // Panjang IP menentukan akhir paket: sisa frame hanya padding Ethernet
                let total = u16::from_be_bytes([f[16], f[17]]) as usize;
                if ihl < 20 || total < ihl + 8 || f.len() < 14 + total || !for_us {
                    return;
                }
                let payload = &f[14 + ihl..14 + total];
                let l2src = [f[6], f[7], f[8], f[9], f[10], f[11]];
                match f[23] {
                    1 => match payload[0] {
                        8 => {
                            // echo request -> balas
                            let mut r = payload.to_vec();
                            r[0] = 0;
                            r[2] = 0;
                            r[3] = 0;
                            let c = checksum(&r);
                            r[2..4].copy_from_slice(&c.to_be_bytes());
                            let smac = [f[6], f[7], f[8], f[9], f[10], f[11]];
                            self.learn(src, smac);
                            let me = self.ip;
                            let ip = self.ipv4(me, src, 1, &r);
                            let frame = eth(smac, self.mac, 0x0800, &ip);
                            self.send(&frame);
                        }
                        0 => {
                            if self.replies.len() < 16 {
                                self.replies.push(Reply {
                                    id: u16::from_be_bytes([payload[4], payload[5]]),
                                    seq: u16::from_be_bytes([payload[6], payload[7]]),
                                    ttl: f[22],
                                    tsc: tsc(),
                                });
                            }
                        }
                        _ => {}
                    },
                    6 => self.tcp_input(l2src, src, payload),
                    17 => {
                        let sport = u16::from_be_bytes([payload[0], payload[1]]);
                        let dport = u16::from_be_bytes([payload[2], payload[3]]);
                        let len = u16::from_be_bytes([payload[4], payload[5]]) as usize;
                        let end = len.min(payload.len()).max(8);
                        let data = payload[8..end].to_vec();
                        if let Some(s) = self.socks.iter_mut().find(|s| s.port == dport) {
                            if s.queue.len() < 8 {
                                s.queue.push((src, sport, data));
                            }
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
    let nic = E1000::init();
    let (mac, msg) = match &nic {
        Some(n) => (n.mac, format!("Jaringan: {} MAC {}, IP 10.0.2.15 (statis; ketik: dhcp)", n.name, fmt_mac(n.mac))),
        None => (
            [0x02, 0x4D, 0x41, 0x43, 0x43, 0x41], // MAC lokal (loopback)
            String::from("Jaringan: tanpa kartu e1000 (hanya loopback: peramban + web server lokal tetap jalan)"),
        ),
    };
    *NET.lock() = Some(Net {
        nic,
        mac,
        loopq: Vec::new(),
        listeners: Vec::new(),
        ip: [10, 0, 2, 15],
        mask: [255, 255, 255, 0],
        gw: [10, 0, 2, 2],
        dns: [10, 0, 2, 3],
        arp: Vec::new(),
        replies: Vec::new(),
        socks: Vec::new(),
        tcp: Vec::new(),
        tcp_next_id: 1,
        tcp_next_port: 40000,
        rx: 0,
        tx: 0,
        ip_id: 1,
    });
    (true, msg)
}

pub fn available() -> bool {
    NET.lock().is_some()
}

/// Proses frame yang masuk (ARP, ping, UDP). Dipanggil dari loop utama dan dari perintah jaringan.
pub fn poll() {
    let Some(mut g) = NET.try_lock() else { return };
    let Some(n) = g.as_mut() else { return };
    // frame dari kartu jaringan
    let mut frames: Vec<Vec<u8>> = Vec::new();
    if let Some(nic) = n.nic.as_mut() {
        for _ in 0..32 {
            match nic.recv() {
                Some(f) => frames.push(f),
                None => break,
            }
        }
    }
    for f in frames {
        n.handle(&f);
    }
    // frame loopback (bisa memicu frame loopback lagi, mis. SYN -> SYN-ACK -> ACK)
    for _ in 0..32 {
        if n.loopq.is_empty() {
            break;
        }
        let q = core::mem::take(&mut n.loopq);
        for f in q {
            n.handle(&f);
        }
    }
    n.tcp_tick();
}

pub fn status() -> String {
    let g = NET.lock();
    match g.as_ref() {
        None => String::from("Tidak ada antarmuka jaringan."),
        Some(n) => format!(
            "eth0: {}  MAC {}\n  link {}\n  IP {}  mask {}  gateway {}\n  DNS {}\n  paket diterima {}, dikirim {}\n  loopback (localhost / IP sendiri): aktif",
            n.nic.as_ref().map_or("(tanpa kartu)", |x| x.name),
            fmt_mac(n.mac),
            n.nic.as_ref().map_or("hanya loopback", |x| if x.link_up() { "naik" } else { "turun" }),
            fmt_ip(n.ip),
            fmt_ip(n.mask),
            fmt_ip(n.gw),
            fmt_ip(n.dns),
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

pub fn set_dns(ip: [u8; 4]) -> bool {
    match NET.lock().as_mut() {
        Some(n) => {
            n.dns = ip;
            true
        }
        None => false,
    }
}

fn with_net<R>(f: impl FnOnce(&mut Net) -> R) -> Option<R> {
    let mut g = NET.lock();
    g.as_mut().map(f)
}

/// Tunggu sampai `f()` benar, memproses paket masuk, maksimal `ms` milidetik (kooperatif).
fn wait_for(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let deadline = timer::ticks() + (ms * timer::HZ / 1000).max(1);
    loop {
        poll();
        if f() {
            return true;
        }
        if sched::cancelled() || timer::ticks() >= deadline {
            return false;
        }
        sched::sleep_ms(2);
    }
}

/// Ambil satu datagram dari antrean socket UDP di `port`.
fn take_udp(port: u16) -> Option<([u8; 4], u16, Vec<u8>)> {
    with_net(|n| {
        let s = n.socks.iter_mut().find(|s| s.port == port)?;
        if s.queue.is_empty() { None } else { Some(s.queue.remove(0)) }
    })
    .flatten()
}

/// Cari MAC dari `ip` lewat tabel ARP; kalau belum ada, kirim permintaan ARP (3 kali).
fn resolve(ip: [u8; 4]) -> Option<[u8; 6]> {
    if let Some(m) = with_net(|n| if ip == n.ip || ip[0] == 127 { Some(n.mac) } else { None }).flatten() {
        return Some(m); // komputer ini sendiri: loopback
    }
    for _ in 0..3 {
        if let Some(Some(m)) = with_net(|n| n.arp.iter().find(|e| e.0 == ip).map(|e| e.1)) {
            return Some(m);
        }
        with_net(|n| {
            let p = n.arp_packet(1, [0; 6], ip);
            let f = eth(BROADCAST, n.mac, 0x0806, &p);
            n.send(&f);
        })?;
        wait_for(500, || matches!(with_net(|n| n.arp.iter().any(|e| e.0 == ip)), Some(true)));
        if sched::cancelled() {
            return None;
        }
    }
    with_net(|n| n.arp.iter().find(|e| e.0 == ip).map(|e| e.1)).flatten()
}

// ============================ DHCP ============================

struct DhcpInfo {
    kind: u8, // 2 = OFFER, 5 = ACK, 6 = NAK
    yiaddr: [u8; 4],
    mask: Option<[u8; 4]>,
    router: Option<[u8; 4]>,
    dns: Option<[u8; 4]>,
    server: Option<[u8; 4]>,
}

/// Susun pesan DHCP (BOOTP 236 byte + magic cookie + opsi). kind: 1 = DISCOVER, 3 = REQUEST.
fn dhcp_build(xid: u32, mac: [u8; 6], kind: u8, req_ip: Option<[u8; 4]>, server: Option<[u8; 4]>) -> Vec<u8> {
    let mut p = vec![0u8; 240];
    p[0] = 1; // op: BOOTREQUEST
    p[1] = 1; // htype: Ethernet
    p[2] = 6; // hlen
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    p[10..12].copy_from_slice(&0x8000u16.to_be_bytes()); // flag broadcast: server membalas lewat broadcast
    p[28..34].copy_from_slice(&mac); // chaddr
    p[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]); // magic cookie
    p.extend_from_slice(&[53, 1, kind]);
    if let Some(ip) = req_ip {
        p.extend_from_slice(&[50, 4]);
        p.extend_from_slice(&ip);
    }
    if let Some(ip) = server {
        p.extend_from_slice(&[54, 4]);
        p.extend_from_slice(&ip);
    }
    p.extend_from_slice(&[55, 3, 1, 3, 6]); // minta: mask, router, DNS
    p.push(255);
    p
}

fn dhcp_parse(d: &[u8], xid: u32) -> Option<DhcpInfo> {
    if d.len() < 241 || d[0] != 2 || u32::from_be_bytes([d[4], d[5], d[6], d[7]]) != xid || d[236..240] != [0x63, 0x82, 0x53, 0x63] {
        return None;
    }
    let mut info = DhcpInfo { kind: 0, yiaddr: [d[16], d[17], d[18], d[19]], mask: None, router: None, dns: None, server: None };
    let mut i = 240;
    while i < d.len() {
        let code = d[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        if i + 1 >= d.len() {
            break;
        }
        let l = d[i + 1] as usize;
        if i + 2 + l > d.len() {
            break;
        }
        let v = &d[i + 2..i + 2 + l];
        let ip = |v: &[u8]| if v.len() >= 4 { Some([v[0], v[1], v[2], v[3]]) } else { None };
        match code {
            53 if l >= 1 => info.kind = v[0],
            1 => info.mask = ip(v),
            3 => info.router = ip(v),
            6 => info.dns = ip(v),
            54 => info.server = ip(v),
            _ => {}
        }
        i += 2 + l;
    }
    Some(info)
}

/// Ambil konfigurasi jaringan dari server DHCP (DISCOVER -> OFFER -> REQUEST -> ACK).
/// Boleh berjalan di tugas latar belakang. Mengembalikan pesan hasil.
pub fn dhcp() -> String {
    let Some(mac) = with_net(|n| n.mac) else {
        return String::from("Tidak ada antarmuka jaringan.");
    };
    calibrate_tsc();
    let xid = (tsc() as u32) ^ 0x5A5A_1234;
    with_net(|n| n.bind(68));

    let send = |msg: &[u8]| {
        with_net(|n| n.send_udp(BROADCAST, [0; 4], [255; 4], 68, 67, msg));
    };
    let mut offer: Option<DhcpInfo> = None;
    for _ in 0..3 {
        send(&dhcp_build(xid, mac, 1, None, None));
        let got = wait_for(2500, || {
            while let Some((_, _, d)) = take_udp(68) {
                if let Some(i) = dhcp_parse(&d, xid) {
                    if i.kind == 2 {
                        offer = Some(i);
                        return true;
                    }
                }
            }
            false
        });
        if got || sched::cancelled() {
            break;
        }
    }
    let Some(o) = offer else {
        with_net(|n| n.unbind(68));
        return String::from("DHCP: tidak ada penawaran dari server (cek kabel/jaringan). Konfigurasi lama dipertahankan.");
    };

    send(&dhcp_build(xid, mac, 3, Some(o.yiaddr), o.server));
    let mut ack: Option<DhcpInfo> = None;
    let mut nak = false;
    wait_for(3000, || {
        while let Some((_, _, d)) = take_udp(68) {
            if let Some(i) = dhcp_parse(&d, xid) {
                if i.kind == 5 {
                    ack = Some(i);
                    return true;
                }
                if i.kind == 6 {
                    nak = true;
                    return true;
                }
            }
        }
        false
    });
    with_net(|n| n.unbind(68));

    match ack {
        Some(a) => {
            with_net(|n| {
                n.ip = a.yiaddr;
                n.mask = a.mask.unwrap_or([255, 255, 255, 0]);
                if let Some(r) = a.router {
                    n.gw = r;
                }
                if let Some(d) = a.dns {
                    n.dns = d;
                }
                n.arp.clear();
            });
            format!("DHCP berhasil.\n{}", status())
        }
        None if nak => String::from("DHCP: permintaan ditolak server (NAK). Konfigurasi lama dipertahankan."),
        None => String::from("DHCP: tidak ada konfirmasi (ACK). Konfigurasi lama dipertahankan."),
    }
}

// ============================ DNS ============================

fn dns_query(id: u16, name: &str) -> Option<Vec<u8>> {
    if name.is_empty() || name.len() > 253 || !name.is_ascii() {
        return None;
    }
    let mut q = Vec::with_capacity(18 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&0x0100u16.to_be_bytes()); // recursion desired
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]); // 1 pertanyaan
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return None;
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 1, 0, 1]); // tipe A, kelas IN
    Some(q)
}

/// Lewati satu nama DNS (mendukung kompresi); mengembalikan posisi setelahnya.
fn skip_name(buf: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let l = *buf.get(pos)?;
        if l == 0 {
            return Some(pos + 1);
        }
        if l & 0xC0 == 0xC0 {
            return Some(pos + 2);
        }
        pos += 1 + l as usize;
    }
}

/// Ambil alamat IPv4 pertama (rekaman A) dari balasan DNS.
fn dns_parse(r: &[u8], id: u16) -> Option<[u8; 4]> {
    if r.len() < 12 || u16::from_be_bytes([r[0], r[1]]) != id {
        return None;
    }
    let flags = u16::from_be_bytes([r[2], r[3]]);
    if flags & 0x8000 == 0 || flags & 0xF != 0 {
        return None; // bukan balasan, atau galat (mis. NXDOMAIN)
    }
    let (qd, an) = (u16::from_be_bytes([r[4], r[5]]), u16::from_be_bytes([r[6], r[7]]));
    let mut pos = 12;
    for _ in 0..qd {
        pos = skip_name(r, pos)? + 4;
    }
    for _ in 0..an {
        pos = skip_name(r, pos)?;
        if pos + 10 > r.len() {
            return None;
        }
        let ty = u16::from_be_bytes([r[pos], r[pos + 1]]);
        let rdlen = u16::from_be_bytes([r[pos + 8], r[pos + 9]]) as usize;
        pos += 10;
        if pos + rdlen > r.len() {
            return None;
        }
        if ty == 1 && rdlen == 4 {
            return Some([r[pos], r[pos + 1], r[pos + 2], r[pos + 3]]);
        }
        pos += rdlen; // CNAME dst.: lanjut ke jawaban berikutnya
    }
    None
}

fn udp_exchange_inner(sport: u16, dst: [u8; 4], dport: u16, data: &[u8], timeout_ms: u64) -> Option<Vec<u8>> {
    let hop = with_net(|n| n.next_hop(dst))?;
    let mac = resolve(hop)?;
    for _ in 0..2 {
        with_net(|n| {
            let me = n.ip;
            n.send_udp(mac, me, dst, sport, dport, data)
        })?;
        let mut got = None;
        wait_for(timeout_ms / 2, || match take_udp(sport) {
            Some((_, _, d)) => {
                got = Some(d);
                true
            }
            None => false,
        });
        if got.is_some() || sched::cancelled() {
            return got;
        }
    }
    None
}

/// Kirim satu datagram UDP ke `dst:dport` dan tunggu balasan pertama.
fn udp_exchange(dst: [u8; 4], dport: u16, data: &[u8], timeout_ms: u64) -> Option<Vec<u8>> {
    let sport = 49152 + (tsc() % 10_000) as u16;
    with_net(|n| n.bind(sport))?;
    let r = udp_exchange_inner(sport, dst, dport, data, timeout_ms);
    with_net(|n| n.unbind(sport));
    r
}

/// Ubah nama host jadi alamat IPv4 (alamat berbentuk angka langsung dikembalikan).
pub fn resolve_host(name: &str) -> Option<[u8; 4]> {
    if let Some(ip) = parse_ip(name) {
        return Some(ip);
    }
    if name.eq_ignore_ascii_case("localhost") {
        return Some([127, 0, 0, 1]);
    }
    let dns = with_net(|n| n.dns)?;
    if dns == [0; 4] {
        return None;
    }
    let id = (tsc() & 0xFFFF) as u16;
    let q = dns_query(id, name)?;
    let resp = udp_exchange(dns, 53, &q, 4000)?;
    dns_parse(&resp, id)
}

// ============================ ping ============================

/// Perintah `ping`: kirim `count` echo request ke `dst` dan tampilkan hasilnya.
/// Boleh berjalan di tugas latar belakang (memakai `sleep_ms` yang kooperatif).
pub fn ping(dst: [u8; 4], count: u32) {
    let Some(dst) = with_net(|n| if dst[0] == 127 { n.ip } else { dst }) else {
        println!("Tidak ada antarmuka jaringan.");
        return;
    };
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
            let me = n.ip;
            let ip = n.ipv4(me, dst, 1, &payload);
            let f = eth(mac, n.mac, 0x0800, &ip);
            n.send(&f);
        });
        sent += 1;

        let deadline = timer::ticks() + timer::HZ; // tunggu maks 1 detik
        let spin_until = t0 + 20_000 * per_us; // 20 ms pertama: polling rapat supaya waktu akurat
        let reply = loop {
            poll();
            let r = with_net(|n| {
                n.replies.iter().position(|r| r.id == id && r.seq == seq as u16).map(|i| n.replies.remove(i))
            })
            .flatten();
            if r.is_some() || sched::cancelled() {
                break r;
            }
            if tsc() < spin_until {
                core::hint::spin_loop();
                continue;
            }
            if timer::ticks() >= deadline {
                break None;
            }
            sched::sleep_ms(1);
        };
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

// ============================ TCP ============================

fn tcp_advance(c: &mut TcpConn, now: u64) {
    match c.state {
        TcpState::Established => {
            if c.fin_rcvd {
                c.state = TcpState::CloseWait;
            }
        }
        TcpState::FinWait1 => {
            if c.fin_acked && c.fin_rcvd {
                c.state = TcpState::TimeWait;
                c.time_wait_until = now + 200;
            } else if c.fin_acked {
                c.state = TcpState::FinWait2;
            } else if c.fin_rcvd {
                c.state = TcpState::Closing;
            }
        }
        TcpState::FinWait2 => {
            if c.fin_rcvd {
                c.state = TcpState::TimeWait;
                c.time_wait_until = now + 200;
            }
        }
        TcpState::Closing => {
            if c.fin_acked {
                c.state = TcpState::TimeWait;
                c.time_wait_until = now + 200;
            }
        }
        TcpState::LastAck => {
            if c.fin_acked {
                c.state = TcpState::Closed;
            }
        }
        _ => {}
    }
}

impl Net {
    fn tcp_idx(&self, id: u32) -> Option<usize> {
        self.tcp.iter().position(|c| c.id == id)
    }

    fn tcp_find(&self, lport: u16, rip: [u8; 4], rport: u16) -> Option<usize> {
        self.tcp.iter().position(|c| c.lport == lport && c.rip == rip && c.rport == rport)
    }

    /// Susun dan kirim satu segmen TCP (checksum dengan pseudo-header). `syn` = sertakan opsi MSS.
    fn tcp_xmit(&mut self, i: usize, seq: u32, flags: u8, data: &[u8], syn: bool) {
        let (lport, rport, rip, rmac, ack, buffered) = {
            let c = &self.tcp[i];
            (c.lport, c.rport, c.rip, c.rmac, c.rcv_nxt, c.recv_buf.len())
        };
        let win = (RCV_BUF_MAX - buffered.min(RCV_BUF_MAX)) as u16;
        let hlen = if syn { 24 } else { 20 };
        let mut s = Vec::with_capacity(hlen + data.len());
        s.extend_from_slice(&lport.to_be_bytes());
        s.extend_from_slice(&rport.to_be_bytes());
        s.extend_from_slice(&seq.to_be_bytes());
        s.extend_from_slice(&ack.to_be_bytes());
        s.push(((hlen / 4) as u8) << 4);
        s.push(flags);
        s.extend_from_slice(&win.to_be_bytes());
        s.extend_from_slice(&[0, 0]); // checksum (diisi di bawah)
        s.extend_from_slice(&[0, 0]); // urgent pointer
        if syn {
            s.extend_from_slice(&[2, 4, (MSS >> 8) as u8, MSS as u8]); // opsi MSS
        }
        s.extend_from_slice(data);

        let me = self.ip;
        let mut pseudo = Vec::with_capacity(12 + s.len());
        pseudo.extend_from_slice(&me);
        pseudo.extend_from_slice(&rip);
        pseudo.extend_from_slice(&[0, 6]);
        pseudo.extend_from_slice(&(s.len() as u16).to_be_bytes());
        pseudo.extend_from_slice(&s);
        let c = checksum(&pseudo);
        s[16..18].copy_from_slice(&c.to_be_bytes());

        let ip = self.ipv4(me, rip, 6, &s);
        let f = eth(rmac, self.mac, 0x0800, &ip);
        self.send(&f);
    }

    fn tcp_open(&mut self, rip: [u8; 4], rport: u16, rmac: [u8; 6]) -> u32 {
        let id = self.tcp_next_id;
        self.tcp_next_id += 1;
        let lport = self.tcp_next_port;
        self.tcp_next_port = if lport >= 60000 { 40000 } else { lport + 1 };
        let iss = (tsc() as u32).wrapping_mul(2_654_435_761) ^ timer::ticks() as u32;
        let now = timer::ticks();
        self.tcp.push(TcpConn {
            id,
            lport,
            rip,
            rport,
            rmac,
            state: TcpState::SynSent,
            iss,
            snd_una: iss,
            snd_nxt: iss.wrapping_add(1),
            snd_wnd: 0,
            rcv_nxt: 0,
            send_buf: Vec::new(),
            recv_buf: Vec::new(),
            mss: MSS,
            cwnd: 2 * MSS,
            fin_wanted: false,
            fin_sent: false,
            fin_acked: false,
            fin_rcvd: false,
            rto: 100,
            deadline: now + 100,
            retries: 0,
            time_wait_until: 0,
            error: None,
            accepted: true,
        });
        let i = self.tcp.len() - 1;
        self.tcp_xmit(i, iss, SYN, &[], true);
        id
    }

    /// Terima SYN pada port yang didengarkan: buat koneksi SYN_RCVD dan balas SYN-ACK.
    fn tcp_passive_open(&mut self, rmac: [u8; 6], rip: [u8; 4], rport: u16, lport: u16, peer_isn: u32, peer_mss: Option<usize>) {
        let iss = (tsc() as u32).wrapping_mul(2_654_435_761) ^ (timer::ticks() as u32).rotate_left(13);
        let now = timer::ticks();
        let id = self.tcp_next_id;
        self.tcp_next_id += 1;
        self.tcp.push(TcpConn {
            id,
            lport,
            rip,
            rport,
            rmac,
            state: TcpState::SynRcvd,
            iss,
            snd_una: iss,
            snd_nxt: iss.wrapping_add(1),
            snd_wnd: 0,
            rcv_nxt: peer_isn.wrapping_add(1),
            send_buf: Vec::new(),
            recv_buf: Vec::new(),
            mss: peer_mss.map_or(MSS, |m| MSS.min(m.max(256))),
            cwnd: 2 * MSS,
            fin_wanted: false,
            fin_sent: false,
            fin_acked: false,
            fin_rcvd: false,
            rto: 100,
            deadline: now + 100,
            retries: 0,
            time_wait_until: 0,
            error: None,
            accepted: false,
        });
        let i = self.tcp.len() - 1;
        self.tcp_xmit(i, iss, SYN | ACK, &[], true);
    }

    /// Balas segmen untuk koneksi yang tidak ada dengan RST (menolak koneksi ke port tertutup).
    fn tcp_rst(&mut self, rmac: [u8; 6], rip: [u8; 4], sport: u16, dport: u16, seq: u32, ack: u32, flags: u8, dlen: usize) {
        let (rseq, rack, rflags) = if flags & ACK != 0 {
            (ack, 0u32, RST)
        } else {
            let extra = dlen as u32 + if flags & (SYN | FIN) != 0 { 1 } else { 0 };
            (0u32, seq.wrapping_add(extra), RST | ACK)
        };
        let mut s = Vec::with_capacity(20);
        s.extend_from_slice(&dport.to_be_bytes()); // port kita = tujuan segmen yang masuk
        s.extend_from_slice(&sport.to_be_bytes());
        s.extend_from_slice(&rseq.to_be_bytes());
        s.extend_from_slice(&rack.to_be_bytes());
        s.push(5 << 4);
        s.push(rflags);
        s.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // window, checksum, urgent
        let me = self.ip;
        let mut pseudo = Vec::with_capacity(32);
        pseudo.extend_from_slice(&me);
        pseudo.extend_from_slice(&rip);
        pseudo.extend_from_slice(&[0, 6]);
        pseudo.extend_from_slice(&20u16.to_be_bytes());
        pseudo.extend_from_slice(&s);
        let c = checksum(&pseudo);
        s[16..18].copy_from_slice(&c.to_be_bytes());
        let ip = self.ipv4(me, rip, 6, &s);
        let f = eth(rmac, self.mac, 0x0800, &ip);
        self.send(&f);
    }

    /// Kirim data baru yang muat di jendela, lalu FIN kalau aplikasi sudah minta menutup.
    fn tcp_output(&mut self, i: usize) {
        let now = timer::ticks();
        loop {
            let c = &self.tcp[i];
            if !matches!(c.state, TcpState::Established | TcpState::CloseWait) || c.fin_sent {
                break;
            }
            let inflight = c.snd_nxt.wrapping_sub(c.snd_una) as usize;
            let unsent = c.send_buf.len().saturating_sub(inflight);
            let room = (c.snd_wnd as usize).min(c.cwnd).saturating_sub(inflight);
            let chunk = c.mss.min(unsent).min(room);
            if chunk == 0 {
                break;
            }
            let data = c.send_buf[inflight..inflight + chunk].to_vec();
            let nxt = c.snd_nxt;
            self.tcp_xmit(i, nxt, ACK | PSH, &data, false);
            let c = &mut self.tcp[i];
            c.snd_nxt = c.snd_nxt.wrapping_add(chunk as u32);
            if c.deadline == 0 {
                c.deadline = now + c.rto;
            }
        }
        let c = &self.tcp[i];
        if c.fin_wanted && !c.fin_sent && matches!(c.state, TcpState::Established | TcpState::CloseWait) {
            let inflight = c.snd_nxt.wrapping_sub(c.snd_una) as usize;
            if c.send_buf.len().saturating_sub(inflight) == 0 {
                let nxt = c.snd_nxt;
                self.tcp_xmit(i, nxt, FIN | ACK, &[], false);
                let c = &mut self.tcp[i];
                c.fin_sent = true;
                c.snd_nxt = nxt.wrapping_add(1);
                c.state = if c.state == TcpState::Established { TcpState::FinWait1 } else { TcpState::LastAck };
                if c.deadline == 0 {
                    c.deadline = now + c.rto;
                }
            }
        }
    }

    fn tcp_ack_now(&mut self, i: usize) {
        let nxt = self.tcp[i].snd_nxt;
        self.tcp_xmit(i, nxt, ACK, &[], false);
    }

    /// Proses satu segmen TCP yang masuk dari `src`.
    fn tcp_input(&mut self, smac: [u8; 6], src: [u8; 4], seg: &[u8]) {
        if seg.len() < 20 {
            return;
        }
        let sport = u16::from_be_bytes([seg[0], seg[1]]);
        let dport = u16::from_be_bytes([seg[2], seg[3]]);
        let seq = u32::from_be_bytes([seg[4], seg[5], seg[6], seg[7]]);
        let ack = u32::from_be_bytes([seg[8], seg[9], seg[10], seg[11]]);
        let doff = (seg[12] >> 4) as usize * 4;
        let flags = seg[13];
        let win = u16::from_be_bytes([seg[14], seg[15]]) as u32;
        if doff < 20 || doff > seg.len() {
            return;
        }
        let data = &seg[doff..];
        let Some(i) = self.tcp_find(dport, src, sport) else {
            // Tidak ada koneksi: SYN ke port yang didengarkan = koneksi baru; selain itu dijawab RST.
            if flags & SYN != 0 && flags & (ACK | RST) == 0 {
                let ok = match self.listeners.iter().find(|l| l.port == dport) {
                    Some(l) => (!l.local_only || src == self.ip) && l.queue.len() < 4 && self.tcp.len() < 32,
                    None => {
                        self.tcp_rst(smac, src, sport, dport, seq, ack, flags, data.len());
                        return;
                    }
                };
                if ok {
                    let mut peer_mss = None;
                    let mut o = 20;
                    while o + 1 < doff {
                        let kind = seg[o];
                        if kind == 0 {
                            break;
                        }
                        if kind == 1 {
                            o += 1;
                            continue;
                        }
                        let l = seg[o + 1] as usize;
                        if l < 2 || o + l > doff {
                            break;
                        }
                        if kind == 2 && l == 4 {
                            peer_mss = Some(u16::from_be_bytes([seg[o + 2], seg[o + 3]]) as usize);
                        }
                        o += l;
                    }
                    self.learn(src, smac);
                    self.tcp_passive_open(smac, src, sport, dport, seq, peer_mss);
                }
            } else if flags & RST == 0 {
                self.tcp_rst(smac, src, sport, dport, seq, ack, flags, data.len());
            }
            return;
        };
        let now = timer::ticks();

        if flags & RST != 0 {
            let c = &mut self.tcp[i];
            if c.state != TcpState::Closed {
                c.state = TcpState::Closed;
                c.error = Some("koneksi di-reset oleh lawan");
            }
            return;
        }

        match self.tcp[i].state {
            TcpState::SynSent => {
                let c = &mut self.tcp[i];
                if flags & (SYN | ACK) == (SYN | ACK) && ack == c.iss.wrapping_add(1) {
                    c.rcv_nxt = seq.wrapping_add(1);
                    c.snd_una = ack;
                    c.snd_nxt = ack;
                    c.snd_wnd = win;
                    let mut o = 20;
                    while o + 1 < doff {
                        let kind = seg[o];
                        if kind == 0 {
                            break;
                        }
                        if kind == 1 {
                            o += 1;
                            continue;
                        }
                        let l = seg[o + 1] as usize;
                        if l < 2 || o + l > doff {
                            break;
                        }
                        if kind == 2 && l == 4 {
                            let m = u16::from_be_bytes([seg[o + 2], seg[o + 3]]) as usize;
                            c.mss = c.mss.min(m.max(256));
                        }
                        o += l;
                    }
                    c.cwnd = 2 * c.mss;
                    c.state = TcpState::Established;
                    c.deadline = 0;
                    c.retries = 0;
                    c.rto = 100;
                    self.tcp_ack_now(i);
                }
                return;
            }
            TcpState::SynRcvd => {
                if flags & SYN != 0 && flags & ACK == 0 {
                    let iss = self.tcp[i].iss;
                    self.tcp_xmit(i, iss, SYN | ACK, &[], true); // SYN dikirim ulang: ulangi SYN-ACK
                    return;
                }
                let c = &mut self.tcp[i];
                if flags & ACK != 0 && ack == c.iss.wrapping_add(1) {
                    c.snd_una = ack;
                    c.snd_wnd = win;
                    c.cwnd = 2 * c.mss;
                    c.state = TcpState::Established;
                    c.deadline = 0;
                    c.retries = 0;
                    c.rto = 100;
                    c.accepted = true;
                    let (lport, id) = (c.lport, c.id);
                    if let Some(l) = self.listeners.iter_mut().find(|l| l.port == lport) {
                        l.queue.push(id);
                    }
                    // lanjut: data/FIN yang ikut di segmen ACK ini diproses di bawah
                } else {
                    return;
                }
            }
            TcpState::Closed => {
                // Koneksi sudah tertutup: segmen susulan dijawab RST supaya lawan cepat berhenti mengulang
                self.tcp_rst(smac, src, sport, dport, seq, ack, flags, data.len());
                return;
            }
            TcpState::TimeWait => {
                if flags & FIN != 0 {
                    self.tcp_ack_now(i); // FIN lawan terkirim ulang: ACK lagi
                }
                return;
            }
            _ => {}
        }

        // --- ACK: geser jendela kirim, buang data yang sudah diterima lawan ---
        if flags & ACK != 0 {
            let c = &mut self.tcp[i];
            let acked = ack.wrapping_sub(c.snd_una) as i32;
            let outstanding = c.snd_nxt.wrapping_sub(c.snd_una) as i32;
            if acked > 0 && acked <= outstanding {
                let mut n = acked as usize;
                if c.fin_sent && ack == c.snd_nxt {
                    c.fin_acked = true;
                    n -= 1; // FIN memakai satu nomor urut tapi bukan data
                }
                let n = n.min(c.send_buf.len());
                c.send_buf.drain(..n);
                c.snd_una = ack;
                c.retries = 0;
                c.rto = 100;
                c.cwnd = (c.cwnd + c.mss).min(8 * c.mss);
                c.deadline = if c.snd_una == c.snd_nxt { 0 } else { now + c.rto };
            }
            c.snd_wnd = win;
        }

        // --- data masuk: hanya yang berurutan; sisanya memicu ACK ganda ---
        let mut need_ack = false;
        if !data.is_empty() {
            let c = &mut self.tcp[i];
            let diff = c.rcv_nxt.wrapping_sub(seq) as i32;
            let fresh: &[u8] = if diff == 0 {
                data
            } else if diff > 0 && (diff as usize) < data.len() {
                &data[diff as usize..] // sebagian sudah pernah diterima
            } else {
                &[]
            };
            if !fresh.is_empty() {
                let room = RCV_BUF_MAX - c.recv_buf.len();
                let take = fresh.len().min(room);
                c.recv_buf.extend_from_slice(&fresh[..take]);
                c.rcv_nxt = c.rcv_nxt.wrapping_add(take as u32);
            }
            need_ack = true;
        }
        if flags & FIN != 0 {
            let c = &mut self.tcp[i];
            let fin_seq = seq.wrapping_add(data.len() as u32);
            if fin_seq == c.rcv_nxt && !c.fin_rcvd {
                c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
                c.fin_rcvd = true;
            }
            need_ack = true;
        }
        tcp_advance(&mut self.tcp[i], now);
        if need_ack {
            self.tcp_ack_now(i);
        }
        self.tcp_output(i);
    }

    /// Pewaktu: retransmisi (RTO berlipat ganda, maks 6 kali) dan penutupan TIME_WAIT.
    fn tcp_tick(&mut self) {
        let now = timer::ticks();
        self.tcp.retain(|c| !(c.state == TcpState::Closed && !c.accepted)); // koneksi masuk yang gagal sebelum diterima
        for i in 0..self.tcp.len() {
            let (state, deadline, tw) = {
                let c = &self.tcp[i];
                (c.state, c.deadline, c.time_wait_until)
            };
            if state == TcpState::TimeWait && now >= tw {
                self.tcp[i].state = TcpState::Closed;
                continue;
            }
            if matches!(state, TcpState::Closed | TcpState::TimeWait) || deadline == 0 || now < deadline {
                continue;
            }
            let c = &mut self.tcp[i];
            c.retries += 1;
            if c.retries > 10 {
                c.state = TcpState::Closed;
                c.error = Some("timeout: tidak ada balasan dari lawan");
                c.deadline = 0;
                continue;
            }
            c.rto = (c.rto * 2).min(800);
            c.cwnd = c.mss;
            c.deadline = now + c.rto;
            let (iss, una, nxt, mss, fin_sent, fin_acked) = (c.iss, c.snd_una, c.snd_nxt, c.mss, c.fin_sent, c.fin_acked);
            if state == TcpState::SynSent {
                self.tcp_xmit(i, iss, SYN, &[], true);
                continue;
            }
            if state == TcpState::SynRcvd {
                self.tcp_xmit(i, iss, SYN | ACK, &[], true);
                continue;
            }
            let inflight = nxt.wrapping_sub(una) as usize;
            let data_inflight = inflight - if fin_sent { 1 } else { 0 };
            if data_inflight > 0 {
                let n = mss.min(data_inflight).min(self.tcp[i].send_buf.len());
                let d = self.tcp[i].send_buf[..n].to_vec();
                self.tcp_xmit(i, una, ACK | PSH, &d, false);
            } else if fin_sent && !fin_acked {
                self.tcp_xmit(i, nxt.wrapping_sub(1), FIN | ACK, &[], false);
            }
        }
    }
}

/// Buka koneksi TCP ke `ip:port` (handshake tiga arah). Mengembalikan id koneksi.
pub fn tcp_connect(ip: [u8; 4], port: u16, timeout_ms: u64) -> Result<u32, &'static str> {
    let ip = with_net(|n| if ip[0] == 127 { n.ip } else { ip }).ok_or("tidak ada antarmuka jaringan")?;
    let hop = with_net(|n| n.next_hop(ip)).ok_or("tidak ada antarmuka jaringan")?;
    let mac = resolve(hop).ok_or("tidak ada balasan ARP (cek konfigurasi: ifconfig)")?;
    let id = with_net(|n| n.tcp_open(ip, port, mac)).ok_or("tidak ada antarmuka jaringan")?;
    wait_for(timeout_ms, || {
        !matches!(with_net(|n| n.tcp_idx(id).map(|i| n.tcp[i].state)).flatten(), Some(TcpState::SynSent))
    });
    let st = with_net(|n| n.tcp_idx(id).map(|i| (n.tcp[i].state, n.tcp[i].error))).flatten();
    match st {
        Some((TcpState::Established, _)) => Ok(id),
        other => {
            with_net(|n| n.tcp.retain(|c| c.id != id));
            Err(match other {
                Some((_, Some(e))) => e,
                _ => "koneksi gagal (ditolak atau timeout)",
            })
        }
    }
}

/// Tulis data ke koneksi (menunggu kalau buffer kirim penuh).
pub fn tcp_write(id: u32, data: &[u8]) -> Result<(), &'static str> {
    let mut off = 0;
    while off < data.len() {
        let r = with_net(|n| {
            let i = n.tcp_idx(id)?;
            let c = &mut n.tcp[i];
            if c.state == TcpState::Closed || c.fin_wanted {
                return Some(Err(c.error.unwrap_or("koneksi sudah tertutup")));
            }
            let take = (SND_BUF_MAX - c.send_buf.len()).min(data.len() - off);
            c.send_buf.extend_from_slice(&data[off..off + take]);
            n.tcp_output(i);
            Some(Ok(take))
        })
        .flatten();
        match r {
            Some(Ok(0)) => {
                poll();
                sched::sleep_ms(5);
            }
            Some(Ok(t)) => off += t,
            Some(Err(e)) => return Err(e),
            None => return Err("koneksi hilang"),
        }
        if sched::cancelled() {
            return Err("dibatalkan");
        }
    }
    Ok(())
}

/// Baca data yang sudah tiba ke `out`. Menunggu sampai ada data, lawan menutup, atau habis waktu.
pub fn tcp_read(id: u32, out: &mut Vec<u8>, timeout_ms: u64) -> TcpRead {
    let mut res = TcpRead::Timeout;
    wait_for(timeout_ms, || {
        let st = with_net(|n| {
            let i = n.tcp_idx(id)?;
            let c = &mut n.tcp[i];
            if !c.recv_buf.is_empty() {
                out.extend_from_slice(&c.recv_buf);
                c.recv_buf.clear();
                n.tcp_ack_now(i); // jendela terima terbuka lagi
                return Some(TcpRead::Data);
            }
            if c.fin_rcvd || c.state == TcpState::Closed {
                return Some(match c.error {
                    Some(e) => TcpRead::Error(e),
                    None => TcpRead::Eof,
                });
            }
            None
        })
        .flatten();
        match st {
            Some(r) => {
                res = r;
                true
            }
            None => false,
        }
    });
    res
}

/// Tutup koneksi (kirim FIN, tunggu penutupan singkat), lalu buang dari tabel.
pub fn tcp_close(id: u32) {
    with_net(|n| {
        if let Some(i) = n.tcp_idx(id) {
            n.tcp[i].fin_wanted = true;
            n.tcp_output(i);
        }
    });
    // Tunggu sampai semua data terkirim dan FIN di-ACK (atau koneksi sudah tertutup), maks 8 detik
    wait_for(8000, || {
        match with_net(|n| n.tcp_idx(id).map(|i| (n.tcp[i].state, n.tcp[i].fin_acked))).flatten() {
            None => true,
            Some((st, acked)) => matches!(st, TcpState::Closed | TcpState::TimeWait) || acked,
        }
    });
    with_net(|n| n.tcp.retain(|c| c.id != id));
}

// ---------- API sisi server ----------

/// Mulai mendengarkan `port`. `local_only`: hanya terima koneksi dari komputer ini. False kalau port sudah dipakai.
pub fn tcp_listen(port: u16, local_only: bool) -> bool {
    with_net(|n| {
        if n.listeners.iter().any(|l| l.port == port) {
            false
        } else {
            n.listeners.push(Listener { port, local_only, queue: Vec::new() });
            true
        }
    })
    .unwrap_or(false)
}

pub fn tcp_unlisten(port: u16) {
    with_net(|n| n.listeners.retain(|l| l.port != port));
}

/// Tunggu koneksi masuk di `port`; mengembalikan id koneksi yang sudah ESTABLISHED.
pub fn tcp_accept(port: u16, timeout_ms: u64) -> Option<u32> {
    let mut got = None;
    wait_for(timeout_ms, || {
        got = with_net(|n| {
            n.listeners
                .iter_mut()
                .find(|l| l.port == port)
                .and_then(|l| if l.queue.is_empty() { None } else { Some(l.queue.remove(0)) })
        })
        .flatten();
        got.is_some()
    });
    got
}

/// Alamat IP lawan dari koneksi `id`.
pub fn tcp_peer(id: u32) -> Option<[u8; 4]> {
    with_net(|n| n.tcp_idx(id).map(|i| n.tcp[i].rip)).flatten()
}

/// Jumlah koneksi TCP yang ada (untuk halaman status).
pub fn tcp_count() -> usize {
    with_net(|n| n.tcp.len()).unwrap_or(0)
}

/// Alamat IP komputer ini.
pub fn my_ip() -> [u8; 4] {
    with_net(|n| n.ip).unwrap_or([127, 0, 0, 1])
}
