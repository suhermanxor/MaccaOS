# Panduan Kontributor MaccaOS

Untuk pemula yang ingin ikut mengembangkan.

## Apa itu MaccaOS

Sistem operasi hobi untuk PC x86_64, ditulis dengan Rust: desktop sederhana, shell, editor teks, penyimpanan file, jaringan, dan penjelajah web teks (hanya `http://`).

Di dalam OS tidak ada OS lain yang menolong: tidak ada library standar Rust (`no_std`), dan memori serta perangkat harus dikelola sendiri. Bagian intinya disebut **kernel**.

## Menjalankan pertama kali

Butuh Git, [rustup](https://rustup.rs), dan QEMU. Pengguna Windows paling mudah memakai WSL2.

```bash
sudo apt install qemu-system-x86 ovmf   # Ubuntu/Debian/WSL
git clone https://github.com/suhermanxor/maccaos
cd maccaos
cargo run
```

Toolchain nightly dipasang otomatis dari `rust-toolchain.toml`. Klik jendela QEMU agar keyboard dan mouse tertangkap (lepas: Ctrl+Alt+G). Ketik `help` untuk daftar perintah. Untuk mencoba penyimpanan, ketik `format yes` sekali (di disk data QEMU).

**Hati-hati di PC asli:** uji di QEMU dulu. Menulis image ke flashdisk menghapus seluruh isinya.

## Peta kode

`src/main.rs` hanya menjalankan QEMU. Kernel ada di `kernel/src/`, titik awalnya `kernel/src/main.rs`.

| Area | File (`.rs`) |
|---|---|
| CPU dan interupsi | `gdt`, `interrupts`, `timer`, `sched` |
| Memori | `memory`, `allocator` |
| Input | `input`, `mouse`, `i2c_hid` (draf) |
| Disk dan USB | `ata`, `ahci`, `pci`, `xhci`, `usb`, `disk` |
| File | `fs`, `part`, `persist` |
| Jaringan dan web | `e1000`, `net`, `http`, `html` |
| Tampilan | `console`, `gfx`, `gui`, `cursor`, `splash`, `mousetest` |
| Aplikasi | `shell`, `apps`, `editor`, `settings` |
| Lain-lain | `rtc`, `power` |
| Jaringan dan web | `e1000`, `net`, `http`, `httpd`, `html` |

`devices.rs` tidak didaftarkan di `main.rs`; perlu dicek apakah masih dipakai.

## Urutan boot

1. Bootloader memanggil `kernel_main`.
2. Daya, paging, heap, penjadwal, console.
3. GDT, IDT, PIC, timer, mouse, lalu interupsi dinyalakan.
4. RAM disk, data dari disk, pengaturan, jaringan.
5. Splash, lalu desktop. Tanpa mouse, langsung ke shell.

## Konsep dasar

- **Paging dan heap.** Paging memetakan alamat program ke memori fisik. Heap (64 MiB) dipakai `Vec`, `String`, dan `Box`.
- **Interupsi.** Sinyal perangkat yang menyela CPU. IDT berisi daftar penanganannya.
- **Polling, MMIO, DMA.** Driver bertanya terus; register diakses seperti memori; perangkat menulis sendiri ke RAM.
- **Multitasking kooperatif.** Tugas lama harus memanggil `sleep_ms`/`yield_now` dan memeriksa `sched::cancelled()`. Jangan menyerahkan CPU sambil memegang lock.
- **RAM disk dan MaccaFS.** File dikerjakan di RAM lalu disalin ke disk.

## Arsitektur dan arah ke depan

Saat ini **kernel monolitik**: satu kesalahan bisa menjatuhkan semuanya. Tujuannya **microkernel** (belum dikerjakan). Usulan tahapan:

1. Kelompokkan file ke `core`, `drivers`, `fs`, `net`, `ui`, `apps` tanpa mengubah logika.
2. Pisahkan ketergantungan dengan trait dan antrean event.
3. Ganti panggilan antarlayanan dengan pesan.
4. Bangun user mode, address space terpisah, syscall, dan IPC.
5. Pindahkan driver ke user space satu per satu.

Rust mengurangi bug memori, tetapi tidak mencegah panic, kesalahan di `unsafe`, DMA yang salah, atau deadlock. Perangkat ber-DMA juga perlu IOMMU.

## Aturan menulis kode

- Blok `unsafe` sekecil mungkin, dengan komentar `// SAFETY:`.
- Data dari perangkat dan jaringan tidak bisa dipercaya: pakai `.get()` dan `Result`, hindari `unwrap()`.
- Setiap loop tunggu perangkat punya batas waktu.
- Jangan menulis ke disk yang tidak kosong atau tidak bertanda MaccaFS.

## Cara berkontribusi

Tanpa hak push, fork dulu repo ini.

```bash
git switch -c nama-fitur
cargo run
git add nama-file
git commit -m "Jelaskan perubahannya"
git push -u origin nama-fitur
```

Buka Pull Request: apa yang berubah, mengapa, dan cara mengujinya. Satu PR untuk satu hal.

## Menguji

Jalankan di QEMU. Opsi berguna: `cargo run -- --debug`, `--ahci`, `--usb`, `--usbhid`.

Folder `tests/` berisi simulasi Python yang menyalin algoritma Rust (menguji logika, bukan kode Rust asli):

```bash
cd tests && python tcpsim.py
```

`i2c_hid.rs` punya unit test sendiri:

```bash
rustc --edition 2021 --test kernel/src/i2c_hid.rs -o /tmp/i2c_hid_test && /tmp/i2c_hid_test
```

## Tugas pertama yang cocok

- Tab-completion nama file di shell.
- `cp` bisa menyalin folder.
- Menambahkan komentar `// SAFETY:`, mulai dari file kecil.

Lanjutan: frame allocator yang bisa mengembalikan memori, dan driver controller I2C untuk `i2c_hid.rs`.
