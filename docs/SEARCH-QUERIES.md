# 20 kueri uji pencarian cepat (Fase 3)

Kueri ini dicatat sebagai kriteria roadmap Fase 3 dan dijalankan
otomatis sebagai unit test `twenty_recorded_queries_top_hit` di
`crates/zylunara-core/src/search_session.rs`, melawan fixture yang
menyerupai mesin beneran (aplikasi id/en, folder, pengaturan,
berkas). Hasil teratas yang diharapkan:

| Kueri | Hasil teratas |
|---|---|
| `pengaturan` | Pengaturan |
| `settings` | Pengaturan |
| `berkas` | Berkas |
| `explorer` | Berkas |
| `kalkulator` | Kalkulator |
| `calc` | Kalkulator |
| `wifi` | Wi-Fi |
| `jaringan` | Wi-Fi |
| `bluetooth` | Bluetooth |
| `unduhan` | Unduhan |
| `downloads` | Unduhan |
| `visual code` | Visual Studio Code |
| `vscode` | Visual Studio Code |
| `catatan` | Catatan |
| `notepad` | Catatan |
| `tema gelap` | Tema Gelap (aksi ganti tema) |
| `update` | Pembaruan Windows |
| `layar` | Layar |
| `musik` | Spotify |
| `laporan` | laporan-akhir.pdf |

Di Windows beneran hasilnya tergantung aplikasi/berkas yang
terinstall; daftar ini patokan kewarasan ranking, bukan janji hasil
persis di semua mesin. Tes manual Mason: coba kueri yang sama di
panel pencarian dan catat yang hasil teratasnya nggak masuk akal.
