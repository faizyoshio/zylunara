# Arsitektur Zylunara

Dokumen ini keputusan arsitektur Fase 1–4. Tujuannya satu: shell yang bisa
dibangun bertahap berbulan-bulan tanpa jadi bola lumpur, dan yang logika
pentingnya bisa dites otomatis tanpa PC Windows.

## Prinsip

1. **Keputusan di core, gambar di platform.** Ukuran ikon Dock, urutan hasil
   pencarian, warna tema, validasi pengaturan — semua dihitung
   `zylunara-core`. Lapisan Windows menerima angka/warna jadi dan menggambar.
2. **Clean-room.** Konsep umum (menu bar, Dock, pencarian cepat) boleh
   terinspirasi produk yang ada; kode, aset, string, dan nama internal
   proyek lain tidak disalin. Nama produk: Zylunara, kata karangan baru yang dipilih 16 Des 2026.
3. **Tidak ada Electron/web view.** UI native: Win32 + Direct2D +
   DirectComposition lewat crate `windows-sys` (dipilih karena binding
   mentah dan kecil; `windows` crate yang lebih ergonomis bisa
   dipertimbangkan lagi kalau boilerplate COM mulai menyakitkan).
4. **Desktop pengguna tidak boleh jadi sandera.** Setiap fase harus punya
   jalan keluar yang jelas dan teruji. Fase 1 bahkan belum menyentuh
   Explorer sama sekali.
5. **Bahasa Indonesia kelas satu.** Locale bawaan `id`, Inggris `en`,
   fallback berurutan locale → Inggris → kunci. Test menjamin kedua
   bahasa menutupi kunci yang sama.

## Batas crate

### `zylunara-core` (platform-independent, nol dependency)

| Modul | Tanggung jawab |
|---|---|
| `settings` | Model pengaturan, default, validasi, perbaikan nilai rusak |
| `settings_file` | Serialisasi/parse subset TOML pengaturan (lenient, peringatan per baris) |
| `shell_menus` | Menu Zylunara, menu aplikasi, menu konteks Dock, layout panel dropdown |
| `appbar` | Geometri reservasi tepi layar (AppBar) |
| `animation` | Easing + spring kritis/smoothing frame-rate independent |
| `theme` | Token warna/kaca terang-gelap, kontras WCAG |
| `dock` | Model item Dock, magnifikasi, metrik jendela, penempatan di work area, hit-test |
| `bar` | Layout bar atas (zona nama/menu/jam/tombol keluar) + hit-test |
| `clock` | Format jam/tanggal `id`/`en` dari nilai waktu terurai |
| `launch` | Target klik Dock + pencocokan indikator aplikasi berjalan |
| `geometry` | `Rect` piksel logis bersama |
| `menu` | Model menu/submenu, pencarian aksi, aksi yang aktif |
| `search` | Ranking pencarian (exact > prefix > kata > substring > fuzzy, multi-token, lipat diakritik) |
| `search_session` | Sesi panel pencarian (query, seleksi, layout, kebijakan batas indeks + throttle refresh) |
| `settings_entries` | Entri pengaturan Windows (`ms-settings:`) + aksi Zylunara kurasi, dwibahasa |
| `hotkey` | Model chord shortcut global (parse/validasi Ctrl-Alt-Win/rantai fallback) |
| `i18n` | Lookup string `id`/`en` dengan fallback |
| `files` | Model entri berkas, sort natural, filter, format ukuran/tanggal |
| `files_nav` | Riwayat navigasi, breadcrumb, normalisasi path |
| `files_view` | Layout grid/list + virtualisasi, seleksi |
| `files_ops` | Validasi nama Windows, nama unik, kategori error Win32 |
| `files_preview` | Klasifikasi pratinjau, deteksi biner, dimensi gambar header |
| `tabs` | Model tab pengelola berkas |

Aturan keras: crate ini tidak boleh mengimpor Win32, tidak membaca file,
tidak tahu jam berapa sekarang. Input masuk sebagai nilai, output keluar
sebagai nilai. Karena itu `cargo test -p zylunara-core` jalan di Linux, macOS,
Windows, dan CI tanpa jaringan (nol dependency eksternal).

### `zylunara` (binary, host Windows)

- `main.rs` — memilih jalur per OS dengan `cfg(target_os = "windows")`.
  Di non-Windows: mencetak penjelasan dan hasil cek core, keluar 0.
- `windows_app.rs` — khusus Windows: empat jendela layered topmost
  (bar atas, Dock, panel dropdown menu, panel pencarian yang
  pre-created tersembunyi), rendering DIB per-pixel alpha, timer
  jam/indikator/animasi/karet, registrasi AppBar + shortcut global,
  enumerasi jendela untuk indikator berjalan, indeks pencarian di
  thread latar, baca/tulis settings.toml, input pointer/keyboard,
  launch via `ShellExecuteW` (path absolut/URI saja), mutex
  satu-instance, message loop.

Dependency `windows-sys` dideklarasikan di bawah
`[target.'cfg(target_os = "windows")'.dependencies]` supaya build Linux
tidak ikut menariknya.

### `zylunara-ipc` (codec pesan, nol dependency)

Framing biner berversi shell ↔ aplikasi: header 8 byte
(payload_len u32 LE + versi u16 + kind u16), payload maks total
64 KiB, string u32-len + UTF-8. Pesan: `RegisterApp`,
`MenuAction`, `OpenPath`, `SetBadge`, `AppExiting`,
`SettingsChanged`. Decode tidak pernah panik pada input hostile;
kind tag tidak boleh dinomori ulang. Transport-agnostik dan
dites penuh di OS apa pun.

### `zylunara-ui` (helper raster bersama)

Canvas DIB opaque 32bpp, teks GDI (single-line ellipsis + wrapped
+ monospace), ikon shell, ukur teks. Dipakai Files; shell masih
punya Canvas layered-nya sendiri (migrasi ditunda supaya tidak
menggoyang permukaan yang sudah jalan — renderer GPU nanti yang
menyatukan).

### `zylunara-files` (binary Berkas, proses terpisah)

Jendela overlapped normal (Alt-Tab/taskbar/snap), satu-instance
(mutex per sesi + pipe forwarding path), scan async generasi+
batch, watch `ReadDirectoryChangesW` debounce, ikon
`SHGetFileInfoW` cache per ekstensi, operasi
`SHFileOperationW` serial di worker (progress/tabrakan/undo
Windows), clipboard CF_HDROP + Preferred DropEffect, pratinjau
terbatas tanpa memicu unduhan cloud. Crash Files tidak
menjatuhkan shell; shell mati tidak membunuh Files (IPC
reconnect pelan di latar).

### `zylunara-updater` (binary helper pembaruan, Fase 8)

Proses kecil terpisah buat penukaran berkas saat update: jurnal
berfase (`downloaded → staged → swapping → awaiting_health →
done/rolled_back`, model + keputusan recovery di
`zylunara-core::update`), backup versi lama, penanda sehat dari
shell baru, rollback otomatis kalau shell baru tidak sehat.
Juga perintah `verify` (tanda tangan manifest + hash payload)
dan `recover`. Tidak mengunduh apa pun dan tidak menjalankan
kode yang belum terverifikasi.

### Crate masa depan (belum dibuat, jangan dibuat sebelum dibutuhkan)

- `zylunara-render` — pembungkus Direct2D/DirectComposition: permukaan kaca,
  blur backdrop, teks, animasi. Muncul saat blur beneran dikerjakan.
- `zylunara-notify` — helper bertanda tangan buat tangkap
  notifikasi Windows (gerbang packaging Fase 5/8).

Membuat crate kosong di muka cuma menambah permukaan yang harus dirawat;
crate baru lahir saat fase yang membutuhkannya dimulai.

## Rendering

**Fase 2a–3 (sudah jalan):** satu jendela layered per permukaan
(bar, Dock, panel menu, panel pencarian), digambar ke DIB section
32bpp lalu dipresentasikan dengan
`UpdateLayeredWindow` (alpha per-pixel, premultiplied, blend
source-over beneran). Bentuk dirasterisasi software dari
`ThemeTokens`; teks digambar GDI `DrawTextW` ke DIB yang sama.
Penting: GDI **merusak byte alpha** piksel glyph, jadi persegi teks
di-snapshot sebelum menggambar dan alpha piksel yang berubah
dipulihkan sesudahnya — tanpa fixup ini teks bisa tak terlihat.
Anti-aliasing grayscale (bukan ClearType, yang tidak cocok untuk
layered window). Belum
ada blur backdrop: translusen aja. Dipilih karena andal dan tanpa
plumbing COM di `windows-sys`; jendela Dock diukur sekali untuk layout
termagnifikasi maksimum supaya nggak resize saat pointer bergerak.

**Blur ditunda dengan sadar (2b):** cara terdokumentasi,
`DwmEnableBlurBehindWindow`, tidak bergabung andal dengan jendela
layered alpha per-pixel (blur-behind dan `UpdateLayeredWindow`
saling meniadakan), dan atribut komposisi akrilik
(`SetWindowCompositionAttribute`) tidak terdokumentasi resmi.
Memaksakannya berisiko merusak permukaan yang sudah jalan, jadi 2b
tetap translusen jujur. Blur beneran datang bersama renderer GPU.

**Animasi (2b):** magnifikasi Dock dan kemunculan panel dianimasikan
dengan spring kritis + easing dari `zylunara-core::animation`
(frame-rate independent, tanpa overshoot), digerakkan timer 16 ms
yang hanya hidup selama animasi berjalan dan mati saat settle —
idle tetap CPU ~0. Ini mulus, tapi belum sekelas macOS: rendering
software layered-window tidak punya blur backdrop dan tidak punya
frame pacing vsync. Langkah yang direncanakan untuk kemulusan
sekelas macOS adalah DirectComposition/Direct2D di GPU dengan
pacing vsync; primitif animasi core-nya sudah siap dipakai ulang
di renderer itu.

**Rencana berikutnya:**

- Direct2D ke permukaan DirectComposition supaya blur/refraksi kaca bisa
  dikomposit GPU di atas desktop, bukan digambar ulang di CPU tiap frame.
- Animasi digerakkan jam refresh display (vsync), bukan timer polling.
  Saat diam: nol polling, nol redraw.
- Semua warna/radius/blur dari `ThemeTokens` di core. Renderer dilarang
  hard-code warna; tema baru = set token baru.
- Hormati `reduce_transparency`: blur mati, permukaan nyaris opak.
  Ini aksesibilitas sekaligus jalur performa buat GPU lemah.

## IPC shell ↔ aplikasi (Fase 4, sudah jalan)

- Aplikasi bawaan adalah proses terpisah. Shell yang crash tidak boleh
  membunuh aplikasi, dan sebaliknya.
- Transport: named pipe per sesi `\\.\pipe\Zylunara-<session>`
  dibuat shell, mode pesan, `PIPE_REJECT_REMOTE_CLIENTS`,
  security descriptor owner-only (pengguna saat ini + SYSTEM).
  Codec di `zylunara-ipc` supaya kedua sisi tidak drift diam-diam.
- Alur: Files connect (reconnect pelan selamanya) →
  `RegisterApp{app_id, pid, menu}` → shell menampilkan grup menu
  Files di bar hanya saat PID Files yang foreground → klik item
  mengirim `MenuAction` → Files menjalankan aksi yang sama dengan
  shortcut lokalnya. `SetBadge` menggerakkan badge tile Berkas,
  `SettingsChanged` setelah ganti tema, `OpenPath` buat folder
  dari pencarian, `AppExiting`/disconnect membersihkan registrasi.
- Kegagalan IPC di titik mana pun hanya mematikan integrasi menu/
  badge; shell balik ke menu fallback Fase 3 dan Files tetap
  berfungsi standalone. Tidak ada IPC yang memblokir UI thread:
  baca pipe di thread khusus, pesan lewat antrean + `PostMessage`.
- Fase 5 menambah kind 7/8/9 (append-only, tidak pernah renumber):
  `NotificationPosted{id, app, title, body, created_ms}`,
  `NotificationRemoved{id}`, `CaptureStatus{state}` buat helper
  notifikasi masa depan. Shell sudah mengonsumsi ketiganya ke
  pusat notifikasi in-memory. **Gerbang helper:** menangkap
  notifikasi Windows (`UserNotificationListener`) adalah
  restricted capability yang butuh identitas paket (sparse MSIX)
  + tanda tangan + izin pengguna — proses unpackaged bisa dapat
  `Allowed` tapi daftar kosong. Jadi helper adalah proses
  terpisah bertanda tangan di Fase 8 yang meneruskan lewat IPC
  ini; shell tetap jalan penuh tanpa helper, Action Center tetap
  sumber kebenaran, menghapus di panel hanya menghapus salinan
  Zylunara. Sejak fix audit Fase 5 ada **dua pipe per peran**
  (`Zylunara-<session>` aplikasi, `Zylunara-helper-<session>`
  helper): peran ditentukan pipe, bukan isi frame; kind di luar
  peran ditolak; peer divalidasi harus binary `zylunara-*` di
  folder yang sama dengan shell (`GetNamedPipeClientProcessId` +
  image path); `RegisterApp.pid` harus sama dengan PID peer;
  `OpenPath` divalidasi sintaksis di crate IPC (absolut lokal,
  bukan executable/UNC/shell-namespace) + harus ada di disk;
  antrean terbatas drop-oldest, chunk baca 64 KiB (pipe
  message-mode). Batas jujur: penyerang se-pengguna yang bisa
  menulis ke folder instalasi tetap bisa menyamar — itu bukan
  eskalasi privilege, dan tanda tangan paket Fase 8 yang
  menutupnya.
  Isi notifikasi = data pribadi: memori saja, maks 200/7 hari,
  tidak pernah di-log/dipersist di fase ini.

## Pusat kontrol + notifikasi (Fase 5)

- Model murni di core: `control` (snapshot per kontrol
  Unknown/Unavailable(alasan)/Ready/Changing{target, previous,
  deadline}, optimistis + rollback + timeout, mapping
  volume/kecerahan/slider), `control_panel` (layout/hit-test dua
  tab), `notifications` (dedupe by (source,id), grup per aplikasi,
  retensi/jumlah berbatas, unread/badge/mode tenang). Host cuma
  menggambar snapshot dan meneruskan klik.
- Semua I/O sistem di dua worker thread (`windows_control.rs`):
  audio (Core Audio COM) terpisah supaya DDC/WMI yang lambat tidak
  pernah menunda volume; sistem (registry tema, Native Wi-Fi,
  kecerahan WMI→DDC/CI). Perintah lewat channel, hasil lewat
  antrean bersama + `PostMessage`; callback COM hanya enqueue.
  Idle = tidur di channel; timer timeout 250 ms hanya hidup
  selama ada perubahan belum terkonfirmasi.
- windows-sys 0.59 tidak mengekspos vtable COM Core Audio/WMI,
  jadi layout vtable terdokumentasi minimal dideklarasikan manual
  (slot yang dipanggil bertipe, sisanya placeholder urutan persis;
  GUID dari header SDK publik). Callback volume + ganti perangkat
  default terdaftar dan di-unregister sebelum release; ganti
  perangkat membangunkan worker buat re-aktivasi, bukan kerja di
  callback.
- Kejujuran API: Bluetooth power + Windows Focus tidak punya API
  Win32 publik unpackaged → deep-link `ms-settings:` + Mode
  Tenang Zylunara internal yang dilabeli milik sendiri. Wi-Fi
  sakelar hardware/mode pesawat dan kecerahan tanpa jalur
  WMI/DDC tampil sebagai tidak tersedia + alasan, bukan toggle
  palsu. Nilai slider selalu hasil baca ulang perangkat.
- Satu-satunya tulisan registry: toggle Mode Gelap menulis
  `AppsUseLightTheme`+`SystemUsesLightTheme` (HKCU Personalize)
  + broadcast `ImmersiveColorSet`, atas klik pengguna, dan memin
  appearance Zylunara ke `System`. Uninstall Fase 8 wajib
  mencatat ini di log perubahan.
- Fix audit Fase 5 yang masuk bareng Fase 6: callback COM
  Arc-owned refcount sungguhan + guard self-reference + join
  worker saat quit (deadline 5 dtk, worker macet ditinggalkan);
  antrean perintah latest-wins terbatas, event drop-oldest,
  PostMessage coalesced; timeout WMI 3 dtk; re-probe kecerahan +
  monitor DDC yang sama antara baca/tulis; registry mode gelap
  open + read-back + rollback; modal Files guard pesan sent +
  ValidateRect + deferral coalescing; end-session gate;
  clipboard offset/cap; notifikasi anti-resurrect-unread +
  clamp timestamp. Ditunda: sequence anti event basi penuh,
  multi-adapter Wi-Fi, verifikasi runtime GetMethod WMI.
- Fix audit Fase 4 yang masuk bareng: seleksi Files remap
  by-path (core `Selection::remap` + tes), popup modal
  non-reentrant (filter per-HWND, defer/repost pesan kerja,
  parent di-disable), gate tutup saat operasi jalan,
  `FOF_WANTNUKEWARNING`, clipboard berbatas `GlobalSize`, pipe
  first-instance, rename tanpa replace, guard paste
  subfolder/reparse, pratinjau tidak mengikuti reparse.
  Ditunda tercatat: autentikasi PID pipe + cap antrean IPC,
  watcher overlapped/CancelIoEx, worker pratinjau tunggal +
  jangan auto-preview `.env`, path `OsString` penuh (sekarang
  metadata dari `dent.path()` asli tapi `FileEntry.path` masih
  String lossy buat nama surrogate tak berpasangan), manifest
  long-path, rubber-band auto-scroll.

## Title bar aman (Fase 6)

- Kebijakan murni di core: `allowlist::decide` atas `WindowFacts`
  (pengecualian keras sebelum allowlist), `titlebar` (geometri
  traffic-light fisik per-DPI + state machine visibilitas),
  `caption_theme` (warna caption dari token, kontras WCAG dites).
  Host hanya melaporkan fakta (pid, image path, class, style,
  cloaked, fullscreen vs monitor, integritas token) dan
  menjalankan keputusan.
- Harmonisasi: `DwmSetWindowAttribute` immersive-dark/sudut/
  warna caption-border-teks; registry `(hwnd, pid)` jendela
  tersentuh; reset `DWMWA_COLOR_DEFAULT` + sudut default + dark
  ke preferensi OS saat keluar/nonaktif; re-apply saat tema
  berubah; sweep 2 detik (timer yang sama) buat jendela baru
  aplikasi ter-allowlist, pre-filter nama exe. Identitas
  divalidasi ulang (HWND+pid) sebelum setiap sentuhan — HWND
  dipakai ulang tidak pernah kena.
- Overlay: jendela layered no-activate milik sendiri, hanya
  jendela foreground ter-allowlist caption-standar; WinEvent
  out-of-context `SKIPOWNPROCESS` event sempit (foreground,
  move/size, minimize, destroy/hide, location-change target saja,
  cloaked) yang callback-nya cuma `PostMessage` ke bar; hook
  hanya terpasang saat fitur nyala + allowlist non-kosong.
  Sembunyi saat drag/minimize/fullscreen/cloaked/panel fullscreen
  shell; `WM_NCHITTEST` klik-tembus di luar lingkaran; aksi
  `PostMessage` saja. Tombol native tetap di kanan.
- Bawaan mati; opt-in per aplikasi dari menu Zylunara (aplikasi
  foreground ditangkap sebelum panel mengambil fokus) atau
  settings.toml. Crash bisa meninggalkan warna caption kosmetik
  sampai aplikasi ditutup; tidak ada state lain yang persisten.

## Aplikasi bawaan (Fase 7)

- Satu binary multi-call `zylunara-apps.exe`, argv
  `pengaturan|catatan|kalkulator|jam|terminal|monitor`, proses
  terpisah per aplikasi (isolasi crash struktural), satu-instance
  per aplikasi: mutex bernama + pipe fokus owner-only yang
  peer-nya divalidasi nama persis `zylunara-apps.exe` sibling,
  antrean/handler terbatas (audit M2). Jendela overlapped normal,
  canvas DIB `zylunara-ui` + EDIT native buat editor Catatan dan
  kotak cari/saring.
- Semua keputusan di core: `app` registry/argv/menu,
  `settings_ui` binding field (didukung vs segera + alasan),
  `calc`, `clock_app`, `notes`, `proc`, `term`. Host menyampel
  (ToolHelp/GetProcessTimes/GetProcessMemoryInfo, ConPTY,
  GetSystemTime) dan menggambar.
- IPC multi-aplikasi: server shell menerima banyak koneksi
  (thread per koneksi, first-instance anti-squat), registry
  aplikasi per pid, menu bar dari aplikasi foreground, MenuAction
  dirutekan ke pid foreground, OpenPath ke Files, SettingsChanged
  broadcast. Klien (Files + aplikasi) mengautentikasi server
  sebagai sibling `zylunara.exe` persis sebelum frame pertama
  (audit M1); shell memvalidasi klien nama persis per peran
  (`zylunara-files.exe`/`zylunara-apps.exe`/`zylunara-notify.exe`).
  SettingsChanged aplikasi→shell = hint reload saja: shell baca
  ulang settings.toml lewat parse+sanitize, debounce, klaim frame
  diabaikan (audit M5).
- Penyimpanan atomik bersama: temp satu direktori + flush +
  MoveFileEx write-through + `.bak` salinan sebelumnya.
  Pengaturan menulis settings.toml yang sama; Catatan
  `%APPDATA%\Zylunara\catatan\<id>.md` + indeks lenient yang
  dibangun ulang dari berkas .md; Jam/Kalkulator file kecil
  berversi lenient. Berkas rusak tidak pernah dibuang diam-diam.
- Terminal: ConPTY + PowerShell (fallback cmd) path absolut,
  grid VT core (scrollback, alt-screen, SGR 256/RGB, bracketed
  paste), resize diteruskan, tempel multi-baris tanpa bracketed
  paste minta konfirmasi. Tanpa logging perintah.

## Pengaturan & penyimpanan

- Model dan validasi di `zylunara-core::settings`; format file di
  `zylunara-core::settings_file`: subset TOML datar `key = value`
  yang ditulis lengkap dengan komentar, di-parse lenient (kunci
  asing/nilai rusak = peringatan + bawaan per kunci, tidak pernah
  panik), lalu di-`sanitize()`.
- Lapisan platform membaca/menulis satu file di
  `%APPDATA%\Zylunara\settings.toml`: dibuat dengan nilai bawaan
  saat pertama jalan, ditulis atomik (temp + rename) setiap tema
  diganti dari menu. Kalau berkas ada tapi tidak terbaca (terkunci,
  non-UTF-8, kegedean) atau foldernya gagal dibuat, shell menandai
  `settings_writable = false`: perubahan tema hanya berlaku sesi
  itu dan berkas pengguna **tidak pernah ditimpa** nilai bawaan.
  Files membaca berkas yang sama read-only. `Appearance::System` diselesaikan terhadap
  preferensi terang/gelap Windows dari registry
  (`AppsUseLightTheme`, dibaca saja).
- Pengaturan tidak pernah menyimpan rahasia. Kalau kelak ada kunci API
  (mis. fitur AI), itu urusan Windows DPAPI, bukan file pengaturan.

## Tema & lokalisasi

- Tema = `ThemeTokens` dari `Settings` + preferensi terang/gelap OS.
  `Appearance::System` diselesaikan di core, platform cuma melaporkan
  preferensi OS.
- String UI lewat `zylunara_core::i18n::t`. String baru wajib masuk kedua
  bahasa sekaligus; test `both_locales_cover_every_key` yang menjaga.
- Nama aplikasi bawaan orisinal (Berkas, Pengaturan Sistem, Catatan, …),
  bukan nama dagang produk lain.

## Menu, panel & AppBar (2b)

- Menu adalah data core (`shell_menus`): menu Zylunara berisi aksi
  nyata (Tentang, ganti tema, Keluar), menu aplikasi lain tampil
  dengan item nonaktif yang jujur sampai ada model dokumen/aplikasi
  aktif. Panel dropdown adalah jendela layered ketiga dengan
  capture pointer + fokus selama terbuka, sehingga Esc dan
  klik-away menutupnya seperti menu native.
- Klik kanan bar membuka menu Zylunara (bukan keluar seperti 2a);
  klik kanan tile Dock membuka menu konteks tile itu; klik kanan
  Dock kosong membuka menu Zylunara di atas Dock. Keluar selalu
  lewat ✕, item Keluar, atau Esc tanpa menu terbuka.
- Bar terdaftar sebagai AppBar (`SHAppBarMessage` ABM_NEW/QUERYPOS/
  SETPOS, tepi atas) supaya jendela maximized memesan ruang di
  bawah bar. Registrasi gagal = fallback bar melayang ala 2a +
  pesan stderr. ABM_REMOVE selalu dipanggil saat keluar (dan lagi
  setelah message loop selesai, untuk jaga-jaga), jadi strip
  reservasi tidak pernah nyangkut. Geometri negosiasinya di
  `zylunara-core::appbar`.
- Indikator berjalan (0.9.1): WinEvent out-of-context
  (create..hide, namechange, foreground, movesize-end,
  desktop-switch; callback cuma PostMessage) + debounce core
  200 ms/max-wait 1 detik memicu enumerasi jendela top-level;
  polling tinggal sweep keamanan 30 detik. Pasang hook gagal
  (all-or-nothing) = polling 2 detik persis seperti sebelumnya.
  Pencocokan proses/judul di core, redraw Dock hanya saat flag
  berubah. Nama proses di-cache per PID (dibersihkan ke PID yang
  masih hidup + eviksi saat jendela mati), judul hanya kalau
  perlu. Foreground/fullscreen/menu Files di-refresh ringan
  segera saat event foreground, tanpa menunggu debounce.
  Layout bar di-cache supaya mouse-move tidak mengukur teks.

## Pencarian cepat (Fase 3)

- Shortcut global `RegisterHotKey` di jendela bar, bawaan
  **Ctrl+Alt+Space** (bukan Alt+Space: accelerator menu sistem +
  bawaan launcher populer). Chord bisa diatur di settings.toml
  (validasi core: wajib Ctrl/Alt/Win — Shift doang ditolak karena
  itu huruf kapital biasa — + tombol whitelist). Bentrok
  (`ERROR_HOTKEY_ALREADY_REGISTERED`) → rantai fallback
  Ctrl+Shift+Space → Win+Alt+Space + pemberitahuan di panel;
  tombol Cari di bar dan item menu selalu jadi jalan masuk.
  Tidak ada hook keyboard global.
- Panel pre-created tersembunyi + katalog saran sinkron kecil,
  jadi membuka tidak menunggu indeks. Indeks penuh (shortcut
  Start Menu `.lnk`, berkas Desktop/Dokumen/Unduhan dari Known
  Folders — bukan tebakan `%USERPROFILE%`, jadi redirect OneDrive
  benar) dibangun di thread latar dengan batas keras core
  (kedalaman, total 6.000 berkas, 2.500/root, 2.000 item
  dipindai/direktori, stack 4.000, deadline kooperatif 20 detik;
  konstanta core dan host sama), dikirim lewat slot bersama +
  `PostMessage`, refresh ter-throttle (60 detik normal, lantai
  10 detik buat refresh paksa). Seleksi/hover panel bertahan
  melewati swap indeks. Indeks hanya di memori; bisa dimatikan
  (`search_index_files = false`).
- Launch hasil pencarian selalu path absolut dari enumerasi atau
  URI `ms-settings:`; target Dock di-resolve absolut di bawah
  folder Windows (anti search-order hijack). Gagal membuka =
  pesan inline di panel + indeks ulang latar, bukan crash.
- Fokus: foreground ditangkap **sebelum** panel menu ditutup,
  divalidasi bukan permukaan sendiri; panel mengambil fokus saat
  dibuka (kegagalan, mis. aplikasi admin, diberitahukan di panel),
  mengembalikan ke jendela sebelumnya yang masih ada/terlihat saat
  ditutup. Bar/Dock `WS_EX_NOACTIVATE` tidak pernah mencuri fokus
  dan sembunyi saat fullscreen; panel pencarian ikut ditutup dan
  hotkey tidak membuka panel di atas game fullscreen. Hasil
  folder dibuka di Files kalau ada.

## Keamanan & keselamatan desktop

- **Fase 1–7: risiko terkelola.** Fase 6 menambah permukaan
  WinEvent out-of-context + atribut DWM jendela lain, tapi hanya
  saat pengguna menyalakan opt-in per aplikasi; mati = tidak ada
  hook, tidak ada sentuhan. Tanpa injeksi/subclass/hook global. Permukaan topmost berdampingan
  dengan desktop, reservasi AppBar yang dilepas bersih, satu file
  pengaturan di %APPDATA% (baca dibatasi 64 KiB, berkas rusak
  tidak pernah ditimpa), baca registry satu nilai tema, satu
  shortcut global terdaftar resmi, indeks nama berkas di memori,
  named pipe per sesi owner-only terpisah peran dengan autentikasi
  peer nama persis dua arah, aplikasi bawaan proses terpisah
  (Monitor bisa mengakhiri proses atas konfirmasi pengguna,
  proses terlindungi ditolak; Terminal menjalankan shell pilihan
  pengguna di ConPTY), dan aplikasi Berkas
  terpisah yang operasi destruktifnya selalu konfirmasi +
  Recycle Bin. Fase 5 menambah worker kontrol (COM audio, Wi-Fi,
  WMI/DDC) dan satu tulisan registry atas klik pengguna (mode
  gelap). Tetap tidak menyembunyikan apa pun permanen, tidak
  mengganti Explorer, tidak memasang hook global, tidak menginjeksi DLL,
  tidak membuat scheduled task, tidak
  ada jaringan/telemetri/autostart/elevasi. Keluar selalu bisa:
  tombol ✕ atau menu Keluar dari Zylunara.
- Repo GitHub-ready: `.gitignore` (target/artefak/settings lokal),
  `LICENSE-MIT` + `LICENSE-APACHE` sesuai lisensi workspace, CI
  `.github/workflows/ci.yml`, `CONTRIBUTING.md` dengan aturan
  clean-room. Init/push repo tetap keputusan Mason.
- Fase yang menyentuh shell Windows (menyembunyikan taskbar, title bar
  jendela aplikasi lain, shortcut global) adalah fase tersendiri dengan
  tinjauan khusus, bukan efek samping fase lain.
- Konsep jalan keluar darurat (wajib ada sebelum fase shell mana pun
  dianggap selesai): kombinasi tombol khusus yang menghentikan Zylunara
  dan mengembalikan Explorer/taskbar, plus watchdog yang melakukan hal
  yang sama kalau shell membeku. Keduanya harus dites manual di Windows
  sebelum fase itu dirilis ke pemakaian harian.
- Antivirus akan curiga pada shell mana pun (hook keyboard, DLL di proses
  lain). Rencana jangka panjang: rilis bertanda tangan (signed) dan
  perilaku yang transparan (log perubahan, uninstall bersih), bukan
  mengakali heuristik.

## Yang sengaja belum diputuskan

- `windows-sys` vs `windows` crate untuk COM/Direct2D (saat blur
  dikerjakan; `windows-sys` 0.59 tidak mengekspos vtable COM buat
  `IFileOperation`/`IShellItemImageFactory`, makanya Files v1
  pakai `SHFileOperationW` + ikon per ekstensi).
- Canvas reuse per permukaan vs langsung renderer GPU (sekarang
  canvas dialokasi per gambar; audit performa mencatat ini,
  cache layout bar + cache PID sudah masuk Fase 4).

## Installer, updater & rilis (Fase 8)

- **Layout per-pengguna, tanpa admin**: program di
  `%LocalAppData%\Programs\Zylunara\`, pengaturan tetap
  `%APPDATA%\Zylunara\settings.toml`, log + staging/backup
  update di `%LocalAppData%\Zylunara\{logs,update}\`, shortcut
  Start Menu, entri uninstall HKCU, autostart opsional nilai
  Run HKCU (`"path" --autostart`, checkbox installer bawaan
  **tidak** tercentang). Tidak ada tulisan ke Program Files,
  HKLM, service, atau driver — itu yang membuat uninstall
  bersih bisa benar-benar bersih.
- **Installer NSIS** (`installer/zylunara.nsi`, MUI2 id/en):
  berhenti anggun dulu (`zylunara.exe --quit`, AppBar dilepas),
  pasang lewat staging + rename dengan backup/rollback,
  `install.log` mencatat semua perubahan. Uninstaller urutan
  sama, hapus Run/shortcut/ARP/program/staging, pengaturan +
  catatan + log dipertahankan bawaan dengan checkbox purge,
  halaman akhir + log menyebut persis yang tersisa — termasuk
  catatan nilai registry Mode Gelap Windows (pengaturan Windows
  milik pengguna, ditinggalkan seperti yang pengguna set) dan
  warna caption title bar yang kembali saat shell keluar.
- **Updater**: manifest TOML bertanda tangan Ed25519 terpisah
  (`.sig`) + SHA-256 payload, diverifikasi sebelum apa pun
  dieksekusi/ditukar. Keputusan (downgrade ditolak, kanal,
  arsitektur, `min_supported`, versi dilewati), jurnal +
  recovery, jadwal cek, dan guard crash-loop autostart semua
  di `zylunara-core::update` dengan unit test. SHA-256/SHA-512
  dan verifikasi Ed25519 diimplementasikan di core (safe Rust,
  nol dependency, hanya verifikasi — tidak ada kunci rahasia di
  binary), dipin test vector FIPS 180-4 + RFC 8032.
- **Fail-closed saat ini**: `UPDATE_PUBKEYS` masih kosong
  (keypair penandatangan belum dibuat Mason secara offline),
  jadi tidak ada manifest yang bisa terverifikasi dan cek
  pembaruan tidak pernah menawarkan apa pun. Toggle
  `update_check` di Pengaturan tampil nonaktif + alasan sampai
  kunci publik tertanam + repo rilis ada. Prosedur kunci,
  rotasi, dan signing Authenticode: `docs/RELEASING.md`.
- **Flag shell**: `--version` (probe updater), `--quit`
  (sinyal keluar anggun buat installer/uninstaller),
  `--autostart` (guard crash-loop: 3 keluar abnormal dalam
  10 menit = berhenti autostart, launch manual mereset),
  `--after-update <dari>` (tulis penanda sehat setelah
  bar/Dock naik).
- **Rilis**: versi workspace 0.8.0 (1.0.0 menunggu tes manual
  Windows lolos), `CHANGELOG.md` id/en, skrip packaging
  (`scripts/package.ps1` / `.sh`) menghasilkan zip payload +
  `SHA256SUMS.txt`, workflow GitHub Actions
  `.github/workflows/release.yml` (tag `v*`, build Windows,
  signing Authenticode hanya kalau secret ada — tanpa secret
  rilis draft jujur berlabel unsigned + peringatan SmartScreen).
  Tangkap notifikasi Windows tetap menunggu paket/helper
  bertanda tangan; itu gerbang signing yang sama.

## Fase 9 — Renderer GPU (2026-12-17)

`zylunara-render` adalah satu-satunya pemakai crate `windows`
(=0.62.2, MIT/Apache-2.0) + `windows-numerics` (=0.3.1); host
tetap `windows-sys`, core tetap nol-dependency (kebijakan di
`zylunara-core::render`). Batas crate sempit: HWND `isize` +
scene plain-data (rect/warna/teks, piksel logis). Jendela GPU
`WS_EX_NOREDIRECTIONBITMAP` + target DComp; jendela CPU layered.
Pilihan renderer diputus sebelum jendela dibuat; fallback
device-loss me-restyle jendela jadi layered. Akrilik DWM hanya
bar/panel; Dock pill tidak pernah (mengisi kotak jendela).
Pacing compositor-clock di thread khusus saat animasi saja.
