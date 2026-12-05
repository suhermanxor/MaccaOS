# MaccaOS 🦀

OS mainan berbasis Rust (x86_64), dibuat untuk senang-senang.

Fitur: boot splash dengan logo (fade-in + progress bar), console framebuffer
dengan buffer teks, scrollback 1000 baris dan warna, GDT/TSS/IDT dengan exception handler, timer PIT 100 Hz,
keyboard dan mouse PS/2, paging + heap, RAM disk berfolder, editor teks mini, shell `maccaos:/>`.

## 1. Kebutuhan

| Alat | Keterangan |
|---|---|
| **rustup** | https://rustup.rs. Toolchain nightly + komponen dipasang otomatis dari `rust-toolchain.toml` |
| **QEMU** | `qemu-system-x86_64` harus ada di PATH |
| **Firmware UEFI** | hanya untuk mode `--uefi`. Di Windows sudah ikut terpasang bersama QEMU; di Linux paket `ovmf` |
| **Internet** | untuk mengunduh crate saat build pertama |

Instal QEMU:

```bash
# Debian / Ubuntu / WSL
sudo apt install qemu-system-x86 ovmf
# Fedora
sudo dnf install qemu-system-x86 edk2-ovmf
# Arch
sudo pacman -S qemu-system-x86 edk2-ovmf
# macOS
brew install qemu
```

Windows: pakai WSL2 (paling mudah), atau instal QEMU dan pastikan ada di PATH.

## 2. Menjalankan

```bash
cargo run                # boot lewat BIOS (default, tanpa OVMF)
cargo run -- --uefi      # boot lewat UEFI (butuh OVMF)
cargo run -- --debug     # log exception CPU dari QEMU, tanpa reboot otomatis
cargo run -- --export    # simpan image ke dist/ lalu jalankan
cargo run -- --export --no-run   # hanya simpan image ke dist/
```

Build pertama agak lama karena bootloader ikut dikompilasi. Klik jendela QEMU
supaya keyboard tertangkap.

Kalau firmware UEFI ada di lokasi lain:

```powershell
$env:OVMF_CODE="C:\path\edk2-x86_64-code.fd"; cargo run -- --uefi      # Windows
```
```bash
OVMF_CODE=/path/OVMF_CODE.fd cargo run -- --uefi                         # Linux/macOS
```

Boot UEFI di QEMU menampilkan logo firmware (TianoCore) dulu, lalu splash MaccaOS.
Splash digambar oleh kernel sendiri, jadi sama di mode BIOS dan UEFI.

Di PC asli (UEFI): Secure Boot harus dimatikan karena image belum ditandatangani.
Tulis `dist/maccaos-uefi.img` ke flashdisk dengan Rufus (mode DD) atau Win32DiskImager;
isi flashdisk akan terhapus.

## 3. Perintah shell

| Kelompok | Perintah |
|---|---|
| Sistem | `help`, `clear`, `echo <teks>`, `uptime`, `mem`, `heap`, `history`, `panic`, `reboot`, `poweroff` |
| Tampilan | `logo`, `color <nama>`, `date [utc]`, `mousetest`, `gui` |
| Folder | `pwd`, `cd [path]`, `ls [path]`, `mkdir <path>`, `tree [path]` |
| File | `cat`, `edit`, `touch`, `write`, `append`, `cp`, `mv`, `rm [-r]`, `df` |

Path boleh absolut (`/home/a.txt`) atau relatif (`../tmp`, `./a.txt`). `cp` dan `mv` ke
folder yang sudah ada otomatis memasukkan file ke dalamnya; `mv` juga bisa memindah folder.
`rm -r` menghapus folder beserta isinya. `cp` baru bisa menyalin file, belum folder.

Warna: `mint putih merah abu kuning biru ungu oranye reset`.
Panah atas/bawah memanggil history. **PgUp/PgDn** menggulir riwayat layar (scrollback), **End** kembali ke bawah.
Isi layar tetap utuh setelah `logo` dan `edit`.

Coba:

```
maccaos:/> ls
maccaos:/> cat README.txt
maccaos:/> cd home
maccaos:/home> mkdir proyek
maccaos:/home> edit proyek/catatan.txt
maccaos:/home> cd ..
maccaos:/> tree
maccaos:/> mv home/proyek /tmp
maccaos:/> rm -r tmp/proyek
maccaos:/> color kuning
maccaos:/> logo
```

### Mouse (`mousetest`)

Klik kiri = gambar, klik kanan = hapus kanvas, **Esc** atau **q** = keluar.
Di QEMU, **klik jendelanya** agar mouse tertangkap; lepas dengan **Ctrl+Alt+G**.
Kalau muncul `FAIL` pada baris "Mouse PS/2 aktif" saat boot, mouse tidak terdeteksi
(mouse USB di PC asli butuh emulasi PS/2 dari BIOS).

### Desktop (`gui`) - tampilan default setelah boot

Kalau mouse PS/2 terdeteksi, MaccaOS langsung masuk desktop setelah splash. Kalau tidak,
langsung ke shell teks. Untuk mematikan autostart, ubah `GUI_AUTOSTART` di `kernel/src/main.rs`.

| Elemen | Cara pakai |
|---|---|
| Ikon desktop | Klik dua kali: Berkas, Editor, Terminal, Info, Pengaturan (desktop kosong saat pertama tampil) |
| Menu **MaccaOS** (taskbar kiri) | Buka aplikasi, **Shell Teks**, **Mulai Ulang**, **Matikan** |
| Jendela | Klik untuk fokus (maju ke depan), seret judul untuk menggeser, `_` minimize, `x` tutup |
| Taskbar | Satu tombol per jendela: klik untuk fokus, klik lagi untuk minimize |
| Jam | WITA, di kanan taskbar |
| **Esc** | Tutup menu; kalau tidak ada menu dan fokus bukan editor, keluar ke shell teks |

Aplikasi:

- **Berkas**: jelajah folder RAM disk. Klik dua kali untuk membuka folder/file; tombol `..`, `File+`, `Folder+`, `Hapus`.
  Keyboard: panah, Enter (buka), Backspace (naik folder), Delete (hapus).
- **Editor Teks**: Ctrl+S simpan, Ctrl+Q tutup (kalau belum disimpan, diminta dua kali), klik untuk memindah kursor.
  Esc tidak keluar dari desktop saat editor yang fokus.
- **Terminal**: shell di dalam jendela (history dengan panah atas/bawah, PgUp/PgDn untuk scroll). `edit <file>` membuka jendela Editor. `clear`, `exit`, `reboot`, `poweroff` didukung; `gui`, `logo`, `mousetest`, `color` hanya di shell teks.
- **Pengaturan**: ganti warna aksen (mint, biru, ungu, oranye, kuning, merah muda).
- **Info Sistem**: resolusi, RAM, uptime, status mouse.

Shell dan GUI memakai RAM disk yang sama, jadi file yang dibuat di satu tempat langsung terlihat di tempat lain.
Perintah `gui` di shell membuka desktop lagi; `poweroff` mematikan komputer dari shell.

### Editor (`edit <file>`)

| Tombol | Fungsi |
|---|---|
| Panah, Home, End, PgUp, PgDn | Gerak kursor |
| Enter / Backspace / Delete / Tab | Edit teks (Tab = 4 spasi) |
| **Ctrl+S** | Simpan ke RAM disk |
| **Ctrl+Q** | Keluar (tekan dua kali kalau belum disimpan) |

## 4. Struktur proyek

```
maccaos/
├── Cargo.toml            workspace + runner QEMU
├── build.rs              membuat image BIOS & UEFI dari kernel
├── rust-toolchain.toml   nightly + komponen yang dibutuhkan
├── .cargo/config.toml    mengaktifkan artifact dependency (bindeps)
├── src/main.rs           runner: menjalankan QEMU
└── kernel/
    ├── assets/logo.raw   logo 512x341 RGB mentah (sumber: logo-original.png)
    └── src/
        ├── main.rs        entry point, urutan boot
        ├── console.rs     console framebuffer + buffer teks, scrollback, print!/println!, tema warna
        ├── splash.rs      animasi boot dan perintah `logo`
        ├── gdt.rs         GDT + TSS (stack khusus double fault)
        ├── interrupts.rs  IDT, exception, PIC, handler timer & keyboard
        ├── timer.rs       PIT 100 Hz, sleep_ms
        ├── input.rs       antrean tombol
        ├── mouse.rs       driver mouse PS/2 (IRQ12)
        ├── gfx.rs         primitif gambar (piksel, kotak, teks)
        ├── cursor.rs      kursor panah dengan save-under
        ├── mousetest.rs   kanvas tes mouse
        ├── gui.rs         desktop: jendela, taskbar, menu mulai, ikon, loop utama
        ├── apps.rs        aplikasi jendela: Berkas, Editor, Terminal, Pengaturan, Info
        ├── memory.rs      page table mapper + frame allocator
        ├── allocator.rs   heap 64 MiB
        ├── fs.rs          RAM disk berbentuk pohon direktori
        ├── editor.rs      editor teks
        ├── rtc.rs         jam CMOS + zona waktu (TZ_OFFSET/TZ_NAME, sekarang WITA)
        ├── power.rs       reboot (ACPI, 8042, 0xCF9, triple fault) dan poweroff (ACPI S5)
        └── shell.rs       shell dan semua perintah
```

## 5. Mengganti logo

```bash
magick logo-baru.png -resize 512x -depth 8 RGB:kernel/assets/logo.raw
magick identify logo-baru.png    # cek ukuran hasil
```

Lalu sesuaikan `LOGO_W` dan `LOGO_H` di `kernel/src/splash.rs`. Ukuran file
harus tepat `LOGO_W * LOGO_H * 3` byte.

## 6. Pemecahan masalah

| Gejala | Solusi |
|---|---|
| `bindeps` / `artifact` error | Pastikan memakai nightly (`rustc --version` harus ada `-nightly`) dan `.cargo/config.toml` tidak terhapus |
| Build gagal setelah update nightly | Nightly sering berubah. Pin ke tanggal tertentu, misalnya `channel = "nightly-2025-06-01"` di `rust-toolchain.toml` |
| `qemu-system-x86_64` tidak ditemukan | Instal QEMU dan buka ulang terminal |
| Layar hitam / reboot terus | `cargo run -- --debug` lalu lihat exception di terminal |
| Animasi lambat | Pastikan memakai `cargo run` (profil dev sudah `opt-level = 3`) |
| Keyboard tidak merespons | Klik jendela QEMU. Di hardware asli, USB keyboard butuh emulasi PS/2 |
| `poweroff` / menu Matikan tidak mematikan PC asli | Memakai ACPI S5 (membaca objek `_S5_` di DSDT) lalu port emulator sebagai cadangan; tidak semua firmware didukung. Kabari tipe PC-nya |
| `reboot` tidak bereaksi di PC asli | Sudah memakai 4 metode berurutan (ACPI, 8042, port 0xCF9, triple fault). Di QEMU dengan `--debug`, reboot justru menutup QEMU karena ada `-no-reboot` |
| `date` selisih jam | QEMU memberi RTC UTC. Perintah `date` sudah menambah +8 (WITA). Pakai `date utc` untuk jam mentah |
| Error nama feature `noto-sans-mono-bitmap` | Cek daftar feature versi crate yang terpasang di docs.rs, lalu sesuaikan `kernel/Cargo.toml` |

## 7. Batasan saat ini

- Heap 64 MiB; butuh RAM minimal sekitar 128 MiB.
- RAM disk hilang saat reboot (maks 512 KiB isi file, maks 512 file/folder, nama maks 32 karakter, path maks 128 karakter).
- Backspace belum menembus baris yang di-wrap otomatis (baris input panjang).
- Hanya ASCII; keyboard layout US.
- Frame allocator belum bisa mengembalikan frame.

## 8. Ide berikutnya

Tab-completion nama file, multitasking kooperatif
(`async/await`), frame allocator bitmap, driver disk (virtio-blk/ATA).
