//! Zylunara entry point.
//!
//! Phase 8 scope: menu bar + Dock + quick search + control center
//! alongside the taskbar, role-separated IPC servers for Zylunara
//! Files and the future notification helper, and safe opt-in title
//! bars (DWM caption harmonisation + traffic-light overlay, default
//! off, no injection/subclassing/global hooks — see
//! docs/ROADMAP.md).
//!
//! Release builds on Windows use the GUI subsystem so no console
//! window appears; debug builds keep the console for diagnostics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
mod windows_app;
#[cfg(target_os = "windows")]
mod windows_control;

fn main() {
    // Phase 8 flags, parsed identically on every OS:
    //   --version           print version and exit (updater probe)
    //   --quit              signal the running shell to exit
    //                       gracefully (installer/uninstaller)
    //   --autostart         launched from the HKCU Run value;
    //                       crash-loop guard applies
    //   --after-update <v>  relaunched by zylunara-updater after
    //                       a swap; write the health marker
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "version") {
        println!("zylunara {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let autostart = args.iter().any(|a| a == "--autostart");
    let quit_signal = args.iter().any(|a| a == "--quit");
    let after_update = args
        .windows(2)
        .find(|pair| pair[0] == "--after-update")
        .map(|pair| pair[1].clone());

    #[cfg(target_os = "windows")]
    {
        if let Err(message) = windows_app::run_with_options(autostart, after_update, quit_signal) {
            eprintln!("Zylunara: {message}");
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (autostart, after_update, quit_signal);
        print_non_windows_notice();
    }
}

/// On Linux/macOS there is nothing to draw — the shell targets the Win32
/// desktop. Instead of failing cryptically, explain that and show that
/// the platform-independent core is alive and sane.
#[cfg(not(target_os = "windows"))]
fn print_non_windows_notice() {
    use zylunara_core::clock::{format_clock, BrokenDownTime};
    use zylunara_core::launch::DEFAULT_TARGETS;
    use zylunara_core::settings_file::{parse_settings_toml, settings_to_toml};
    use zylunara_core::shell_menus::bar_menu;
    use zylunara_core::{i18n, search, Locale, Settings, ThemeTokens};

    let settings = Settings::default();
    let tokens = ThemeTokens::from_settings(&settings, true);

    println!(
        "{} — Fase 8 (menu bar + Dock + pencarian + Berkas + Pusat Kontrol + title bar aman + aplikasi bawaan + installer/updater)",
        i18n::t(Locale::Id, "shell.name")
    );
    println!("Zylunara adalah shell desktop untuk Windows 11.");
    println!("Binary ini dijalankan di OS non-Windows, jadi tidak ada jendela yang dibuka.");
    println!("(This is a Windows 11 shell; on this OS only the core logic runs.)");
    println!();
    println!("Cek core:");
    println!("  bahasa bawaan      : {}", settings.locale.tag());
    println!(
        "  pengaturan valid   : {}",
        if settings.validate().is_ok() {
            "ya"
        } else {
            "tidak"
        }
    );
    println!(
        "  opasitas kaca      : {:.2}",
        settings.effective_glass_opacity()
    );
    println!(
        "  kontras teks tema  : {:.1}:1",
        tokens.foreground.contrast_ratio(tokens.window_background)
    );

    let demo_entries = vec![
        search::SearchEntry::new("app.files", "Berkas", search::EntryKind::App)
            .with_keywords(&["file manager"]),
        search::SearchEntry::new("app.settings", "Pengaturan Sistem", search::EntryKind::App)
            .with_keywords(&["settings"]),
        search::SearchEntry::new("app.notes", "Catatan", search::EntryKind::App)
            .with_keywords(&["notes"]),
    ];
    let hits = search::rank("pengaturan", &demo_entries, 3);
    println!(
        "  contoh pencarian   : \"pengaturan\" -> {}",
        hits.first().map(|(e, _)| e.title.as_str()).unwrap_or("-")
    );
    let contoh_jam = BrokenDownTime {
        year: 2026,
        month: 12,
        day: 16,
        weekday: 3,
        hour: 22,
        minute: 36,
        second: 0,
    };
    println!(
        "  contoh format jam  : {}",
        format_clock(Locale::Id, &contoh_jam)
    );
    println!(
        "  ikon Dock bawaan   : {}",
        DEFAULT_TARGETS
            .iter()
            .map(|t| t.label(Locale::Id).into_owned())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let round_trip = parse_settings_toml(&settings_to_toml(&settings));
    println!(
        "  settings.toml      : round-trip {} ({} peringatan)",
        if round_trip.settings == settings {
            "utuh"
        } else {
            "RUSAK"
        },
        round_trip.warnings.len()
    );
    let zylunara_menu = bar_menu(Locale::Id, 0, tokens.appearance);
    println!(
        "  menu Zylunara      : {}",
        zylunara_menu
            .enabled_actions()
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    );
    println!();
    println!("Di Windows 11: menu bar + Dock muncul berdampingan dengan taskbar.");
    {
        use zylunara_core::control::ControlSnapshot;
        use zylunara_core::control_panel::{ControlPanelLayout, ControlTab};
        use zylunara_core::notifications::NotificationCenter;
        let snapshot = ControlSnapshot::default();
        let layout = ControlPanelLayout::layout(1280.0, 32.0, 0);
        let center = NotificationCenter::default();
        println!(
            "  pusat kontrol      : panel {:.0}x{:.0}, tab {:?}, bluetooth jujur={:?}, tangkap notifikasi={:?}",
            layout.rect.width,
            layout.rect.height,
            ControlTab::Controls,
            snapshot.bluetooth,
            center.capture
        );
    }
    println!(
        "Pencarian cepat: {} (bisa diganti di settings.toml) atau tombol Cari di bar.",
        settings.search_hotkey.label()
    );
    println!(
        "  title bar aman     : bawaan {} (opt-in per aplikasi lewat menu Zylunara)",
        if settings.titlebar_enabled {
            "NYALA"
        } else {
            "mati"
        }
    );
    println!("Keluar: tombol ✕ di bar atau menu Keluar dari Zylunara.");
    println!("Build & tes di Windows 11: lihat README.md.");
    println!("Tes logika core di OS ini: cargo test -p zylunara-core -p zylunara-ipc");
}
