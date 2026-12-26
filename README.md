# MaccaOS 🦀

OS mainan berbasis Rust (x86_64), dibuat untuk senang-senang.

Fitur: boot splash dengan logo (fade-in + progress bar), console framebuffer
dengan buffer teks, scrollback 1000 baris dan warna, GDT/TSS/IDT dengan exception handler, timer PIT 100 Hz,
keyboard dan mouse PS/2, paging + heap, RAM disk berfolder yang tersimpan permanen ke disk (MaccaFS), editor teks mini, shell `maccaos:/>`.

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
cargo run -- --no-disk    # tanpa disk data (RAM disk sementara)
cargo run -- --reset-disk # buat ulang disk data kosong (hapus semua data tersimpan)
cargo run -- --ahci       # pasang disk data lewat controller SATA (AHCI), untuk mengetes driver AHCI
cargo run -- --usb        # pasang disk data sebagai flashdisk USB (xHCI), untuk mengetes driver USB (lalu: usb on yes)
cargo run -- --usbhid     # tambah keyboard + mouse USB (xHCI), untuk mengetes driver HID (lalu: usb on yes)
cargo run -- --reset-disk --part   # disk data baru berisi satu partisi MaccaOS (MBR 0xDA), untuk mengetes dukungan partisi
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
| Disk | `disk` (status), `disk scan` (diagnosis: apa yang terdeteksi dan kenapa), `sync`, `format yes` |
| Tugas | `ps`, `kill <id>`, `sleep <detik>`, `count <n>`, `bg <sleep\|count\|ping ...>` |
| Jaringan | `ifconfig [ip [gateway [mask]]]`, `dhcp`, `dns [ip]`, `arp`, `ping <ip\|nama> [jumlah]`, `nslookup <nama>` |
| Web | `curl [-i] [-d data] <url>`, `wget <url> [berkas]`, `web <url\|nomor tautan>` (hanya `http://`; `-d` = POST, data tanpa spasi, pakai `+`) |
| Server | `httpd start [port] [lokal]`, `httpd stop`, `httpd status`, `httpd log` |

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
| Jendela | Klik untuk fokus (maju ke depan), seret judul untuk menggeser, seret **pojok kanan-bawah** untuk mengubah ukuran, klik dua kali judul atau tombol kotak untuk memaksimalkan/mengembalikan, `_` minimize, `x` tutup |
| Taskbar | Satu tombol per jendela: klik untuk fokus, klik lagi untuk minimize |
| Jam | WITA, di kanan taskbar |
| **Esc** | Tutup menu; kalau tidak ada menu dan fokus bukan editor, keluar ke shell teks |

Aplikasi:

- **Berkas**: jelajah folder RAM disk. Klik dua kali untuk membuka folder/file; tombol `..`, `File+`, `Folder+`, `Hapus`.
  Keyboard: panah, Enter (buka), Backspace (naik folder), Delete (hapus).
- **Editor Teks**: Ctrl+S simpan, Ctrl+Q tutup (kalau belum disimpan, diminta dua kali), klik untuk memindah kursor.
  Esc tidak keluar dari desktop saat editor yang fokus.
- **Peramban**: peramban web buatan sendiri (ikon "Web" atau menu). Bilah alamat, tombol `<` (Kembali), tautan berwarna dan bergaris bawah yang bisa diklik, judul berwarna, gulir (panah, PgUp/PgDn, Home/End, atau tombol kecil di tepi kanan). **Formulir**: kolom isian (teks, sandi disamarkan, textarea satu baris) dan tombol kirim bisa diklik; ketik untuk mengisi, `Tab` pindah kolom, `Enter` kirim (GET atau POST sesuai halaman). `Ctrl+L` ke bilah alamat, `Ctrl+R` muat ulang, `Backspace` kembali, `Ctrl+Q` tutup. Halaman dimuat di tugas latar belakang, jadi GUI tidak macet. Saat dibuka, **web server lokal** dinyalakan otomatis (hanya menerima koneksi dari komputer ini) dan halaman awalnya `http://localhost:8080/`.
- **Monitor Tugas**: daftar tugas kernel (ID, nama, status) dan tombol **Matikan** (atau Delete) untuk menghentikan tugas terpilih.
- **Terminal**: shell di dalam jendela (history dengan panah atas/bawah, PgUp/PgDn untuk scroll). `edit <file>` membuka jendela Editor. `clear`, `exit`, `reboot`, `poweroff` didukung; `gui`, `logo`, `mousetest`, `color` hanya di shell teks.
- **Pengaturan**: warna aksen (6 pilihan) dan **zona waktu** (WIB/WITA/WIT, default WITA). Tersimpan di `/settings.cfg`, jadi ikut tersimpan ke disk data. Di shell: `tz wib|wita|wit`.

**Seleksi teks dengan mouse**: di Editor, klik lalu **seret** untuk memilih teks (boleh banyak baris; mengetik atau Backspace/Delete menggantikan atau menghapus pilihan; `Ctrl+C/X/V` bekerja pada pilihan). Di Terminal, seret di atas output untuk memilih; saat tombol dilepas, pilihan **otomatis disalin** (klik tanpa menggeser menyalin satu baris).

**Salin-tempel** (clipboard bersama semua jendela): di Editor `Ctrl+C` menyalin baris kursor, `Ctrl+X` memotongnya, `Ctrl+V` menempel (boleh banyak baris);
di Terminal `Ctrl+C` menyalin teks yang sedang diketik, `Ctrl+V` menempel, dan **klik sebuah baris output** menyalin baris itu;
di Berkas `Ctrl+C` menyalin path item terpilih.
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

## Penyimpanan permanen (disk data)

RAM disk tetap jadi struktur utama (cepat), tetapi sekarang disalin ke disk dan dimuat kembali saat boot.

- `cargo run` otomatis membuat **`disk/maccaos-data.img`** (64 MiB) dan memasangnya ke QEMU sebagai disk IDE kedua.
- **Pertama kali**: disk masih kosong. Ketik **`format yes`** (di shell atau Terminal). Setelah itu semua perubahan
  berkas tersimpan otomatis ~2 detik setelah perubahan terakhir, dan juga saat `reboot`/`poweroff`.
- **Boot berikutnya**: isi disk dimuat otomatis; baris `Disk data (...) : N file dimuat` muncul saat boot.
- `sync` menyimpan sekarang, `disk` menampilkan status.
- Penulisan memakai dua slot bergantian (payload dulu, header terakhir), jadi kalau listrik mati saat menyimpan,
  simpanan sebelumnya tetap utuh. Data dilindungi checksum.

**Keselamatan:** MaccaOS hanya menulis ke disk yang sudah bertanda MaccaFS, atau yang sektor 0-nya
kosong total dan kamu format sendiri dengan `format yes`. Disk yang punya tabel partisi atau boot sector
(termasuk disk boot dan disk Windows/Linux) **tidak pernah disentuh**.

**Driver disk:** ATA/IDE (PIO) dan **AHCI (SATA)**. AHCI memakai PCI + DMA lewat satu halaman bounce
(transfer 4 KiB per perintah), dengan polling dan semua timeout dibatasi. Cara mengetesnya di QEMU:

```powershell
cargo run -- --ahci         # disk data muncul sebagai "SATA port 0"
```

### Partisi

MaccaOS memakai salah satu dari tiga lokasi, berurutan:

1. disk/partisi yang **sudah berstempel MaccaFS** (dimuat otomatis),
2. **partisi bertipe MaccaOS** yang sektor awalnya kosong: MBR tipe `0xDA`, atau GPT dengan GUID tipe
   `4D616363-614F-5300-A1B2-4D4143434653`,
3. disk **tanpa tabel partisi** yang sektor 0-nya kosong total.

Partisi lain (Windows, Linux, EFI, data) dan disk berisi apa pun **tidak pernah ditulis**. Tabel partisi hanya dibaca.
`disk scan` menampilkan tiap disk dan partisinya beserta alasan diterima atau diabaikan.

Menyiapkan partisi MaccaOS di Windows (`diskpart`; **pilih disk dengan benar, `clean` menghapus semuanya**):

```
diskpart
list disk
select disk N
clean
convert gpt
create partition primary
set id=4D616363-614F-5300-A1B2-4D4143434653
exit
```

(Untuk MBR: `convert mbr`, `create partition primary`, `set id=DA`.) Atau, lebih sederhana: cukup `clean` saja,
lalu MaccaOS memformat seluruh disk (lokasi no. 3). Di Linux: `sgdisk -n 1:0:0 -t 1:4D616363-614F-5300-A1B2-4D4143434653 /dev/sdX`.
Setelah itu boot MaccaOS dan ketik `format yes`.

### Flashdisk USB (xHCI + USB Mass Storage)

Driver USB mengambil alih controller **xHCI (USB 3)** dari BIOS, mengenali flashdisk yang tersambung
**langsung ke port komputer** (tanpa hub), lalu membacanya sebagai disk biasa (SCSI READ/WRITE lewat Bulk-Only
Transport, blok 512 byte). Lokasi data memakai aturan yang sama (partisi MaccaOS atau disk kosong).

**Keyboard dan mouse USB (HID boot)** ikut dikenali oleh `usb on yes` dan langsung aktif: MaccaOS membacanya sendiri
(keyboard layout US, key repeat, Ctrl+huruf, panah/Home/End/PgUp/PgDn/Delete; mouse 3 tombol). Hanya yang tersambung
**langsung ke port komputer** (tanpa hub).

**USB tidak aktif otomatis.** Mengambil alih xHCI mematikan emulasi PS/2 milik BIOS; kalau keyboard/mouse USB Anda tidak
terbaca driver HID (mis. lewat hub), keduanya bisa berhenti sampai restart (keyboard internal laptop tidak terpengaruh). Karena itu:

```
usb            # lihat hasil terakhir
usb on         # tampilkan peringatan
usb on yes     # aktifkan USB: keyboard + mouse USB aktif, flashdisk dicari dan dipakai sebagai disk data
disk scan      # diagnosis lengkap (bagian USB ikut tampil)
```

Rencana dua flashdisk: **flashdisk 1** = boot MaccaOS (tidak pernah ditulis; punya tabel partisi sehingga otomatis
diabaikan), **flashdisk 2** = data. Siapkan flashdisk 2 dengan `diskpart` (`clean`, lihat bagian Partisi), colok sebelum
boot atau sebelum `usb on yes`, lalu `usb on yes` dan `format yes` sekali.

Mengetes di QEMU: `cargo run -- --reset-disk --usb`, lalu `usb on yes` dan `format yes`; setelah restart, `usb on yes` lagi
dan berkas harus kembali. Untuk memuat otomatis saat boot, ubah `USB_AUTOINIT` di `kernel/src/main.rs` (hanya kalau keyboard
Anda tetap berfungsi setelah `usb on yes`).

**Batasan:** hanya xHCI (bukan EHCI/OHCI murni), tanpa hub, keyboard/mouse hanya HID boot protocol (tanpa LED Caps Lock, tanpa scroll wheel, tanpa layout selain US), tanpa hot-plug, transfer 4 KiB per perintah, blok 4096 byte belum didukung,
dan satu perangkat gagal tidak dipulihkan otomatis (restart).

## Peramban dan web server buatan sendiri (tanpa TLS dan tanpa pihak ketiga)

Dua ujungnya sama-sama milik sendiri: **peramban** (`apps.rs`, jendela "Web") dan **web server** (`httpd.rs`, tugas latar belakang). Karena tidak ada server
orang lain di antaranya, tidak perlu sertifikat atau TLS; lalu lintasnya **teks biasa (tidak terenkripsi)**, jadi cocok untuk localhost dan jaringan sendiri
dan **tidak untuk data rahasia** di jaringan yang tidak dipercaya.

**Server (`httpd`)**
- Melayani berkas dari RAM disk di folder **`/www`** (dibuat otomatis dengan situs contoh: `index.html`, `tentang.html`, `catatan.txt`). Edit lewat jendela Editor, simpan, muat ulang di peramban.
- Metode GET, HEAD, dan **POST**; indeks folder otomatis (atau `index.html` di folder itu); `/status` = halaman dinamis (uptime, IP, tugas, RAM disk, jumlah permintaan); pengalihan `301` untuk folder tanpa `/`; halaman `400`/`404`/`405`.
- **Buku tamu** di `/bukutamu`: halaman dinamis berisi formulir (nama + pesan). Peramban mengirimnya dengan **POST** (`application/x-www-form-urlencoded`), server menyimpannya di `/www/data/bukutamu.txt`
  (maks 100 entri / 16 KiB, ikut tersimpan ke disk data) lalu menjawab `303` ke `GET /bukutamu` (Post/Redirect/Get, jadi muat ulang tidak mengirim dobel). Masukan dibersihkan (ASCII, panjang dibatasi)
  dan **di-escape saat ditampilkan**, sehingga `<script>` atau `</form>` yang diketik pengunjung tampil sebagai teks, bukan sebagai HTML. POST ke alamat lain ditolak `405`.
  Uji dari shell: `curl -d nama=Budi&pesan=halo+dunia http://localhost:8080/bukutamu` lalu `curl http://localhost:8080/bukutamu`.
  (Disk data yang sudah punya `/www/index.html` lama tidak ditimpa: hapus berkas itu lalu `httpd stop` dan `httpd start` kalau ingin tautan buku tamu di beranda; atau buka `/bukutamu` langsung.)
- Path dibersihkan sebelum dipakai: `%XX` didekode, lalu `..`, backslash, byte NUL, dan hex tidak sah **ditolak**, jadi tidak bisa keluar dari `/www`.
- `httpd start` (semua alamat, port 8080) atau `httpd start 9000 lokal` (hanya komputer ini). Peramban hanya menyalakan server dalam mode **lokal**.

**Loopback.** Alamat `localhost`, `127.x.x.x`, dan IP komputer sendiri dijawab di dalam kernel tanpa melewati kartu jaringan. Jadi peramban dan server berbicara
satu sama lain **bahkan di PC tanpa kartu jaringan yang didukung** (pesan boot: "tanpa kartu e1000: hanya loopback").

**Mencoba (QEMU):**
```
cargo run
# di MaccaOS: klik ikon "Web" (atau menu MaccaOS > Peramban) -> halaman awal muncul
# di Terminal: httpd status / httpd log / curl http://localhost:8080/status / ping localhost
```
Untuk membuka server MaccaOS dari peramban **komputer host** (mis. Chrome/Firefox di Windows Anda):
```
cargo run -- --web          # meneruskan port 8080 host (hanya loopback host) ke port 8080 MaccaOS
# lalu di MaccaOS: httpd start      (mode semua alamat, supaya menerima dari luar)
# di host: buka http://localhost:8080/
```

**Batasan:** satu koneksi dilayani sekali waktu; tanpa keep-alive; POST hanya diterima di `/bukutamu`; badan permintaan maks 4 KiB; tanpa HTTPS; peramban belum punya gambar, CSS, JavaScript, kotak centang/radio/pilihan (`<select>`) atau unggah berkas
(hanya teks, judul, tautan, kolom teks/sandi/textarea satu baris, dan tombol kirim); berkas maksimal 160 KiB per halaman di peramban.

## Multitasking (kooperatif)

MaccaOS menjalankan beberapa **tugas** (kernel thread), masing-masing dengan stack sendiri (128 KiB) dan context switch sungguhan
(`sched.rs`). Pergantian tugas **kooperatif**: terjadi hanya di titik yang disengaja (`sleep_ms`, `yield_now`, `idle`), bukan diputus paksa
oleh timer. Alasannya: pergantian paksa mengharuskan semua lock di kernel (heap, layar, filesystem, disk) aman terhadap preemption, dan satu
lock yang terlewat berarti deadlock. Konsekuensinya: tugas yang berjalan lama harus memanggil `sleep_ms`/`yield_now` dan memeriksa
`sched::cancelled()`, dan **tugas yang tidak pernah menyerahkan CPU akan membekukan semuanya**. Perintah bawaan yang menunggu (`ping`, `sleep`,
`count`) sudah mengikuti aturan ini.

Di desktop, **setiap perintah di jendela Terminal berjalan di tugasnya sendiri**: GUI tetap responsif, beberapa Terminal bisa berjalan bersamaan,
`Ctrl+C` membatalkan perintah, dan menutup jendela membatalkan tugasnya. Coba: buka dua Terminal, ketik `count 20` di satu dan `ping 10.0.2.2` di
yang lain; lihat keduanya di **Monitor Tugas**. Di shell teks: `bg count 10` menjalankan tugas latar belakang, `ps` dan `kill <id>` untuk mengelolanya.

**Aturan untuk kode baru:** jangan memanggil `yield_now`/`sleep_ms` sambil memegang lock spin (`FS`, disk, dsb.).

## Jaringan

Driver **Intel e1000** (kartu default QEMU; keluarga 8254x) dengan polling, dan tumpukan jaringan minimal: Ethernet, **ARP**, **IPv4**,
**ICMP echo**, **UDP**, klien **DHCP**, dan resolver **DNS** (rekaman A). Konfigurasi awal statis untuk jaringan bawaan QEMU:
IP `10.0.2.15`, gateway `10.0.2.2`, DNS `10.0.2.3`.

```
ifconfig                 # MAC, IP, link, DNS, jumlah paket
ifconfig <ip> <gw> [mask]  # atur alamat manual
dhcp                     # ambil IP, mask, gateway, DNS dari server DHCP
dns [ip]                 # lihat / atur server DNS
arp                      # tabel ARP
ping 10.0.2.2            # ping gateway (4 kali); ping <ip|nama> <jumlah>
ping example.com         # nama diterjemahkan lewat DNS dulu
nslookup example.com     # hanya terjemahan nama -> IP
```

`cargo run` otomatis menambah `-nic user,model=e1000` (matikan dengan `--no-net`). Di QEMU user-mode networking, `dhcp` mengembalikan
alamat yang sama dengan default, dan `nslookup`/`ping nama` memakai DNS host. Ping ke internet bergantung pada host (ICMP keluar sering dibatasi);
ping ke `10.0.2.2` seharusnya selalu berhasil. Untuk memakai DHCP otomatis saat boot, ubah `NET_DHCP` di `kernel/src/main.rs`.

### TCP, HTTP, dan penjelajah teks

**TCP (sisi klien)** di `net.rs`: handshake tiga arah, nomor urut melingkar 32 bit, ACK kumulatif, segmen hanya diterima berurutan (yang di luar
urutan memicu ACK ganda), **retransmisi** dengan RTO berlipat ganda (maks 6 kali, lalu koneksi gagal), jendela terima 16 KiB yang diiklankan,
jendela kirim mengikuti jendela lawan dan jendela kemacetan sederhana (mulai 2 segmen, tumbuh sampai 8), opsi MSS, serta penutupan lengkap (FIN, TIME_WAIT).
Logikanya diuji dengan simulasi terhadap jaringan yang menjatuhkan, menunda, dan mengacak paket (lihat bagian pengujian di bawah).

**Klien HTTP/1.1** (`http.rs`): GET, pengalihan otomatis (maks 5), `Content-Length`, dan `Transfer-Encoding: chunked`.

```
curl http://10.0.2.2:8000/        # badan halaman sebagai teks (maks 64 KiB); curl -i menampilkan header
wget http://10.0.2.2:8000/data.txt   # simpan ke RAM disk (maks 400 KiB); nama berkas opsional
web  http://example.com/          # penjelajah teks: judul, teks, tautan bernomor [1] [2] ...
web 2                             # buka tautan nomor 2 dari halaman terakhir
```

`html.rs` menyaji HTML jadi teks: membuang `<script>`/`<style>`/komentar, tag blok jadi baris baru, daftar jadi `* `, tabel jadi `A | B`, gambar
jadi `[gambar: alt]`, entitas (`&amp;`, `&#8217;`, ...) jadi ASCII. Karakter non-ASCII tampil sebagai `?`.

**Cara mengetes tanpa internet** (paling andal): di komputer host jalankan `python -m http.server 8000` di sebuah folder berisi beberapa berkas
(boleh ada `index.html`), lalu di MaccaOS (QEMU) `curl http://10.0.2.2:8000/`, `web http://10.0.2.2:8000/`, dan `wget http://10.0.2.2:8000/NAMA_BERKAS`.
Untuk internet: `curl http://example.com` atau `web http://info.cern.ch`.

**Batas penting: belum ada HTTPS (TLS).** Sebagian besar situs modern mengalihkan `http://` ke `https://`, dan MaccaOS menjawab pengalihan itu dengan
pesan "HTTPS belum didukung". Itu bukan kegagalan jaringan. TLS (kriptografi, sertifikat) adalah pekerjaan jauh lebih besar dan sengaja belum dikerjakan.

**Batasan jaringan lain:** belum ada TCP sisi server/`listen`, IPv6, pembaruan sewa DHCP (lease tidak diperpanjang), cache DNS, atau respons DNS
yang terpotong (>512 byte); hanya e1000 (bukan e1000e, Realtek, WiFi); tanpa interrupt (paket diproses saat loop utama berjalan); di PC asli
hanya berguna kalau kartunya keluarga 8254x.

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
        ├── fs.rs          RAM disk berbentuk pohon direktori + serialisasi (snapshot/restore)
        ├── ata.rs         driver disk ATA PIO (LBA28)
        ├── ahci.rs        driver disk SATA (AHCI, DMA, polling)
        ├── pci.rs         akses PCI configuration space
        ├── xhci.rs        driver xHCI (USB 3): ring TRB, port, slot, transfer control/bulk
        ├── usb.rs         enumerasi USB + USB Mass Storage (BOT/SCSI) jadi UsbDrive
        ├── disk.rs        penyatu ATA + AHCI jadi satu tipe Drive
        ├── part.rs        membaca tabel partisi MBR/GPT (hanya baca)
        ├── persist.rs     MaccaFS: simpan/muat RAM disk ke disk atau partisi, autosave, format
        ├── editor.rs      editor teks
        ├── rtc.rs         jam CMOS + zona waktu (WIB/WITA/WIT, bisa diganti saat berjalan)
        ├── settings.rs    pengaturan tersimpan di /settings.cfg (warna aksen, zona waktu)
        ├── sched.rs       penjadwal tugas kooperatif (context switch, capture output per tugas)
        ├── e1000.rs       driver kartu jaringan Intel e1000
        ├── net.rs         Ethernet + ARP + IPv4 + ICMP (ping) + UDP + DHCP + DNS + TCP (klien)
        ├── http.rs        klien HTTP/1.1 + perintah curl, wget, web, pemuat halaman untuk peramban
        ├── httpd.rs       web server HTTP/1.1 (melayani /www, halaman /status)
        ├── html.rs        penyaji HTML -> teks dengan tautan bernomor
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
| Peramban: "Gagal: ..." untuk halaman awal | Cek `httpd status`. Server lokal harus berjalan; port 8080 mungkin sudah dipakai (`httpd stop`, atau `httpd start 9000 lokal` lalu ketik `http://localhost:9000/` di bilah alamat) |
| Peramban tidak bisa dibuka dari host (`--web`) | Jalankan `httpd start` di MaccaOS (mode semua alamat), bukan hanya Peramban (mode lokal) |
| `curl`/`web` menjawab "HTTPS belum didukung" | Situs mengalihkan ke https://. Pakai situs yang melayani http:// biasa, atau server lokal (`python -m http.server 8000` di host, lalu `http://10.0.2.2:8000/`) |
| `curl`/`wget` "koneksi gagal" atau "timeout" | Uji dulu `ping 10.0.2.2` dan `nslookup`. Pastikan server di host mendengarkan di semua antarmuka (python http.server default-nya begitu) |
| `ping nama` gagal "tidak bisa menemukan host" | Cek `dns` (alamat server DNS harus terjangkau) dan `ifconfig`. Coba `dhcp`, atau `dns 8.8.8.8`; uji dulu `ping 10.0.2.2` |
| `ping` tidak ada balasan / `Tidak ada balasan ARP` | Cek `ifconfig` (link harus naik, IP harus satu jaringan dengan gateway). Di QEMU gunakan `ping 10.0.2.2`; jangan memakai `--no-net` |
| Terminal terasa macet pada satu perintah | Tugas kooperatif: perintah yang tidak pernah `sleep`/`yield` membekukan GUI sampai selesai (mis. `usb on yes`, beberapa detik). Hentikan dengan Ctrl+C hanya berlaku untuk perintah yang memeriksa pembatalan |
| `Disk data: tidak ada` padahal ada disk | Di QEMU pastikan tidak memakai `--no-disk`. Di PC asli: disk harus ATA/IDE atau SATA (AHCI) dan **kosong total**; disk berisi partisi sengaja diabaikan. NVMe belum didukung; USB perlu `usb on yes` |
| `tidak ada disk data yang aman untuk diformat` | Tidak ada disk kosong yang terdeteksi. Jalankan **`disk scan`**: bagian "Keputusan saat boot" menjelaskan tiap disk (kosong/diabaikan/dll), dan bagian PCI menunjukkan jenis controller (AHCI/NVMe/RAID/USB) |
| `format yes` menolak: "tabel partisi/boot" | Disk itu bukan disk kosong. Itu perlindungan yang disengaja. Pakai `cargo run -- --reset-disk` untuk disk data QEMU |
| `reboot` tidak bereaksi di PC asli | Sudah memakai 4 metode berurutan (ACPI, 8042, port 0xCF9, triple fault). Di QEMU dengan `--debug`, reboot justru menutup QEMU karena ada `-no-reboot` |
| `date` selisih jam | QEMU memberi RTC UTC. `date` menambah selisih zona aktif (default WITA, +8); ganti dengan `tz wib` dsb. Pakai `date utc` untuk jam mentah |
| Error nama feature `noto-sans-mono-bitmap` | Cek daftar feature versi crate yang terpasang di docs.rs, lalu sesuaikan `kernel/Cargo.toml` |

## 7. Batasan saat ini

- Heap 64 MiB; butuh RAM minimal sekitar 128 MiB.
- Penyimpanan permanen hanya di disk ATA/IDE atau SATA/AHCI yang kosong (lihat bagian di atas). RAM disk: maks 512 KiB isi file, maks 512 file/folder, nama maks 32 karakter, path maks 128 karakter).
- Backspace belum menembus baris yang di-wrap otomatis (baris input panjang).
- Hanya ASCII; keyboard layout US.
- Frame allocator belum bisa mengembalikan frame.

## 8. Ide berikutnya

Tab-completion nama file, multitasking kooperatif
(`async/await`), frame allocator bitmap, driver disk (virtio-blk/ATA).


## Pengujian logika yang bisa dijalankan tanpa mesin

Folder `tests/` berisi simulasi Python yang menyalin algoritma Rust dan mengujinya (kode kernel sendiri tidak bisa dijalankan di luar QEMU/PC):

```
python tests/tcpsim.py      # klien TCP vs server independen, jaringan menjatuhkan/menunda/mengacak paket (384 skenario)
python tests/check3.py      # nomor urut melingkar (ISS dekat 2^32) + half-close (288 skenario)
python tests/check2.py      # periksa paket benar-benar hilang + uji mutasi (simulasi harus gagal kalau logika dirusak)
python tests/httptest.py    # parse URL, tautan relatif, dechunk, entitas, penyaji HTML
python tests/browsertest.py # keamanan path server (clean_path, 200 ribu kasus acak), tata letak peramban, render rich
python tests/servertest.py  # server: dekode formulir, escape HTML, buku tamu, pembacaan permintaan bertahap, alur POST->halaman
python tests/formtest.py    # formulir: penyaji, widget di tata letak, Tab/Enter/kirim, alur penuh klien<->server dengan halaman ASLI httpd.rs
python tests/mutate_forms.py # uji mutasi (21 mutan pada logika formulir); semua harus terdeteksi
python tests/passive.py     # sisi server TCP (SYN_RCVD) aktif<->pasif, RST untuk port tertutup (160 skenario)
python tests/lexcheck.py    # pemeriksa kurung seimbang untuk semua berkas .rs (mengenali string, karakter, komentar)
```

Simulasi ini membuktikan **logika**, bukan bahwa kode Rust bebas error compile atau benar di perangkat keras sungguhan.
