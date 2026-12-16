//! Zylunara Files entry point (Phase 4).
//!
//! A separate-process file manager: sidebar known folders + drives,
//! breadcrumb, tabs, async folder scan, virtualized grid/list,
//! copy/cut/paste/delete-to-Bin with confirmation, rename validation,
//! preview pane, and IPC registration with the shell. Crash isolation
//! is structural — this process dying cannot take the shell with it.
//!
//! Release builds on Windows use the GUI subsystem (no console);
//! debug builds keep the console for diagnostics.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
mod windows_files;

fn main() {
    #[cfg(target_os = "windows")]
    {
        let arg = std::env::args().nth(1);
        if let Err(message) = windows_files::run(arg) {
            eprintln!("Zylunara Berkas: {message}");
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        print_non_windows_notice();
    }
}

#[cfg(not(target_os = "windows"))]
fn print_non_windows_notice() {
    use zylunara_core::files::{format_size, natural_cmp};
    use zylunara_core::files_ops::validate_file_name;
    use zylunara_core::{i18n, Locale};

    println!(
        "{} — Fase 4 (pengelola berkas)",
        i18n::t(Locale::Id, "app.files")
    );
    println!("Berkas adalah aplikasi Windows 11; di OS ini hanya logika core yang jalan.");
    println!("(Zylunara Files is a Windows 11 app; on this OS only the core logic runs.)");
    println!();
    println!("Cek core:");
    println!(
        "  urutan alami       : file2 {} file10",
        match natural_cmp("file2.txt", "file10.txt") {
            std::cmp::Ordering::Less => "<",
            _ => "!<",
        }
    );
    println!(
        "  format ukuran      : {}",
        format_size(1_500_000_000, true)
    );
    println!(
        "  validasi nama CON  : {}",
        if validate_file_name("CON").is_err() {
            "ditolak (benar)"
        } else {
            "DITERIMA (salah)"
        }
    );
    println!();
    println!("Di Windows 11: cargo run -p zylunara-files -- [path]");
    println!("Tes logika core di OS ini: cargo test -p zylunara-core -p zylunara-ipc");
}
