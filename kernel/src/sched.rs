//! Penjadwal tugas KOOPERATIF: tiap tugas punya stack sendiri, dan pergantian tugas terjadi
//! hanya di titik yang disengaja (`yield_now`, `sleep_ms`, `idle`). Tugas yang berjalan lama
//! wajib sesekali memanggil `sleep_ms`/`yield_now` dan memeriksa `cancelled()`.
//!
//! Aturan keselamatan: JANGAN memanggil `yield_now`/`sleep_ms` sambil memegang lock spin
//! (FS, DISK, dst.): tugas lain yang menunggu lock itu akan berputar selamanya (deadlock).
//!
//! Output `print!` sebuah tugas bisa "ditangkap" ke buffer tugas itu (`capture_enable`),
//! dipakai jendela Terminal supaya beberapa terminal bisa berjalan bersamaan.

use crate::timer;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

const STACK_SIZE: usize = 128 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Ready,
    Sleeping(u64), // tick saat boleh bangun
    Done,
}

struct Task {
    id: u32,
    name: String,
    state: State,
    rsp: u64,
    _stack: Vec<u8>,
    entry: Option<Box<dyn FnOnce() + Send>>,
    cap: Option<String>,    // output yang ditangkap
    cancel: bool,
    owned: bool,            // ada pemilik yang akan memanggil `release`
    result: Option<String>, // hasil akhir yang dititipkan tugas
}

struct Sched {
    tasks: Vec<Box<Task>>,
    cur: u32,
    next_id: u32,
}

static SCHED: Mutex<Sched> = Mutex::new(Sched { tasks: Vec::new(), cur: 0, next_id: 1 });
/// Saat kernel panic: semua output harus ke layar, jangan ke buffer tugas.
static PANICKING: AtomicBool = AtomicBool::new(false);

impl Sched {
    fn idx(&self, id: u32) -> Option<usize> {
        self.tasks.iter().position(|t| t.id == id)
    }
    fn cur_task(&mut self) -> Option<&mut Task> {
        let cur = self.cur;
        self.tasks.iter_mut().find(|t| t.id == cur).map(|b| &mut **b)
    }
}

core::arch::global_asm!(
    r#"
    .global macca_switch
macca_switch:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
"#
);

extern "C" {
    /// Simpan konteks sekarang (rsp ke `*old`), pindah ke stack `new`.
    fn macca_switch(old: *mut u64, new: u64);
}

/// Daftarkan konteks boot sebagai tugas 0 ("kernel"). Panggil sekali setelah heap aktif.
pub fn init() {
    let mut s = SCHED.lock();
    if s.tasks.is_empty() {
        s.tasks.push(Box::new(Task {
            id: 0,
            name: String::from("kernel"),
            state: State::Ready,
            rsp: 0,
            _stack: Vec::new(),
            entry: None,
            cap: None,
            cancel: false,
            owned: false,
            result: None,
        }));
        s.cur = 0;
    }
}

extern "C" fn task_main() -> ! {
    // Konteks baru mulai dari dalam `without_interrupts` milik pemanggil `yield_now`
    x86_64::instructions::interrupts::enable();
    let f = without_interrupts(|| SCHED.lock().cur_task().and_then(|t| t.entry.take()));
    if let Some(f) = f {
        f();
    }
    exit()
}

fn spawn_inner(name: &str, f: Box<dyn FnOnce() + Send>, owned: bool) -> u32 {
    let mut stack = vec![0u8; STACK_SIZE];
    let top = ((stack.as_mut_ptr() as usize + STACK_SIZE) & !0xF) as u64;
    let rsp = top - 64;
    // Isi awal stack: 6 register (nol), alamat `task_main` sebagai return address, penampung 0
    unsafe {
        let p = rsp as *mut u64;
        for i in 0..6 {
            p.add(i).write(0);
        }
        p.add(6).write(task_main as usize as u64);
        p.add(7).write(0);
    }
    without_interrupts(|| {
        let mut s = SCHED.lock();
        let id = s.next_id;
        s.next_id += 1;
        s.tasks.push(Box::new(Task {
            id,
            name: String::from(name),
            state: State::Ready,
            rsp,
            _stack: stack,
            entry: Some(f),
            cap: None,
            cancel: false,
            owned,
            result: None,
        }));
        id
    })
}

/// Buat tugas latar belakang tanpa pemilik (dibersihkan otomatis saat selesai).
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> u32 {
    spawn_inner(name, Box::new(f), false)
}

/// Buat tugas yang punya pemilik: pemilik harus memanggil `release` setelah selesai.
pub fn spawn_owned(name: &str, f: impl FnOnce() + Send + 'static) -> u32 {
    spawn_inner(name, Box::new(f), true)
}

/// Serahkan CPU ke tugas lain yang siap (kalau ada), lalu lanjut saat giliran kembali.
pub fn yield_now() {
    without_interrupts(|| {
        let (old, new) = {
            let mut s = SCHED.lock();
            let cur = s.cur;
            s.tasks.retain(|t| !(t.state == State::Done && !t.owned && t.id != cur));
            let n = s.tasks.len();
            let Some(ci) = s.idx(cur) else { return };
            let now = timer::ticks();
            let mut pick = None;
            for step in 1..n {
                let i = (ci + step) % n;
                let ok = match s.tasks[i].state {
                    State::Ready => true,
                    State::Sleeping(until) => now >= until,
                    State::Done => false,
                };
                if ok {
                    pick = Some(i);
                    break;
                }
            }
            let Some(ni) = pick else { return };
            s.tasks[ni].state = State::Ready;
            let new = s.tasks[ni].rsp;
            s.cur = s.tasks[ni].id;
            let old = &mut s.tasks[ci].rsp as *mut u64;
            (old, new)
        };
        unsafe { macca_switch(old, new) };
    });
}

fn has_ready_others() -> bool {
    let s = SCHED.lock();
    let (cur, now) = (s.cur, timer::ticks());
    s.tasks.iter().any(|t| {
        t.id != cur
            && match t.state {
                State::Ready => true,
                State::Sleeping(u) => now >= u,
                State::Done => false,
            }
    })
}

/// Dipakai loop utama (shell/GUI) sebagai pengganti `hlt`: beri giliran ke tugas lain kalau ada,
/// kalau tidak, tidur sampai interrupt berikutnya.
pub fn idle() {
    if has_ready_others() {
        yield_now();
    } else {
        x86_64::instructions::hlt();
    }
}

pub fn current_id() -> u32 {
    if PANICKING.load(Ordering::Relaxed) {
        return 0;
    }
    SCHED.lock().cur
}

pub fn cancelled() -> bool {
    SCHED.lock().cur_task().map_or(false, |t| t.cancel)
}

/// Tidur `ms` milidetik tanpa menahan CPU: tugas lain tetap berjalan. Selesai lebih awal kalau dibatalkan.
pub fn sleep_ms(ms: u64) {
    let until = timer::ticks() + (ms * timer::HZ / 1000).max(1);
    let main = current_id() == 0;
    loop {
        if cancelled() || timer::ticks() >= until {
            return;
        }
        if main {
            yield_now();
            x86_64::instructions::hlt();
        } else {
            if let Some(t) = SCHED.lock().cur_task() {
                t.state = State::Sleeping(until);
            }
            yield_now();
        }
    }
}

/// Akhiri tugas yang sedang berjalan.
pub fn exit() -> ! {
    without_interrupts(|| {
        if let Some(t) = SCHED.lock().cur_task() {
            t.state = State::Done;
        }
    });
    loop {
        yield_now();
        x86_64::instructions::hlt();
    }
}

/// Minta tugas berhenti (kooperatif: tugas harus memeriksa `cancelled()`). Tugas 0 tidak bisa dibunuh.
pub fn kill(id: u32) -> bool {
    if id == 0 {
        return false;
    }
    let mut s = SCHED.lock();
    match s.tasks.iter_mut().find(|t| t.id == id) {
        Some(t) => {
            t.cancel = true;
            if let State::Sleeping(_) = t.state {
                t.state = State::Ready;
            }
            true
        }
        None => false,
    }
}

/// Lepas kepemilikan: tugas akan dibersihkan otomatis begitu selesai.
pub fn detach(id: u32) {
    if let Some(t) = SCHED.lock().tasks.iter_mut().find(|t| t.id == id) {
        t.owned = false;
    }
}

/// Hapus tugas yang sudah selesai (dipanggil pemiliknya).
pub fn release(id: u32) {
    let mut s = SCHED.lock();
    s.tasks.retain(|t| !(t.id == id && t.state == State::Done));
}

pub struct TaskInfo {
    pub id: u32,
    pub name: String,
    pub state: &'static str,
}

pub fn list() -> Vec<TaskInfo> {
    let s = SCHED.lock();
    let (cur, now) = (s.cur, timer::ticks());
    s.tasks
        .iter()
        .map(|t| TaskInfo {
            id: t.id,
            name: t.name.clone(),
            state: if t.id == cur {
                "berjalan"
            } else {
                match t.state {
                    State::Ready => "siap",
                    State::Sleeping(u) if now >= u => "siap",
                    State::Sleeping(_) => "tidur",
                    State::Done => "selesai",
                }
            },
        })
        .collect()
}

// ---------- output yang ditangkap per tugas ----------

/// Mulai menangkap output `print!` tugas yang sedang berjalan.
pub fn capture_enable() {
    if let Some(t) = SCHED.lock().cur_task() {
        t.cap = Some(String::new());
    }
}

/// Dipanggil `print!`: kalau tugas sekarang menangkap output, tambahkan ke buffernya.
pub fn capture_append(args: fmt::Arguments) -> bool {
    if PANICKING.load(Ordering::Relaxed) {
        return false;
    }
    let mut s = SCHED.lock();
    match s.cur_task().and_then(|t| t.cap.as_mut()) {
        Some(c) => {
            let _ = c.write_fmt(args);
            true
        }
        None => false,
    }
}

pub fn capturing() -> bool {
    !PANICKING.load(Ordering::Relaxed) && SCHED.lock().cur_task().map_or(false, |t| t.cap.is_some())
}

/// Titipkan hasil akhir (mis. folder aktif Terminal) untuk diambil pemilik lewat `drain`.
pub fn set_result(r: String) {
    if let Some(t) = SCHED.lock().cur_task() {
        t.result = Some(r);
    }
}

/// Ambil output baru milik tugas `id`: (output, sudah selesai?, hasil akhir kalau selesai).
pub fn drain(id: u32) -> Option<(String, bool, Option<String>)> {
    let mut s = SCHED.lock();
    let t = s.tasks.iter_mut().find(|t| t.id == id)?;
    let out = t.cap.as_mut().map(core::mem::take).unwrap_or_default();
    let done = t.state == State::Done;
    let res = if done { t.result.take() } else { None };
    Some((out, done, res))
}

/// Dipanggil panic handler / exception handler: buka lock dan arahkan semua output ke layar.
pub unsafe fn force_unlock() {
    PANICKING.store(true, Ordering::Relaxed);
    SCHED.force_unlock();
}
