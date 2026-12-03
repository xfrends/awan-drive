# Awan Drive

Menampilkan bucket dari penyimpanan **S3-compatible** sebagai drive di file manager,
berdampingan dengan disk lokal, di **Windows** dan **Ubuntu desktop**. Seperti Google Drive
for desktop atau OneDrive, tetapi datanya ada di bucket Anda sendiri.

- **Stepper penyiapan**: pilih penyedia, isi kredensial, tes koneksi, pilih bucket, beri nama
  drive. Selesai, drive langsung muncul.
- **Seperti folder biasa**: copy/paste, drag-and-drop, dan buka file langsung dari aplikasi
  lain, dari dan ke disk lokal.
- **Penyedia**: Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, DigitalOcean Spaces, MinIO, dan
  layanan S3-compatible lain.
- **Beberapa drive sekaligus**, masing-masing bucket (atau folder di dalam bucket) sendiri.
- **Secret key di penyimpanan kunci sistem** (GNOME Keyring / Windows Credential Manager),
  tidak pernah ditulis ke file pengaturan.
- **Jalan di tray** dan bisa otomatis saat login.

Situs: <https://xfrends.github.io/awan-drive/>
([English](https://xfrends.github.io/awan-drive/en/))

![Jendela Awan Drive dengan dua drive](docs/screenshots/daftar-drive.png)

> Status: versi awal. Sudah diuji di Ubuntu dan belum ditemukan bug; Windows belum diuji. Lihat
> [Status pengujian](#status-pengujian).

## Cara kerja

```
Jendela (Vite + TypeScript)  ──>  Rust core  ──>  rclone mount  ──S3──>  bucket
  stepper, daftar drive           pengaturan,       FUSE (Ubuntu)
                                  kunci, mount      WinFsp (Windows)
```

Awan Drive adalah antarmuka dan pengelola proses di atas [rclone](https://rclone.org) yang
ikut dibundel. Rclone yang me-mount bucket dan berbicara protokol S3; Awan Drive mengurus
penyiapan, penyimpanan kredensial, siklus hidup mount, tray, dan autostart.

Drive bekerja dalam **mode stream dengan cache**:

- membuka file mengunduhnya ke cache lokal (dibatasi, default 10 GB per drive);
- menyalin file ke drive menaruhnya di cache dulu lalu mengunggahnya di latar belakang. Daftar
  drive menampilkan jumlah file yang masih diunggah, dan Awan Drive bertanya dulu sebelum
  melepas drive atau keluar selagi masih ada unggahan. Unggahan yang terputus dilanjutkan saat
  drive dipasang lagi.

Di mana drive muncul:

| Sistem | Lokasi |
| --- | --- |
| Ubuntu | `~/AwanDrive/<nama drive>`, tampil di sidebar aplikasi Files |
| Windows | huruf drive pilihan Anda (mis. `S:`), tampil di *This PC* |

## Batasan

- **Bukan sinkronisasi dua arah.** Tanpa internet, hanya file yang sudah ada di cache yang bisa
  dibuka. Belum ada mode mirror.
- **Tidak ada ikon status per file** di file manager, dan tidak ada link berbagi.
- **S3 bukan filesystem.** Mengganti nama folder besar berarti menyalin lalu menghapus setiap
  objek di sisi server, jadi lambat. Waktu modifikasi yang tampil adalah waktu unggah.
- Perubahan yang dibuat pihak lain di bucket baru terlihat setelah daftar folder dimuat ulang
  (paling lama 1 menit).

## Memasang

Installer dibuat oleh GitHub Actions (`.github/workflows/release.yml`) untuk setiap tag `v*` dan
dilampirkan ke halaman [Releases](https://github.com/xfrends/awan-drive/releases). Selama belum
ada rilis yang diterbitkan, bangun sendiri dari kode sumber (lihat [Pengembangan](#pengembangan)).

- **Ubuntu**: pasang berkas `.deb` (`sudo apt install ./awan-drive_*.deb`). Paket `fuse3` ikut
  terpasang sebagai dependensi. AppImage juga tersedia, tetapi AppImage sendiri butuh
  `libfuse2`.
- **Windows**: jalankan installer `.exe`. Bila [WinFsp](https://winfsp.dev) belum ada,
  installer memasangnya (Windows akan meminta izin administrator).

## Cara pakai

### Menambah drive

Klik **Tambah drive**, lalu ikuti lima langkahnya:

1. **Penyedia**: pilih layanan tempat bucket Anda disimpan. Pilihan ini menentukan isian apa
   yang diminta di langkah berikutnya.
2. **Kredensial**: isi endpoint dan region (bila diminta), access key ID, dan secret access
   key, lalu klik **Tes koneksi**. Kredensial dicek langsung ke penyedia sebelum lanjut.
3. **Bucket**: pilih bucket dari daftar. Kalau key Anda tidak boleh melihat daftar bucket,
   ketik nama bucket-nya. Bisa juga hanya memakai satu folder di dalam bucket.
4. **Drive**: beri nama drive (nama ini yang tampil di file manager), pilih huruf drive di
   Windows, atur batas cache, dan pilih apakah drive dipasang otomatis.
5. **Selesai**: drive langsung dipasang. Klik **Buka di file manager** untuk melihatnya.

| Pilih penyedia | Isi kredensial |
| --- | --- |
| ![Langkah 1: pilih penyedia](docs/screenshots/stepper-penyedia.png) | ![Langkah 2: kredensial](docs/screenshots/stepper-kredensial.png) |

### Penyedia

| Penyedia | Endpoint | Region |
| --- | --- | --- |
| Amazon S3 | tidak perlu diisi | wajib, mis. `ap-southeast-3` |
| Cloudflare R2 | `https://<account-id>.r2.cloudflarestorage.com` (dashboard R2, bagian "S3 API") | `auto` |
| Backblaze B2 | mis. `https://s3.us-west-004.backblazeb2.com` (halaman detail bucket) | tidak ada |
| Wasabi | mis. `https://s3.ap-southeast-1.wasabisys.com`, sesuai region bucket | opsional |
| DigitalOcean Spaces | mis. `https://sgp1.digitaloceanspaces.com`, tanpa nama Space di depannya | tidak ada |
| MinIO | alamat API MinIO Anda, bukan alamat konsolnya | tidak ada |
| Lainnya | alamat S3 API dari penyedia Anda | opsional |

MinIO dan "Lainnya" memakai alamat gaya path (`endpoint/bucket`) secara default. Untuk penyedia
lain, opsi ini bisa dinyalakan di bagian **Lanjutan** pada langkah Kredensial.

### Mengelola drive

Bagian **Drive saya** menampilkan satu baris per drive: nama, status, bucket, dan lokasinya.

| Status | Arti |
| --- | --- |
| Terpasang | Drive tampil di file manager dan siap dipakai |
| Mengunggah N file | Ada file yang masih diunggah dari cache ke bucket |
| Memasang… | Drive sedang dipasang |
| Tidak terpasang | Drive tersimpan, tetapi tidak tampil di file manager |
| Gagal dipasang | Pemasangan gagal; penyebabnya tertulis di bawah nama drive |

- **Buka** membuka drive di file manager; **Lepas** melepasnya. Bila masih ada unggahan atau ada
  program yang membuka file di drive itu, Awan Drive bertanya dulu.
- **Pasang**, **Ubah**, dan **Hapus** tersedia saat drive tidak terpasang. Saat mengubah drive,
  secret key boleh dikosongkan untuk memakai yang sudah tersimpan.
- **Hapus** menghapus pengaturan, secret key tersimpan, dan cache drive itu dari komputer. Isi
  bucket tidak disentuh.

### Pengaturan dan tray

- Bagian **Pengaturan** berisi pilihan **Jalankan Awan Drive saat login** dan tombol **Keluar**.
  Saat dijalankan otomatis, Awan Drive langsung ke tray tanpa membuka jendela, lalu memasang
  drive yang ditandai pasang otomatis.
- Menutup jendela tidak melepas drive: Awan Drive tetap berjalan di tray. Menu tray berisi
  **Buka Awan Drive** dan **Keluar**.
- **Keluar** melepas semua drive lalu menutup aplikasi.

## Troubleshooting

| Gejala | Yang dicek |
| --- | --- |
| Peringatan "FUSE 3 belum terpasang" (Ubuntu) | `sudo apt install fuse3`, lalu buka ulang Awan Drive |
| Peringatan "WinFsp belum terpasang" (Windows) | Pasang dari [winfsp.dev](https://winfsp.dev), lalu buka ulang Awan Drive |
| "Access key atau secret key ditolak" | Salin ulang kedua key; periksa spasi yang ikut tersalin |
| "Server penyimpanan tidak bisa dihubungi" | Alamat endpoint (termasuk `https://`) dan koneksi internet |
| "Bucket atau folder itu tidak ditemukan" | Ejaan nama bucket dan folder; untuk Wasabi dan Spaces, endpoint harus sesuai region bucket |
| Langkah Bucket tidak menampilkan daftar, hanya kolom nama | Key tidak boleh melihat daftar bucket: ketik nama bucket yang boleh diaksesnya |
| "Lokasi drive sedang dipakai atau foldernya tidak kosong" | Folder di `~/AwanDrive/<nama drive>` harus kosong sebelum drive dipasang |
| "Secret key drive ini tidak ada di penyimpanan kunci" | **Ubah** drive itu, lalu isi secret key lagi |
| Drive gagal dipasang tanpa pesan yang jelas | Log rclone drive itu, lihat lokasi berkas di bawah |

Lokasi pengaturan, cache, dan log ada di tabel [berkas yang dipakai app](#struktur).

## Pengembangan

Prasyarat di Ubuntu:

```bash
# Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Library sistem untuk Tauri, keyring, dan FUSE
sudo apt install -y build-essential pkg-config libssl-dev libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libxdo-dev libdbus-1-dev fuse3
```

Lalu:

```bash
npm install
npm run app:dev      # unduh rclone (sekali) lalu jalankan app dengan hot reload
npm run app:build    # buat installer untuk sistem ini (target/release/bundle/)
```

| Perintah | Fungsi |
| --- | --- |
| `npm run dev` | Antarmuka saja di browser (`http://127.0.0.1:1420`), dengan backend tiruan |
| `npm run typecheck` | Periksa tipe TypeScript |
| `cargo test -p awan-core` | Unit test core |
| `npm run e2e` | Uji end-to-end: server S3 lokal (`rclone serve s3`), mount FUSE, salin dua arah |
| `npm run fetch-rclone [target]` | Unduh rclone versi ter-pin (checksum diverifikasi) |
| `npm run fetch-winfsp` | Unduh installer WinFsp ter-pin (hanya untuk build Windows) |

### Struktur

```
index.html           kerangka jendela: bagian di kiri, panel di kanan, dialog penyiapan
src/                 antarmuka: stepper.ts, drives.ts, providers.ts, api.ts, messages.ts
docs/                situs GitHub Pages (Indonesia dan Inggris) beserta screenshot
crates/core/         awan-core: semua logika tanpa GUI
  config.rs          model drive + drives.json
  secrets.rs         penyimpanan kunci sistem
  rclone.rs          argumen & environment rclone, tes koneksi, klasifikasi error
  mount.rs           memasang, memantau, melepas mount
  platform.rs        beda Linux/Windows: lokasi mount, cek FUSE/WinFsp
  tests/e2e.rs       uji end-to-end
src-tauri/           app desktop: jendela, tray, perintah (lapisan tipis di atas awan-core)
scripts/             fetch-rclone.mjs, fetch-winfsp.mjs, e2e.sh
```

Berkas yang dipakai app saat berjalan (Ubuntu; di Windows di bawah `%APPDATA%` /
`%LOCALAPPDATA%`):

| Lokasi | Isi |
| --- | --- |
| `~/.config/id.web.frendi.awandrive/drives.json` | Pengaturan drive (tanpa secret key) |
| `~/.cache/id.web.frendi.awandrive/drives/<id>/` | Cache file tiap drive |
| `~/.local/share/id.web.frendi.awandrive/logs/<id>.log` | Log rclone tiap drive |

### Memperbarui rclone atau WinFsp

Versi dan SHA-256 keduanya di-pin di `scripts/fetch-rclone.mjs` dan
`scripts/fetch-winfsp.mjs`. Ubah versi beserta hash-nya bersamaan.

## Status pengujian

- **Pendekatan mount** (rclone + FUSE di Ubuntu 24.04): diuji manual. Bucket dari server S3
  lokal ter-mount, file tersalin dua arah dengan isi identik, dan drive muncul di Files.
- **Antarmuka**: lolos typecheck dan build.
- **Core Rust** (Ubuntu 24.04, Rust 1.100): `cargo test -p awan-core` lolos, dan `npm run e2e`
  lolos (tes koneksi, simpan drive, mount, salin dua arah, hapus, lepas, bucket yang tidak ada).
- **App di Ubuntu** (24.04): sudah diuji dengan tangan dan belum ditemukan bug.
- **Paket `.deb`/AppImage**: belum diuji dengan tangan.
- **Windows**: belum diuji sama sekali (kode, installer, maupun pemasangan WinFsp).

Menemukan bug? Laporkan di [Issues](https://github.com/xfrends/awan-drive/issues).

## Lisensi

Open source dengan [Apache License 2.0](LICENSE): bebas dipakai, diubah, di-fork, dan
didistribusikan ulang, termasuk untuk keperluan komersial.

**Kredit wajib disertakan.** Jika kamu mem-fork proyek ini atau membangunnya ulang dengan nama atau
branding baru, kamu harus mempertahankan atribusi di [NOTICE](NOTICE) dan menampilkannya di versimu
(file NOTICE, README/dokumentasi, atau layar "About"/kredit), misalnya:

> Based on Awan Drive by Frendi Triarista (https://frendi.web.id)

Installer menyertakan perangkat lunak pihak ketiga dengan lisensinya sendiri: rclone (MIT) dan, di
Windows, installer WinFsp (GPLv3 dengan pengecualian FLOSS).

Copyright 2026 Frendi Triarista ([frendi.web.id](https://frendi.web.id)).
