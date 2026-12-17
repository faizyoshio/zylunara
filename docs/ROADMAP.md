# Roadmap Zylunara

Jujur-jujuran soal skala: shell desktop penuh (menu bar, Dock, pencarian,
pengelola berkas, panel kontrol, title bar, aplikasi bawaan, installer)
itu **proyek berbulan-bulan** untuk satu orang, bahkan dengan bantuan AI.
Roadmap ini memecahnya jadi fase yang masing-masing menghasilkan sesuatu
yang bisa dilihat, dites, dan dipakai — bukan lompatan raksasa di akhir.

Aturan main tiap fase:

- Selesai = kriteria penerimaannya terpenuhi **dan** tes manual Windows-nya
  sudah dijalankan Mason di PC Windows 11 beneran. "Kompilasi lolos" saja
  tidak cukup untuk software yang menggambar di atas desktop.
- Logika baru masuk `zylunara-core` dengan unit test dulu; lapisan Windows
  tetap tipis.
- Setiap fase mempertahankan jalan keluar yang jelas (tutup jendela /
  tombol darurat) dan tidak merusak desktop kalau prosesnya dibunuh.

---

## Fase 1 — Fondasi ✅

Workspace Cargo, `zylunara-core` (settings, theme, dock, menu, search, i18n)
dengan unit test, binary yang membuka jendela Win32 native di Windows dan
menjelaskan diri dengan sopan di OS lain. Dokumen arsitektur + roadmap ini.

**Kriteria selesai**

- [x] `cargo test -p zylunara-core` hijau (diverifikasi di Linux saat fase ini dibuat)
- [x] `cargo check -p zylunara` hijau di Linux (dependency Windows ter-gate)
- [ ] `cargo run -p zylunara` di Windows 11 membuka jendela "Zylunara — Fase 1"

**Tes manual Mason (Windows 11)**

1. Install Rust + VS Build Tools + Windows SDK (lihat README).
2. `cargo test -p zylunara-core`, lalu `cargo run -p zylunara`.
3. Jendela muncul, bisa di-resize, Alt+F4 menutupnya, desktop tidak berubah.

## Fase 2a — Bar atas + Dock kaca statis ✅ (kode selesai, tes manual pending)

Dua permukaan layered topmost berdampingan dengan desktop, tanpa
menyembunyikan apa pun: bar full-width (nama + label menu, jam hidup
Indonesia, tombol ✕) dan Dock di atas taskbar (work area) dengan
magnifikasi pointer dan klik-untuk-launch 4 aplikasi bawaan Windows
(Berkas/Catatan/Kalkulator/Pengaturan, tile placeholder). Rendering
DIB per-pixel alpha dari token tema, belum blur backdrop, belum
AppBar/reservasi ruang, monitor utama aja. Keluar: ✕, klik kanan, Esc.

**Kriteria selesai**

- [x] Logika core (bar/clock/launch/penempatan Dock) + unit test hijau
- [x] `cargo clippy` bersih (host + target Windows MSVC)
- [x] `cargo check` target Windows MSVC hijau
- [ ] Tes manual Mason di Windows 11 (di bawah)

**Tes manual Mason (Windows 11)**

1. `cargo test -p zylunara-core`, lalu `cargo run -p zylunara`.
2. Bar muncul di atas, Dock melayang di atas taskbar, taskbar tetap ada.
3. Jam benar format Indonesia dan berubah tiap menit.
4. Pointer di atas Dock: tile membesar mulus, nggak tumpang tindih.
5. Klik tiap tile: Berkas/Catatan/Kalkulator/Pengaturan kebuka.
6. Keluar lewat ✕, lalu jalanin lagi dan keluar lewat klik kanan,
   lalu Esc. Desktop balik normal tiap kali.
7. Bunuh proses dari Task Manager: desktop tetap bisa dipakai.

## Fase 2b — Menu bar + Dock penuh ✅ (kode selesai, tes manual di akhir)

Menu bar beneran bisa diklik: menu Zylunara (Tentang, ganti tema
terang/gelap yang tersimpan, Keluar), menu lain tampil dengan item
nonaktif yang jujur, dropdown panel dengan hover + Esc/klik-away.
Dock: klik kanan tile membuka menu konteks (Buka/Keluar), titik
indikator aplikasi berjalan dari enumerasi jendela tiap 2 detik
(redraw hanya kalau berubah). Pengaturan persisten di
`%APPDATA%\Zylunara\settings.toml` (subset TOML yang di-parse core,
tulis atomik, file rusak tidak mengunci shell). Bar terdaftar sebagai
AppBar (`SHAppBarMessage`) sehingga jendela maximized memesan ruang
di bawah bar; gagal registrasi = fallback melayang seperti 2a.
Perubahan display/work-area dan DPI ditangani. Blur backdrop
**ditunda** dengan alasan tercatat di README/ARCHITECTURE (cara
terdokumentasi tidak akur dengan layered alpha; akrilik tidak
terdokumentasi) — translusen jujur dulu.

Catatan proses: Mason memutuskan 16 Des 2026 untuk lanjut fase demi
fase sampai beres dan tes manual Windows-nya di akhir sekaligus.
Kriteria "tes manual" di bawah tetap wajib sebelum pemakaian harian,
hanya waktunya digeser.

**Kriteria selesai**

- [x] Menu bar + Dock tergambar kaca translusen, terang/gelap mengikuti pengaturan tersimpan
- [x] Magnifikasi mulus mengikuti pointer (spring core, timer animasi
  hanya hidup saat bergerak), tanpa ikon tumpang tindih; panel menu
  fade+geser halus. Pacing vsync GPU menyusul renderer Direct2D
- [x] Klik ikon Dock menjalankan aplikasi; klik kanan menampilkan menu konteks
- [x] Indikator aplikasi berjalan; diam = CPU ~0% (timer lambat, redraw hanya saat berubah)
- [x] Reservasi ruang AppBar + lepas bersih saat keluar (fallback kalau gagal)
- [x] Jalan keluar menghentikan shell dan desktop kembali normal (✕ / menu Keluar / Esc)
- [ ] Blur backdrop (ditunda ke renderer Direct2D/DirectComposition)
- [ ] Tes manual Mason di Windows 11 (di akhir, sesuai keputusan di atas)

**Tes manual Mason**

- Jalankan berdampingan dengan taskbar, pakai 30 menit: buka/tutup aplikasi
  dari Dock, ganti tema terang/gelap, cabut-colok monitor kedua kalau ada.
- Maksimalkan jendela aplikasi: harus berhenti di bawah bar.
- Edit settings.toml jadi rusak sebagian: shell tetap jalan, tema dari menu tetap tersimpan.
- Bunuh prosesnya dari Task Manager: desktop harus tetap bisa dipakai,
  reservasi AppBar tidak nyangkut.

## Fase 3 — Pencarian cepat ✅ (kode selesai, tes manual di akhir)

Panel pencarian tengah layar dibuka shortcut global
**Ctrl+Alt+Space** (bisa diatur di settings.toml; fallback otomatis
Ctrl+Shift+Space → Win+Alt+Space kalau bentrok, plus tombol Cari di
bar dan item menu Zylunara supaya selalu bisa dijangkau). Alt+Space
sengaja bukan bawaan (accelerator menu sistem Windows + bawaan
launcher populer). Panel dibuat sekali di awal dan disembunyikan,
jadi membuka = show + gambar, bukan bikin jendela. Sumber data:
target Dock, entri pengaturan Windows/Zylunara kurasi core, folder
umum, shortcut `.lnk` Start Menu (per-user lalu all-users, dedupe,
uninstaller disaring), dan jalan berkas terbatas di
Desktop/Dokumen/Unduhan — semua di thread latar, batas keras di
core, indeks hanya di memori, refresh saat panel dibuka paling
sering semenit sekali. Ranking core: exact > prefix > kata >
substring > fuzzy, multi-token, lipat diakritik, bonus jenis.
Ketik/Backspace/↑/↓ (muter)/Enter/Esc/klik hasil/klik-away;
fokus dikembalikan ke aplikasi sebelumnya. Launch selalu path
absolut dari enumerasi (atau URI `ms-settings:`), tidak pernah nama
exe telanjang. Sekalian audit fix: alpha teks GDI diperbaiki
(teks tidak lagi tak terlihat di layered window), blend alpha
beneran, bar/Dock sembunyi saat fullscreen, satu-instance mutex,
target Dock absolut dari folder Windows, settings rusak tidak
pernah ditimpa.

**Kriteria selesai**

- [x] Panel pre-created + katalog saran instan; indeks latar tidak
  memblokir pembukaan (target < 100 ms; bukti rasa di tes manual)
- [x] 20 kueri uji tercatat di `docs/SEARCH-QUERIES.md` dan lolos
  sebagai unit test core
- [x] Indeks terbatas (kedalaman/jumlah/direktori sampah disaring),
  thread latar, refresh ter-throttle, bisa dimatikan di settings
- [x] Shortcut konflik ditangani fallback + pemberitahuan jujur;
  pencarian selalu bisa dibuka dari bar
- [ ] Tes manual Mason di Windows 11 (di akhir)

**Tes manual Mason**

- Ctrl+Alt+Space: panel muncul cepat, ketik kueri Indonesia dan
  Inggris dari `docs/SEARCH-QUERIES.md`, hasil teratas masuk akal.
- Enter membuka aplikasi/berkas/pengaturan; Esc menutup dan fokus
  balik; klik hasil membuka; klik di luar menutup.
- Bentrokkan shortcut-nya duluan di aplikasi lain: Zylunara harus
  pindah ke fallback dan ngasih tahu, bukan diam-diam mati.
- CPU diam saat panel tertutup; berkas di Unduhan ketemu dicari.
- Aplikasi fullscreen (game/video): bar/Dock sembunyi, balik lagi
  setelahnya. Teks di bar/Dock/panel terlihat jelas (fix alpha).

## Fase 4 — Pengelola berkas ✅ (kode selesai, tes manual di akhir)

Aplikasi Berkas (`zylunara-files.exe`) sebagai proses terpisah,
jendela overlapped normal, satu-instance (jalanin lagi dengan path
= tab baru): sidebar Known Folders + drive + tombol Recycle Bin
(lewat Explorer), breadcrumb klik/edit, back/forward/up, tab,
scan async generasi+batch, watch folder debounce, sort natural,
filter dalam folder, grid/list virtualisasi, ikon asli per
ekstensi (SHGetFileInfoW, cache), pratinjau metadata + teks
64 KiB + dimensi gambar dari header, ringkasan multi-seleksi.
Operasi salin/potong/tempel (clipboard CF_HDROP interop Explorer),
hapus ke Recycle Bin dengan konfirmasi bawaan Batal (Enter tidak
pernah mengonfirmasi), hapus permanen Shift+Delete konfirmasi
terpisah, rename validasi nama Windows di core, folder/teks baru,
buka aplikasi bawaan/open-with, SHFileOperationW buat progress/
tabrakan/undo (tidak pernah timpa diam-diam), satu operasi shell
pada satu waktu, error manusiawi id/en, placeholder cloud tidak
dibaca. IPC shell ↔ aplikasi mulai di sini: Files mendaftarkan
menu-nya (Berkas/Sunting/Tampilan/Jendela tampil di bar saat Files
aktif), badge Dock saat operasi jalan, SettingsChanged saat tema
diganti, OpenPath dari pencarian folder. Tile Berkas membuka
Files di samping shell, fallback Explorer. Sekalian fix audit
Fase 3: settings tak terbaca tidak pernah ditimpa
(`settings_writable`), fokus pencarian ditangkap sebelum panel
ditutup + validasi restore, fullscreen fallback tanpa AppBar +
panel pencarian ikut tutup + hotkey tidak mencuri fokus game,
batas indeks keras (per-direktori/stack/deadline, konstanta
core=host), hotkey wajib Ctrl/Alt/Win, katalog Known Folders,
satu-instance fail-closed + sinyal instance pertama, cache PID
indikator + cache layout bar.

**Kriteria selesai**

- [x] Operasi berkas destruktif selalu konfirmasi dan menghormati Recycle Bin.
- [x] Folder besar (10 ribu item) tetap responsif (virtualisasi daftar core).
- [x] Crash aplikasi Berkas tidak menjatuhkan shell (proses terpisah, IPC gagal = menu fallback).
- [x] GitHub-ready dasar: `.gitignore`, `LICENSE-MIT`/`LICENSE-APACHE`, CI, `CONTRIBUTING.md` (tanpa init/push repo).
- [ ] Tes manual Mason di Windows 11 (di akhir)

Thumbnail gambar asli + drag-drop masuk/OLE keluar selesai 0.13.0. Ditunda jujur: drag internal Files, folder
virtual selain Recycle Bin, canvas reuse/renderer GPU blur+vsync,
fringe alpha teks GDI, paste Ctrl+V/surrogate/IME di pencarian,
konfirmasi khusus membuka berkas executable dari pencarian.

**Tes manual Mason**

- Build kedua binary, taruh sejajar, jalanin shell: tile Berkas
  membuka Files; fokus Files → menu bar jadi menu Files; klik
  menu-nya beneran jalan; badge muncul saat salin berkas besar.
- Pakai buat kerja beneran: unduhan, dokumen, drive eksternal,
  folder 10 ribu item (scroll tetap mulus), folder OneDrive
  placeholder (pratinjau tidak memicu unduhan).
- Hapus berkas: konfirmasi bawaan Batal, Enter tidak menghapus;
  Shift+Delete konfirmasi terpisah; salin ke folder berisi nama
  sama: dialog tabrakan Windows, tidak ada timpa diam-diam.
- Salin di Files → tempel di Explorer dan sebaliknya (termasuk cut).
- Bunuh Files dari Task Manager: shell tetap jalan, menu balik
  fallback. Bunuh shell: Files tetap bisa dipakai standalone.
- Uji berkas terkunci/izin ditolak: pesan error-nya manusiawi.
- Bandingkan pemakaian CPU/memori dengan baseline WacOS yang
  dicatat Mason (beban setara) sebelum klaim lebih ringan.

## Fase 5 — Pusat kontrol + notifikasi ✅ (kode selesai, tes manual di akhir)

Panel dua tab (Kontrol / Notifikasi) dari tombol Kontrol di bar
(klik jam = tab Notifikasi), badge belum-dibaca, animasi panel
yang sama. Kontrol beneran, semua I/O di worker thread, snapshot
core optimistis + rollback + timeout: volume/bisukan Core Audio
COM (callback perubahan eksternal + ganti perangkat default),
Mode Gelap Windows via registry Personalize + broadcast
`WM_SETTINGCHANGE` (tema Zylunara dipin ke Sistem), Wi-Fi radio
Native Wi-Fi + SSID (sakelar hardware/mode pesawat ditampilkan
jujur), kecerahan WMI panel internal lalu DDC/CI monitor eksternal
(baca ulang setelah set; tidak tersedia = jujur). Bluetooth dan
Fokus Windows tidak punya API Win32 publik untuk unpackaged:
deep-link Pengaturan, bukan toggle palsu; Mode Tenang Zylunara
internal dilabeli jelas. Notifikasi: pusat in-memory (dedupe,
grup, retensi 7 hari/maks 200, badge, mode tenang, hapus/
bersihkan salinan sendiri saja) diisi peristiwa internal;
tangkap notifikasi Windows **menunggu paket bertanda tangan**
(gerbang helper IPC kind 7/8/9 sudah siap + dites, panel
menyatakan belum ditangkap terus terang). Sekalian fix audit
Fase 4 (kelas kehilangan data): seleksi Files remap by-path di
setiap resort/scan-batch/filter + operasi destruktif mati saat
scanning + konfirmasi mencantumkan nama terdampak; popup modal
tidak lagi men-dispatch pesan jendela utama (defer + repost,
parent di-disable); tutup jendela diblokir selama operasi berkas
jalan; hapus-ke-Keranjang memakai `FOF_WANTNUKEWARNING` supaya
yang tidak bisa masuk Keranjang tidak hancur diam-diam; clipboard
CF_HDROP dibatasi `GlobalSize`; pipe `FILE_FLAG_FIRST_PIPE_INSTANCE`
+ baca forward berbatas; rename `MoveFileExW` tanpa replace dari
parent entry; paste ke subfolder sendiri/reparse ditolak +
clipboard cut dibersihkan setelah move; pratinjau tidak mengikuti
reparse point; metadata scan dari `dent.path()` OsString asli.

**Kriteria selesai** (diamendemen jujur: "setiap toggle dua arah"
mustahil literal untuk Bluetooth/Fokus/tangkap notifikasi dengan
API publik unpackaged)

- [x] Volume/mode gelap/Wi-Fi/kecerahan mencerminkan keadaan Windows asli dua arah, atau menyatakan tidak tersedia + alasannya.
- [x] Bluetooth/Fokus deep-link jujur; mode tenang internal dilabeli milik Zylunara.
- [x] Notifikasi internal tercatat saat panel tertutup, badge, tidak ada yang ditelan; tangkap Windows dinyatakan belum tersedia sampai paket bertanda tangan.
- [x] Idle CPU ~0: worker tidur di channel, timer timeout hanya saat perubahan belum terkonfirmasi.
- [ ] Tes manual Mason di Windows 11 (di akhir)

Ditunda jujur: tangkap notifikasi Windows (paket/helper Fase 8),
watcher
overlapped, worker pratinjau tunggal, path OsString penuh +
long-path manifest, canvas reuse/renderer GPU.

**Tes manual Mason**

- Toggle Wi-Fi/volume/mode gelap/kecerahan dari panel dan dari
  Windows bergantian; harus sinkron. Ganti headset/speaker saat
  panel terbuka: volume ikut perangkat baru.
- Monitor eksternal DDC/CI + panel laptop WMI; monitor tanpa DDC
  harus bilang tidak tersedia, bukan slider bohong. Mode pesawat
  nyala: Wi-Fi bilang sakelar hardware.
- Bluetooth/Fokus membuka Pengaturan yang benar; Mode Tenang
  membisukan badge tapi notifikasi tetap tercatat.
- Files: pilih berkas di folder besar selagi scan jalan / ganti
  sort / rescan watcher — seleksi tidak boleh pindah berkas;
  buka konfirmasi hapus lalu ubah folder dari Explorer — tidak
  crash; coba tutup Files saat salin berkas besar — ditolak
  dengan pesan; hapus berkas lebih besar dari kuota Keranjang —
  Windows harus memperingatkan sebelum permanen.

## Fase 6 — Title bar jendela aplikasi lain ✅ (kode selesai, tes manual di akhir)

Bentuk aman saja, sesuai riset keselamatan Fase 6: **tanpa injeksi
DLL, tanpa subclass jendela asing, tanpa hook global
SetWindowsHookEx**. Yang dibangun: (1) harmonisasi caption lewat
atribut DWM terdokumentasi (`DwmSetWindowAttribute`: immersive
dark, sudut membulat, warna caption/border/teks dari token tema,
reset `DWMWA_COLOR_DEFAULT`), dengan registry jendela tersentuh +
kontrak restore saat keluar/nonaktif/ganti tema; (2) overlay
traffic-light (jendela layered milik sendiri) di kiri caption
jendela **foreground** saja, dilacak WinEvent out-of-context
`SKIPOWNPROCESS` event sempit, sembunyi saat drag/minimize/
fullscreen/cloaked, aksi lewat `PostMessage` saja (`WM_CLOSE`,
`SC_MINIMIZE/MAXIMIZE/RESTORE`), hover glyph, DPI per-jendela,
klik-tembus di luar lingkaran. **Bawaan mati**, opt-in per
aplikasi (nama exe + path) dari menu Zylunara untuk aplikasi aktif
atau `titlebar_enabled`/`titlebar_allowlist` di settings.toml.
Pengecualian keras yang tidak bisa dioverride setting: elevated/
integritas tak dikenal, game/anticheat, fullscreen, jendela
sistem/desktop, tool/owned/cloaked, tanpa caption standar, proses
tak teridentifikasi, Zylunara sendiri; aplikasi caption-kustom
(browser, VS Code, Discord, Office, Terminal, …) harmonisasi saja
tanpa overlay. Tombol native Windows tetap di kanan — bukan
penggantian caption penuh, dan itu disengaja. Kebijakan murni di
core (`allowlist`/`titlebar`/`caption_theme`, dites unit).

Sekalian fix audit Fase 5: lifetime callback COM Arc/refcount
sungguhan + join worker saat quit (timeout 5 dtk); guard modal
Files untuk pesan sent (DPI/size/close) + `ValidateRect` anti
busy-loop + deferral coalescing yang tidak pernah membuang pesan
selesai; IPC dua pipe per peran (aplikasi vs helper) + validasi
peer binary sibling + OpenPath menolak executable/UNC; antrean
perintah kontrol latest-wins terbatas + event drop-oldest +
PostMessage coalesced; timeout WMI `Next` 3 dtk; re-probe
kecerahan + identitas monitor DDC konsisten; registry mode gelap
open-bukan-create + read-back + rollback parsial; end-session
gate + `CoUninitialize` thread operasi; clipboard offset ganjil/
cap kumulatif; notifikasi re-send tidak menghidupkan unread +
timestamp masa depan di-clamp + antrean IPC terbatas + redraw
sekali per drain; chunk pipe 64 KiB; ABI `PROPERTYKEY`.
Ditunda tercatat: generation/sequence anti event basi (M11 penuh),
watcher overlapped, autentikasi kriptografis peer (sekarang
path+role), GetMethod class-object WMI (verifikasi runtime),
multi-adapter Wi-Fi/PHY.

**Kriteria selesai**

- [x] Hanya aplikasi opt-in yang disentuh; exe anticheat dikenal/elevated/fullscreen tidak pernah (kebijakan core + tes). Game windowed non-anticheat hanya atas opt-in pengguna sendiri — dicatat jujur di README (audit Fase 6 M3).
- [x] Keluar/nonaktif mengembalikan caption seperti semula (registry tersentuh + reset DWM; crash = warna kosmetik tertinggal sampai aplikasi ditutup).
- [x] Tidak ada injeksi/subclass/hook global; idle CPU ~0 saat mati (tidak ada hook sama sekali).
- [ ] Tes manual Mason di Windows 11 (di akhir): matriks aplikasi harian satu-satu, antivirus tidak mengarantina, overlay tidak mengganggu drag/snap/DPI campuran.

**Tes manual Mason**

- Nyalakan title bar buat Notepad/Explorer dari menu Zylunara:
  caption berubah warna tema, tiga tombol muncul di kiri saat
  jendela aktif, klik tutup/minimize/maximize bekerja, tombol
  native kanan tetap ada. Drag jendela: overlay sembunyi, muncul
  lagi setelah lepas. Matikan lagi dari menu: caption balik.
- Chrome/VS Code: maksimal warna caption, tanpa tombol overlay.
  Game fullscreen / aplikasi admin: tidak disentuh sama sekali.
- Keluar dari Zylunara saat aplikasi ter-harmonisasi masih terbuka:
  caption-nya balik ke bawaan Windows.
- Pastikan antivirus lu tidak mengarantina apa pun; kalau iya, berhenti dan nilai ulang.

## Fase 7 — Aplikasi bawaan ✅ (kode selesai, tes manual di akhir)

Satu binary multi-call `zylunara-apps.exe`
(`pengaturan|catatan|kalkulator|jam|terminal|monitor`), proses
terpisah per aplikasi, satu-instance per aplikasi (launch kedua
memfokuskan yang pertama lewat pipe terautentikasi), menu
terdaftar ke bar lewat IPC multi-aplikasi, jalan mandiri tanpa
shell. Logika tiap aplikasi di core + unit test: `app` (registry/
argv/menu), `settings_ui` (binding semua field Settings, yang
belum didukung shell = nonaktif + alasan), `calc` (mesin ekspresi
+ format id/en + riwayat), `clock_app` (stopwatch/countdown/
alarm/jam dunia offset tetap), `notes` (model + indeks lenient +
autosave gate), `proc` (CPU% ternormalisasi, sort/filter, proses
terlindungi termasuk svchost sebagai kelas), `term` (parser VT
grid + scrollback + bracketed paste). Penyimpanan atomik
(temp+flush+rename+`.bak`) di `%APPDATA%\Zylunara\<aplikasi>\`;
Catatan satu `.md` per catatan + indeks yang dibangun ulang dari
berkas kalau rusak. Tile Pengaturan/Catatan/Kalkulator membuka
aplikasi bawaan (fallback Windows), Jam/Terminal/Monitor di
pencarian cepat. Terminal ConPTY PowerShell/cmd subset VT dasar
(satu tab) — batasnya dicatat di README, bukan disembunyikan.

Sekalian fix audit Fase 6: M1 klien IPC (Files + aplikasi)
mengautentikasi server pipe sebagai sibling `zylunara.exe` persis
sebelum menerima frame; M2 pipe forwarding Files + pipe fokus
aplikasi: validasi peer nama persis, antrean terbatas, handler
per koneksi ber-cap; M3 dokumentasi game jujur (anticheat +
fullscreen pengecualian keras, game windowed opt-in pengguna);
M4 atribut caption DWM asli dibaca sebelum disentuh dan
dipulihkan saat keluar/nonaktif; M5 SettingsChanged aplikasi→
shell hanya hint reload — shell membaca ulang settings.toml
sendiri lewat parse+sanitize, debounce 250 ms, nilai klaim frame
diabaikan. Nama peer persis per peran di kedua arah.

**Kriteria selesai (per aplikasi)**

- [x] Berdiri sendiri sebagai proses, menu-nya terdaftar ke menu bar.
- [x] Data pengguna tersimpan aman (tulis atomik), tidak hilang saat crash.
- [x] String lengkap `id` + `en`.
- [ ] Tes manual Mason di Windows 11 (di akhir).

**Tes manual Mason**

- Pakai tiap aplikasi buat kebutuhan aslinya, bukan cuma dibuka-tutup.
- Pengaturan: ganti tema/bahasa/kepekatan → shell berubah langsung
  tanpa restart; field "segera" nonaktif + alasan.
- Catatan: tulis, tutup paksa, buka lagi → isi utuh; cari, semat,
  keranjang, pulihkan.
- Kalkulator: hitung campuran koma/desimal id, riwayat, salin hasil.
- Jam: stopwatch+putaran, timer 1 menit sampai bunyi, alarm 1 menit
  lagi; jam dunia Jakarta vs Tokyo.
- Terminal: PowerShell jalan, `dir`, Ctrl+C, resize, tempel
  multi-baris minta konfirmasi, scrollback.
- Monitor: urut CPU/memori, saring "zylunara", bandingkan memori/
  thread lawan baseline WacOS (±198 MB/70 thread); akhiri proses
  uji (mis. Notepad) dengan konfirmasi; proses terlindungi menolak.
- Launch aplikasi yang sama dua kali → jendela pertama fokus,
  bukan duplikat. Matikan shell → aplikasi tetap jalan mandiri.

## Fase 8 — Installer, updater, rilis ✅ (kode selesai, tes manual di akhir)

Installer NSIS per-pengguna (`installer/zylunara.nsi`, MUI2
id/en, tanpa admin): program `%LocalAppData%\Programs\Zylunara`,
pengaturan `%APPDATA%\Zylunara`, log/staging
`%LocalAppData%\Zylunara\{logs,update}`, shortcut Start Menu,
entri uninstall HKCU, autostart Run HKCU opt-in checkbox
bawaan mati (upgrade menghormati nilai yang ada). Install
berhenti anggun (`--quit`) lalu staging→rename dengan
backup/rollback; `install.log` mencatat semua perubahan.
Uninstaller: berhenti anggun, tanya sebelum paksa, hapus
Run/shortcut/ARP/program/staging, pengaturan+catatan+log
dipertahankan bawaan dengan checkbox purge, halaman akhir +
log menyebut persis yang tersisa (termasuk catatan registry
Mode Gelap Windows + warna caption).

Updater: `zylunara-core::update` (semver, manifest TOML
tervalidasi, keputusan anti-downgrade/kanal/arch/min_supported/
skip, jurnal + recovery, jadwal cek, guard crash-loop
autostart) + SHA-256/SHA-512/verifikasi Ed25519 safe-Rust
nol-dependency dipin test vector FIPS/RFC 8032.
`zylunara-updater.exe` helper: `verify` (tanda tangan + hash),
`apply` (tunggu mutex shell, jurnal swapping, backup, tukar,
awaiting_health, penanda sehat, rollback otomatis), `recover`.
Flag shell `--version/--quit/--autostart/--after-update`.
Versi workspace **0.20.0** (perbaikan panel kosong + Dock/bar kaca ramping + tema sistem + tray keluar setelah tes 0.19.0; sebelumnya 0.19.0) (1.0.0 menunggu tes manual lolos),
`CHANGELOG.md` id/en, packaging `scripts/package.{ps1,sh}`,
workflow rilis tag `v*` (signing Authenticode hanya kalau
secret ada, rilis draft berlabel unsigned jujur kalau tidak).

**Fail-closed yang disengaja:** kunci publik Ed25519 belum
tertanam (`UPDATE_PUBKEYS` kosong) dan build belum
ditandatangani Authenticode — cek pembaruan tidak pernah
menawarkan apa pun, toggle-nya nonaktif + alasan, SmartScreen
akan memperingatkan. Tangkap notifikasi Windows menunggu
paket/helper bertanda tangan. Prosedur kunci/signing/upload
GitHub: `docs/RELEASING.md`. NSIS + PowerShell belum pernah
dijalankan di Windows/CI dari sisi pembuat (tidak ada
makensis/pwsh di Linux) — itu bagian tes akhir di bawah.

Sekalian fix audit Fase 7: catatan gagal-baca read-only tidak
pernah ditimpa + kegagalan simpan disurface/dirty dipertahankan;
Monitor melindungi explorer.exe + semua binary Zylunara +
verifikasi handle sebelum kill (anti PID-reuse) + daftar
kritis diperluas; paste terminal konfirmasi untuk CR/kontrol
+ sanitasi + plafon; channel terminal bounded + budget poll + job object kill-on-close;
tmp atomik tak terprediksi; alarm last-fired persisten;
konflik tulis settings merge/mtime; IPC app_id terikat
identitas binary + writer generation. Yang ditunda dicatat di
README/laporan audit.

**Kriteria selesai**

- [x] Installer per-pengguna + autostart opt-in + uninstall bersih tercatat log (kode; bukti runtime di tes akhir).
- [x] Update terverifikasi tanda tangan + hash, jurnal/rollback, tidak pernah downgrade/silent (logika + helper dites unit/integrasi Linux).
- [x] Packaging + workflow rilis GitHub + changelog id/en; signing tergerbang secret dengan peringatan unsigned jujur.
- [ ] Tes manual Mason di Windows 11 (matriks akhir di bawah) — termasuk siklus install→pakai→update→uninstall di PC/VM bersih.

---

## Matriks tes manual akhir Mason (semua fase, Windows 11)

Jalankan berurutan; catat yang gagal apa adanya (screenshot +
langkah), jangan perbaiki diam-diam di tengah.

**A. Build & jalan pertama**
1. `cargo test -p zylunara-core -p zylunara-ipc -p zylunara-updater`
   hijau; `cargo build --release` keempat binary; taruh sejajar.
2. `zylunara.exe --version` mencetak 0.8.0; jalanin shell: bar +
   Dock muncul, taskbar tetap ada, teks terlihat jelas, jam
   Indonesia benar, jendela maximized berhenti di bawah bar.
3. Hover Dock magnifikasi spring mulus; klik tiap tile kebuka;
   titik indikator benar (Explorer tidak selalu menyala);
   klik kanan tile/bar; ganti tema terang/gelap tersimpan
   setelah restart; Esc/klik-away menutup panel; ✕ keluar,
   desktop + reservasi AppBar balik normal.
4. Jalanin shell dua kali: instance kedua membuka pencarian.
   `zylunara.exe --quit` dari terminal: shell keluar anggun.
   Bunuh dari Task Manager: desktop tetap bisa dipakai.

**B. Pencarian, Berkas, kontrol, title bar, aplikasi**
5. Ctrl+Alt+Space cepat (<100 ms terasa), kueri id/en dari
   `docs/SEARCH-QUERIES.md`, Enter/Esc/klik, fokus balik,
   bentrok shortcut → fallback + pemberitahuan.
6. Files: sidebar/breadcrumb/tab/grid-list, folder 10 ribu
   item scroll mulus, salin/potong/tempel antar-Explorer,
   hapus konfirmasi bawaan Batal, Shift+Delete terpisah,
   tabrakan nama dialog Windows, pratinjau, OneDrive
   placeholder tidak memicu unduhan, bunuh Files shell tetap
   jalan dan sebaliknya.
7. Pusat kontrol: volume/bisukan, mode gelap, Wi-Fi, kecerahan
   sinkron dua arah dengan Windows; Bluetooth/Fokus deep-link;
   mode tenang membisukan badge; notifikasi internal tercatat;
   panel jujur soal tangkap notifikasi belum tersedia.
8. Title bar: opt-in Notepad/Explorer (warna + tombol kiri,
   drag sembunyi, matikan caption balik), Chrome/VS Code tanpa
   overlay, game fullscreen/admin tidak disentuh, antivirus
   tidak mengarantina.
9. Aplikasi bawaan dipakai beneran: Pengaturan apply langsung,
   Catatan tulis/tutup paksa/buka lagi utuh (termasuk catatan
   besar), Kalkulator, Jam timer/alarm, Terminal PowerShell
   + paste multi-baris/CR minta konfirmasi, Monitor urut/
   saring/akhiri Notepad + proses terlindungi menolak
   (explorer.exe + binary Zylunara tidak bisa diakhiri).

**C. Benchmark lawan baseline WacOS (beban setara)**
10. Baseline Mason 16 Des 2026: Dock utama WacOS ±198,3 MB
    memory, 70 thread, CPU sesaat 5,5%, GPU ±10% (RTX 2050,
    RAM 16,87 GB). Ukur Zylunara di Task Manager/Monitor
    Aktivitas dengan beban sama: idle 5 menit, hover Dock
    30 detik, buka pencarian, buka Files + aplikasi bawaan.
    Catat CPU rata-rata, memory, GPU, thread, handle tiap
    proses Zylunara. Target: idle CPU ~0%, memory jauh di
    bawah 198 MB — laporkan angka aslinya, bukan targetnya.

**D. Installer / updater / uninstall (PC/VM bersih)**
11. Build installer NSIS (makensis) + packaging script di
    Windows/CI pertama kali; perbaiki yang ketemu di situ.
12. Install tanpa prompt admin, autostart bawaan mati;
    nyalakan autostart, sign out/in: shell mulai sendiri;
    matikan lagi dari installer/settings. Crash-loop: paksa
    shell gagal jalan 3× saat autostart → berhenti autostart
    dengan pemberitahuan.
13. Update: `zylunara-updater verify` menolak manifest tanpa
    tanda tangan valid; simulasi swap dengan staging palsu +
    jurnal (sehat → bersih; tanpa penanda sehat → rollback ke
    versi lama jalan lagi); bunuh proses di tengah swap →
    `recover` deterministik.
14. Uninstall: shell berhenti anggun, program/shortcut/
    autostart/ARP hilang, pengaturan+catatan tersisa sesuai
    halaman akhir; ulangi dengan purge: tidak ada sisa selain
    yang dicatat log (termasuk catatan Mode Gelap Windows).
15. SmartScreen/antivirus: catat peringatan unsigned apa
    adanya; VirusTotal installer + exe; putuskan signing
    (docs/RELEASING.md) sebelum rilis publik.

**E. GitHub**
16. Ikuti `docs/RELEASING.md`: buat repo kosong, init/commit/
    push sendiri, CI hijau, tag `v0.8.0`, periksa rilis draft
    (zip + setup + SHA256SUMS + peringatan unsigned), baru
    publish. Jangan publish sebelum A–D lolos atau kegagalannya
    dicatat jujur di catatan rilis.

---

## Di luar roadmap (sengaja)

- Menyalin kode/aset/string proyek shell lain yang source-available.
- Mengganti kernel/driver/Explorer secara permanen tanpa jalan kembali.
- Fitur AI yang mengirim data tanpa pilihan dan kunci pengguna sendiri.

---

## Fase 9 — GPU rendering: blur + vsync ✅ (kode; runtime belum dites)

Crate `zylunara-render` (`windows` =0.62.2, MIT/Apache-2.0, hanya
di crate ini; host tetap windows-sys): D3D11 BGRA → D2D → DComp
desktop device dari device D2D, layer visual per permukaan dan
per tile Dock, konten Direct2D/DirectWrite (grayscale AA, alpha
teks benar), transform/opacity kompositor untuk fade/slide panel.
Blur akrilik DWM (`DWMSBT_TRANSIENTWINDOW`) di bar/panel sesuai
kebijakan core `render::decide_blur`; pill Dock dikecualikan
selalu. Pacing: thread `DCompositionWaitForCompositorClock`
hanya saat animasi; idle tidak ada thread/frame. Setting
`renderer = auto|gpu|cpu` (restart), `backdrop`, `blur_intensity`
(langsung). Fallback CPU DIB permanen: probe gagal, device loss
(satu percobaan recreate), session remote, reduce-transparency,
atau pilihan pengguna — jendela di-restyle layered, tidak ada
ghost window. Overlay title bar tetap CPU.

Tes Mason: kemulusan hover Dock vs 0.8, blur bar/panel di atas
jendela bergerak, toggle renderer cpu/gpu (restart), blur
intensity, idle GPU/CPU ~0, klik-tembus sudut Dock, DPI 125/150%,
fullscreen, cabut/colok monitor, RDP.
