# Awan Drive

Menampilkan bucket dari penyimpanan **S3-compatible** sebagai drive di file manager,
berdampingan dengan disk lokal, di **Windows** dan **Ubuntu desktop**. Seperti Google Drive
for desktop atau OneDrive, tetapi datanya ada di bucket Anda sendiri.

- **Stepper penyiapan**: pilih penyedia, isi kredensial, tes koneksi, pilih bucket, beri nama
  drive. Selesai, drive langsung muncul.
- **Seperti folder biasa**: copy/paste, drag-and-drop, dan buka file langsung dari aplikasi
  lain, dari dan ke disk lokal.
- **Tiga cara kerja**: *stream langsung* (dibaca langsung dari bucket, tidak ada yang
  diunduh), *stream + cache* (file diunduh saat dibuka dan disimpan di cache terbatas), atau
  *mirror* (salinan penuh di folder biasa, disinkronkan dua arah, bisa dipakai tanpa internet).
- **Penyedia**: Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, DigitalOcean Spaces, MinIO, dan
  layanan S3-compatible lain.
- **Beberapa drive sekaligus**, masing-masing bucket (atau folder di dalam bucket) sendiri.
- **Secret key di penyimpanan kunci sistem** (GNOME Keyring / Windows Credential Manager),
  tidak pernah ditulis ke file pengaturan.
- **Jalan di tray** dan bisa otomatis saat login.

Fitur tambahan, terpisah dari drive:

- **Terminal SSH dan lokal**: daftar server tersinkron dengan `~/.ssh/config`, login dengan
  password atau private key, tab dan panel split seperti Terminator.
- **Jendela file SFTP, FTP, FTPS**: dua panel (komputer ini dan server) dengan antrean transfer,
  mirip Termius.
- **Database MariaDB/MySQL, PostgreSQL, SQLite**: jelajahi dan ubah tabel, jalankan query SQL,
  langsung atau lewat host SSH, dengan *mode aman* (perubahan baru tersimpan setelah Commit).
  Ekspor, impor CSV, dump, dan diagram relasi tersedia tanpa program tambahan.

Ada juga **versi Android** dengan bucket, server, dan database yang sama, tanpa mount: lihat
[Android](#android).

Situs: <https://xfrends.github.io/awan-drive/>
([English](https://xfrends.github.io/awan-drive/en/))

![Jendela Awan Drive dengan tiga drive](docs/screenshots/daftar-drive.webp)

> Status: versi awal. Sudah diuji di Ubuntu dan belum ditemukan bug; Windows belum diuji. Lihat
> [Status pengujian](#status-pengujian).

## Cara kerja

```
Jendela (Vite + TypeScript)  ──>  Rust core  ──>  rclone mount   ──S3──>  bucket
  stepper, daftar drive           pengaturan,       FUSE / WinFsp (stream)
                                  kunci, mount,   rclone bisync
                                  sinkronisasi      folder biasa (mirror)
```

Terminal SSH, jendela file, dan jendela database tidak memakai rclone: core Rust sendiri yang
berbicara SSH/SFTP (russh), FTP/FTPS (suppaftp), dan MariaDB/PostgreSQL/SQLite (sqlx).

Awan Drive adalah antarmuka dan pengelola proses di atas [rclone](https://rclone.org) yang
ikut dibundel. Rclone yang me-mount bucket dan berbicara protokol S3; Awan Drive mengurus
penyiapan, penyimpanan kredensial, siklus hidup mount, tray, dan autostart.

Saat membuat drive, pilih salah satu dari tiga cara kerja. Drive yang sudah ada boleh berpindah
antara stream langsung dan stream + cache; mirror hanya bisa dipilih untuk drive baru, dan drive
mirror tidak bisa diubah ke cara lain.

| | Stream langsung | Stream + cache | Mirror |
| --- | --- | --- | --- |
| Membuka file | diambil dari bucket setiap kali | diambil sekali, lalu dari cache | dari disk |
| Ruang disk terpakai | tidak ada (kecuali file yang sedang diunggah) | sampai batas cache | sebesar isi bucket |
| Tanpa internet | tidak bisa dibuka | hanya file yang ada di cache | semua file |

**Stream langsung**: bucket di-mount tanpa cache baca.

- membuka file membacanya langsung dari bucket; data yang dibaca hanya lewat memori dan tidak
  ditulis ke disk. Membuka file yang sama lagi berarti mengambilnya lagi dari bucket;
- menyalin atau menyimpan file ke drive menampungnya di disk hanya sampai selesai diunggah, lalu
  dibersihkan (paling lama sekitar 10 detik setelahnya). Tampungan ini perlu karena kebanyakan
  program tidak bisa menyimpan file tanpa itu;
- berpindah dari stream + cache ke stream langsung menghapus cache drive itu;
- catatan: file manager bisa tetap membaca gambar dan video untuk membuat thumbnail (dan
  menyimpan thumbnail itu di cache-nya sendiri), sama seperti pada folder biasa.

**Stream + cache** (default): bucket di-mount, file diambil saat dibuka.

- membuka file mengunduhnya ke cache lokal (dibatasi, default 10 GB per drive);
- menyalin file ke drive menaruhnya di cache dulu lalu mengunggahnya di latar belakang. Daftar
  drive menampilkan jumlah file yang masih diunggah, dan Awan Drive bertanya dulu sebelum
  melepas drive atau keluar selagi masih ada unggahan. Unggahan yang terputus dilanjutkan saat
  drive dipasang lagi.

**Mirror**: seluruh isi bucket disalin ke folder biasa di komputer ini dan disinkronkan dua arah
dengan `rclone bisync`.

- folder diperiksa tiap 3 detik: perubahan (file baru, diubah, dihapus, diganti nama) dikirim ke
  bucket begitu berhenti berubah;
- bucket diperiksa tiap menit, jadi perubahan dari komputer atau orang lain ikut masuk; tombol
  **Sinkronkan** menyinkronkan saat itu juga;
- tanpa internet folder tetap bisa dipakai seperti biasa; statusnya menjadi *Offline* dan
  perubahan dikirim saat penyimpanan bisa dihubungi lagi;
- perubahan dibandingkan menurut isi (ukuran dan MD5), bukan waktu. MD5 file di komputer ini
  diingat, jadi hanya file yang berubah yang dibaca ulang;
- bila satu file diubah di dua tempat sebelum sempat tersinkron, versi di komputer ini tetap
  memakai namanya dan versi dari bucket disimpan di sebelahnya sebagai
  `nama.dari-bucket1.ext` (di kedua sisi). Tidak ada versi yang dibuang;
- pengaman: bila folder tiba-tiba kosong padahal bucket berisi (atau sebaliknya), atau sebagian
  besar file berubah atau terhapus sekaligus, sinkronisasi ditahan. Klik **Sinkronkan** untuk
  memutuskan: mengunduh/mengunggah ulang, atau meneruskan perubahan besar itu;
- **disk tidak pernah diisi sampai penuh.** Saat Mirror dipilih, langkah Drive menghitung isi
  bucket dan ruang kosong di disk; drive tidak bisa dibuat bila salinannya tidak muat dengan
  sisa cadangan 2 GB. Sebelum sinkronisasi pertama (dan setiap penggabungan ulang) hitungan itu
  diulang. Setiap sinkronisasi juga ditahan selama ruang kosong kurang dari 2 GB, dan bila disk
  penuh di tengah unduhan. Sinkronisasi yang ditahan karena disk dicoba lagi tiap 10 menit, atau
  saat **Sinkronkan** diklik;
- file kunci program office (`.~lock.*#`, `~$*`) dan folder sampah (`.Trash-*`) tidak
  disinkronkan.

Di mana drive muncul:

| Sistem | Stream langsung / Stream + cache | Mirror |
| --- | --- | --- |
| Ubuntu | `~/AwanDrive/<nama drive>`, tampil di sidebar aplikasi Files | folder `~/AwanDrive/<nama drive>` |
| Windows | huruf drive pilihan Anda (mis. `S:`), tampil di *This PC* | folder `%USERPROFILE%\AwanDrive\<nama drive>` |

## Akses dari perangkat lain

Terminal, file, dan web server komputer Anda (Ubuntu atau Windows) bisa dibuka dari laptop, PC, HP,
atau tablet lain, dari jaringan mana pun, tanpa port forwarding, IP publik, atau hak admin.
Perangkat tersambung langsung lewat WireGuard yang berjalan di dalam app. HP dan tablet hanya bisa
mengakses, tidak bisa diakses.

1. Di komputer yang ingin diakses: **Perangkat → Izinkan akses**, dan isi port web yang ingin
   dibagikan (bila ada). Kode QR langsung tampil.
2. Di HP: **Perangkat → Pindai kode QR** (kamera bawaan HP juga bisa). Di laptop atau PC lain: salin
   kodenya ke **Perangkat → +**. Kode berlaku sekali, selama 10 menit. Untuk perangkat berikutnya: **Pasangkan perangkat**.

Tidak perlu akun atau server. Perangkat saling menemukan lewat beberapa relay
[Nostr](https://nostr.com) publik sekaligus, jadi tetap jalan bila sebagian mati.

Yang perlu diketahui:

- **Relay hanya mempertemukan perangkat.** Pesannya terenkripsi dengan rahasia dari kode pairing.
  Yang terlihat oleh relay hanya alamat IP perangkat dan kapan perangkat itu terhubung. Terminal,
  file, dan web tidak lewat sana. Alamat publik perangkat ditanyakan ke server STUN Google dan Cloudflare.
- **Relay itu milik orang lain** dan bisa berhenti atau menolak kapan saja. Relay lain (`wss://…`) atau
  server sendiri bisa diisi di **Pakai server sendiri**; perangkat lalu harus dipasangkan ulang.
- **Perangkat yang dipasangkan mendapat terminal penuh** dan semua file user Anda di komputer itu.
  Aksesnya bisa dicabut kapan saja dari daftar perangkat, dan langsung berakhir.
- **Web dibuka di `http://127.0.0.1:<port>`** pada perangkat yang mengakses. Selama terbuka, aplikasi
  lain di perangkat itu juga bisa membukanya. Situs yang mengunci nama domain atau HTTPS bisa
  menolak alamat itu.
- Komputernya harus menyala, tidak sleep, user sudah login, dan Awan Drive berjalan (boleh di tray).
- Koneksi selalu langsung: bila kedua jaringan sama-sama ketat (sebagian kantor, hotspot, atau
  operator seluler), koneksi bisa gagal.

### Membagikan koneksi ke HP

**Perangkat → Bagikan koneksi…** di komputer mengirim salinan koneksi SSH/FTP, database, dan bucket
yang Anda centang, lengkap dengan password dan private key-nya, ke satu perangkat lewat tunnel. Di
perangkat itu, buka **Perangkat** dalam 10 menit dan ketuk **Simpan … kiriman**. Kiriman hanya ada di
memori komputer sampai diambil.

- Yang dikirim adalah salinan: mencabut akses tidak menghapusnya, dan perubahan harus dibagikan lagi
  (koneksi yang sama diperbarui, tidak menjadi dobel).
- Database di `localhost` komputer itu dibuka perangkat lewat komputer tersebut. File SQLite tidak ikut.
- Penerima yang berupa komputer tidak menyimpan bucket, karena drive di sana perlu lokasi sendiri.

### Server sendiri (opsional)

Untuk yang tidak ingin bergantung pada relay publik, folder `server/` berisi server penghubung kecil
untuk akun Cloudflare sendiri (paket gratis cukup):

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/xfrends/awan-drive/tree/main/server)

Isi `SERVER_KEY` dengan kata sandi buatan sendiri, minimal 16 karakter. Tanpa tombol itu:
`cd server && npm install && npm run deploy && npx wrangler secret put SERVER_KEY`. Lalu isi alamat dan
kuncinya di pengaturan akses komputer itu; perangkat lain mendapatkannya dari kode pairing.

## Batasan

- **Mode stream bukan sinkronisasi.** Tanpa internet, stream langsung tidak bisa membuka apa pun,
  dan stream + cache hanya file yang sudah ada di cache. Untuk kerja offline, pakai mode mirror.
- **Stream langsung lebih lambat untuk file yang sering dibuka**, karena setiap pembukaan
  mengambil ulang dari bucket (dan menambah pemakaian bandwidth/egress di penyedia).
- **Mode mirror butuh ruang disk sebesar isi bucket** (Awan Drive menolak membuatnya bila tidak
  muat), dan perubahan di bucket baru masuk pada sinkronisasi berikutnya (paling lama 1 menit).
  Menghitung isi bucket besar butuh waktu, karena setiap objek didaftar.
- **Tidak ada ikon status per file** di file manager, dan tidak ada link berbagi.
- **S3 bukan filesystem.** Mengganti nama folder besar berarti menyalin lalu menghapus setiap
  objek di sisi server, jadi lambat. Waktu modifikasi yang tampil adalah waktu unggah.
- Perubahan yang dibuat pihak lain di bucket baru terlihat setelah daftar folder dimuat ulang
  (stream) atau sinkronisasi berikutnya (mirror), paling lama 1 menit.

## Memasang

Installer dibuat oleh GitHub Actions (`.github/workflows/release.yml`) untuk setiap tag `v*` dan
dilampirkan ke halaman [Releases](https://github.com/xfrends/awan-drive/releases). Unduh versi
terbaru dari sana, atau bangun sendiri dari kode sumber (lihat [Pengembangan](#pengembangan)).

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
4. **Drive**: pilih cara kerja (stream langsung, stream + cache, atau mirror), beri nama drive
   (nama ini yang tampil di file manager), pilih huruf drive di Windows (selain mirror), dan
   atur batas cache (stream + cache saja). Pilih juga apakah drive dipasang (atau disinkronkan)
   otomatis.
5. **Selesai**: drive stream langsung dipasang; drive mirror mulai menyalin isi bucket ke
   foldernya. Klik **Buka di file manager** untuk melihatnya.

| Pilih penyedia | Isi kredensial |
| --- | --- |
| ![Langkah 1: pilih penyedia](docs/screenshots/stepper-penyedia.webp) | ![Langkah 2: kredensial](docs/screenshots/stepper-kredensial.webp) |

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

Drive mirror punya status sendiri:

| Status | Arti |
| --- | --- |
| Tersinkron | Folder dan bucket sama; waktu sinkron terakhir tertulis di bawahnya |
| Menunggu sinkron / Menyinkronkan… | Ada perubahan yang sedang atau akan dikirim |
| Offline | Penyimpanan tidak bisa dihubungi; folder tetap bisa dipakai |
| Sinkron ditahan | Pengaman aktif (folder atau bucket kosong, perubahan besar); klik **Sinkronkan** |
| Disk tidak cukup / Disk penuh | Isi bucket tidak muat, atau ruang kosong tinggal kurang dari 2 GB; sinkronisasi ditahan |
| Sinkron gagal | Penyebabnya tertulis di bawah nama drive; dicoba lagi otomatis |
| Sinkron berhenti | Drive dihentikan; folder tetap bisa dipakai, perubahan dikirim saat **Mulai** |

- **Buka** membuka drive di file manager; **Lepas** melepasnya. Bila masih ada unggahan atau ada
  program yang membuka file di drive itu, Awan Drive bertanya dulu.
- **Pasang**, **Ubah**, dan **Hapus** tersedia saat drive tidak terpasang. Saat mengubah drive,
  secret key boleh dikosongkan untuk memakai yang sudah tersimpan.
- **Hapus** menghapus pengaturan, secret key tersimpan, dan cache drive itu dari komputer. Isi
  bucket tidak disentuh.
- Drive mirror memakai **Sinkronkan**, **Hentikan**, dan **Mulai** sebagai ganti Pasang/Lepas.
  **Buka** selalu tersedia karena foldernya ada di komputer ini. Mengganti nama drive mirror ikut
  memindahkan foldernya. **Hapus** pada drive mirror tidak menghapus foldernya: file di sana
  tetap ada. Bila drive dibuat lagi di folder yang sama, isinya digabung dengan bucket tanpa
  menimpa apa pun (file yang berbeda disimpan dua-duanya).

### Terminal (lokal dan SSH)

Bagian **SSH** menyimpan daftar server dan membuka terminal, mirip Termius. Semua sesi terbuka
sebagai **tab** di satu jendela terminal, dan tiap tab bisa dibagi menjadi beberapa panel seperti
Terminator.

- **Terminal lokal** membuka shell di komputer ini (shell bawaan pengguna di Ubuntu, `cmd`
  di Windows).
- **Tambah host**: isi nama, alamat, port (bawaan 22), username, lalu pilih cara login:
  - **Password**: disimpan di penyimpanan kunci sistem, bukan di file biasa.
  - **Private key (PEM)**: pilih file key (PEM, OpenSSH, atau PuTTY `.ppk`). Hanya **lokasi**
    file yang disimpan; file dibaca setiap kali terhubung, jadi jangan dipindah atau dihapus.
    Passphrase (bila ada) disimpan di penyimpanan kunci sistem.
- **Cari**: kolom cari di atas daftar menyaring host berdasarkan nama, `user@host`, atau port.
  Ctrl+F memindahkan kursor ke kolom itu; Escape mengosongkannya.
- **Hubungkan** menambah tab SSH ke jendela terminal (jendelanya dibuka bila belum ada).
  Tombol **+** di jendela terminal juga bisa membuka tab lokal atau tab ke host mana pun.
- Saat split (tombol, menu klik kanan, atau Ctrl+Shift+O / Ctrl+Shift+E) muncul pilihan isi
  panel baru, sama seperti tab baru: **Sama seperti panel ini** (langsung Enter), terminal
  lokal, atau salah satu host SSH. Panah atas/bawah berpindah antarpilihan. Garis pemisah antarpanel bisa digeser (klik dua kali untuk membagi rata).
  Klik kanan pada panel membuka menu salin, tempel, split, dan tutup.
- Shell yang keluar normal (`exit`, Ctrl+D) menutup panelnya. Bila koneksi putus atau proses
  keluar dengan error, panel tetap ada dan Enter membukanya lagi.
- Saat pertama kali terhubung ke sebuah server, sidik jari kunci server ditampilkan untuk
  dipercayai. Bila kunci itu kemudian berubah, koneksi ditolak sampai Anda memilih
  **Lupakan kunci lama**.
- Menutup jendela terminal saat masih ada sesi terbuka akan ditanyakan dulu.

#### Sinkron dengan `~/.ssh/config`

Daftar host tersinkron dua arah dengan `~/.ssh/config`, file yang juga dibaca perintah `ssh`.

- Setiap `Host` di file itu (yang namanya jelas, bukan pola seperti `Host *`) muncul di menu
  SSH. Nilainya dibaca seperti cara `ssh` membacanya: untuk tiap opsi, nilai pertama yang
  ditemukan yang berlaku, termasuk dari `Host *` dan file `Include`. Yang dipakai app adalah
  `HostName`, `User`, `Port`, dan `IdentityFile`. Bila tidak ada `IdentityFile`, dipakai key
  bawaan (`~/.ssh/id_ed25519`, `id_ecdsa`, `id_rsa`) yang ada. Opsi lain seperti `ProxyJump`
  tetap tersimpan di file tetapi belum dipakai oleh terminal Awan Drive.
- Menambah host dengan pilihan **Simpan di ~/.ssh/config** (bawaan) menulis blok `Host` baru,
  diletakkan sebelum `Host *` supaya nilainya tidak kalah oleh nilai umum. Mengubah dan menghapus
  hanya menyentuh blok host itu; komentar, blok lain, `Match`, `Include`, dan opsi yang tidak
  dikenal app dibiarkan. Host yang ada di file `Include` atau yang satu bloknya berisi beberapa
  nama ditampilkan **baca saja**.
- Sebelum app pertama kali mengubah file, salinan aslinya disimpan sebagai
  `~/.ssh/config.awan-drive.bak`. File ditulis dengan izin `600`.
- Password tidak bisa ditulis di format ssh config, jadi tetap di penyimpanan kunci sistem.
  Catatan host mana yang login dengan password disimpan app di `ssh_config_hosts.json`.
- Tanpa centang **Simpan di ~/.ssh/config**, host hanya disimpan di app. Mencentang atau
  menghapus centang saat mengubah host akan memindahkannya.
- **Impor** memilih file berformat ssh config lalu menyalin setiap blok `Host`-nya apa adanya
  (termasuk opsi lain) ke `~/.ssh/config`. Host yang namanya sudah ada dilewati; `Host *` dan
  `Match` tidak ikut disalin.
- **Ekspor** menulis semua host ke satu file berformat ssh config: blok dari `~/.ssh/config`
  disalin apa adanya, host yang hanya di app dibuatkan bloknya. Password dan passphrase tidak
  ikut diekspor.

#### File: SFTP, FTP, FTPS

Tombol **File** di tiap host membuka jendela file dua panel seperti Termius: komputer ini di
kiri, server di kanan, dan antrean transfer di bawah.

- Host SSH dibuka lewat **SFTP** dengan login dan pemeriksaan kunci server yang sama seperti
  terminal. Host **FTP** dan **FTPS** ditambahkan lewat pilihan **Protokol** di dialog host;
  host itu hanya punya jendela file (tanpa terminal), selalu login dengan password, dan disimpan
  di app saja (`~/.ssh/config` hanya untuk SSH, jadi ikut tidak diekspor).
- FTPS memakai TLS explicit (`AUTH TLS`). Sertifikat yang dijamin otoritas publik langsung
  dipercaya; sertifikat lain (misalnya self-signed) ditanyakan dulu dengan sidik jarinya, lalu
  diingat bersama kunci server SSH. FTP biasa tidak terenkripsi, dan diberi tanda di daftar host.
- Pindahkan file dengan menyeret ke panel lain, klik dua kali pada file, tombol
  **Unggah**/**Unduh**, atau menu klik kanan. Folder disalin beserta isinya, dan app bertanya dulu
  sebelum menimpa nama yang sudah ada. Transfer bisa dihentikan; file yang setengah tersalin
  dihapus. FTP memakai koneksi terpisah untuk tiap transfer, jadi menjelajah tetap jalan.
- Menu klik kanan juga untuk ganti nama, hapus (folder beserta isinya), folder baru, salin lokasi,
  dan **Izin** (chmod) di sisi server.

| Tombol (di daftar file) | Fungsi |
| --- | --- |
| Enter / klik dua kali | Buka folder, atau salin file ke panel lain |
| Backspace | Naik satu folder |
| Delete | Hapus |
| F2 | Ganti nama |
| F5 | Muat ulang |
| Ctrl+A | Pilih semua |
| Ctrl+L | Ketik lokasi folder |
| Tab | Pindah ke panel lain |

| Pintasan | Fungsi |
| --- | --- |
| Ctrl+Shift+O | Bagi panel atas-bawah |
| Ctrl+Shift+E | Bagi panel kiri-kanan |
| Ctrl+Shift+W | Tutup panel |
| Ctrl+Shift+T | Tab terminal lokal baru |
| Ctrl+Shift+C / Ctrl+Shift+V | Salin / tempel |
| Alt+panah | Pindah ke panel di sebelahnya |
| Ctrl+PageUp / Ctrl+PageDown | Pindah tab |
| Ctrl++ / Ctrl+- / Ctrl+0 (atau Ctrl+scroll) | Perbesar / perkecil / ukuran teks normal, untuk semua panel; ukurannya diingat |
| Ctrl+Shift+Q | Tutup jendela terminal |

### Database (MariaDB, PostgreSQL, SQLite)

Bagian **Database** menyimpan koneksi ke MariaDB/MySQL, PostgreSQL, dan file SQLite. Tombol **Buka**
memunculkan jendela database: daftar database beserta isinya (tabel, view, fungsi, dan lainnya) di
kiri, tab di kanan.

- **Cari**: kolom cari di atas daftar koneksi menyaring koneksi, sama seperti di bagian SSH
  (Ctrl+F untuk ke kolom itu).
- **Koneksi**: server, port, user, password, database awal, dan enkripsi TLS (kalau tersedia,
  wajib, atau mati). Password disimpan di penyimpanan kunci sistem. **Tes koneksi** mencoba
  menghubungkan sebelum disimpan.
- **Lewat SSH**: pilih host SSH yang sudah tersimpan. App login seperti terminal (dengan
  pemeriksaan kunci server yang sama), lalu meneruskan koneksi database lewat SSH. Alamat server
  ditulis seperti yang terlihat dari host SSH, biasanya `127.0.0.1`. SQLite hanya untuk file di
  komputer ini.
- **Tab tabel**: **Data** (100 baris per halaman, urutkan dengan klik judul kolom, saring dengan
  kondisi `WHERE` atau tombol **Saring…**), **Struktur** (kolom, tipe, null, bawaan, primary key, indeks), dan **SQL**
  (perintah `CREATE`-nya).
- **Database** (tombol ⋯ di samping daftar database): buat, ubah, dan hapus. MariaDB: set karakter
  dan collation. PostgreSQL: nama dan pemilik, serta buat/ganti nama/hapus schema. Menghapus
  meminta namanya diketik. File SQLite baru dibuat dari dialog koneksi (tombol **Baru…**);
  menghapus koneksinya tidak menghapus filenya.
- **Desain tabel** (tombol + di atas daftar tabel, atau klik kanan → **Desain tabel**): kolom,
  primary key, indeks, foreign key, dan check. SQL-nya selalu ditampilkan sebelum dijalankan.
  Nilai bawaan ditulis sebagai SQL (`'teks'`, `0`, `now()`). Kolom terhitung dan indeks khusus
  (sebagian, ekspresi, FULLTEXT) dipertahankan, tapi hanya bisa dihapus di sini, tidak diubah.
- **Klik kanan tabel**: ganti nama, duplikat (dengan atau tanpa baris), kosongkan, hapus.
  Ctrl+klik atau Shift+klik memilih beberapa tabel untuk dikosongkan atau dihapus sekaligus.
- **View, fungsi, prosedur, trigger**, juga event (MariaDB) serta materialized view dan sequence
  (PostgreSQL), dikelompokkan di bawah daftar tabel. Tombol + di tiap kelompok membuat yang baru
  dari contoh; klik objeknya (atau klik kanan → **Ubah SQL**) untuk mengubah definisinya. Fungsi dan
  prosedur bisa dipanggil lewat klik kanan → **Panggil di query baru**. Kalau server tidak bisa
  mengganti di tempat, objeknya dihapus lalu dibuat lagi (terlihat di pratinjau): di PostgreSQL dan
  SQLite dalam transaksi, di MySQL definisi lama dipasang lagi kalau yang baru gagal. Di PostgreSQL,
  hak akses, komentar, pemilik, dan indeks, trigger, atau rule-nya ikut dipasang lagi (hak dan komentar per
  kolom tidak). Mengganti namanya di SQL berarti mengganti nama: yang lama dihapus. `sql_mode` dan zona
  waktu objek MariaDB/MySQL tetap seperti saat dibuat.
- **User dan hak akses** (tombol ⋯, MariaDB/MySQL dan PostgreSQL): buat dan hapus user, ganti
  password, beri dan cabut hak pada server, database, schema, atau tabel. Password tidak pernah
  ditampilkan di pratinjau SQL. Di PostgreSQL, hak schema dan tabel yang tampil adalah milik
  database yang sedang dipakai.
- **SQLite** hanya bisa mengubah sebagian hal lewat `ALTER TABLE`; selebihnya app membuat ulang
  tabelnya dalam satu transaksi tersendiri yang langsung tersimpan. Indeks, trigger, dan
  nomor otomatis ikut dipulihkan. Tabel yang memakai sesuatu yang akan hilang (misalnya
  `ON CONFLICT` atau foreign key `DEFERRABLE`) ditolak dan perlu diubah lewat SQL.
- **Mengubah baris**: klik dua kali sel untuk mengubah nilainya, klik kanan untuk menjadikan NULL
  atau membuka formulir baris, **Tambah baris**, dan **Hapus** untuk baris yang dipilih. Baris
  ditemukan lewat primary key-nya, jadi tabel tanpa primary key dan view hanya bisa dibaca di
  sini (ubah lewat SQL). Nilai selalu dikirim sebagai parameter, tidak disisipkan ke SQL.
- **Banyak baris sekaligus**: **Tempel baris…** (atau Ctrl+V di tabel) memasukkan sel yang disalin
  dari spreadsheet; baris pertama berisi nama kolom dikenali, dan kalau satu baris gagal tidak ada
  yang masuk. Pilih beberapa baris lalu klik kanan sel untuk mengisi kolom itu di semuanya, atau
  **Duplikat baris…** untuk formulir yang sudah terisi.
- **Teks panjang, JSON, dan file**: nilai berbaris-baris dibuka di editor tersendiri (dengan
  **Rapikan JSON**). Kolom biner bisa diisi dari file (maksimal 256 MB, dan server biasanya
  membatasi lebih kecil) atau disimpan ke file lewat klik kanan.
- **Query SQL** (tombol + atau Ctrl+T): Ctrl+Enter menjalankan perintah di kursor atau yang
  dipilih, Ctrl+Shift+Enter semuanya. Tiap hasil tampil sebagai tabel (maksimal 1000 baris)
  atau jumlah baris yang terpengaruh. Editor mewarnai SQL dan menawarkan nama tabel, kolom, dan kata
  kunci (Tab menerima yang teratas, panah lalu Enter memilih); Ctrl+F mencari dan mengganti.
- **Hentikan, Explain, Rapikan**: **Hentikan** membatalkan query yang sedang berjalan tanpa memutus
  koneksi (lewat koneksi kedua ke server). Perubahan lain yang belum di-commit tetap ada, kecuali di
  SQLite: menghentikan perintah yang sedang mengubah data bisa me-rollback seluruh transaksinya, dan
  app memberi tahu. **Explain** menampilkan rencana perintah tanpa menjalankannya; **Rapikan** menata
  ulang SQL (atau bagian yang dipilih).
- **Query tersimpan dan riwayat**: Ctrl+S menyimpan query dengan nama. Tombol **Tersimpan dan
  riwayat** menampilkan query tersimpan dan 500 perintah terakhir untuk koneksi itu. Riwayat bisa
  dimatikan dan dikosongkan; SQL yang memuat kata `PASSWORD` atau `IDENTIFIED` tidak dicatat.
  Menghapus koneksi ikut menghapus query tersimpan dan riwayatnya.
- **Menyaring dan mengikuti relasi**: **Saring…** menyusun syarat per kolom dan menuliskannya sebagai
  `WHERE` di kotak saring. Klik kanan sel untuk menampilkan hanya nilai itu, semua kecuali nilai itu,
  baris yang dirujuk foreign key-nya, atau baris tabel lain yang merujuk ke baris ini.
- **Ekspor** (**Berkas ▾** di tab tabel, klik kanan tabel, atau **Ekspor…** di tab query): CSV, JSON, atau
  SQL `INSERT`, untuk semua baris (tidak dibatasi 1000). Dari tab tabel, saringan dan urutannya ikut
  berlaku. Perubahan yang belum di-commit di jendela itu ikut diekspor. Di CSV, NULL ditulis sebagai sel
  kosong dan teks kosong sebagai `""`; nilai biner ditulis sebagai heksadesimal (`\x…`) di CSV dan JSON.
- **Impor CSV**: pratinjau, pemisah, dan pemetaan kolom sebelum dijalankan. Filenya harus UTF-8. Semua
  baris masuk atau tidak sama sekali, dan pesan kesalahan menyebut nomor barisnya.
- **Dump** (tombol ⋯): database yang sedang dipakai menjadi satu file SQL, dengan atau tanpa isinya, tanpa
  `mysqldump` atau `pg_dump`. Isinya keadaan pada satu saat, hanya yang sudah di-commit. Yang tidak ikut:
  user, pemilik, dan hak akses, serta opsi penyimpanan. `DEFINER` di MariaDB/MySQL dihilangkan. Beberapa hal
  yang jarang dipakai (misalnya sequence MariaDB, foreign table dan policy PostgreSQL, tabel virtual SQLite)
  juga tidak ikut, dan app menyebutkannya setelah selesai. Untuk cadangan yang penting, coba muat
  hasilnya ke database kosong.
- **Jalankan file SQL** (tombol ⋯): file sebesar apa pun, di koneksi tersendiri, jadi perubahannya tidak
  menunggu Commit; app meminta Anda mencentang bahwa ini dimengerti sebelum menjalankannya. Di PostgreSQL dan SQLite seluruh file bisa dibatalkan kalau ada yang gagal; di
  MariaDB/MySQL perintah sebelum yang gagal tetap berlaku. `DELIMITER` dan `COPY … FROM stdin` (hasil
  `pg_dump`) dikenali; perintah `psql` lain seperti `\connect` tidak.
- Ekspor, impor, dump, dan file SQL menampilkan kemajuannya dan bisa dihentikan.
- **Diagram** (tombol ⋯): tabel dan relasinya, hanya untuk dilihat. Geser dengan mouse, perbesar dengan roda,
  klik dua kali untuk membuka tabel. Letak kotak yang digeser tidak disimpan.
- **Proses server** (tombol ⋯, MariaDB/MySQL dan PostgreSQL): siapa menjalankan apa. Klik kanan untuk
  menghentikan query atau memutus koneksinya, sejauh hak user mengizinkan.
- **Mode aman** (menyala di tiap jendela baru): setiap perubahan, dari tabel maupun SQL, berjalan
  di dalam transaksi (`BEGIN`) dan belum tersimpan sampai **Commit** di bar atas; **Rollback**
  membatalkannya. Perubahan yang gagal dibatalkan sendiri tanpa merusak transaksinya. Jendela
  lain belum melihat perubahan sebelum di-commit. Menutup jendela atau keluar dari app dengan
  perubahan yang belum di-commit, atau saat ekspor, impor, dump, atau file SQL masih berjalan, akan
  ditanyakan dulu (lalu di-rollback). MariaDB langsung
  menyimpan `CREATE`, `ALTER`, `DROP`, `TRUNCATE`, dan `RENAME` walaupun di dalam transaksi, jadi
  app bertanya dulu sebelum menjalankannya. PostgreSQL dan SQLite bisa me-rollback perintah itu.
  Membuat, mengubah, atau menghapus database, dan membuat ulang tabel SQLite, juga langsung
  tersimpan; app mengatakannya sebelum dijalankan dan meminta perubahan yang menunggu
  diselesaikan dulu. Perintah `SELECT` tidak menunggu Commit, jadi fungsi yang mengubah data dan
  dipanggil lewat `SELECT` bisa langsung tersimpan. Tanpa mode aman, setiap perubahan langsung tersimpan.

| Tombol (di jendela database) | Fungsi |
| --- | --- |
| Ctrl+Enter / Ctrl+Shift+Enter | Jalankan perintah di kursor / semua |
| Ctrl+S / Ctrl+Shift+F | Simpan / rapikan query |
| Ctrl+F | Cari dan ganti di editor SQL |
| Ctrl+T | Query SQL baru |
| Ctrl+W | Tutup tab |
| F5 | Muat ulang tab |
| Enter / Escape (saat mengubah sel) | Simpan / batal |
| Delete | Hapus baris yang dipilih |

### Pengaturan dan tray

- Bagian **Pengaturan** berisi pilihan **Bahasa** (English atau Bahasa Indonesia; bawaannya
  English), **Jalankan Awan Drive saat login**, dan tombol **Keluar**. Bahasa berlaku untuk
  jendela utama, jendela terminal, dan menu tray.
  Saat dijalankan otomatis, Awan Drive langsung ke tray tanpa membuka jendela, lalu memasang
  drive yang ditandai pasang otomatis. Pilihan ini hanya bisa dinyalakan dari app yang terpasang
  (installer), bukan dari build pengembangan (`npm run app:dev`), karena build itu memuat
  antarmukanya dari server Vite yang tidak berjalan saat login.
- Keterangan tiap bagian di sidebar muncul sebagai tooltip saat kursor diarahkan ke sana.
  Daftar drive dan host yang panjang bisa digulir, sementara judul panel tetap di tempat.
- Menutup jendela tidak melepas drive: Awan Drive tetap berjalan di tray. Menu tray berisi
  **Open Awan Drive / Buka Awan Drive** dan **Quit / Keluar**, mengikuti bahasa yang dipilih.
- **Keluar** melepas semua drive lalu menutup aplikasi. Bila masih ada sesi terminal yang
  terbuka, Awan Drive bertanya dulu sebelum memutus sesinya.

## Android

Aplikasi Android dibangun dari kode yang sama (Tauri, awan-core, antarmuka yang sama) untuk
Android 11 ke atas. Unduh
[awan-drive-android.apk](https://github.com/xfrends/awan-drive/releases/download/android-latest/awan-drive-android.apk)
dari HP atau tablet (arm64), lalu buka berkasnya; Android akan meminta izin memasang aplikasi dari
browser itu. Versi baru dipasang menimpa yang lama tanpa menghapus pengaturan.

Yang tidak mungkin di HP ditiadakan, dan gantinya disesuaikan:

| | Desktop | Android |
| --- | --- | --- |
| Bucket | drive di file manager (mount atau mirror) | dijelajahi di dalam app, dan tampil di aplikasi **File** serta pemilih file aplikasi lain |
| SSH, SFTP, FTP, FTPS | ada | ada, dengan baris tombol Ctrl, Esc, Tab, dan panah di terminal |
| Database | ada | ada; file SQLite yang dipilih disalin dulu ke folder app |
| Terminal lokal, panel split, `~/.ssh/config`, tray, autostart | ada | tidak ada |
| Pengaturan | file JSON | satu database SQLite (`awan.db`) |
| Password, secret key, private key | penyimpanan kunci sistem | di database yang sama, dienkripsi AES-256-GCM; kuncinya dibungkus Android Keystore |

- **File yang diunduh** dan hasil ekspor masuk ke `Download/Awan Drive`. App tidak meminta izin
  penyimpanan, jadi file aplikasi lain dipilih lewat pemilih file Android (tombol unggah).
- **Lewat aplikasi File**, file dibuka dengan mengunduhnya utuh, dan yang diubah aplikasi lain
  diunggah saat ditutup. Bila unggahan itu gagal, hasilnya disimpan di `Download/Awan Drive`.
- **Private key** disalin ke dalam app saat dipilih. Menghapus host yang memakainya menghapus
  salinannya.
- **Sesi SSH dan transfer bisa terputus** bila app lama berada di latar belakang, karena Android
  menghentikan app yang tidak tampil.
- **Menghapus app menghapus semua pengaturannya**; pengaturan tidak ikut cadangan Google.

## Troubleshooting

| Gejala | Yang dicek |
| --- | --- |
| Peringatan "FUSE 3 belum terpasang" (Ubuntu) | `sudo apt install fuse3`, lalu buka ulang Awan Drive |
| Peringatan "WinFsp belum terpasang" (Windows) | Pasang dari [winfsp.dev](https://winfsp.dev), lalu buka ulang Awan Drive |
| "Access key atau secret key ditolak" | Salin ulang kedua key; periksa spasi yang ikut tersalin |
| "Server penyimpanan tidak bisa dihubungi" | Alamat endpoint (termasuk `https://`) dan koneksi internet |
| "Bucket atau folder itu tidak ditemukan" | Ejaan nama bucket dan folder; untuk Wasabi dan Spaces, endpoint harus sesuai region bucket |
| Langkah Bucket tidak menampilkan daftar, hanya kolom nama | Key tidak boleh melihat daftar bucket: ketik nama bucket yang boleh diaksesnya |
| "Lokasi drive sedang dipakai atau foldernya tidak kosong" | Folder di `~/AwanDrive/<nama drive>` harus kosong sebelum drive stream dipasang |
| Drive mirror berstatus *Offline* terus | Endpoint dan koneksi internet; perubahan menunggu dengan aman di folder |
| "Ruang disk tidak cukup untuk mirror" saat membuat drive | Isi bucket lebih besar dari ruang kosong: pakai mode Stream, atau pilih satu folder di dalam bucket |
| Drive mirror berstatus *Disk tidak cukup* atau *Disk penuh* | Kosongkan ruang disk lalu klik **Sinkronkan**, atau hapus drive itu dan buat ulang sebagai drive Stream |
| Muncul file `*.dari-bucket1.*` di drive mirror | File itu diubah di dua tempat; bandingkan keduanya lalu hapus yang tidak dipakai |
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

Untuk Android dibutuhkan juga JDK 21, Android SDK (platform dan build-tools), dan NDK, dengan
`JAVA_HOME`, `ANDROID_HOME`, dan `NDK_HOME` menunjuk ke sana:

```bash
rustup target add aarch64-linux-android x86_64-linux-android
npm run android:dev     # jalankan di HP atau emulator yang tersambung
npm run android:build   # APK untuk HP (arm64), di src-tauri/gen/android/app/build/outputs/apk/
```

APK rilis harus ditandatangani (`apksigner`) sebelum bisa dipasang. Setiap push ke branch
`android` melakukannya di GitHub Actions (`.github/workflows/android.yml`), dengan kunci dari secret
`ANDROID_KEYSTORE_BASE64` dan `ANDROID_KEYSTORE_PASSWORD`, dan menaruh APK di pra-rilis `android-latest`.

| Perintah | Fungsi |
| --- | --- |
| `npm run dev` | Antarmuka saja di browser (`http://127.0.0.1:1420`), dengan backend tiruan |
| `npm run typecheck` | Periksa tipe TypeScript |
| `cargo test -p awan-core` | Unit test core, termasuk SFTP terhadap server SFTP di dalam proses dan FTP/FTPS terhadap server FTP kecil yang dijalankan tes sendiri |
| `AWAN_TEST_MYSQL=user:pass@127.0.0.1:3306/db AWAN_TEST_POSTGRES=user:pass@127.0.0.1:5432/db cargo test -p awan-core --test db --test db_schema -- --include-ignored` | Uji jendela database terhadap server MariaDB/PostgreSQL sungguhan (membuat dan menghapus tabel `awan_*` di database itu, serta database `awan_test_*` dan user `awan_o'user`; user-nya perlu hak membuat database dan user) |
| `cargo test -p awan-core --test ssh -- --ignored` | Uji sesi SSH terhadap `sshd` pribadi di port acak (Linux; perlu `openssh-server` terpasang, tidak perlu root) |
| `(cd server && npm install && npm test)` | Uji server penghubung di komputer ini, tanpa akun Cloudflare |
| `cargo test -p awan-core --test remote -- --ignored` | Uji akses dari perangkat lain lewat relay publik dan server itu (perlu `npm install` di `server/` dan internet) |
| `AWAN_RCLONE=$PWD/src-tauri/binaries/rclone/rclone cargo test -p awan-core --test buckets -- --ignored` | Uji klien S3 versi Android terhadap server S3 lokal (`rclone serve s3`) |
| `npm run e2e` | Uji end-to-end: server S3 lokal (`rclone serve s3`); drive stream + cache (mount FUSE, salin dua arah), drive stream langsung (membaca tanpa menyimpan, tampungan unggah dibersihkan) dan drive mirror (sinkron dua arah, konflik, pengaman, offline, ganti nama) |
| `npm run fetch-rclone [target]` | Unduh rclone versi ter-pin (checksum diverifikasi) |
| `npm run fetch-winfsp` | Unduh installer WinFsp ter-pin (hanya untuk build Windows) |
| `python3 scripts/build-site.py` | Tulis ulang halaman situs di `docs/` (Indonesia dan Inggris) dari satu template; CSS, screenshot, dan video diedit langsung di `docs/` |

### Struktur

```
index.html           kerangka jendela: bagian di kiri, panel di kanan, dialog penyiapan
terminal.html        jendela terminal: tab, panel split, sesi lokal dan SSH
files.html           jendela file: komputer ini dan server (SFTP/FTP/FTPS), antrean transfer
db.html              jendela database: database dan tabel, tab data/struktur/query, mode aman
src/                 antarmuka: stepper.ts, drives.ts, hosts.ts, dbs.ts, terminal.ts, files.ts, db.ts, providers.ts, api.ts, messages.ts
  db/                bagian jendela database: daftar tabel, tab tabel, desainer, query, pratinjau SQL,
                     ekspor/impor/dump, saringan, diagram, proses server
  i18n.ts            teks antarmuka dalam English (bawaan) dan Bahasa Indonesia
  mobile.ts, mobile.css  yang berbeda di HP: satu jendela, tombol kembali, pemilih file
docs/                situs GitHub Pages (Indonesia dan Inggris) beserta screenshot
crates/core/         awan-core: semua logika tanpa GUI
  config.rs          model drive + drives.json
  secrets.rs         penyimpanan kunci sistem
  storage.rs         tempat menyimpan pengaturan: file (desktop) atau satu database SQLite dengan rahasia terenkripsi (Android)
  buckets.rs, s3.rs  bucket tersimpan dan klien S3 sendiri (Android, tanpa rclone)
  rclone.rs          argumen & environment rclone, tes koneksi, klasifikasi error
  mount.rs           memasang, memantau, melepas mount (stream)
  mirror.rs          sinkronisasi dua arah drive mirror (rclone bisync)
  platform.rs        beda Linux/Windows: lokasi mount, cek FUSE/WinFsp
  ssh.rs             host SSH (dari ~/.ssh/config dan ssh_hosts.json), impor/ekspor, kunci server yang dikenal, sesi SSH (russh)
  ssh_config.rs      membaca ~/.ssh/config seperti OpenSSH dan mengubah satu blok Host di tempat
  terminal.rs        event sesi terminal, shell lokal di PTY/ConPTY (portable-pty)
  files.rs           jendela file: SFTP (russh-sftp), FTP/FTPS (suppaftp), file lokal, transfer
  net/               akses dari perangkat lain: tunnel WireGuard di dalam app (boringtun + smoltcp), STUN, pairing,
                     pesan terenkripsi lewat relay Nostr atau server sendiri, server SSH/SFTP dan penerus port web
  db/                koneksi database dan jendela database: MariaDB/MySQL, PostgreSQL, SQLite (sqlx), tunnel SSH, mode aman,
                     desain tabel dan DDL per engine, ekspor/impor CSV, dump, file SQL
  tests/e2e.rs       uji end-to-end
  tests/ssh.rs       uji sesi SSH terhadap sshd lokal
  tests/remote.rs    uji pairing, terminal, file, dan web lewat relay publik dan server sendiri (`wrangler dev`)
  tests/ftp.rs       uji FTP dan FTPS terhadap server FTP kecil di dalam tes
  tests/db.rs        uji jendela database terhadap server MariaDB/PostgreSQL (lewat variabel lingkungan)
  tests/db_schema.rs uji buat/ubah/hapus database, tabel, objek lain, user, banyak baris, ekspor/impor, dan dump (SQLite selalu, server lain seperti di atas)
server/              server penghubung opsional untuk akses dari perangkat lain (Cloudflare Worker + Durable Object)
src-tauri/           app: jendela dan perintah (lapisan tipis di atas awan-core)
  src/commands.rs    perintah yang sama di desktop dan Android
  src/desktop.rs     drive, tray, dan jendela-jendela desktop
  src/mobile.rs      bucket, file HP, dan jembatan ke Kotlin
  gen/android/       proyek Android; Native.kt (kunci), BucketsProvider.kt (aplikasi File), MainActivity.kt
scripts/             net-probe.sh (uji tembus NAT antara komputer ini dan HP), fetch-rclone.mjs, fetch-winfsp.mjs, e2e.sh, build-site.py
```

Berkas yang dipakai app saat berjalan (Ubuntu; di Windows di bawah `%APPDATA%` /
`%LOCALAPPDATA%`):

| Lokasi | Isi |
| --- | --- |
| `~/.config/id.web.frendi.awandrive/drives.json` | Pengaturan drive (tanpa secret key) |
| `~/.ssh/config` | Host SSH yang tersinkron (dibaca dan ditulis app); salinan aslinya di `~/.ssh/config.awan-drive.bak` |
| `~/.config/id.web.frendi.awandrive/ssh_hosts.json` | Host SSH yang hanya disimpan di app (tanpa password/passphrase; private key hanya dirujuk lewat lokasinya) |
| `~/.config/id.web.frendi.awandrive/ssh_config_hosts.json` | Host `~/.ssh/config` mana yang login dengan password |
| `~/.config/id.web.frendi.awandrive/ssh_known_hosts.json` | Sidik jari kunci server SSH (dan sertifikat FTPS, sebagai `ftps://host:port`) yang sudah dipercayai |
| `~/.config/id.web.frendi.awandrive/remote.json` | Akses dari perangkat lain: nama, server atau relay, port web, perangkat dan komputer yang dipasangkan (tanpa kunci) |
| `~/.config/id.web.frendi.awandrive/db_connections.json` | Koneksi database (tanpa password) |
| `~/.config/id.web.frendi.awandrive/db_queries/` | Query tersimpan dan riwayat, satu file per koneksi (hanya bisa dibaca user Anda) |
| `~/.cache/id.web.frendi.awandrive/drives/<id>/` | Cache file tiap drive; untuk drive mirror, catatan sinkron terakhir (`bisync/`) dan MD5 yang diingat (`hashes/`) |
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
- **Mode mirror**: `npm run e2e` lolos (isi awal, dua arah, hapus, konflik, folder dikosongkan,
  offline lalu online lagi, berhenti/mulai, ganti nama, dibuat ulang di folder lama). Pola
  sinkronnya juga dicek manual terhadap MinIO. Belum diuji dengan tangan di app, dan belum
  terhadap penyedia S3 sungguhan.
- **App di Ubuntu** (24.04): sudah diuji dengan tangan dan belum ditemukan bug.
- **Jendela file**: `cargo test -p awan-core` menguji SFTP terhadap server SFTP di dalam proses,
  dan FTP/FTPS (termasuk sertifikat self-signed) terhadap server FTP kecil di dalam tes.
- **Jendela database**: `cargo test -p awan-core` menguji SQLite (menjelajah, mengubah baris,
  mode aman, mengubah struktur tabel, view, trigger, ekspor/impor, dump yang dimuat kembali); `tests/db.rs`, `tests/db_schema.rs`, dan `tests/db_review.rs` menguji MariaDB/PostgreSQL bila server uji diberikan lewat
  `AWAN_TEST_MYSQL` / `AWAN_TEST_POSTGRES`.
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
