//! Zylunara built-in apps entry point (Phase 7).
//!
//! One multi-call binary, one OS process per app:
//! `zylunara-apps.exe pengaturan|catatan|kalkulator|jam|terminal|monitor`.
//! Each app is single-instance (a second launch focuses the first),
//! registers its menu with the shell over IPC when the shell is
//! running, and works standalone when it is not. Crash isolation is
//! structural: an app dying cannot take the shell with it.
//!
//! Release builds on Windows use the GUI subsystem (no console);
//! debug builds keep the console for diagnostics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
mod windows_apps;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "windows")]
    {
        std::process::exit(windows_apps::run(&args));
    }
    #[cfg(not(target_os = "windows"))]
    {
        print_non_windows_notice(&args);
    }
}

#[cfg(not(target_os = "windows"))]
fn print_non_windows_notice(args: &[String]) {
    use zylunara_core::app::{parse_argv, usage, wants_help, BUILTIN_APPS};
    use zylunara_core::calc::evaluate;
    use zylunara_core::{i18n, Locale};

    if wants_help(args) {
        println!("{}", usage(Locale::Id));
        return;
    }
    match parse_argv(args) {
        Ok(Some(app)) => {
            println!("{} — Fase 7 (aplikasi bawaan)", i18n::t(Locale::Id, app.id));
        }
        Ok(None) => println!("Zylunara Apps — Fase 7 (aplikasi bawaan)"),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
    println!("Aplikasi bawaan adalah aplikasi Windows 11; di OS ini hanya logika core yang jalan.");
    println!("(Built-in apps are Windows 11 apps; on this OS only the core logic runs.)");
    println!();
    println!("Aplikasi:");
    for app in BUILTIN_APPS {
        println!("  {:12} {}", app.argv, app.label(Locale::Id));
    }
    println!();
    println!("Cek core:");
    println!(
        "  kalkulator 12+7*2 = {}",
        evaluate("12+7*2")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    println!("Di Windows 11: cargo run -p zylunara-apps -- pengaturan");
    println!("Tes logika core di OS ini: cargo test -p zylunara-core -p zylunara-ipc");
}
