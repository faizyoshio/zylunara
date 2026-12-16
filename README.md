# Zylunara

Yo bro, ini fondasi shell desktop ala macOS buat Windows 11 — menu bar, Dock,
pencarian cepat, panel kontrol, tema kaca — ditulis native di Rust, tanpa
Electron dan tanpa web view. Nama **Zylunara** adalah kata karangan baru yang dipilih
16 Des 2026; pencarian exact di web saat itu tidak menemukan pemakaian
sebelumnya (itu bukan jaminan merek dagang).

> **Status: Fase 9 — GPU blur + vsync di atas 8 fase roadmap**
> (menu bar + Dock + pencarian cepat + pengelola berkas + pusat
> kontrol & notifikasi + title bar aman opt-in + aplikasi
> bawaan + installer/updater/rilis), versi **0.19.0**. Di Windows 11 sekarang ada **menu bar** di atas yang
> beneran bisa diklik, jam hidup format Indonesia, tombol **Cari**,
> **Dock** di tengah di atas taskbar dengan magnifikasi pointer,
> dan **pencarian cepat** Ctrl+Alt+Space. Baru di Fase 4:
> **Zylunara Files** (`zylunara-files.exe`), pengelola berkas
> proses terpisah dengan sidebar folder/drive, breadcrumb, tab,
> grid/list virtualisasi, ikon asli per ekstensi, pratinjau
> metadata/teks/dimensi gambar, dan operasi salin/potong/tempel/
> hapus-ke-Recycle-Bin dengan konfirmasi aman. Tile **Berkas** di
> Dock membuka Files kalau binary-nya ada di samping shell
> (fallback Explorer), dan saat Files jadi jendela aktif, menu
> Berkas/Sunting/Tampilan/Jendela di bar jadi menu Files beneran
> lewat IPC named-pipe. Bar terdaftar sebagai AppBar, pengaturan
> di `%APPDATA%\Zylunara\settings.toml`, nggak ada yang
> disembunyikan permanen, Explorer nggak diganti, nggak ada
> injeksi/subclass. Baru di Fase 6: **title bar aman** — bawaan
> **mati**, opt-in per aplikasi dari menu Zylunara (aplikasi yang
> lagi aktif): caption aplikasi itu diselaraskan warnanya dengan
> tema Zylunara lewat atribut DWM resmi, plus tiga tombol
> merah/kuning/hijau di kiri caption jendela aktif (tutup/minimize/
> maximize-restore lewat pesan posted saja). Tombol native Windows
> tetap ada di kanan — ini bukan penggantian caption penuh, dan
> memang sengaja begitu: tanpa injeksi DLL, tanpa subclass jendela
> asing, tanpa hook global. Yang pengecualian keras (tidak bisa
> dioverride setting): exe anticheat yang dikenal, fullscreen,
> aplikasi admin (elevated), jendela sistem, dan aplikasi
> caption-kustom (browser, VS Code, Discord, Office, …) untuk
> overlay-nya. Jujur soal batasnya: game windowed/borderless yang
> tidak fullscreen dan tidak ada di daftar anticheat **bisa** lu
> opt-in sendiri — itu pilihan lu, bukan yang Zylunara sentuh
> diam-diam; jangan opt-in game yang anticheat-nya sensitif.
> Keluar dari Zylunara mengembalikan caption yang disentuh ke
> nilai aslinya sebelum disentuh (dibaca dulu lewat DWM; yang
> tidak terbaca balik ke bawaan Windows). Baru di Fase 7:
> **aplikasi bawaan** (`zylunara-apps.exe`, satu binary multi-call,
> proses terpisah per aplikasi): **Pengaturan Sistem** (semua
> field settings.toml, apply langsung; yang belum didukung shell
> tampil nonaktif + alasan, bukan toggle palsu), **Catatan**
> (satu .md per catatan di `%APPDATA%\Zylunara\catatan`, autosave
> atomik, cari/semat/keranjang), **Kalkulator** (mesin ekspresi,
> format angka id/en, riwayat), **Jam** (jam dunia offset tetap
> tanpa DST, stopwatch, timer, alarm selama Jam/shell jalan),
> **Terminal** (ConPTY + PowerShell/cmd, grid VT dasar, scrollback,
> salin/tempel dengan peringatan multi-baris), dan **Monitor
> Aktivitas** (proses CPU%/memori/thread/handle, urut/saring,
> akhiri tugas dengan konfirmasi + proses terlindungi — sekalian
> alat benchmark lawan baseline WacOS). Tile Pengaturan/Catatan/
> Kalkulator membuka aplikasi Zylunara kalau binary-nya ada di
> samping shell, fallback aplikasi Windows kalau tidak; Jam/
> Terminal/Monitor muncul di pencarian cepat. Tiap aplikasi
> satu-instance, menu-nya terdaftar ke bar lewat IPC, dan tetap
> jalan mandiri tanpa shell. Tes runtime Windows 11 tetap di akhir sesuai
> keputusan Mason; yang terverifikasi sejauh ini unit test +
> compile-check target Windows.

## Clean-room, bukan copy

Proyek ini ditulis dari nol dari konsep umumnya aja (shell bergaya macOS di
atas Windows). Kode, aset, ikon, teks, dan struktur file proyek lain yang
source-available **tidak** disalin ke sini. Semua string UI orisinal, dan
Bahasa Indonesia jadi bahasa kelas satu sejak awal, bukan terjemahan belakangan.

## Arsitektur singkat

```
crates/
  zylunara-core/    Logika murni, tanpa Win32, nol dependency.
                 settings · theme · dock · bar · clock · launch · menu
                 search · hotkey · i18n · geometry · animation · appbar
                 files · files_nav · files_view · files_ops
                 files_preview · tabs · control · control_panel
                 notifications · allowlist · titlebar · caption_theme
                 app · settings_ui · calc · clock_app · notes · proc · term
                 update (semver/manifest/jurnal/SHA-256/Ed25519)
  zylunara-ipc/     Codec pesan berversi shell <-> aplikasi (framing
                 biner, batas 64 KiB), dites di OS apa pun.
  zylunara-ui/      Helper raster DIB bersama (canvas, teks, ikon)
                 buat jendela aplikasi biasa.
  zylunara/         Binary shell. Windows: bar + Dock + pencarian +
                 server IPC. Non-Windows: pesan jelas + cek core.
  zylunara-files/   Binary Berkas proses terpisah. Windows: jendela
                 overlapped normal. Non-Windows: pesan + cek core.
  zylunara-apps/    Binary aplikasi bawaan multi-call:
                 pengaturan|catatan|kalkulator|jam|terminal|monitor,
                 proses terpisah per aplikasi, satu-instance.
  zylunara-updater/ Helper pembaruan: verifikasi manifest,
                 penukaran berjurnal, rollback.
installer/         Skrip NSIS per-pengguna (id/en).
scripts/           Packaging rilis (PowerShell + sh).
docs/
  ARCHITECTURE.md  Batas crate, rendering, IPC, keamanan
  ROADMAP.md       Fase-fase berikutnya + kriteria selesai tiap fase
```

Prinsipnya: keputusan (ukuran ikon, ranking hasil cari, warna tema, validasi
pengaturan) tinggal di `zylunara-core` dan dites otomatis. Lapisan Windows cuma
menggambar hasil keputusan itu. Detailnya di
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Install (pengguna akhir)

Jalankan `zylunara-0.8.0-setup.exe` dari rilis GitHub (atau zip
payload-nya diekstrak ke satu folder). Installer per-pengguna:
tanpa admin, program di `%LocalAppData%\Programs\Zylunara`,
pengaturan di `%APPDATA%\Zylunara\settings.toml`, autostart
saat sign-in **opsional dan bawaan mati**. Uninstall dari
Pengaturan Windows → Aplikasi: shell dihentikan anggun dulu
(AppBar dilepas), lalu program/shortcut/autostart dihapus;
pengaturan + catatan dipertahankan kecuali lu centang purge.
Selama build belum ditandatangani, SmartScreen akan
memperingatkan — itu jujur dicatat di catatan rilis.

## Build di Windows 11

Butuh:

1. [Rust](https://rustup.rs) stable (`rustup default stable`)
2. Visual Studio 2022 Build Tools (linker MSVC) — workload
   "Desktop development with C++"
3. Windows 10/11 SDK

Terus, dari folder proyek ini di PowerShell:

```powershell
cargo test -p zylunara-core -p zylunara-ipc   # tes logika inti + IPC
cargo run -p zylunara                        # menu bar + Dock muncul
cargo build --release -p zylunara -p zylunara-files -p zylunara-apps -p zylunara-updater
```

Binary release ada di `target\release\zylunara.exe`,
`zylunara-files.exe`, `zylunara-apps.exe`, dan
`zylunara-updater.exe`. **Penting:** taruh
keempatnya di folder yang sama supaya tile Berkas membuka Files,
tile Pengaturan/Catatan/Kalkulator membuka aplikasi bawaan, dan
menu aplikasi nyambung ke bar; kalau ada yang nggak ada, tile-nya
fallback ke aplikasi Windows dan shell tetap jalan normal.
Aplikasi bawaan juga bisa dijalankan langsung:
`zylunara-apps.exe pengaturan|catatan|kalkulator|jam|terminal|monitor`.

**Yang harus lu lihat:** bar kaca tipis di tepi atas layar (Zylunara +
Berkas/Sunting/Tampilan/Jendela/Bantuan di kiri; Cari/Kontrol/jam kayak
"Rab, 16 Des 2026  22.36" di kanan, tanpa tombol ✕ — keluar lewat menu
Zylunara), plus Dock kaca ramping di tengah bawah, melayang di atas
taskbar: ikon saja tanpa label permanen (nama aplikasi muncul sebagai
tooltip saat hover), separator setelah Berkas, titik kecil di bawah
ikon aplikasi yang lagi jalan. Isi Dock pertama kali dipilih otomatis
dari aplikasi nyata yang terdeteksi di Start Menu (browser, VS Code,
Discord, Steam, dst. dengan ikon aslinya) plus aplikasi bawaan
Zylunara; pilihan itu tersimpan sebagai pin di settings.toml. Jendela aplikasi yang dimaksimalkan
berhenti di bawah bar (reservasi AppBar), bukan ketutup bar.

**Yang bisa dicoba:**

- Klik **Zylunara** di bar: dropdown Tentang / Tema Terang (atau
  Gelap) / Keluar dari Zylunara. Ganti tema langsung kelihatan dan
  tersimpan — jalanin lagi, temanya tetap pilihan lu.
- Klik menu Berkas/Sunting/Jendela: itemnya tampil nonaktif (abu)
  selama aplikasi lain yang aktif. Begitu jendela **Files** yang
  aktif, menu itu berubah jadi menu Files beneran (folder baru,
  potong/salin/tempel, tampilan grid/list, tab baru, …) dengan
  shortcut-nya. Menu Tampilan punya ganti tema; Bantuan membuka
  Tentang.
- Esc atau klik di tempat lain menutup dropdown.
- Gerakin pointer di atas Dock: tile membesar ngikutin pointer
  dengan animasi spring yang mulus (masuk/keluar Dock juga
  mengembang/mengecil halus, nggak lompat). Dropdown menu muncul
  dengan fade + geser halus. Klik tile: aplikasinya kebuka, dan
  titik kecil muncul di bawah
  ikonnya selama aplikasi itu jalan, dan nama aplikasi muncul
  sebagai tooltip di atas ikon yang di-hover.
- Klik kanan tile Dock: menu konteks Buka … / Lepas dari Dock /
  Keluar dari Zylunara. Melepas tile menyimpannya ke `dock_pins`
  di settings.toml; Dock tidak diacak ulang oleh refresh indeks.
  Klik kanan di bar membuka menu Zylunara (di 2a klik kanan =
  keluar; sekarang nggak lagi, biar nggak kepencet).
- **Ctrl+Alt+Space** (atau tombol **Cari** di bar, atau menu
  Zylunara → Pencarian Cepat): panel pencarian muncul di tengah.
  Query kosong menampilkan saran; ketik buat nyaring aplikasi
  terinstall (shortcut Start Menu), berkas/folder di
  Desktop/Dokumen/Unduhan, dan pengaturan Windows/Zylunara.
  ↑/↓ milih (muter), Enter atau klik membuka, Esc/klik di luar
  menutup dan fokus balik ke aplikasi sebelumnya. Indeksnya di
  memori aja, dibangun di thread latar dengan batas keras, nggak
  ditulis ke disk dan nggak dikirim ke mana-mana; matikan indeks
  berkas dengan `search_index_files = false` di settings.toml.
  Shortcut bisa diganti lewat `search_hotkey = "ctrl+alt+space"`;
  kalau chord-nya dipakai aplikasi lain, Zylunara otomatis coba
  Ctrl+Shift+Space lalu Win+Alt+Space dan ngasih tahu di panel.
  Alt+Space sengaja bukan bawaan: itu accelerator menu sistem
  Windows dan bawaan launcher populer, paling rawan bentrok.
  Chord wajib mengandung Ctrl/Alt/Win (Shift doang ditolak, itu
  huruf kapital biasa). Hasil folder dibuka di Files kalau ada.
- **Files** (tile Berkas, atau `zylunara-files.exe [path]`):
  sidebar Rumah/Desktop/Dokumen/Unduhan/Gambar/Musik/Video
  (Known Folders, jadi redirect OneDrive bener) + Recycle Bin
  (lewat Explorer, jujur v1) + drive. Breadcrumb bisa diklik /
  diedit, back/forward/up (Alt+←/→/↑), tab Ctrl+T/Ctrl+W,
  filter dalam folder Ctrl+F, grid/list, sort nama/ukuran/
  tanggal/jenis, tampilkan berkas tersembunyi, pratinjau kanan.
  Scan folder async (generasi + batch), watch perubahan folder
  debounce, virtualisasi buat folder 10 ribu item, ikon asli
  per ekstensi dari shell Windows (cache). Operasi: salin/potong/
  tempel antar-Explorer (clipboard CF_HDROP), hapus ke Recycle
  Bin dengan konfirmasi bawaan **Batal** (Enter nggak pernah
  mengonfirmasi), hapus permanen Shift+Delete dengan konfirmasi
  terpisah, rename validasi nama Windows, folder/berkas teks
  baru, buka dengan aplikasi bawaan / "buka dengan". Tabrakan
  nama diputuskan dialog Windows — nggak pernah timpa diam-diam.
  Pratinjau: metadata, teks maks 64 KiB (deteksi biner), dimensi
  gambar dari header (PNG/JPEG/GIF/BMP/WebP); berkas cloud yang
  belum terunduh **tidak** dibaca supaya nggak memicu unduhan.
  Badge merah kecil di tile Berkas selama operasi berkas jalan.

**Pengaturan:** `%APPDATA%\Zylunara\settings.toml`, dibuat otomatis
saat pertama jalan dan boleh diedit tangan (bahasa, tema, kepekatan
kaca, ukuran/magnifikasi Dock, bar tampil atau nggak). Nilai rusak
diabaikan per baris dengan peringatan di stderr — shell tetap jalan.
Tulisnya atomik (file temp + rename).

**Cara keluar (selalu ada):** klik ✕ di bar atau pilih Keluar dari
Zylunara di menu Zylunara / menu konteks Dock / hasil pencarian.
Esc menutup menu/panel pencarian yang terbuka. Reservasi AppBar
dan shortcut global dilepas, desktop balik persis seperti semula.
Jalanin Zylunara dua kali juga aman: instance kedua memberi sinyal
instance pertama buat membuka pencarian, lalu keluar (mutex
satu-instance, fail-closed). Files juga satu-instance: jalanin
lagi dengan path akan membuka tab baru di jendela yang ada. Bar
dan Dock sembunyi otomatis saat aplikasi fullscreen jalan
(termasuk fallback deteksi kalau AppBar gagal), panel pencarian
ikut ditutup, dan hotkey nggak nyuri fokus dari game fullscreen.

**Keterbatasan Fase 8 yang disengaja:**

- Build ini **belum ditandatangani** (Authenticode): Windows
  SmartScreen akan memperingatkan saat installer diunduh, dan
  antivirus bisa false-positive ke shell topmost/autostart.
  Opsi + biaya signing dicatat di `docs/RELEASING.md`; jangan
  bayar sertifikat sebelum verifikasi kelayakan.
- Cek pembaruan **fail-closed**: kunci publik Ed25519 belum
  tertanam, jadi manifest apa pun ditolak dan toggle-nya di
  Pengaturan tampil nonaktif + alasan. Setelah Mason membuat
  keypair offline + repo GitHub rilis, baru dinyalakan.
- Tangkap notifikasi Windows menunggu paket/helper bertanda
  tangan (gerbang yang sama); panel notifikasi menyatakan itu
  terus terang.
- Installer NSIS + skrip PowerShell belum pernah dikompilasi/
  dijalankan di Windows/CI dari sisi pembuatnya (tidak ada
  makensis/pwsh di mesin build Linux) — jalan pertama di
  Windows/CI adalah bagian tes akhir.

**Keterbatasan Fase 7 yang disengaja:**

- Pengaturan Sistem: posisi Dock kiri/kanan, auto-hide, dan bar
  menu semua layar tampil nonaktif + alasan "segera" (shell belum
  menggambarnya); allowlist title bar diatur per aplikasi dari
  menu Zylunara, bukan editor mentah. Perubahan bahasa/tema
  langsung berlaku; geometri Dock + shortcut pencarian berlaku
  penuh setelah shell jalan ulang. Shortcut pencarian dipilih
  dari preset (edit bebas tetap bisa di settings.toml).
- Jam: offset zona tetap (tanpa database DST — London/New York/
  Sydney bisa meleset sejam saat DST mereka); alarm/timer
  berbunyi selama Jam atau shell berjalan, bukan scheduled task.
- Terminal: subset VT buat PowerShell/cmd (satu tab, tanpa mouse
  reporting/grafik/OSC-8, karakter lebar CJK/emoji satu sel);
  bukan pengganti Windows Terminal.
- Monitor Aktivitas: CPU% dinormalisasi 0–100 lintas semua CPU
  logis (gaya Task Manager); svchost dilindungi sebagai kelas
  (tidak bisa tahu layanan apa di dalamnya — pakai Services);
  tanpa elevasi, proses admin bisa tampil tanpa detail dan
  akhiri-tugas bisa ditolak akses. Kolom Pengguna sungguhan dari token proses (cache per instans, — bila akses ditolak).
- Catatan: teks polos/markdown mentah, tanpa sinkron/ lampiran/
  folder/tag. Data aplikasi ditulis atomik (temp+flush+rename,
  salinan `.bak`); indeks catatan rusak dibangun ulang dari
  berkas .md-nya, bukan dibuang.

**Keterbatasan Fase 6 yang disengaja:**

- Title bar hanya buat jendela **aktif** (foreground) aplikasi yang
  lu opt-in satu-satu; jendela latar cuma dapat harmonisasi warna
  caption. Overlay sembunyi saat drag/minimize/fullscreen, bukan
  ngekor di belakang jendela. Tombol native tetap di kanan.
- Aplikasi caption-kustom (browser/editor/chat/Office) maksimal
  harmonisasi warna, tanpa tombol overlay. Aplikasi elevated,
  exe anticheat dikenal, fullscreen, dan jendela sistem tidak
  pernah disentuh; game windowed non-anticheat hanya kalau lu
  opt-in sendiri (jangan). Crash Zylunara bisa meninggalkan warna
  caption sampai aplikasi itu ditutup (kosmetik saja).
- Setting-nya: `titlebar_enabled` + `titlebar_allowlist` di
  settings.toml (format `nama.exe|path|harmonize+overlay;…`),
  tapi cara normalnya lewat menu Zylunara saat aplikasi target
  lagi aktif. Antivirus bisa saja memperhatikan WinEvent hook
  out-of-context — kalau dikarantina, berhenti dan nilai ulang.
- IPC sekarang dua pipe terpisah per peran (aplikasi vs helper
  notifikasi) + validasi peer harus binary Zylunara di folder yang
  sama; OpenPath dari IPC menolak executable/UNC. Files harus
  tetap satu folder dengan shell.

**Keterbatasan Fase 5 yang disengaja:**

- **Fase 9 GPU**: renderer DirectComposition + Direct2D/DirectWrite
  (`zylunara-render`), blur akrilik DWM di bar/panel, frame pacing
  compositor-clock (vsync) saat animasi, layer per tile Dock.
  Setting `renderer = auto|gpu|cpu`, `backdrop = auto|acrylic|none`,
  `blur_intensity` di Pengaturan/settings.toml (renderer berlaku
  setelah restart; blur langsung). Fallback CPU DIB permanen:
  GPU gagal/device loss/session remote/reduce-transparency =
  balik ke DIB, shell tidak pernah mati gara-gara rendering.
  Batas jujur: **pill Dock tidak dapat akrilik** (akrilik mengisi
  kotak jendela, sudutnya akan kelihatan) — Dock tetap kaca
  translusen di layer GPU. Overlay title bar tetap CPU.
- Ikon asli Dock/pencarian dari shell (fallback tile glyph bila
  tidak bisa diekstrak); exe Zylunara sendiri belum punya ikon
  tertanam, jadi ikon Files/aplikasi bisa generik.
- Multi-monitor: shell pindah sebagai satu unit mengikuti monitor
  jendela aktif (bukan bar/Dock duplikat di semua monitor); satu
  skala DPI bersama, monitor DPI campuran adalah batas jujur.
- `dock_position` bawah/kiri/kanan + `dock_auto_hide` (strip
  ungkap 4 px) sungguhan.
- Menu aplikasi aktif: aplikasi Zylunara terdaftar memakai menu
  mereka; aplikasi asing dapat identitas jendela + aksi Jendela
  sungguhan (Perkecil/Perbesar/Tutup), menu Berkas/Sunting tetap
  nonaktif jujur (tanpa injeksi).
- Files: thumbnail gambar asli dari cache thumbnail shell (async,
  terbatas, ikon jadi fallback; placeholder cloud/tautan tidak
  pernah di-thumbnail supaya tidak memicu unduhan) dan drag-drop
  masuk (salin bawaan, Shift pindah) + drag keluar OLE CF_HDROP ke
  Explorer. Drag internal antar-folder di dalam Files belum ada;
  folder virtual selain tombol Recycle Bin,
  kolom kustom/grouping, zip terintegrasi, atau preview handler
  pihak ketiga. Enumerasi drive masih sinkron. Canvas shell/Files
  masih dialokasi per gambar (reuse + renderer GPU menyusul).
- Bluetooth/Fokus = deep-link Pengaturan (nggak ada API publik);
  tangkap notifikasi Windows menunggu paket bertanda tangan
  (Fase 8). Kecerahan: satu panel/monitor pertama yang menjawab;
  HDR/adaptive brightness Windows bisa melawan slider — nilai yang
  ditampilkan selalu hasil baca ulang. Wi-Fi: adapter pertama;
  SSID bisa kosong kalau izin lokasi Windows menolak.
- Toggle Mode Gelap adalah **satu-satunya tulisan registry**
  Zylunara di luar settings.toml (HKCU Personalize, atas klik
  pengguna); uninstall Fase 8 wajib mencatat/mengembalikannya.
- Belum ada penggantian Explorer, hook global SetWindowsHookEx, atau injeksi DLL. WinEvent out-of-context saja: indikator berjalan (selalu aktif sejak 0.9.1, callback cuma PostMessage; kalau pasang hook gagal balik polling 2 detik) dan title bar (hanya saat dinyalakan).
- Pencarian: ikon hasil asli dari shell (fallback tile glyph),
  aplikasi Store/UWP dari enumerasi AppsFolder, sampai 50 hasil
  dengan jendela gulir 8 baris, urutan pemakaian lokal,
  dan kalau aplikasi admin lagi fokus, panel mungkin nggak dapat
  fokus ketik (batasan Windows, bukan diakali pakai hook).

## Build & tes di Linux/macOS

Logika inti bisa dites di mana aja:

```sh
cargo test -p zylunara-core -p zylunara-ipc
cargo run -p zylunara        # penjelasan + cek core, tanpa jendela
cargo run -p zylunara-files  # penjelasan + cek core, tanpa jendela
cargo run -p zylunara-apps -- jam  # idem, aplikasi bawaan
```

Dependency Windows (`windows-sys`) di-gate dengan
`cfg(target_os = "windows")`, jadi workspace ini tetap ke-check di Linux.

## Roadmap

Ringkasnya: fondasi → bar + Dock statis → menu/Dock penuh → pencarian cepat →
pengelola berkas → pusat kontrol + notifikasi → title bar
jendela lain → aplikasi bawaan → installer/updater (fase ini,
terakhir). Tiap fase ada kriteria selesainya dan
daftar tes manual yang harus lu jalanin di Windows 11, di
[docs/ROADMAP.md](docs/ROADMAP.md).

## Lisensi

Kode proyek ini: MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`).
CI GitHub Actions ada di `.github/workflows/ci.yml` (Linux: tes
core+IPC+updater; Windows: clippy workspace + build release
keempat binary) dan `.github/workflows/release.yml` (tag `v*` →
build + packaging + rilis draft; signing hanya kalau secret
sertifikat ada). Langkah upload ke GitHub + checklist rilis:
`docs/RELEASING.md`.
Aturan kontribusi + clean-room: `CONTRIBUTING.md`. Aset pihak
ketiga (ikon, font, suara) belum ada di repo ini; kalau nanti
ditambah, lisensinya dicatat terpisah dan nggak boleh asal comot
dari produk orang.
