use crate::allocator::ALLOCATOR;
use crate::fs::{join, resolve, FsError, Kind, RamFs, FS, MAX_TOTAL};
use crate::{console, editor, gui, input, mouse, mousetest, power, rtc, splash, timer};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

fn prompt(cwd: &str) {
    console::set_color(console::MINT);
    print!("maccaos:{}> ", cwd);
    console::reset_color();
}

/// Ganti isi baris yang sedang diketik (hapus di layar, tulis yang baru).
fn replace_line(line: &mut String, new: &str) {
    for _ in 0..line.len() {
        console::backspace();
    }
    line.clear();
    line.push_str(new);
    print!("{}", new);
}

/// Ambil sisa baris setelah `words` kata pertama (spasi di dalam teks tetap utuh).
fn args_after(line: &str, words: usize) -> &str {
    let mut s = line.trim_start();
    for _ in 0..words {
        match s.find(char::is_whitespace) {
            Some(i) => s = s[i..].trim_start(),
            None => return "",
        }
    }
    s
}

fn report(r: Result<(), FsError>) {
    if let Err(e) = r {
        console::set_color(console::RED);
        println!("error: {}", e.msg());
        console::reset_color();
    }
}

/// Resolve argumen path terhadap folder aktif; cetak error kalau tidak valid.
fn path_of(cwd: &str, arg: &str) -> Option<String> {
    match resolve(cwd, arg) {
        Ok(p) => Some(p),
        Err(e) => {
            report(Err(e));
            None
        }
    }
}

fn color_by_name(name: &str) -> Option<console::Rgb> {
    Some(match name {
        "mint" => console::MINT,
        "putih" | "reset" => console::WHITE,
        "merah" => console::RED,
        "abu" => console::GRAY,
        "kuning" => (240, 220, 120),
        "biru" => (120, 170, 240),
        "ungu" => (190, 140, 240),
        "oranye" => (240, 160, 90),
        _ => return None,
    })
}

fn tree(fs: &RamFs, path: &str, prefix: &str) {
    let Ok(entries) = fs.list(path) else { return };
    let n = entries.len();
    for (i, e) in entries.iter().enumerate() {
        let last = i + 1 == n;
        print!("{}{}", prefix, if last { "`-- " } else { "|-- " });
        if e.is_dir {
            console::set_color(console::MINT);
            println!("{}/", e.name);
            console::reset_color();
            let next = format!("{}{}", prefix, if last { "    " } else { "|   " });
            tree(fs, &join(path, &e.name), &next);
        } else {
            println!("{}", e.name);
        }
    }
}

pub fn run(ram_mib: u64) -> ! {
    let mut line = String::new();
    let mut history: Vec<String> = Vec::new();
    let mut cursor = 0usize; // == history.len() artinya baris baru
    let mut cwd = String::from("/");

    prompt(&cwd);

    loop {
        match input::pop() {
            Some('\n') => {
                println!();
                let cmd = line.trim().to_string();
                if !cmd.is_empty() && history.last() != Some(&cmd) {
                    history.push(cmd.clone());
                }
                cursor = history.len();
                line.clear();
                if cmd.split_whitespace().next() == Some("gui") {
                    // GUI memakai FS sendiri: jangan menahan lock-nya di sini
                    gui::launch(ram_mib);
                } else {
                    let mut fs = FS.lock();
                    execute(&cmd, ram_mib, &history, &mut fs, &mut cwd);
                }
                prompt(&cwd);
            }
            Some('\u{8}') => {
                if line.pop().is_some() {
                    console::backspace();
                }
            }
            Some(input::UP) => {
                if cursor > 0 {
                    cursor -= 1;
                    replace_line(&mut line, &history[cursor]);
                }
            }
            Some(input::PGUP) => console::scroll_page(true),
            Some(input::PGDN) => console::scroll_page(false),
            Some(input::END) => console::scroll_bottom(),
            Some(input::DOWN) => {
                if cursor < history.len() {
                    cursor += 1;
                    let new = if cursor == history.len() { "" } else { history[cursor].as_str() };
                    replace_line(&mut line, new);
                }
            }
            Some(c) if c.is_ascii() && !c.is_control() => {
                if line.len() < 120 {
                    line.push(c);
                    print!("{}", c);
                }
            }
            Some(_) => {}
            None => x86_64::instructions::hlt(),
        }
    }
}

pub fn execute(line: &str, ram_mib: u64, history: &[String], fs: &mut RamFs, cwd: &mut String) {
    let mut parts = line.split_whitespace();
    let Some(cmd) = parts.next() else { return };
    let a = parts.next();
    let b = parts.next();

    match cmd {
        "help" => {
            println!("Sistem : help, clear, echo, uptime, mem, heap, history, panic, reboot, poweroff");
            println!("Tampil : logo, color <nama>, date [utc], mousetest, gui  (PgUp/PgDn = scrollback)");
            println!("Folder : pwd, cd [path], ls [path], mkdir <path>, tree [path]");
            println!("File   : cat, edit, touch, write, append, cp, mv, rm [-r], df");
        }
        "clear" => console::clear(),
        "echo" => println!("{}", args_after(line, 1)),
        "uptime" => {
            let t = timer::ticks() / timer::HZ;
            println!("Up {} menit {} detik", t / 60, t % 60);
        }
        "mem" => println!("RAM usable: {} MiB", ram_mib),
        "heap" => {
            let h = ALLOCATOR.lock();
            println!("Heap: {} KiB dipakai, {} KiB bebas", h.used() / 1024, h.free() / 1024);
        }
        "history" => {
            for (i, c) in history.iter().enumerate() {
                println!("{:>3}  {}", i + 1, c);
            }
        }

        // ----- tampilan -----
        "logo" => {
            console::with_framebuffer(|buf, info| splash::show_logo(buf, info));
            console::redraw(); // isi layar shell dipulihkan
            console::reset_color();
        }
        "mousetest" => {
            if mouse::available() {
                mousetest::run();
                console::redraw(); // isi layar shell dipulihkan
                console::reset_color();
            } else {
                println!("mouse PS/2 tidak terdeteksi");
            }
        }
        "color" => match a {
            Some(n) => match color_by_name(n) {
                Some(c) => console::set_theme(c),
                None => println!("warna tidak dikenal"),
            },
            None => println!("pakai: color <mint|putih|merah|abu|kuning|biru|ungu|oranye|reset>"),
        },
        "date" => {
            let mut t = rtc::now();
            let zone = if a == Some("utc") {
                "UTC"
            } else {
                t.add_hours(rtc::TZ_OFFSET);
                rtc::TZ_NAME
            };
            println!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {}",
                t.year, t.month, t.day, t.hour, t.minute, t.second, zone
            );
        }

        // ----- folder -----
        "pwd" => println!("{}", cwd),
        "cd" => {
            if let Some(p) = path_of(cwd, a.unwrap_or("/")) {
                match fs.kind(&p) {
                    Some(Kind::Dir) => *cwd = p,
                    Some(Kind::File) => report(Err(FsError::NotDir)),
                    None => report(Err(FsError::NotFound)),
                }
            }
        }
        "ls" => {
            if let Some(p) = path_of(cwd, a.unwrap_or(".")) {
                match fs.kind(&p) {
                    Some(Kind::File) => {
                        let size = fs.read(&p).map(|d| d.len()).unwrap_or(0);
                        println!("{:>7} B  {}", size, p);
                    }
                    Some(Kind::Dir) => match fs.list(&p) {
                        Ok(entries) => {
                            for e in &entries {
                                if e.is_dir {
                                    console::set_color(console::MINT);
                                    println!("{:>7}    {}/", "<dir>", e.name);
                                    console::reset_color();
                                } else {
                                    println!("{:>7} B  {}", e.size, e.name);
                                }
                            }
                            println!("{} item", entries.len());
                        }
                        Err(e) => report(Err(e)),
                    },
                    None => report(Err(FsError::NotFound)),
                }
            }
        }
        "mkdir" => match a {
            Some(n) => {
                if let Some(p) = path_of(cwd, n) {
                    report(fs.mkdir(&p));
                }
            }
            None => println!("pakai: mkdir <path>"),
        },
        "tree" => {
            if let Some(p) = path_of(cwd, a.unwrap_or(".")) {
                match fs.kind(&p) {
                    Some(Kind::Dir) => {
                        println!("{}", p);
                        tree(fs, &p, "");
                    }
                    Some(Kind::File) => println!("{}", p),
                    None => report(Err(FsError::NotFound)),
                }
            }
        }

        // ----- file -----
        "cat" => match a {
            Some(n) => {
                if let Some(p) = path_of(cwd, n) {
                    match fs.read(&p) {
                        Ok(data) => match core::str::from_utf8(data) {
                            Ok(s) => {
                                print!("{}", s);
                                if !s.ends_with('\n') {
                                    println!();
                                }
                            }
                            Err(_) => println!("(file biner, {} byte)", data.len()),
                        },
                        Err(e) => report(Err(e)),
                    }
                }
            }
            None => println!("pakai: cat <file>"),
        },
        "edit" => match a {
            Some(n) => {
                if let Some(p) = path_of(cwd, n) {
                    editor::run(fs, &p);
                }
            }
            None => println!("pakai: edit <file>"),
        },
        "touch" => match a {
            Some(n) => {
                if let Some(p) = path_of(cwd, n) {
                    report(fs.touch(&p));
                }
            }
            None => println!("pakai: touch <file>"),
        },
        "write" | "append" => match a {
            Some(n) => {
                if let Some(p) = path_of(cwd, n) {
                    // "\n" yang diketik dijadikan baris baru sungguhan
                    let mut text = args_after(line, 2).replace("\\n", "\n");
                    text.push('\n');
                    let r = if cmd == "write" {
                        fs.write(&p, text.as_bytes())
                    } else {
                        fs.append(&p, text.as_bytes())
                    };
                    report(r);
                }
            }
            None => println!("pakai: {} <file> <teks>", cmd),
        },
        "rm" => {
            let (recursive, target) = if a == Some("-r") { (true, b) } else { (false, a) };
            match target {
                Some(n) => {
                    if let Some(p) = path_of(cwd, n) {
                        report(fs.remove(&p, recursive));
                    }
                }
                None => println!("pakai: rm [-r] <path>"),
            }
        }
        "cp" => match (a, b) {
            (Some(x), Some(y)) => {
                if let (Some(px), Some(py)) = (path_of(cwd, x), path_of(cwd, y)) {
                    report(fs.copy(&px, &py));
                }
            }
            _ => println!("pakai: cp <asal> <tujuan|folder>"),
        },
        "mv" => match (a, b) {
            (Some(x), Some(y)) => {
                if let (Some(px), Some(py)) = (path_of(cwd, x), path_of(cwd, y)) {
                    report(fs.rename(&px, &py));
                }
            }
            _ => println!("pakai: mv <asal> <tujuan|folder>"),
        },
        "df" => println!(
            "RAM disk: {} / {} KiB dipakai, {} file, {} folder",
            fs.used() / 1024,
            MAX_TOTAL / 1024,
            fs.file_count(),
            fs.dir_count()
        ),

        "panic" => panic!("panic sengaja dari shell"),
        "poweroff" | "shutdown" => {
            println!("Mematikan sistem...");
            if !power::poweroff() {
                console::set_color(console::RED);
                println!("poweroff tidak didukung di perangkat ini");
                console::reset_color();
            }
        }
        "reboot" => {
            println!("Mereset sistem...");
            power::reboot();
        }
        other => {
            console::set_color(console::RED);
            println!("perintah tidak dikenal: {}", other);
            console::reset_color();
        }
    }

    // Kalau folder aktif terhapus/dipindah, kembali ke root
    if cwd.as_str() != "/" && fs.kind(cwd) != Some(Kind::Dir) {
        *cwd = String::from("/");
    }
}
