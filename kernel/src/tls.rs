//! Klien TLS 1.2/1.3 untuk `https://`, memakai rustls (API "unbuffered", tanpa std).
//! Sertifikat SELALU diverifikasi terhadap akar Mozilla (webpki-roots).
//! Penyedia kriptografinya (rustls-rustcrypto) masih alpha: jangan untuk data penting.

use crate::net::{self, TcpRead};
use crate::{rtc, sched, timer};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use rustls::client::UnbufferedClientConnection;
use rustls::pki_types::{ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{AppDataRecord, ConnectionState, EncodeError, UnbufferedStatus};
use rustls::{ClientConfig, RootCertStore};

/// Waktu dari RTC, dianggap UTC (bawaan QEMU). Dipakai memeriksa masa berlaku sertifikat.
#[derive(Debug)]
struct Clock;

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        let d = rtc::now();
        // jumlah hari sejak 1970-01-01 (algoritma days_from_civil)
        let y = d.year as u64 - u64::from(d.month <= 2);
        let m = (d.month as u64 + 9) % 12;
        let doy = (153 * m + 2) / 5 + d.day as u64 - 1;
        let yoe = y % 400;
        let days = y / 400 * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
        let secs = days * 86400 + d.hour as u64 * 3600 + d.minute as u64 * 60 + d.second as u64;
        Some(UnixTime::since_unix_epoch(Duration::from_secs(secs)))
    }
}

fn has_rdrand() -> bool {
    // CPUID daun 1, ECX bit 30
    unsafe { core::arch::x86_64::__cpuid(1) }.ecx & (1 << 30) != 0
}

pub struct Tls {
    id: u32,
    conn: UnbufferedClientConnection,
    incoming: Vec<u8>, // byte TLS dari server yang belum diproses
    outgoing: Vec<u8>, // byte TLS yang menunggu dikirim
    plain: Vec<u8>,    // data terdekripsi yang belum diambil
    ready: bool,       // handshake selesai
    closed: bool,      // server mengirim close_notify
}

enum Step {
    Progress,
    NeedRead,
}

impl Tls {
    /// Handshake di atas koneksi TCP `id` yang sudah tersambung.
    pub fn connect(id: u32, host: &str) -> Result<Self, String> {
        if !has_rdrand() {
            return Err(String::from("HTTPS butuh CPU dengan RDRAND (QEMU: -cpu qemu64,+rdrand)"));
        }
        let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let config = ClientConfig::builder_with_details(Arc::new(rustls_rustcrypto::provider()), Arc::new(Clock))
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS: {}", e))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(String::from(host)).map_err(|_| String::from("nama host tidak valid"))?;
        let conn = UnbufferedClientConnection::new(Arc::new(config), name).map_err(|e| format!("TLS: {}", e))?;
        let mut t = Tls { id, conn, incoming: Vec::new(), outgoing: Vec::new(), plain: Vec::new(), ready: false, closed: false };

        let start = timer::ticks();
        while !t.ready {
            if let (Step::NeedRead, false) = (t.step(&mut None)?, t.ready) {
                match net::tcp_read(t.id, &mut t.incoming, 8000) {
                    TcpRead::Data => {}
                    _ => return Err(String::from("TLS: server memutus koneksi atau tidak menjawab saat handshake")),
                }
            }
            if sched::cancelled() || timer::ticks().wrapping_sub(start) > 3000 {
                return Err(String::from("TLS: handshake dibatalkan atau terlalu lama"));
            }
        }
        Ok(t)
    }

    /// Jalankan satu langkah mesin status. `app` = data yang mau dikirim; jadi `None` setelah terkirim.
    fn step(&mut self, app: &mut Option<&[u8]>) -> Result<Step, String> {
        let UnbufferedStatus { mut discard, state } = self.conn.process_tls_records(&mut self.incoming);
        let mut next = Step::Progress;
        match state.map_err(|e| format!("TLS: {}", e))? {
            ConnectionState::EncodeTlsData(mut e) => {
                let old = self.outgoing.len();
                let mut size = 4096;
                loop {
                    self.outgoing.resize(old + size, 0);
                    match e.encode(&mut self.outgoing[old..]) {
                        Ok(n) => {
                            self.outgoing.truncate(old + n);
                            break;
                        }
                        Err(EncodeError::InsufficientSize(s)) => size = s.required_size,
                        Err(e) => return Err(format!("TLS: {}", e)),
                    }
                }
            }
            ConnectionState::TransmitTlsData(t) => {
                net::tcp_write(self.id, &self.outgoing).map_err(String::from)?;
                self.outgoing.clear();
                t.done();
            }
            ConnectionState::BlockedHandshake => next = Step::NeedRead,
            ConnectionState::WriteTraffic(mut w) => {
                self.ready = true;
                match app.take() {
                    Some(data) => {
                        let mut out = vec![0u8; data.len() + data.len() / 16000 * 64 + 256];
                        let n = w.encrypt(data, &mut out).map_err(|e| format!("TLS: {}", e))?;
                        net::tcp_write(self.id, &out[..n]).map_err(String::from)?;
                    }
                    None => next = Step::NeedRead,
                }
            }
            ConnectionState::ReadTraffic(mut r) => {
                while let Some(record) = r.next_record() {
                    let AppDataRecord { discard: used, payload } = record.map_err(|e| format!("TLS: {}", e))?;
                    self.plain.extend_from_slice(payload);
                    discard += used;
                }
            }
            ConnectionState::PeerClosed | ConnectionState::Closed => self.closed = true,
            _ => return Err(String::from("TLS: status tidak dikenal")),
        }
        self.incoming.drain(..discard);
        // Ada record yang baru habis diproses: coba lagi dulu sebelum menunggu jaringan
        if discard > 0 {
            next = Step::Progress;
        }
        Ok(next)
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let mut pending = Some(data);
        while pending.is_some() {
            if self.closed {
                return Err(String::from("TLS: koneksi sudah ditutup server"));
            }
            if let Step::NeedRead = self.step(&mut pending)? {
                if !matches!(net::tcp_read(self.id, &mut self.incoming, 8000), TcpRead::Data) {
                    return Err(String::from("TLS: koneksi terputus saat mengirim"));
                }
            }
        }
        Ok(())
    }

    /// Sama seperti `net::tcp_read`, tetapi mengisi `out` dengan data terdekripsi.
    pub fn read(&mut self, out: &mut Vec<u8>, timeout_ms: u64) -> TcpRead {
        loop {
            if !self.plain.is_empty() {
                out.append(&mut self.plain);
                return TcpRead::Data;
            }
            if self.closed {
                return TcpRead::Eof;
            }
            match self.step(&mut None) {
                Ok(Step::Progress) => continue,
                Ok(Step::NeedRead) => {}
                Err(_) => return TcpRead::Error("TLS: data dari server rusak"),
            }
            match net::tcp_read(self.id, &mut self.incoming, timeout_ms) {
                TcpRead::Data => {}
                // TCP putus tanpa close_notify: datanya bisa saja terpotong
                TcpRead::Eof => return TcpRead::Error("TLS: koneksi terputus"),
                other => return other,
            }
        }
    }
}
