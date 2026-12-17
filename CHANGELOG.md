# Changelog / Catatan Perubahan

Semua perubahan penting Zylunara dicatat di sini. Format mengikuti
[Keep a Changelog](https://keepachangelog.com/) dan versi mengikuti
[Semantic Versioning](https://semver.org/). Bahasa Indonesia dulu, English
setelahnya di tiap entri.

All notable Zylunara changes are recorded here, following
[Keep a Changelog](https://keepachangelog.com/) and
[Semantic Versioning](https://semver.org/). Indonesian first, English after,
in every entry.

## [0.20.0] - 2026-12-17

### Bahasa Indonesia
- **Panel menu/Cari/Kontrol tidak lagi kotak kosong.** Penyebabnya:
  pemetaan hasil `DCompositionWaitForCompositorClock` terbalik,
  jadi thread pacing animasi mati di tick pertama dan panel
  membeku di opacity 0 (yang terlihat hanya backdrop acrylic).
  Pemetaan diperbaiki, ditambah timer watchdog selama animasi,
  dan thread pacing yang mati sekarang terdeteksi + dihidupkan
  lagi. Magnifikasi Dock yang ikut membeku juga hidup lagi.
- **Jalan keluar yang jelas:** ikon system tray baru — klik
  kanan → "Keluar dari Zylunara" (plus Buka Pencarian dan
  Pengaturan; klik dua kali membuka pencarian). Menu Zylunara >
  Keluar dan klik kanan Dock > Keluar tetap ada dan berfungsi.
- Dock lebih ramping dan benar-benar kaca: pill mengikuti lebar
  baris ikon (tidak lagi selebar magnifikasi maksimum), tebal
  64px, radius 18, border hairline digambar sebagai stroke
  (sebelumnya warna border memenuhi seluruh pill sehingga
  terlihat abu-abu opak), alpha lebih rendah, separator lebih
  terlihat, ikon dengan optical sizing.
- Menu bar lebih transparan; tombol Cari/Kontrol tanpa pill
  latar (highlight halus hanya saat hover), lebar zona mengikuti
  teks.
- Tema mengikuti Windows secara default (`appearance =
  "system"`). Migrasi sekali dari settings lama
  (`settings_version` 2): `dark` warisan default lama menjadi
  `system`, dan pin Dock hasil pilihan otomatis lama dipilih
  ulang sekali. Pilihan manual (tema/pin yang pernah diubah
  sendiri) tidak disentuh lagi setelah migrasi.
- Pilihan isi Dock diperbaiki: prioritas kategori benar-benar
  berlaku (Chrome tidak lagi kalah dari urutan katalog), alias
  "Chrome" dan pencocokan nama exe dikenali, slot pengisi
  alfabetis dibuang (tidak ada lagi 7-Zip Help nyasar), ikon
  diambil 256px lewat `IShellItemImageFactory` dari shortcut-nya
  sendiri, dan tile bawaan (Berkas/Catatan/Kalkulator/
  Pengaturan) digambar vektor orisinal, bukan ikon stub
  System32.

### English
- **Menu/search/control panels are no longer empty boxes.** The
  `DCompositionWaitForCompositorClock` return mapping was
  inverted, so the animation pacing thread died on its first
  tick and panels froze at opacity 0 (only the acrylic backdrop
  showed). Mapping fixed, plus an animation watchdog timer and
  dead-pacing-thread detection/respawn. Frozen Dock
  magnification works again too.
- **A findable way out:** new system-tray icon — right-click →
  "Keluar dari Zylunara" (plus search and settings; double-click
  opens search). Zylunara menu > Exit and Dock right-click >
  Exit remain and work.
- Slimmer, genuinely glass Dock: the pill hugs the icon row
  (no longer worst-case magnification width), 64px thick,
  radius 18, hairline border drawn as a stroke (the border
  color previously filled the whole pill, reading as opaque
  gray), lower alpha, visible separator, optically sized icons.
- More transparent menu bar; Cari/Kontrol have no background
  pill (subtle hover highlight only), zones sized to their text.
- Theme follows Windows by default (`appearance = "system"`).
  One-time migration from old settings (`settings_version` 2):
  legacy-default `dark` becomes `system`, and previously
  auto-selected Dock pins are re-selected once. Manual choices
  are never touched again after the migration.
- Dock auto-selection fixed: category priority actually applies
  (Chrome no longer loses to catalog order), "Chrome" alias and
  exe-basename matching recognized, alphabetical fill slots
  removed (no more stray 7-Zip Help), icons fetched at 256px
  via `IShellItemImageFactory` from the shortcut itself, and
  built-in tiles (Files/Notes/Calculator/Settings) are original
  vector drawings instead of System32 stub icons.

## [0.19.0] - 2026-12-17

### Bahasa Indonesia
- Rombak visual Dock + menu bar setelah tes Windows pertama
  (0.18.0 dinilai terlalu polos): Dock ramping (pill 76px)
  ikon-saja tanpa label permanen, nama aplikasi jadi tooltip
  saat hover, titik indikator tepat di bawah ikon yang jalan,
  separator setelah Berkas, kaca gelap transparan border tipis,
  magnifikasi tumbuh ke atas.
- Isi Dock tidak lagi hanya 4 tile bawaan: pertama kali jalan,
  aplikasi nyata yang terdeteksi dari katalog Start Menu
  (browser, editor, Discord, Steam, dll.) dipilih otomatis
  dengan ikon asli hasil ekstraksi target shortcut (tanpa panah
  shortcut), aplikasi bawaan Zylunara tetap ada sebagai
  fallback. Hasil pilihan tersimpan sebagai `dock_pins` di
  settings.toml; klik kanan tile bisa melepas pin, dan refresh
  indeks tidak mengacak ulang Dock.
- Menu bar tipis 30px tanpa tombol ✕ (keluar lewat menu
  Zylunara / menu konteks Dock / Esc), kaca lebih tembus
  pandang di renderer GPU maupun fallback CPU, hormati
  reduce-transparency dan glass_opacity.
- Jujur: tampilan baru ini belum terverifikasi di Windows
  sampai Mason mengetes artifact CI 0.19.0; pill Dock tetap
  tanpa acrylic DWM (translusen dari alpha kaca), fallback CPU
  tembus pandang tanpa blur backdrop asli.

### English
- Visual overhaul of the Dock + menu bar after the first
  Windows test (0.18.0 looked too plain): slim Dock (76px
  pill), icons only with no permanent labels, app name as a
  hover tooltip, running dot right under the icon, separator
  after Files, transparent dark glass with a thin border,
  magnification growing upward.
- Dock contents are no longer just 4 built-in tiles: on first
  run, real apps detected from the Start Menu catalog
  (browser, editor, Discord, Steam, etc.) are auto-selected
  with real icons extracted from the shortcut target (no
  shortcut arrow), Zylunara built-ins remain as fallback. The
  selection persists as `dock_pins` in settings.toml;
  right-click a tile to unpin, and index refreshes never
  reshuffle the Dock.
- Slim 30px menu bar with no ✕ button (quit via the Zylunara
  menu / Dock context menu / Esc), more translucent glass on
  both the GPU renderer and CPU fallback, honoring
  reduce-transparency and glass_opacity.
- Honest limits: this look is unverified on Windows until
  Mason tests the 0.19.0 CI artifact; the Dock pill still has
  no DWM acrylic (translucency comes from glass alpha), and
  the CPU fallback is see-through without real backdrop blur.

## [0.18.0] - 2026-12-17

### Bahasa Indonesia
- Persiapan gerbang tanda tangan (bukan fitur palsu): kerangka
  manifest sparse package di `packaging/sparse/AppxManifest.xml`
  dan `docs/PACKAGE-IDENTITY.md` yang mencatat langkah persis
  Mason untuk sertifikat Authenticode, pendaftaran sparse
  package, tangkap notifikasi, toggle Bluetooth/Fokus, dan kunci
  Ed25519. Sampai sertifikat/kunci itu ada, build tetap unsigned,
  updater tetap fail-closed, notifikasi tetap "tidak tersedia",
  Bluetooth/Fokus tetap deep-link Pengaturan.
- README diperbarui jujur untuk ikon asli, multi-monitor,
  posisi/auto-hide Dock, menu aplikasi aktif, kolom Pengguna,
  dan pencarian 50 hasil + UWP + urutan pemakaian.

### English
- Signing-gate preparation (not a fake feature): a sparse
  package manifest skeleton at `packaging/sparse/AppxManifest.xml`
  and `docs/PACKAGE-IDENTITY.md` recording Mason's exact steps for
  the Authenticode certificate, sparse package registration,
  notification capture, Bluetooth/Focus toggles, and Ed25519 keys.
  Until those exist, builds stay unsigned, the updater stays
  fail-closed, notifications stay "unavailable", and
  Bluetooth/Focus stay Settings deep-links.
- README updated honestly for real icons, multi-monitor, Dock
  positions/auto-hide, the active-app menu, the User column, and
  50-result search + UWP + usage ordering.

## [0.17.0] - 2026-12-17

### Bahasa Indonesia
- Menu aplikasi aktif (best-effort, jujur): saat aplikasi asing
  di depan, menu Berkas/Sunting/Tampilan menampilkan identitas
  jendela aktif (aplikasi + judul) dengan item yang tetap
  nonaktif — Zylunara tidak bisa tahu perintah asli aplikasi lain
  tanpa injeksi, dan tidak berpura-pura bisa. Menu Jendela kini
  sungguhan untuk aplikasi aktif: Perkecil, Perbesar/Pulihkan,
  Tutup Jendela lewat WM_SYSCOMMAND standar, aktif hanya bila
  gaya jendela mengizinkan. HWND+PID divalidasi ulang sebelum
  perintah dikirim, jadi tangkapan basi tidak bisa mengenai
  jendela lain. Aplikasi Zylunara terdaftar tetap memakai menu
  mereka sendiri.

### English
- Active-app menu (best-effort, honest): when a foreign app is in
  front, File/Edit/View show the active window's identity (app +
  title) with items still disabled — Zylunara cannot know another
  app's real commands without injection and does not pretend to.
  The Window menu is now real for the active app: Minimize,
  Zoom/Restore, Close Window via standard WM_SYSCOMMAND, enabled
  only when the window style allows. HWND+PID are revalidated
  before posting, so a stale capture can never hit a different
  window. Registered Zylunara apps keep their own menus.

## [0.16.0] - 2026-12-17

### Bahasa Indonesia
- Pencarian: sampai 50 hasil dengan jendela gulir 8 baris
  (sebelumnya mentok 8). Panah/PageUp/PageDown/roda mouse
  menggulir, pilihan selalu terlihat, scrollbar + indikator
  rentang di footer, hover/klik memetakan lewat offset gulir.
- Pencarian: aplikasi Store/UWP dari enumerasi shell AppsFolder
  (IShellFolder/IEnumIDList manual, maks 500, AppUserModelId
  divalidasi, diluncurkan via shell:AppsFolder). Judul yang sudah
  ada dari shortcut Start Menu tidak diduplikasi. Kegagalan
  enumerasi hanya mengosongkan sumber ini.
- Pencarian: urutan pemakaian lokal. Peluncuran berhasil dicatat
  di %APPDATA%\Zylunara\search-usage.txt (maks 500 entri, tulis
  atomik; berkas rusak/tidak dikenal tidak pernah ditimpa).
  Bonus pemakaian dibatasi ~120 poin: mengurutkan hasil mirip dan
  saran awal, tidak pernah mengalahkan kecocokan judul persis/
  awalan. Data hanya lokal, tidak dikirim ke mana pun.

### English
- Search: up to 50 results with an 8-row scrolling window
  (previously capped at 8). Arrows/PageUp/PageDown/mouse wheel
  scroll, the selection stays visible, scrollbar + range indicator
  in the footer, hover/click map through the scroll offset.
- Search: Store/UWP apps from shell AppsFolder enumeration
  (manual IShellFolder/IEnumIDList, max 500, validated
  AppUserModelIds, launched via shell:AppsFolder). Titles already
  covered by Start Menu shortcuts are not duplicated. Enumeration
  failure only empties this source.
- Search: local usage ordering. Successful launches are recorded
  in %APPDATA%\Zylunara\search-usage.txt (max 500 entries, atomic
  writes; a corrupt/unknown file is never overwritten). The usage
  bonus caps at ~120 points: it reorders near-ties and initial
  suggestions, never beats an exact/prefix title match. Data is
  local only, sent nowhere.

## [0.15.0] - 2026-12-17

### Bahasa Indonesia
- Monitor Aktivitas: kolom Pengguna sungguhan. Pemilik proses
  dibaca dari token proses (SID -> nama akun `DOMAIN\nama`,
  `SYSTEM` untuk proses sistem, SID mentah bila akun sudah tidak
  ada, `—` bila akses ditolak — tidak pernah dikarang). Hasil
  di-cache per instans proses (PID + waktu pembuatan, jadi PID
  daur ulang tidak mewarisi pengguna lama) dan per SID, dipangkas
  ke proses hidup tiap refresh, jadi lookup akun tidak diulang
  tiap detik. Kolom bisa diurutkan (pengguna tak dikenal selalu
  terakhir) dan ikut saringan pencarian. Nama akun hanya tampil
  lokal di Monitor, tidak dikirim ke mana pun.

### English
- Activity Monitor: a real User column. The process owner is read
  from the process token (SID -> account name `DOMAIN\name`,
  `SYSTEM` for system processes, the raw SID when the account no
  longer exists, `—` when access is denied — never fabricated).
  Results are cached per process instance (PID + creation time, so
  a reused PID never inherits the old user) and per SID, pruned to
  live processes on each refresh, so account lookups are not
  repeated every second. The column sorts (unknown owners always
  last) and participates in the filter. Account names are shown
  locally in the Monitor only and sent nowhere.

## [0.14.0] - 2026-12-17

### Bahasa Indonesia
- Terminal: tab sungguhan, maks 8 sesi ConPTY independen. Chip tab
  (judul dari OSC/shell, tanda keluar), tombol +, tutup per tab,
  Ctrl+Shift+T tab baru, Ctrl+Shift+W tutup tab aktif, Ctrl+Tab /
  Ctrl+Shift+Tab pindah tab. Tab latar tetap di-poll (output dan
  status keluar tidak hilang), resize berlaku ke semua tab, dan
  menutup jendela menghentikan semua sesi (job kill-on-close per
  tab). Menutup tab terakhir membuka sesi segar.
- Terminal: mouse reporting ?1000/?1002/?1003 + SGR ?1006 (legacy
  X10 bila SGR tidak dinyalakan) dan focus event ?1004. Klik,
  lepas, drag, gerak, dan roda diteruskan ke program hanya bila
  program memintanya; tahan Shift untuk bypass lokal (scroll/
  seleksi) seperti xterm. Gerak dalam satu sel digabung.
- Terminal: karakter lebar East-Asian/fullwidth/emoji umum memakai
  2 sel (kepala+spacer), tanda gabung (combining) menempel ke sel
  sebelumnya tanpa maju (satu tanda disimpan). Karakter lebar di
  tepi kanan wrap utuh, tidak terbelah; menimpa separuh pasangan
  lebar mengosongkan separuh lainnya. Sekuens ZWJ emoji dan aksara
  langka bisa tetap tampil sebagai glyph terpisah.
- Audit tahap ini: mode mouse/focus ikut reset penuh (ESC c),
  koordinat mouse dijepit ke grid, roda memakai posisi kursor
  sungguhan (konversi screen->client), tab tidak bisa melebihi 8.

### English
- Terminal: real tabs, up to 8 independent ConPTY sessions. Tab
  chips (OSC/shell title, exited marker), + button, per-tab close,
  Ctrl+Shift+T new tab, Ctrl+Shift+W close active tab, Ctrl+Tab /
  Ctrl+Shift+Tab to switch. Background tabs keep being polled
  (output and exit state are not lost), resize applies to every
  tab, and closing the window stops all sessions (per-tab
  kill-on-close job). Closing the last tab opens a fresh session.
- Terminal: mouse reporting ?1000/?1002/?1003 + SGR ?1006 (legacy
  X10 when SGR is off) and ?1004 focus events. Press, release,
  drag, motion, and wheel go to the program only when it asked;
  hold Shift for local bypass (scroll/selection) like xterm.
  Motion within one cell is coalesced.
- Terminal: East-Asian wide/fullwidth/common emoji use 2 cells
  (head+spacer); combining marks attach to the previous cell
  without advancing (one mark stored). A wide character at the
  right edge wraps whole instead of splitting; overwriting half
  of a wide pair blanks the other half. ZWJ emoji sequences and
  rare scripts may still render as separate glyphs.
- Stage audit: mouse/focus modes clear on full reset (ESC c),
  mouse coordinates clamp into the grid, the wheel uses the real
  cursor position (screen->client conversion), tabs cap at 8.

## [0.13.0] - 2026-12-17

### Bahasa Indonesia
- Files: thumbnail gambar asli dari cache thumbnail shell
  (`IShellItemImageFactory`, `SIIGBF_THUMBNAILONLY`, 256 px), async
  maks 4 worker, cache terbatas 128 entri (termasuk hasil negatif),
  kunci cache ikut waktu ubah+ukuran berkas. Grid dan pratinjau
  memakai thumbnail; daftar memakai yang sudah tercache. Ikon tetap
  fallback. Folder, tautan/reparse point, dan placeholder cloud
  tidak pernah di-thumbnail (tidak memicu unduhan).
- Files: drag-and-drop masuk dari Explorer (salin bawaan, Shift =
  pindah, Ctrl = salin, Alt/tautan ditolak), tujuan bisa folder
  saat ini, folder di bawah titik drop, atau folder sidebar.
  Penolakan keamanan: pindah ke folder sama, folder ke subfoldernya
  sendiri, sumber reparse point, daftar >512 berkas. Tabrakan tetap
  diputuskan dialog Windows, tidak pernah timpa diam-diam.
- Files: drag keluar OLE CF_HDROP (IDataObject/IDropSource manual,
  refcount atomik) menawarkan salin/pindah ke Explorer; target yang
  melakukan pindah, Files hanya menyegarkan daftar setelahnya.
  Drag internal antar-folder di dalam Files belum ada.
- Audit tahap ini: drag hanya mulai saat tombol kiri masih ditekan
  (kandidat basi dibuang), DoDragDrop dimulai di luar borrow state
  aplikasi, pesan drop saat popup modal tidak digabung/dibuang
  tanpa DragFinish, HDROP selalu di-DragFinish tepat sekali.

### English
- Files: real image thumbnails from the shell thumbnail cache
  (`IShellItemImageFactory`, `SIIGBF_THUMBNAILONLY`, 256 px), async
  with at most 4 workers, a bounded 128-entry cache (including
  negative results), and cache keys that include mtime+size. Grid
  and preview use thumbnails; list view uses cached ones. Icons
  remain the fallback. Folders, links/reparse points, and cloud
  placeholders are never thumbnailed (no download recall).
- Files: drag-and-drop in from Explorer (copy by default, Shift =
  move, Ctrl = copy, Alt/link rejected), targeting the current
  folder, a folder under the drop point, or a sidebar folder.
  Safety rejections: same-folder move, folder into its own subtree,
  reparse-point sources, lists over 512 files. Collisions are still
  decided by the Windows dialog, never silent overwrite.
- Files: OLE CF_HDROP drag-out (manual IDataObject/IDropSource,
  atomic refcounts) offering copy/move to Explorer; the target
  performs any move and Files only refreshes afterwards. Internal
  folder-to-folder drag inside Files does not exist yet.
- Stage audit: drags only start while the left button is still
  held (stale candidates are dropped), DoDragDrop starts outside
  the app-state borrow, drop messages during modal popups are never
  coalesced away without DragFinish, and every HDROP is finished
  exactly once.

## [0.12.0] - 2026-12-17

### Bahasa Indonesia

- **Alarm di shell (Fase 12).** Alarm Jam kini bunyi walau
  aplikasi Jam tertutup: shell membaca `clock.toml` tiap menit
  (grace bangun-tidur 2 menit), beep berulang + notifikasi,
  stamp terakhir-bunyi digabung balik secara atomik (file rusak
  tidak pernah ditimpa). Tunda 9 menit / matikan dari menu
  Zylunara saat bunyi; snooze persisten melewati restart shell.
  Runtime Windows belum dites.

### English

- **Shell alarm (Phase 12).** Clock alarms now sound with the
  Clock app closed: the shell reads `clock.toml` each minute
  (2-minute wake grace), repeat-beeps + notifies, and merges
  last-fired stamps back atomically (a corrupt file is never
  overwritten). Snooze 9 minutes / dismiss from the Zylunara
  menu while ringing; snooze persists across shell restarts.
  Windows runtime untested.

## [0.11.0] - 2026-12-17

### Bahasa Indonesia

- **Multi-monitor + posisi Dock + auto-hide (Fase 11).** Bar+Dock
  mengikuti monitor jendela aktif (relokasi satu unit ala menu
  bar macOS, AppBar dinegosiasi ulang di monitor itu; bukan
  duplikat simultan per monitor). `dock_position = left/right`
  kini beneran vertikal (tile kolom, label di samping,
  magnifikasi sumbu y, panel konteks di samping). `dock_auto_hide`
  menyembunyikan Dock menyisakan strip reveal 4px; hover strip
  memunculkan lagi. Skala DPI tunggal tetap batas jujur.
  Runtime Windows belum dites.

### English

- **Multi-monitor + Dock positions + auto-hide (Phase 11).**
  Bar+Dock follow the foreground window's monitor (relocating
  as one unit like macOS's active-display menu bar, AppBar
  renegotiated there; not simultaneous per-monitor duplicates).
  `dock_position = left/right` is now truly vertical (tile
  column, side labels, y-axis magnification, side context
  panel). `dock_auto_hide` slides the Dock out leaving a 4px
  reveal strip; hovering it reveals. Single DPI scale remains
  an honest limit. Windows runtime untested.

## [0.10.0] - 2026-12-17

### Bahasa Indonesia

- **Ikon asli Dock + pencarian (Fase 10).** Ikon diekstrak dari
  shell Windows (`SHDefExtractIconW` ukuran bucket DPI,
  `SHGetFileInfoW` fallback termasuk target `.lnk`), di-cache
  terbatas (256), digambar sebagai layer GPU / blit CPU bilinear.
  Gagal ekstrak = tile glyph placeholder seperti sebelumnya.
  Runtime Windows belum dites.

### English

- **Real Dock + search icons (Phase 10).** Icons extracted via
  the Windows shell (`SHDefExtractIconW` at a DPI size bucket,
  `SHGetFileInfoW` fallback incl. `.lnk` targets), bounded cache
  (256), drawn as GPU layers / CPU bilinear blits. Extraction
  failure keeps the placeholder glyph tile. Windows runtime
  untested.

## [0.9.1] - 2026-12-17

### Bahasa Indonesia

- **Perbaikan audit Fase 9 + optimasi.** Fallback GPU kini
  ter-latch: maksimal satu pembuatan ulang perangkat per sesi,
  hanya dihitung pulih kalau present sesudahnya sukses, laporan
  gagal duplikat digabung, error invalid langsung CPU permanen;
  restyle layered terverifikasi (akrilik dicabut penuh termasuk
  margin/corner, ex-style dibaca balik, present CPU dicek).
  Thread pacing: timeout bukan stop, handle dimiliki UI thread +
  join, frame digabung (coalesce), mati/stall balik ke timer.
  Device loss saat idle terdeteksi di resume/display/DWM change.
  Akrilik menipiskan glass fill beneran (tag eksplisit), sudut
  transparan panel/search/control click-through, WARP tidak lagi
  diterima sebagai GPU di mode auto, locale teks dari settings,
  ukur teks GPU pakai DirectWrite.
- **Magnifikasi Dock transform-only:** tile diraster sekali di
  ukuran maks (downscale-only), per frame cuma transform layer;
  label/dot/badge layer tak berskala; surface per-layer seukuran
  konten. Geometri CPU identik (transform saat record).
- **Indikator berjalan WinEvent:** hook out-of-context + debounce
  200 ms, sweep keamanan 30 detik, fallback polling 2 detik
  persis kalau hook gagal. Jam bangun ~1x/menit.
- Pooling alokasi (scene/DIB/font/brush/format teks), bench
  `bench_dock`, MSRV 1.82 jujur, CI `--locked`. Runtime Windows
  tetap belum dites; 1.0 menunggu tes manual Mason.

### English

- **Phase 9 audit fixes + optimizations.** GPU fallback is now
  latched: at most one device recreation per session, counted as
  recovered only when a present then succeeds, duplicate failure
  reports coalesce, invalid errors go straight to permanent CPU;
  layered restyle is verified (acrylic fully reverted incl.
  margins/corners, ex-style read back, CPU present checked).
  Pacing thread: timeout is not stop, UI thread owns the stop
  handle + joins, frames coalesce, death/stall falls back to the
  timer. Idle device loss is detected on resume/display/DWM
  change. Acrylic thins the actual glass fill (explicit tag),
  panel/search/control transparent corners click through, WARP
  no longer counts as GPU in auto mode, text locale comes from
  settings, GPU text is measured with DirectWrite.
- **Transform-only Dock magnification:** tiles rasterized once
  at max size (downscale-only), per frame only layer transforms;
  label/dot/badge are unscaled layers; per-layer surfaces sized
  to content. CPU geometry identical (transform-at-record).
- **WinEvent running indicators:** out-of-context hooks + 200 ms
  debounce, 30 s safety sweep, exact 2 s polling fallback if
  hooks fail. Clock wakes ~1x/minute.
- Allocation pooling (scene/DIB/font/brush/text formats),
  `bench_dock` example, honest MSRV 1.82, CI `--locked`.
  Windows runtime still untested; 1.0 waits for Mason's manual test.

## [0.9.0] - 2026-12-17

### Bahasa Indonesia

- **Fase 9 — GPU blur + vsync.** Crate baru `zylunara-render`
  (DirectComposition + Direct2D + DirectWrite, crate `windows`
  =0.62.2 MIT/Apache-2.0): layer kompositor per permukaan/tile
  Dock, teks DirectWrite (alpha benar), blur akrilik DWM di
  bar/panel, frame pacing compositor-clock saat animasi (idle =
  tidak ada frame). Setting `renderer`/`backdrop`/`blur_intensity`
  di Pengaturan + settings.toml. Fallback CPU DIB permanen untuk
  kegagalan GPU/device loss/remote/reduce-transparency. Pill Dock
  sengaja tanpa akrilik. Runtime Windows belum dites; 1.0 tetap
  menunggu tes manual Mason.

### English

- **Phase 9 — GPU blur + vsync.** New `zylunara-render` crate
  (DirectComposition + Direct2D + DirectWrite, `windows` crate
  =0.62.2 MIT/Apache-2.0): compositor layers per surface/Dock
  tile, DirectWrite text (correct alpha), DWM acrylic blur on
  bar/panels, compositor-clock frame pacing while animating
  (idle = no frames). `renderer`/`backdrop`/`blur_intensity`
  settings. Permanent CPU DIB fallback on GPU failure/device
  loss/remote/reduce-transparency. Dock pill deliberately has
  no acrylic. Windows runtime untested; 1.0 still waits for
  Mason's manual test.

## [0.8.0] - 2026-12-16

Rilis pre-1.0 pertama yang dikemas sebagai installer + zip. Ini rangkuman
Fase 1–8. **Jujur soal status:** logika inti terverifikasi lewat unit test
dan compile-check target Windows; tes runtime manual di Windows 11 oleh
Mason masih menunggu, dan 1.0 hanya keluar setelah tes itu lolos. Binary
rilis ini belum ditandatangani Authenticode, jadi SmartScreen akan
memperingatkan — verifikasi SHA-256 terhadap `SHA256SUMS.txt` sebelum
menjalankan apa pun.

First pre-1.0 release packaged as an installer + zip, summarizing
Phases 1–8. **Honest status:** core logic is verified by unit tests and a
Windows-target compile check; Mason's manual Windows 11 runtime test is
still pending, and 1.0 ships only after it passes. These binaries are not
Authenticode-signed yet, so SmartScreen will warn — verify the SHA-256
against `SHA256SUMS.txt` before running anything.

### Bahasa Indonesia

#### Ditambahkan

- **Fase 1 — Fondasi.** Workspace Rust clean-room (ditulis dari nol, tanpa
  menyalin kode/aset proyek lain), logika inti murni tanpa Win32 yang
  dites otomatis, pengaturan TOML yang bisa diedit tangan di
  `%APPDATA%\Zylunara\settings.toml`, tema terang/gelap, Bahasa Indonesia
  sebagai bahasa kelas satu (English juga tersedia).
- **Fase 2 — Menu bar + Dock.** Bar kaca translusen di tepi atas (menu
  Zylunara/Berkas/Sunting/Tampilan/Jendela/Bantuan, jam hidup format
  Indonesia, tombol keluar), Dock melayang di atas taskbar dengan
  magnifikasi pointer dan animasi spring, reservasi AppBar supaya jendela
  maksimal tidak tertutup bar, satu-instance, keluar selalu tersedia dan
  mengembalikan desktop seperti semula. Explorer tidak diganti, tidak ada
  injeksi DLL atau hook global.
- **Fase 3 — Pencarian cepat.** Ctrl+Alt+Space (dengan fallback chord),
  indeks aplikasi Start Menu + berkas Desktop/Dokumen/Unduhan + pengaturan
  di memori saja (tidak ditulis ke disk, tidak dikirim ke mana pun),
  navigasi keyboard penuh.
- **Fase 4 — Zylunara Files** (`zylunara-files.exe`, proses terpisah):
  sidebar folder/drive, breadcrumb, tab, grid/list virtualisasi, ikon asli
  per ekstensi, pratinjau metadata/teks/dimensi gambar, salin/potong/tempel
  antar-Explorer, hapus ke Recycle Bin dengan konfirmasi aman (Enter tidak
  pernah mengonfirmasi), menu Files asli di menu bar lewat IPC named-pipe.
- **Fase 5 — Pusat kontrol + notifikasi.** Volume, mode gelap Windows,
  Wi-Fi, kecerahan yang beneran bekerja; Bluetooth/Fokus berupa deep-link
  Pengaturan yang jujur (tidak ada API publik); pusat notifikasi dalam
  memori (tangkap notifikasi Windows menunggu paket bertanda tangan).
- **Fase 6 — Title bar aman opt-in.** Bawaan mati, diaktifkan per aplikasi
  dari menu Zylunara: harmonisasi warna caption lewat atribut DWM resmi
  plus tombol merah/kuning/hijau di jendela aktif, tanpa injeksi/subclass.
  Pengecualian keras: anticheat dikenal, fullscreen, aplikasi admin,
  jendela sistem, caption kustom (untuk overlay). Keluar dari Zylunara
  mengembalikan warna caption ke nilai aslinya.
- **Fase 7 — Aplikasi bawaan** (`zylunara-apps.exe`, satu binary
  multi-call, proses terpisah per aplikasi): Pengaturan Sistem (yang belum
  didukung tampil nonaktif + alasan, bukan toggle palsu), Catatan
  (`.md` per catatan, autosave atomik), Kalkulator, Jam, Terminal
  (ConPTY + PowerShell/cmd), Monitor Aktivitas. Semua jalan mandiri tanpa
  shell dan mendaftarkan menunya ke bar lewat IPC.
- **Fase 8 — Installer, updater, rilis.** Installer NSIS per-user tanpa
  admin (`%LocalAppData%\Programs\Zylunara`), checkbox autostart tidak
  dicentang secara bawaan, shortcut Start Menu, entri uninstall HKCU,
  pemasangan staging-then-rename supaya gagal di tengah tidak meninggalkan
  instalasi setengah jadi, `install.log` yang mencatat persis apa yang
  diubah. Uninstaller meminta shell keluar secara normal dulu (AppBar
  dilepas bersih), menghapus autostart/shortcut/entri/folder program/
  staging update, dan menyimpan pengaturan + catatan + log secara bawaan
  (kotak purge opsional), lalu menyatakan persis apa yang tersisa —
  termasuk catatan bahwa pengaturan mode gelap Windows dibiarkan seperti
  yang pengguna setel. Updater (`zylunara-updater.exe`) memverifikasi
  manifest bertanda tangan Ed25519 + SHA-256 payload sebelum menyentuh apa
  pun, dengan staging/backup/journal dan rollback kalau versi baru tidak
  sehat; tidak pernah update diam-diam, tidak pernah downgrade, tidak
  butuh admin. Skrip packaging (`scripts/package.ps1` / `package.sh`)
  membuat zip + `SHA256SUMS.txt`; workflow GitHub Actions membuat draft
  release dari tag `v*`. Shell mendukung `--version`, `--quit`, dan
  `--autostart`.

#### Batasan yang diketahui (0.8.0)

- Tes runtime manual Windows 11 belum dilakukan; jangan anggap ini 1.0.
- Binary belum ditandatangani: SmartScreen/antivirus bisa memperingatkan
  atau salah deteksi. Verifikasi checksum; laporkan false positive.
- Blur backdrop kaca belum ada (translusen per-pixel saja), ikon Dock
  masih tile placeholder, monitor utama saja, posisi Dock kiri/kanan dan
  auto-hide belum digambar.
- Jam memakai offset zona tetap (tanpa database DST); alarm hanya bunyi
  selama Jam/shell berjalan. Terminal adalah subset VT, bukan pengganti
  Windows Terminal. Tangkap notifikasi Windows menunggu paket bertanda
  tangan. ARM64 belum didukung (x64 saja).

### English

#### Added

- **Phase 1 — Foundation.** Clean-room Rust workspace (written from
  scratch, no code/assets copied from other projects), pure Win32-free
  core logic with automated tests, hand-editable TOML settings at
  `%APPDATA%\Zylunara\settings.toml`, light/dark themes, Indonesian as a
  first-class language (English also available).
- **Phase 2 — Menu bar + Dock.** Translucent glass bar at the top edge
  (Zylunara/File/Edit/View/Window/Help menus, live Indonesian-format
  clock, quit button), Dock floating above the taskbar with pointer
  magnification and spring animation, AppBar reservation so maximized
  windows stop below the bar, single-instance, always-available quit that
  restores the desktop exactly. Explorer is not replaced; no DLL
  injection or global hooks.
- **Phase 3 — Quick search.** Ctrl+Alt+Space (with chord fallbacks),
  in-memory index of Start Menu apps + Desktop/Documents/Downloads files +
  settings (never written to disk, never sent anywhere), full keyboard
  navigation.
- **Phase 4 — Zylunara Files** (`zylunara-files.exe`, separate process):
  folder/drive sidebar, breadcrumb, tabs, virtualized grid/list, real
  per-extension icons, metadata/text/image-dimension previews,
  copy/cut/paste with Explorer, delete-to-Recycle-Bin with safe
  confirmations (Enter never confirms), real Files menus in the menu bar
  over named-pipe IPC.
- **Phase 5 — Control center + notifications.** Working volume, Windows
  dark mode, Wi-Fi, and brightness; honest Settings deep-links for
  Bluetooth/Focus (no public API); in-memory notification center
  (capturing Windows notifications waits for a signed package).
- **Phase 6 — Safe opt-in title bars.** Off by default, enabled per app
  from the Zylunara menu: caption-color harmonization via official DWM
  attributes plus red/yellow/green buttons on the active window, no
  injection/subclassing. Hard exclusions: known anticheat, fullscreen,
  elevated apps, system windows, custom captions (for the overlay).
  Quitting Zylunara restores caption colors to their original values.
- **Phase 7 — Built-in apps** (`zylunara-apps.exe`, one multi-call binary,
  separate process per app): System Settings (unsupported fields shown
  disabled with a reason, never fake toggles), Notes (one `.md` per note,
  atomic autosave), Calculator, Clock, Terminal (ConPTY + PowerShell/cmd),
  Activity Monitor. All run standalone without the shell and register
  their menus with the bar over IPC.
- **Phase 8 — Installer, updater, release.** Per-user NSIS installer with
  no admin (`%LocalAppData%\Programs\Zylunara`), autostart checkbox
  unchecked by default, Start Menu shortcut, HKCU uninstall entry,
  staging-then-rename install so a mid-install failure never leaves a
  half-installed shell, and an `install.log` recording exactly what
  changed. The uninstaller asks the shell to quit gracefully first
  (AppBar released cleanly), removes autostart/shortcut/entry/program
  folder/update staging, and keeps settings + notes + logs by default
  (optional purge checkbox), then states exactly what remains — including
  the note that the Windows dark-mode setting is left as the user set it.
  The updater (`zylunara-updater.exe`) verifies an Ed25519-signed manifest
  plus the payload SHA-256 before touching anything, with
  staging/backup/journal and rollback if the new version is unhealthy; it
  never updates silently, never downgrades, never needs admin. Packaging
  scripts (`scripts/package.ps1` / `package.sh`) produce the zip +
  `SHA256SUMS.txt`; a GitHub Actions workflow drafts a release from `v*`
  tags. The shell supports `--version`, `--quit`, and `--autostart`.

#### Known limitations (0.8.0)

- The manual Windows 11 runtime test has not happened yet; do not treat
  this as 1.0.
- Binaries are unsigned: SmartScreen/antivirus may warn or false-positive.
  Verify checksums; report false positives.
- No glass backdrop blur yet (per-pixel translucency only), Dock icons are
  still placeholder tiles, primary monitor only, left/right Dock position
  and auto-hide are not drawn yet.
- Clock uses fixed zone offsets (no DST database); alarms only sound
  while Clock/the shell runs. Terminal is a VT subset, not a Windows
  Terminal replacement. Capturing Windows notifications waits for a signed
  package. ARM64 is not supported yet (x64 only).
