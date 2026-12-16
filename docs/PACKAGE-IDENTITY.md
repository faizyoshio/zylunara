# Package identity, signing, and the remaining hard gates

Bahasa Indonesia dulu, English summary after each section.

Dokumen ini mencatat gerbang yang **tidak bisa** diselesaikan dari
sisi kode saja, supaya tidak ada yang berpura-pura fitur itu sudah
jalan. Semua butuh keputusan/kunci Mason.

## 1. Yang sudah siap di repo

- `packaging/sparse/AppxManifest.xml` — kerangka manifest sparse
  package. Belum ditandatangani, belum terdaftar, tidak melakukan
  apa pun sendiri. Nilai `Identity/@Name`, `@Publisher`, dan
  `@Version` wajib diganti agar cocok dengan sertifikat.
- Updater fail-closed: `UPDATE_PUBKEYS` di
  `crates/zylunara-core/src/update.rs` masih kosong, jadi semua
  manifest update ditolak sampai kunci publik Ed25519 Mason
  ditanam. Langkah membuat kunci + menandatangani manifest ada di
  `docs/RELEASING.md` §4.
- Helper pipe IPC sudah ada sejak Fase 5 (peran Helper terpisah
  dari peran App, peer diautentikasi), jadi helper bertanda tangan
  nanti tinggal menyambung tanpa mengubah protokol shell.

English: the sparse manifest skeleton, the fail-closed updater,
and the authenticated helper IPC pipe are ready; none of them fake
a signed feature.

## 2. Langkah Mason: sertifikat Authenticode

1. Beli/pakai sertifikat code-signing (OV/EV) atas nama yang akan
   jadi `Publisher` di manifest. Lihat opsi + biaya di
   `docs/RELEASING.md` §5.
2. Tanda tangani semua `.exe` sebelum dizip, lalu installer NSIS,
   selalu dengan timestamp RFC 3161, verifikasi
   `signtool verify /pa`.
3. Jangan pernah menempel kunci privat/sertifikat ke chat atau
   repo. Penandatanganan dilakukan di mesin Mason/CI dengan secret
   store, bukan di sini.

English: Mason provides the certificate and signs on his machine;
private keys never enter chat or the repo.

## 3. Langkah Mason: sparse package (identitas paket)

Setelah sertifikat ada:

1. Ganti `Identity/@Name`, `@Publisher` (harus persis subjek
   sertifikat), dan `@Version` di
   `packaging/sparse/AppxManifest.xml`. Siapkan logo di
   `packaging/sparse/Assets/` (StoreLogo, Square150x150,
   Square44x44).
2. Pack: `makeappx pack /d packaging\sparse /p Zylunara.msix /nv`
   (sparse: tambahkan `/nv` dan daftarkan dengan lokasi eksternal
   menunjuk folder instalasi NSIS, sesuai dokumentasi Microsoft
   "Grant identity to non-packaged desktop apps").
3. Sign: `signtool sign /fd SHA256 /a Zylunara.msix`, verifikasi.
4. Installer mendaftarkan paket sparse saat install dan
   melepasnya saat uninstall; uji di VM bersih sebelum rilis.

English: fill the manifest identity from the certificate, pack
with makeappx, sign, register against the NSIS install directory,
test install/uninstall on a clean VM.

## 4. Yang baru terbuka setelah paket bertanda tangan

- **Tangkap notifikasi Windows** (UserNotificationListener):
  butuh identitas paket + izin pengguna di Settings. Rencana:
  helper kecil bertanda tangan membaca notifikasi dan meneruskan
  ke shell lewat pipe Helper yang sudah ada; shell tetap
  menampilkan "tidak tersedia" sampai helper benar-benar
  terhubung dan terverifikasi.
- **Toggle Bluetooth/Fokus sungguhan**: API radio/focus yang
  bisa diandalkan butuh identitas paket/izin; sampai itu ada,
  kontrol tetap deep-link ke Pengaturan (jujur, bukan toggle
  palsu).
- Keduanya sengaja **tidak** dideklarasikan sebagai capability di
  manifest kerangka, supaya tidak ada klaim fitur sebelum
  implementasi + izinnya nyata.

English: notification capture and real Bluetooth/Focus toggles
unlock only with the signed package + user consent; until then the
UI honestly deep-links / reports unavailable.

## 5. Kunci Ed25519 update

Ikuti `docs/RELEASING.md` §4: buat dua pasangan kunci (utama +
cadangan) offline, tanam kedua kunci publik di `UPDATE_PUBKEYS`,
tandatangani manifest rilis secara offline. Tanpa itu updater
tetap menolak semua update (fail-closed, disengaja).

English: generate the Ed25519 keys offline per RELEASING.md §4;
until the public keys are embedded the updater rejects everything.
