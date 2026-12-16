# Merilis Zylunara / Releasing Zylunara

Panduan maintainer (Mason) buat membuat rilis: checklist, tanda tangan
manifest update (Ed25519), opsi tanda tangan Authenticode, dan langkah
upload ke GitHub yang kamu jalankan sendiri. Bahasa Indonesia dulu; ringkasan
English di akhir tiap bagian penting.

Maintainer guide (Mason) for cutting a release: checklist, update-manifest
signing (Ed25519), Authenticode options, and the GitHub upload steps you run
yourself. Indonesian first, English summary at the end of each major section.

Versi saat dokumen ini ditulis: **0.8.0** (pre-1.0). 1.0 hanya setelah tes
manual Windows 11 penuh lolos. / Version when this was written: **0.8.0**
(pre-1.0). 1.0 only after the full manual Windows 11 test passes.

---

## 1. Peta rilis / Release map

| Artefak | Dibuat oleh | Isi |
|---|---|---|
| `dist/zylunara-<versi>-win64/` | `scripts/package.ps1` / `package.sh` | 4 exe + `LICENSE-MIT` + `LICENSE-APACHE` + `README.md` + `CHANGELOG.md` |
| `dist/zylunara-<versi>-win64.zip` | skrip packaging | payload di atas, ter-zip |
| `dist/zylunara-<versi>-setup.exe` | `makensis installer/zylunara.nsi` | installer NSIS per-user (tanpa admin) |
| `dist/SHA256SUMS.txt` | skrip packaging / workflow | SHA-256 zip (+ setup.exe kalau ada) |
| manifest update + `.sig` | ditandatangani **offline** (§4) | versi, URL zip, SHA-256, catatan id/en, tanda tangan Ed25519 |

Empat binary yang selalu satu paket: `zylunara.exe`, `zylunara-files.exe`,
`zylunara-apps.exe`, `zylunara-updater.exe`. Jangan rilis sebagian; tile
Dock, menu IPC, dan updater mengasumsikan keempatnya satu folder.

Layout terpasang (tetap, per-user): program di
`%LocalAppData%\Programs\Zylunara`, pengaturan di
`%APPDATA%\Zylunara\settings.toml`, log di `%LocalAppData%\Zylunara\logs`,
staging update di `%LocalAppData%\Zylunara\update`, shortcut Start Menu,
entri uninstall HKCU, autostart HKCU Run hanya kalau pengguna mencentang
(bawaan tidak dicentang).

## 2. Checklist rilis / Release checklist

1. **Naikkan versi di semua tempat yang harus sinkron** (lewatkan satu =
   aset tidak cocok, workflow menolak tag yang tidak cocok):
   - `Cargo.toml` workspace (versi crate/binary),
   - `installer/zylunara.nsi` — `!define VERSION`,
   - `scripts/package.ps1` — default `-Version`,
   - `scripts/package.sh` — default `VERSION`,
   - `.github/workflows/release.yml` — `RELEASE_VERSION`,
   - `CHANGELOG.md` — entri baru id + en, jujur soal batasan.
2. **Tes + lint:**
   ```powershell
   cargo test -p zylunara-core -p zylunara-ipc
   cargo clippy --workspace --all-targets -- -D warnings
   cargo fmt --all --check
   ```
3. **Build + kemas di Windows:**
   ```powershell
   .\scripts\package.ps1
   makensis installer\zylunara.nsi
   ```
   `package.ps1` menjalankan `cargo build --release --workspace`, memeriksa
   `zylunara.exe --version`, lalu membuat payload + zip + `SHA256SUMS.txt`.
   Di Linux, `scripts/package.sh` mengemas exe yang sudah jadi dari
   `target/x86_64-pc-windows-msvc/release/` atau `target/release/` dan gagal
   dengan pesan jelas kalau exe belum ada (`--build` untuk cross-build kalau
   target MSVC sudah disiapkan).
4. **Tanda tangan** (kalau identitas Authenticode sudah ada, §5): tandatangani
   keempat exe **sebelum** packaging zip dan setup.exe sesudah makensis,
   selalu dengan timestamp RFC 3161, lalu `signtool verify /pa`. Workflow
   release melakukan urutan ini otomatis kalau secret-nya ada (§6).
5. **Manifest update:** buat + tandatangani offline (§4). Kunci privat tidak
   pernah masuk repo atau CI.
6. **Tes VM Windows 11 bersih** (gerbang manual, tidak bisa digantikan CI):
   - pasang setup.exe: tidak ada prompt admin, autostart tidak dicentang;
   - jalan pertama, aktifkan autostart, sign out/in: shell mulai sendiri;
   - update dari versi sebelumnya; update yang sengaja dirusak (unduhan
     korup, matikan proses di tengah swap) harus rollback, bukan setengah
     terpasang;
   - uninstall (pengaturan disimpan), pasang lagi, uninstall dengan purge;
   - konfirmasi tidak ada sisa: folder program, nilai Run, shortcut, entri
     ARP, ruang AppBar; `install.log` menyatakan persis apa yang tersisa;
   - cek catatan mode gelap di halaman akhir uninstaller.
7. **VirusTotal** untuk setup.exe + `zylunara.exe`; ajukan false positive ke
   vendor yang menandai.
8. **Publikasikan** (§6): draft release dari workflow, periksa aset +
   checksum + catatan rilis, tambahkan manifest + `.sig`, baru publish.
   Versi sebelumnya tetap bisa diunduh buat rollback manual.
9. **Setelah rilis:** pantau laporan SmartScreen/antivirus; catat progres
   reputasi tanda tangan.

English summary: bump the version in all six sync points, test/clippy/fmt,
package, build the installer, sign (exes before zipping, installer after,
always timestamped), sign the update manifest offline, run the clean-VM
install → update → broken-update-rollback → uninstall cycle, VirusTotal,
then review and publish the draft release.

## 3. SmartScreen dan rilis unsigned / Unsigned releases

Sampai ada identitas Authenticode, binary Zylunara **unsigned** dan Windows
SmartScreen akan menampilkan "Windows protected your PC". Itu normal untuk
proyek kecil baru, tapi jangan pernah menyuruh pengguna mengabaikannya
membabi buta. Teks yang dipakai di catatan rilis (workflow menyisipkannya
otomatis saat unsigned):

> Rilis ini belum ditandatangani. Verifikasi SHA-256 unduhanmu terhadap
> `SHA256SUMS.txt` dari rilis resmi ini sebelum menjalankan apa pun; hanya
> lanjutkan ("More info" → "Run anyway") kalau hash-nya cocok persis.
> Kalau tidak cocok, hapus berkasnya — itu bukan rilis kami.

> This release is unsigned. Verify your download's SHA-256 against this
> release's `SHA256SUMS.txt` before running anything; only continue
> ("More info" → "Run anyway") if the hash matches exactly. If it does
> not match, delete the file — it is not our release.

Shell yang topmost + autostart memang terlihat seperti hal yang diawasi
heuristik antivirus. Mitigasinya: tanda tangan (§5), tidak ada injeksi
(aturan proyek), perilaku installer yang membosankan dan per-user, dan
pengajuan false positive per rilis.

## 4. Manifest update + tanda tangan Ed25519 / Update manifest signing

Dua sistem kepercayaan yang independen: Authenticode menenangkan
SmartScreen/antivirus; tanda tangan manifest melindungi kanal update bahkan
kalau host unduhan dibobol. Manifest signature itu gratis — lakukan duluan
dan selalu.

### Isi manifest

Manifest adalah berkas statis di host rilis (mis. aset GitHub Release),
kurang lebih:

```toml
version = "0.8.0"
channel = "stable"
arch = "x64"
url = "https://…/zylunara-0.8.0-win64.zip"
sha256 = "…"            # SHA-256 zip, sama dengan SHA256SUMS.txt
notes_id = "…"          # catatan rilis Bahasa Indonesia
notes_en = "…"          # release notes in English
min_supported = "0.8.0" # lebih tua dari ini harus pakai installer penuh
```

Plus tanda tangan terpisah (detached) `….sig` Ed25519 atas byte manifest
persis. Updater memverifikasi tanda tangan → parse → putuskan (lebih baru?
kanal sama? downgrade ditolak) → unduh zip → verifikasi SHA-256 → staging →
probe `--version` → swap dengan backup/journal → marker sehat atau rollback.
Kode yang belum terverifikasi tidak pernah dijalankan.

> **Format terkonfirmasi (Fase 8):** berkas `zylunara-update.toml` +
> `zylunara-update.toml.sig` (detached Ed25519 atas byte manifest persis).
> Parser/validator-nya `zylunara-core::update::parse_manifest_toml`
> (field wajib version/channel/arch/url https/sha256 hex kecil;
> opsional size_bytes/notes_id/notes_en/min_supported; kunci asing
> ditolak). Kunci publik tertanam di `UPDATE_PUBKEYS` di
> `crates/zylunara-core/src/update.rs` — saat ini **kosong**
> (fail-closed) sampai Mason membuat keypair di bawah dan menanam
> kunci publik utama + standby sebagai byte mentah 32 byte.
> Verifikasi manual: `zylunara-updater verify --manifest
> zylunara-update.toml --signature zylunara-update.toml.sig
> --payload zylunara-<versi>-win64.zip`.

### Kunci: utama + standby, offline

- Buat **dua** pasangan kunci Ed25519 sejak awal: kunci utama dan kunci
  standby. Kedua kunci publik tertanam di binary; kunci privat standby
  disimpan terpisah dari kunci utama (tempat fisik/akun berbeda), supaya
  satu kebobolan tidak membunuh kanal update.
- Kunci privat **tidak pernah** masuk repo, CI, atau secret GitHub Actions.
  Tanda tangani rilis dari mesinmu sendiri, idealnya kunci di media
  terenkripsi offline (USB terenkripsi / hardware key) dengan backup
  terenkripsi kedua. Catat siapa memegang apa di luar repo.
- Contoh pembuatan kunci dengan OpenSSL (kalau alat repo belum ada):
  ```sh
  openssl genpkey -algorithm ED25519 -out zylunara-update-main.pem
  openssl pkey -in zylunara-update-main.pem -pubout -out zylunara-update-main.pub
  # tanda tangan detached atas manifest:
  openssl pkeyutl -sign -inkey zylunara-update-main.pem -rawin \
      -in zylunara-update.toml -out zylunara-update.toml.sig
  # verifikasi (yang dilakukan updater, dengan kunci publik tertanam):
  openssl pkeyutl -verify -pubin -inkey zylunara-update-main.pub -rawin \
      -in zylunara-update.toml -sigfile zylunara-update.toml.sig
  ```
  Enkripsi kunci privat saat disimpan (`openssl pkcs8 -topk8` dengan
  passphrase kuat) dan uji pemulihan backup sebelum rilis pertama.

### Rotasi dan kompromi

- **Rotasi terencana:** rilis versi yang menanam kunci publik baru
  (ditandatangani kunci lama yang masih dipercaya) → rilis berikutnya
  ditandatangani kunci baru → versi setelahnya menghapus kunci lama.
  Jangan pernah mengganti kunci secara mendadak tanpa masa tumpang tindih.
- **Kunci utama bocor:** berhenti menandatangani dengannya, rilis versi
  darurat yang ditandatangani kunci **standby** dan menghapus kunci utama
  dari daftar terpercaya, umumkan di catatan rilis. Pengguna di versi yang
  sangat lama (sebelum standby tertanam) harus update lewat installer
  penuh — itu gunanya `min_supported`.
- **Kedua kunci bocor:** kanal update tidak bisa dipercaya lagi; umumkan,
  matikan penawaran update, dan minta pengguna memasang ulang dari rilis
  resmi yang checksum-nya diverifikasi manual.

English summary: sign the manifest offline with Ed25519; embed both the main
and standby public keys from day one; private keys never touch the repo or
CI; rotate with an overlap release; on compromise, ship an emergency release
signed by the standby key that distrusts the old one.

## 5. Opsi Authenticode / Code-signing options

Harga dan kebijakan di bawah adalah kisaran saat rencana Fase 8 ditulis
(2026-12-16) — **verifikasi harga dan kelayakan terkini sebelum membayar**;
pasar ini berubah tiap tahun.

| Opsi | Kisaran biaya | Catatan |
|---|---|---|
| Unsigned | gratis | SmartScreen memperingatkan; false positive AV lebih sering. OK buat tes sendiri, tidak buat rilis publik. |
| Sertifikat OV | ~US$200–400/tahun | Validasi identitas; kunci privat wajib di token hardware / cloud HSM sejak 2023 (tidak ada lagi `.pfx` polos dari CA publik). Reputasi SmartScreen tumbuh seiring volume unduhan; pengguna awal tetap kena peringatan. |
| Sertifikat EV | ~US$300–600/tahun | Validasi lebih ketat, token/HSM. Dulu membeli reputasi SmartScreen instan; Microsoft memperketat ini — verifikasi kebijakan terkini sebelum membayar EV hanya demi asumsi itu. |
| Azure Trusted Signing | ~US$10/bulan | Layanan tanda tangan cloud Microsoft, jauh lebih murah, tapi kelayakan historisnya terbatas (organisasi AS/Kanada, meluas bertahap). Cek apakah developer individu Indonesia memenuhi syarat saat keputusan diambil; kalau ya, ini pilihan yang jelas. |
| SignPath Foundation | gratis untuk OSS yang lolos | Zylunara MIT/Apache-2.0, layak diajukan kalau proyek jadi publik sebagai OSS. Ada proses/persetujuan. |

Mekanik apa pun penyedianya: tandatangani keempat exe + installer, timestamp
RFC 3161 setiap tanda tangan (supaya tetap valid setelah sertifikat
kedaluwarsa), tandatangani di skrip/workflow rilis — tidak pernah ad-hoc —
dan verifikasi dengan `signtool verify /pa`. Kunci Ed25519 manifest (§4)
tetap terpisah dari identitas Authenticode.

Catatan workflow: `.github/workflows/release.yml` mendukung jalur `.pfx`
lewat secret `WINDOWS_CERT_PFX_BASE64` + `WINDOWS_CERT_PASSWORD`. Kalau
penyedia yang dipilih adalah token/HSM, Azure Trusted Signing, atau
SignPath, langkah tanda tangannya harus diganti dengan aksi resmi penyedia
itu — jangan memaksa ekspor `.pfx` dari kunci yang memang tidak boleh
diekspor.

English summary: unsigned is fine for your own testing only; OV/EV cost
real money and now require token/HSM keys; check Azure Trusted Signing
eligibility for an Indonesian individual developer and SignPath Foundation
for OSS before paying; always timestamp and verify.

## 6. Upload ke GitHub (kamu yang menjalankan) / GitHub upload steps

Dokumen ini tidak menjalankan git untukmu. Langkahnya:

1. Buat repo kosong di github.com (nama `zylunara`), **tanpa** README,
   license, atau .gitignore bawaan GitHub, supaya tidak bentrok dengan
   berkas yang sudah ada di sini.
2. Dari folder proyek, periksa dulu tidak ada rahasia/artefak yang ikut:
   ```powershell
   cd <folder-zylunara>
   git init -b main
   git status
   ```
   `git status` tidak boleh menampilkan kunci privat (`.pem`, `.pfx`),
   `target/`, atau `dist/`. `.gitignore` proyek sudah mengecualikan
   artefak build; kalau ada yang mencurigakan, berhenti dan perbaiki
   `.gitignore` dulu — jangan commit lalu menyesal.
3. Commit pertama dan push:
   ```powershell
   git add .
   git commit -m "Zylunara 0.8.0: shell, Files, built-in apps, installer/updater"
   git remote add origin https://github.com/<username-kamu>/zylunara.git
   git push -u origin main
   ```
   Ganti `<username-kamu>` dengan username GitHub-mu. CI
   (`.github/workflows/ci.yml`) jalan otomatis di push pertama.
4. (Opsional, kalau jalur `.pfx` dipakai) tambahkan secret
   `WINDOWS_CERT_PFX_BASE64` dan `WINDOWS_CERT_PASSWORD` di repo
   Settings → Secrets and variables → Actions. Tanpa secret ini rilis
   tetap jalan, tapi unsigned dan catatan rilis menyatakannya.
5. Tag rilis — ini memicu `.github/workflows/release.yml`:
   ```powershell
   git tag -a v0.8.0 -m "Zylunara 0.8.0"
   git push origin v0.8.0
   ```
   Workflow: tes + clippy → build release → tanda tangan exe (kalau secret
   ada) → `package.ps1 -SkipBuild` → NSIS via Chocolatey (best-effort;
   kalau makensis gagal, rilis zip-saja dengan peringatan) → tanda tangan
   installer → `SHA256SUMS.txt` final → **draft** GitHub Release berisi
   zip + setup.exe + checksum.
6. Periksa draft-nya: unduh asetnya, verifikasi checksum, jalankan tes VM
   §2 langkah 6 dengan aset persis itu, tambahkan manifest update + `.sig`
   yang ditandatangani offline (§4), sunting catatan rilis, baru klik
   **Publish release**. Draft yang belum di-publish tidak terlihat publik —
   itu disengaja.
7. Alternatif manual tanpa workflow (mis. GitHub Actions sedang bermasalah):
   ```powershell
   .\scripts\package.ps1
   makensis installer\zylunara.nsi
   gh release create v0.8.0 dist\zylunara-0.8.0-win64.zip dist\zylunara-0.8.0-setup.exe dist\SHA256SUMS.txt --draft --title "Zylunara 0.8.0" --notes-file dist\release-notes.md
   ```
   (`gh` = GitHub CLI, login dulu dengan `gh auth login`.)

English summary: create an empty GitHub repo, `git init`/`add`/`commit`/
`remote add`/`push` yourself after checking `git status` for secrets, push
the `v0.8.0` tag to trigger the release workflow, then review the draft
release, attach the offline-signed update manifest, and publish manually.

## 7. Setelah rilis / After release

- Pantau issue soal SmartScreen/antivirus dan kegagalan update; ajukan
  false positive dengan hash berkas persis dari rilis.
- Jangan menghapus rilis lama: rollback manual dan `min_supported`
  mengandalkannya.
- Kalau rilis rusak: tandai sebagai pre-release/ditarik di catatan rilis,
  rilis versi perbaikan dengan nomor baru — jangan pernah mengganti aset
  di tag yang sama (checksum dan manifest orang lain jadi bohong).
