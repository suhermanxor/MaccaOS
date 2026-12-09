//! Driver xHCI (USB 3 host controller) minimal, dengan polling (tanpa interrupt).
//! Cukup untuk: reset controller, enumerasi perangkat di root port, transfer control
//! dan bulk lewat satu bounce buffer 4 KiB. Belum mendukung hub, isochronous, atau interrupt endpoint.

use crate::pci::{self, PciDev};
use crate::{memory, timer};
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

const RING_TRBS: usize = 256;
/// Bit PORTSC yang bersifat "tulis 1 untuk menghapus": jangan ikut tertulis balik.
const RW1C: u32 = (1 << 1) | (0x7F << 17);
const CHANGE_BITS: u32 = 0x7F << 17;

unsafe fn r32(a: u64) -> u32 {
    read_volatile(a as *const u32)
}
unsafe fn w32(a: u64, v: u32) {
    write_volatile(a as *mut u32, v)
}
unsafe fn w64(a: u64, v: u64) {
    w32(a, v as u32);
    w32(a + 4, (v >> 32) as u32);
}

/// Tunggu sampai `f()` benar, maksimal `ms` milidetik.
fn wait(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let t0 = timer::ticks();
    let limit = (ms * timer::HZ / 1000).max(1) + 1;
    loop {
        if f() {
            return true;
        }
        if timer::ticks().wrapping_sub(t0) > limit {
            return false;
        }
        core::hint::spin_loop();
    }
}

// ---------- ring TRB ----------

pub struct Ring {
    virt: u64,
    phys: u64,
    enq: usize,
    pcs: bool,
}

impl Ring {
    fn new(voff: u64) -> Option<Ring> {
        let phys = memory::alloc_frame()?;
        Some(Ring { virt: phys + voff, phys, enq: 0, pcs: true })
    }

    fn write(&self, idx: usize, t: [u32; 4]) {
        unsafe {
            let p = (self.virt + (idx * 16) as u64) as *mut u32;
            write_volatile(p, t[0]);
            write_volatile(p.add(1), t[1]);
            write_volatile(p.add(2), t[2]);
            fence(Ordering::SeqCst);
            write_volatile(p.add(3), t[3]); // dword dengan cycle bit ditulis terakhir
        }
    }

    /// Tambah satu TRB; mengembalikan alamat fisiknya.
    fn push(&mut self, mut t: [u32; 4]) -> u64 {
        t[3] = (t[3] & !1) | self.pcs as u32;
        let phys = self.phys + (self.enq * 16) as u64;
        self.write(self.enq, t);
        self.enq += 1;
        if self.enq == RING_TRBS - 1 {
            // Link TRB kembali ke awal, toggle cycle
            let link = [self.phys as u32, (self.phys >> 32) as u32, 0, (6 << 10) | (1 << 1) | self.pcs as u32];
            self.write(RING_TRBS - 1, link);
            self.enq = 0;
            self.pcs = !self.pcs;
        }
        phys
    }
}

pub struct Slot {
    pub id: u8,
    in_virt: u64,
    in_phys: u64,
    ep0: Ring,
    pub mps0: u16,
    speed: u32,
    bin: Option<Ring>,
    bout: Option<Ring>,
    dci_in: u8,
    dci_out: u8,
    max_dci: u8,
    ints: Vec<(u8, Ring)>, // endpoint interrupt: (DCI, ring)
}

#[derive(Clone, Copy, PartialEq)]
pub enum EpKind {
    Bulk,
    Interrupt,
}

/// Konfigurasi satu endpoint (alamat USB, mis. 0x81 = IN endpoint 1).
pub struct EpCfg {
    pub addr: u8,
    pub kind: EpKind,
    pub mps: u16,
    pub interval: u8,
}

pub const STALL_MSG: &str = "endpoint STALL";

/// Nilai field Interval di endpoint context (eksponen, satuan 125 us).
fn interval_exp(speed: u32, b: u8) -> u32 {
    if speed >= 3 {
        (b.max(1) - 1).min(15) as u32
    } else {
        let mf = b.max(1) as u32 * 8;
        (31 - mf.leading_zeros()).clamp(3, 10)
    }
}

pub struct Xhci {
    voff: u64,
    op: u64,
    rt: u64,
    db: u64,
    ports: u32,
    ctxs: u64, // ukuran context: 32 atau 64 byte
    dcbaa: u64,
    cmd: Ring,
    evt_virt: u64,
    evt_phys: u64,
    evt_deq: usize,
    evt_ccs: bool,
    buf_virt: u64,
    buf_phys: u64,
    aux_virt: u64,
    aux_phys: u64,
    tag: u32,
    stash: Vec<[u32; 4]>, // transfer event yang datang saat menunggu event lain (mis. HID)
    pub slots: Vec<Slot>,
}

fn code_msg(c: u8) -> &'static str {
    match c {
        3 => "babble (perangkat mengirim terlalu banyak)",
        4 => "error transaksi USB",
        5 => "error TRB",
        6 => STALL_MSG,
        9 => "ring kosong/overrun",
        12 => "kesalahan endpoint",
        17 => "parameter context salah",
        19 => "slot tidak aktif",
        _ => "transfer gagal",
    }
}

impl Xhci {
    pub fn new(dev: PciDev) -> Result<Xhci, &'static str> {
        let bar0 = pci::read32(dev.bus, dev.dev, dev.func, 0x10);
        if bar0 & 1 != 0 {
            return Err("BAR0 bukan MMIO");
        }
        let mut phys = (bar0 & 0xFFFF_FFF0) as u64;
        if (bar0 >> 1) & 3 == 2 {
            phys |= (pci::read32(dev.bus, dev.dev, dev.func, 0x14) as u64) << 32;
        }
        if phys == 0 {
            return Err("BAR0 kosong");
        }
        // MSE + BME + matikan interrupt INTx (kita polling). Jangan menulis balik bit status.
        let c = pci::read32(dev.bus, dev.dev, dev.func, 0x04);
        pci::write32(dev.bus, dev.dev, dev.func, 0x04, (c & 0xFFFF) | 0x406);

        let base = memory::map_mmio(phys, 0x10000).ok_or("gagal memetakan MMIO xHCI")?;
        let voff = memory::phys_to_virt(0);

        unsafe {
            let cap0 = r32(base);
            if cap0 == 0xFFFF_FFFF {
                return Err("MMIO xHCI tidak terbaca");
            }
            let caplen = (cap0 & 0xFF) as u64;
            let hcs1 = r32(base + 4);
            let hcs2 = r32(base + 8);
            let hcc1 = r32(base + 0x10);
            let dboff = (r32(base + 0x14) & !3) as u64;
            let rtsoff = (r32(base + 0x18) & !0x1F) as u64;
            let op = base + caplen;
            let rt = base + rtsoff;
            let db = base + dboff;
            let max_slots = (hcs1 & 0xFF).min(255);
            let ports = hcs1 >> 24;
            let ctxs: u64 = if hcc1 & (1 << 2) != 0 { 64 } else { 32 };

            // ---- ambil alih dari BIOS (USB Legacy Support, extended capability ID 1) ----
            let mut xecp = ((hcc1 >> 16) & 0xFFFF) as u64 * 4;
            for _ in 0..64 {
                if xecp == 0 {
                    break;
                }
                let cap = r32(base + xecp);
                if cap & 0xFF == 1 {
                    if cap & (1 << 16) != 0 {
                        w32(base + xecp, cap | (1 << 24)); // OS owned
                        wait(1000, || r32(base + xecp) & (1 << 16) == 0);
                    }
                    // matikan SMI dari BIOS dan hapus event-nya
                    let ctl = r32(base + xecp + 4);
                    let disable = (0x3 << 1) | (0xFF << 5) | (0x7 << 17);
                    w32(base + xecp + 4, (ctl & !disable) | (0x7 << 29));
                }
                let next = ((cap >> 8) & 0xFF) as u64 * 4;
                if next == 0 {
                    break;
                }
                xecp += next;
            }

            // ---- halt + reset ----
            let cmd = r32(op);
            if cmd & 1 != 0 {
                w32(op, cmd & !1);
                if !wait(500, || r32(op + 4) & 1 != 0) {
                    return Err("xHCI tidak mau berhenti (halt)");
                }
            }
            w32(op, r32(op) | 2); // HCRST
            if !wait(1500, || r32(op) & 2 == 0 && r32(op + 4) & (1 << 11) == 0) {
                return Err("reset xHCI gagal");
            }

            // ---- memori DMA ----
            let a = |_: ()| memory::alloc_frame().ok_or("memori habis");
            let dcbaa_phys = a(())?;
            let cmd_ring = Ring::new(voff).ok_or("memori habis")?;
            let evt_phys = a(())?;
            let erst_phys = a(())?;
            let buf_phys = a(())?;
            let aux_phys = a(())?;

            // scratchpad buffer (diminta controller)
            let sp = (((hcs2 >> 21) & 0x1F) << 5) | ((hcs2 >> 27) & 0x1F);
            if sp > 0 {
                if sp > 512 {
                    return Err("scratchpad xHCI terlalu banyak");
                }
                let arr = a(())?;
                for i in 0..sp as u64 {
                    let pg = a(())?;
                    write_volatile((arr + voff + i * 8) as *mut u64, pg);
                }
                write_volatile((dcbaa_phys + voff) as *mut u64, arr);
            }

            // ERST: satu segmen event ring
            let erst = (erst_phys + voff) as *mut u32;
            write_volatile(erst, evt_phys as u32);
            write_volatile(erst.add(1), (evt_phys >> 32) as u32);
            write_volatile(erst.add(2), RING_TRBS as u32);
            write_volatile(erst.add(3), 0);

            w32(op + 0x38, max_slots); // CONFIG
            w64(op + 0x30, dcbaa_phys); // DCBAAP
            w64(op + 0x18, cmd_ring.phys | 1); // CRCR, RCS = 1
            let ir = rt + 0x20; // interrupter 0
            w32(ir + 8, 1); // ERSTSZ
            w64(ir + 0x18, evt_phys); // ERDP
            w64(ir + 0x10, erst_phys); // ERSTBA

            w32(op, r32(op) | 1); // R/S (tanpa INTE)
            if !wait(500, || r32(op + 4) & 1 == 0) {
                return Err("xHCI tidak mau berjalan");
            }

            Ok(Xhci {
                voff,
                op,
                rt,
                db,
                ports,
                ctxs,
                dcbaa: dcbaa_phys + voff,
                cmd: cmd_ring,
                evt_virt: evt_phys + voff,
                evt_phys,
                evt_deq: 0,
                evt_ccs: true,
                buf_virt: buf_phys + voff,
                buf_phys,
                aux_virt: aux_phys + voff,
                aux_phys,
                tag: 1,
                stash: Vec::new(),
                slots: Vec::new(),
            })
        }
    }

    pub fn ports(&self) -> u32 {
        self.ports
    }

    pub fn buf(&self) -> (u64, u64) {
        (self.buf_virt, self.buf_phys)
    }

    pub fn aux(&self) -> (u64, u64) {
        (self.aux_virt, self.aux_phys)
    }

    pub fn next_tag(&mut self) -> u32 {
        self.tag = self.tag.wrapping_add(1);
        self.tag
    }

    pub fn read_buf(&self, off: usize, out: &mut [u8]) {
        unsafe { core::ptr::copy_nonoverlapping((self.buf_virt + off as u64) as *const u8, out.as_mut_ptr(), out.len()) };
    }

    pub fn write_buf(&self, off: usize, data: &[u8]) {
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), (self.buf_virt + off as u64) as *mut u8, data.len()) };
    }

    fn ring_db(&self, target: u32, val: u32) {
        unsafe { w32(self.db + 4 * target as u64, val) };
    }

    // ---------- event ring ----------

    fn next_event(&mut self) -> Option<[u32; 4]> {
        unsafe {
            let p = (self.evt_virt + (self.evt_deq * 16) as u64) as *const u32;
            let d3 = read_volatile(p.add(3));
            if (d3 & 1) != self.evt_ccs as u32 {
                return None;
            }
            fence(Ordering::SeqCst);
            let ev = [read_volatile(p), read_volatile(p.add(1)), read_volatile(p.add(2)), d3];
            self.evt_deq += 1;
            if self.evt_deq == RING_TRBS {
                self.evt_deq = 0;
                self.evt_ccs = !self.evt_ccs;
            }
            let erdp = self.evt_phys + (self.evt_deq * 16) as u64;
            w64(self.rt + 0x20 + 0x18, erdp | (1 << 3)); // EHB
            Some(ev)
        }
    }

    fn wait_event(&mut self, ms: u64, pred: impl Fn(&[u32; 4]) -> bool) -> Option<[u32; 4]> {
        let t0 = timer::ticks();
        let limit = (ms * timer::HZ / 1000).max(1) + 1;
        loop {
            while let Some(ev) = self.next_event() {
                if pred(&ev) {
                    return Some(ev);
                }
                // Simpan transfer event milik endpoint lain (HID) supaya tidak hilang
                if (ev[3] >> 10) & 0x3F == 32 && self.stash.len() < 64 {
                    self.stash.push(ev);
                }
            }
            if timer::ticks().wrapping_sub(t0) > limit {
                return None;
            }
            core::hint::spin_loop();
        }
    }

    /// Kirim satu command TRB. Mengembalikan (completion code, slot id).
    fn command(&mut self, trb: [u32; 4]) -> Result<(u8, u8), &'static str> {
        let phys = self.cmd.push(trb);
        self.ring_db(0, 0);
        let ev = self
            .wait_event(3000, |e| (e[3] >> 10) & 0x3F == 33 && ((e[1] as u64) << 32 | e[0] as u64) == phys)
            .ok_or("timeout perintah xHCI")?;
        Ok(((ev[2] >> 24) as u8, (ev[3] >> 24) as u8))
    }

    // ---------- port ----------

    fn portsc(&self, n: u32) -> u64 {
        self.op + 0x400 + (n as u64 - 1) * 0x10
    }

    pub fn port_connected(&self, n: u32) -> bool {
        unsafe { r32(self.portsc(n)) & 1 != 0 }
    }

    /// Reset port; mengembalikan kecepatan (1=FS, 2=LS, 3=HS, 4=SS, 5=SSP).
    pub fn reset_port(&mut self, n: u32) -> Result<u32, &'static str> {
        let ps = self.portsc(n);
        unsafe {
            let v = r32(ps);
            if v & (1 << 9) == 0 {
                w32(ps, (v & !RW1C) | (1 << 9)); // nyalakan daya port
                timer::sleep_ms(30);
            }
            let v = r32(ps);
            w32(ps, (v & !RW1C) | (1 << 4)); // PR: reset port
            if !wait(1000, || r32(ps) & (1 << 21) != 0) {
                return Err("reset port timeout");
            }
            timer::sleep_ms(30);
            let v = r32(ps);
            w32(ps, (v & !RW1C) | CHANGE_BITS); // hapus semua bit perubahan
            let v = r32(ps);
            if v & 2 == 0 {
                return Err("port tidak aktif setelah reset");
            }
            Ok((v >> 10) & 0xF)
        }
    }

    // ---------- slot + context ----------

    unsafe fn ctx(&self, in_virt: u64, index: u64, dword: u64, v: u32) {
        w32(in_virt + index * self.ctxs + dword * 4, v);
    }

    /// Enable Slot + Address Device. Mengembalikan indeks slot di `self.slots`.
    pub fn setup_device(&mut self, port: u32, speed: u32) -> Result<usize, &'static str> {
        let (code, sid) = self.command([0, 0, 0, 9 << 10])?; // Enable Slot
        if code != 1 || sid == 0 {
            return Err("Enable Slot gagal");
        }
        let dev_phys = memory::alloc_frame().ok_or("memori habis")?;
        let in_phys = memory::alloc_frame().ok_or("memori habis")?;
        let in_virt = in_phys + self.voff;
        let ep0 = Ring::new(self.voff).ok_or("memori habis")?;
        unsafe { write_volatile((self.dcbaa + sid as u64 * 8) as *mut u64, dev_phys) };

        let mps: u16 = match speed {
            2 => 8,   // LS
            1 => 64,  // FS (dikoreksi nanti dari descriptor)
            3 => 64,  // HS
            _ => 512, // SS
        };
        unsafe {
            self.ctx(in_virt, 0, 1, 0b11); // add flags: slot context + EP0
            self.ctx(in_virt, 1, 0, (speed << 20) | (1 << 27)); // slot: speed, context entries = 1
            self.ctx(in_virt, 1, 1, port << 16); // slot: root hub port
            self.ctx(in_virt, 2, 1, (3 << 1) | (4 << 3) | ((mps as u32) << 16)); // EP0: CErr=3, control
            let deq = ep0.phys | 1; // DCS = 1
            self.ctx(in_virt, 2, 2, deq as u32);
            self.ctx(in_virt, 2, 3, (deq >> 32) as u32);
            self.ctx(in_virt, 2, 4, 8); // rata-rata panjang TRB
        }
        let (code, _) = self.command([in_phys as u32, (in_phys >> 32) as u32, 0, (11 << 10) | ((sid as u32) << 24)])?;
        if code != 1 {
            return Err("Address Device gagal");
        }
        self.slots.push(Slot {
            id: sid,
            in_virt,
            in_phys,
            ep0,
            mps0: mps,
            speed,
            bin: None,
            bout: None,
            dci_in: 0,
            dci_out: 0,
            max_dci: 1,
            ints: Vec::new(),
        });
        Ok(self.slots.len() - 1)
    }

    /// Koreksi max packet size EP0 (Evaluate Context).
    pub fn update_ep0_mps(&mut self, si: usize, mps: u16) -> Result<(), &'static str> {
        let (in_virt, in_phys, sid) = {
            let s = &self.slots[si];
            (s.in_virt, s.in_phys, s.id)
        };
        unsafe {
            self.ctx(in_virt, 0, 1, 0b10); // hanya EP0
            self.ctx(in_virt, 2, 1, (3 << 1) | (4 << 3) | ((mps as u32) << 16));
        }
        let (code, _) = self.command([in_phys as u32, (in_phys >> 32) as u32, 0, (13 << 10) | ((sid as u32) << 24)])?;
        if code != 1 {
            return Err("Evaluate Context gagal");
        }
        self.slots[si].mps0 = mps;
        Ok(())
    }

    /// Pasang endpoint bulk IN dan OUT (alamat endpoint USB, mis. 0x81 dan 0x02).
    pub fn configure_bulk(&mut self, si: usize, ep_in: (u8, u16), ep_out: (u8, u16)) -> Result<(), &'static str> {
        self.configure_eps(
            si,
            &[
                EpCfg { addr: ep_in.0, kind: EpKind::Bulk, mps: ep_in.1, interval: 0 },
                EpCfg { addr: ep_out.0, kind: EpKind::Bulk, mps: ep_out.1, interval: 0 },
            ],
        )
    }

    /// Pasang beberapa endpoint sekaligus (bulk dan/atau interrupt) lewat Configure Endpoint.
    pub fn configure_eps(&mut self, si: usize, list: &[EpCfg]) -> Result<(), &'static str> {
        let (in_virt, in_phys, sid, speed, old_max) = {
            let s = &self.slots[si];
            (s.in_virt, s.in_phys, s.id, s.speed, s.max_dci as u32)
        };
        let mut rings: Vec<(u8, EpKind, Ring)> = Vec::new();
        let mut flags = 1u32; // slot context
        let mut max_dci = old_max;
        for c in list {
            let is_in = c.addr & 0x80 != 0;
            let dci = (c.addr & 0x0F) * 2 + is_in as u8;
            let ring = Ring::new(self.voff).ok_or("memori habis")?;
            let (ty, interval): (u32, u32) = match c.kind {
                EpKind::Bulk => (if is_in { 6 } else { 2 }, 0),
                EpKind::Interrupt => (if is_in { 7 } else { 3 }, interval_exp(speed, c.interval)),
            };
            let idx = dci as u64 + 1; // endpoint context DCI d ada di indeks d + 1
            let deq = ring.phys | 1;
            let avg = if c.kind == EpKind::Bulk { 1024 } else { c.mps as u32 | ((c.mps as u32) << 16) };
            unsafe {
                self.ctx(in_virt, idx, 0, interval << 16);
                self.ctx(in_virt, idx, 1, (3 << 1) | (ty << 3) | ((c.mps as u32) << 16));
                self.ctx(in_virt, idx, 2, deq as u32);
                self.ctx(in_virt, idx, 3, (deq >> 32) as u32);
                self.ctx(in_virt, idx, 4, avg);
            }
            flags |= 1 << dci;
            max_dci = max_dci.max(dci as u32);
            rings.push((dci, c.kind, ring));
        }
        unsafe {
            self.ctx(in_virt, 0, 0, 0); // drop flags
            self.ctx(in_virt, 0, 1, flags);
            self.ctx(in_virt, 1, 0, (speed << 20) | (max_dci << 27));
        }
        let (code, _) = self.command([in_phys as u32, (in_phys >> 32) as u32, 0, (12 << 10) | ((sid as u32) << 24)])?;
        if code != 1 {
            return Err("Configure Endpoint gagal");
        }
        let s = &mut self.slots[si];
        s.max_dci = max_dci as u8;
        for (dci, kind, ring) in rings {
            match (kind, dci & 1 == 1) {
                (EpKind::Bulk, true) => {
                    s.bin = Some(ring);
                    s.dci_in = dci;
                }
                (EpKind::Bulk, false) => {
                    s.bout = Some(ring);
                    s.dci_out = dci;
                }
                (EpKind::Interrupt, _) => s.ints.push((dci, ring)),
            }
        }
        Ok(())
    }

    /// Antrekan satu TRB di endpoint interrupt (menerima satu laporan HID).
    pub fn queue_interrupt(&mut self, si: usize, dci: u8, phys: u64, len: u32) -> Result<(), &'static str> {
        let sid = self.slots[si].id;
        let idx = self.slots[si].ints.iter().position(|e| e.0 == dci).ok_or("endpoint interrupt belum dikonfigurasi")?;
        self.slots[si].ints[idx].1.push([phys as u32, (phys >> 32) as u32, len, (1 << 10) | (1 << 5) | (1 << 2)]); // Normal + IOC + ISP
        self.ring_db(sid as u32, dci as u32);
        Ok(())
    }

    /// Ambil semua transfer event yang tertunda (tanpa menunggu).
    pub fn poll_events(&mut self) -> Vec<[u32; 4]> {
        let mut out = core::mem::take(&mut self.stash);
        while let Some(ev) = self.next_event() {
            if (ev[3] >> 10) & 0x3F == 32 {
                out.push(ev);
            }
        }
        out
    }

    fn ring_state(&self, si: usize, dci: u8) -> Option<(u64, bool)> {
        let s = &self.slots[si];
        let r = if dci == 1 {
            Some(&s.ep0)
        } else if dci == s.dci_in && s.bin.is_some() {
            s.bin.as_ref()
        } else if dci == s.dci_out && s.bout.is_some() {
            s.bout.as_ref()
        } else {
            s.ints.iter().find(|e| e.0 == dci).map(|e| &e.1)
        };
        r.map(|r| (r.phys + (r.enq * 16) as u64, r.pcs))
    }

    /// Pulihkan endpoint yang STALL: Reset Endpoint + Set TR Dequeue Pointer.
    pub fn reset_stalled(&mut self, si: usize, dci: u8) {
        let sid = self.slots[si].id as u32;
        let _ = self.command([0, 0, 0, (14 << 10) | ((dci as u32) << 16) | (sid << 24)]);
        if let Some((deq, dcs)) = self.ring_state(si, dci) {
            let _ = self.command([
                deq as u32 | dcs as u32,
                (deq >> 32) as u32,
                0,
                (16 << 10) | ((dci as u32) << 16) | (sid << 24),
            ]);
        }
    }

    // ---------- transfer ----------

    fn wait_transfer(&mut self, sid: u8, dci: u8) -> Result<u32, &'static str> {
        let ev = self
            .wait_event(5000, move |e| {
                (e[3] >> 10) & 0x3F == 32 && (e[3] >> 24) as u8 == sid && ((e[3] >> 16) & 0x1F) as u8 == dci
            })
            .ok_or("timeout transfer USB")?;
        let code = (ev[2] >> 24) as u8;
        if code == 1 || code == 13 {
            Ok(ev[2] & 0xFF_FFFF) // sisa byte yang tidak terkirim
        } else {
            Err(code_msg(code))
        }
    }

    /// Control transfer di EP0. Data memakai bounce buffer (isi lebih dulu lewat `write_buf`
    /// untuk arah OUT; baca hasilnya lewat `read_buf` untuk arah IN).
    pub fn control(&mut self, si: usize, req_type: u8, req: u8, value: u16, index: u16, len: u16) -> Result<(), &'static str> {
        let in_dir = req_type & 0x80 != 0;
        let setup: u64 = req_type as u64 | (req as u64) << 8 | (value as u64) << 16 | (index as u64) << 32 | (len as u64) << 48;
        let trt: u32 = if len == 0 { 0 } else if in_dir { 3 } else { 2 };
        let (bp, sid) = (self.buf_phys, self.slots[si].id);
        {
            let ring = &mut self.slots[si].ep0;
            ring.push([setup as u32, (setup >> 32) as u32, 8, (2 << 10) | (1 << 6) | (trt << 16)]); // Setup (IDT)
            if len > 0 {
                ring.push([bp as u32, (bp >> 32) as u32, len as u32, (3 << 10) | ((in_dir as u32) << 16)]); // Data
            }
            let status_in = len == 0 || !in_dir;
            ring.push([0, 0, 0, (4 << 10) | ((status_in as u32) << 16) | (1 << 5)]); // Status + IOC
        }
        self.ring_db(sid as u32, 1);
        match self.wait_transfer(sid, 1) {
            Ok(_) => Ok(()),
            Err(e) => {
                if e == STALL_MSG {
                    self.reset_stalled(si, 1);
                }
                Err(e)
            }
        }
    }

    /// Transfer bulk satu TRB. Mengembalikan sisa byte yang tidak ditransfer.
    pub fn bulk(&mut self, si: usize, inbound: bool, phys: u64, len: u32) -> Result<u32, &'static str> {
        let sid = self.slots[si].id;
        let dci = if inbound { self.slots[si].dci_in } else { self.slots[si].dci_out };
        {
            let s = &mut self.slots[si];
            let ring = if inbound { s.bin.as_mut() } else { s.bout.as_mut() }.ok_or("endpoint belum dikonfigurasi")?;
            ring.push([phys as u32, (phys >> 32) as u32, len, (1 << 10) | (1 << 5)]); // Normal + IOC
        }
        self.ring_db(sid as u32, dci as u32);
        match self.wait_transfer(sid, dci) {
            Ok(r) => Ok(r),
            Err(e) => {
                if e == STALL_MSG {
                    self.reset_stalled(si, dci);
                }
                Err(e)
            }
        }
    }
}
