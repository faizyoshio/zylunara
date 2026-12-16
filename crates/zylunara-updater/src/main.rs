//! Zylunara update helper (`zylunara-updater.exe`).
//!
//! A tiny separate process because Windows cannot overwrite a
//! running exe, and because the swap must survive the shell
//! exiting. Flow (docs/RELEASING.md, core `update` module):
//!
//! 1. The shell downloads + hash-verifies the payload, extracts
//!    it to staging, writes `journal.toml` (phase `staged`),
//!    launches this helper, and exits gracefully (AppBar freed).
//! 2. `apply` waits for the shell's single-instance mutex, marks
//!    the journal `swapping`, moves the current install into
//!    backup, moves staging into place, marks `awaiting_health`,
//!    and relaunches the new shell with `--after-update <from>`.
//! 3. The new shell writes a health marker once its bar/Dock are
//!    up. Marker within the timeout: backup + journal deleted.
//!    No marker: the new process is stopped, the backup is
//!    restored, the old shell relaunched, journal `rolled_back`.
//!
//! Every step updates the journal first, so a power loss
//! mid-swap is recovered deterministically by `recover` (core
//! `recovery_action`) instead of guessed at. Settings are never
//! touched. Nothing here downloads anything or runs unverified
//! code: `verify` exists so the shell (and Mason, by hand) can
//! check a manifest signature + payload hash before staging.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zylunara_core::update::{
    decide, parse_manifest_toml, recovery_action, verify_manifest_signature, verify_payload,
    Channel, Journal, JournalPhase, Recovery, Version,
};

/// Files that make up an install. The swap moves exactly these
/// (plus any extra files staging contains), never settings/logs.
const PAYLOAD_FILES: &[&str] = &[
    "zylunara.exe",
    "zylunara-files.exe",
    "zylunara-apps.exe",
    "zylunara-updater.exe",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "README.md",
    "CHANGELOG.md",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("zylunara-updater: {message}");
            1
        }
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("--version") | Some("version") => {
            println!("zylunara-updater {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("verify") => cmd_verify(&args[1..]),
        Some("apply") => cmd_apply(&args[1..]),
        Some("recover") => cmd_recover(&args[1..]),
        _ => Err(
            "pemakaian: zylunara-updater --version | verify --manifest <file> \
             --signature <file> [--payload <zip>] | apply --install-dir <dir> \
             --staging <dir> --backup <dir> --journal <file> \
             [--health-marker <file>] [--health-timeout-secs <n>] [--no-relaunch] | \
             recover --install-dir <dir> --staging <dir> --backup <dir> --journal <file>"
                .to_string(),
        ),
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

fn required(args: &[String], name: &str) -> Result<PathBuf, String> {
    flag(args, name)
        .map(PathBuf::from)
        .ok_or_else(|| format!("flag {name} wajib ada"))
}

// ---------------------------------------------------------------------------
// verify: signature + payload hash, exactly as the shell checks
// ---------------------------------------------------------------------------

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let manifest_path = required(args, "--manifest")?;
    let signature_path = required(args, "--signature")?;
    let manifest_bytes =
        std::fs::read(&manifest_path).map_err(|e| format!("tidak bisa membaca manifest: {e}"))?;
    let signature = std::fs::read(&signature_path)
        .map_err(|e| format!("tidak bisa membaca tanda tangan: {e}"))?;
    if !verify_manifest_signature(&manifest_bytes, &signature) {
        return Err(
            "tanda tangan manifest TIDAK valid (atau belum ada kunci publik tertanam); \
             pembaruan ditolak"
                .to_string(),
        );
    }
    let text = String::from_utf8(manifest_bytes).map_err(|_| "manifest bukan UTF-8".to_string())?;
    let manifest = parse_manifest_toml(&text)
        .map_err(|errors| format!("manifest tidak valid: {}", errors.join("; ")))?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let decision = decide(&Version::current(), &manifest, Channel::Stable, arch, None);
    println!(
        "manifest {} ({}) terverifikasi; keputusan: {decision:?}",
        manifest.version,
        manifest.channel.as_str()
    );
    if let Some(payload_path) = flag(args, "--payload") {
        let payload =
            std::fs::read(&payload_path).map_err(|e| format!("tidak bisa membaca payload: {e}"))?;
        if !verify_payload(&manifest, &payload) {
            return Err("hash/ukuran payload tidak cocok dengan manifest".to_string());
        }
        println!("payload cocok dengan sha256 manifest");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// apply / recover: the swap itself
// ---------------------------------------------------------------------------

struct SwapPaths {
    install_dir: PathBuf,
    staging: PathBuf,
    backup: PathBuf,
    journal: PathBuf,
}

fn swap_paths(args: &[String]) -> Result<SwapPaths, String> {
    Ok(SwapPaths {
        install_dir: required(args, "--install-dir")?,
        staging: required(args, "--staging")?,
        backup: required(args, "--backup")?,
        journal: required(args, "--journal")?,
    })
}

fn read_journal(path: &Path) -> Result<Journal, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("tidak bisa membaca jurnal {}: {e}", path.display()))?;
    Journal::parse_toml(&text).ok_or_else(|| "jurnal rusak/tidak dikenal".to_string())
}

fn write_journal(path: &Path, journal: &Journal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("tidak bisa membuat {}: {e}", parent.display()))?;
    }
    // Write-then-rename so a crash never leaves a torn journal.
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, journal.to_toml())
        .map_err(|e| format!("tidak bisa menulis jurnal: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("tidak bisa mengganti jurnal: {e}"))
}

fn log_line(journal_path: &Path, message: &str) {
    eprintln!("zylunara-updater: {message}");
    if let Some(dir) = journal_path.parent().and_then(|p| p.parent()) {
        let logs = dir.join("logs");
        if std::fs::create_dir_all(&logs).is_ok() {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(logs.join("update.log"))
            {
                let _ = writeln!(file, "{message}");
            }
        }
    }
}

/// Move one file, falling back to copy+delete across volumes.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("tidak bisa membuat {}: {e}", parent.display()))?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(|e| format!("tidak bisa menyalin {}: {e}", from.display()))?;
    std::fs::remove_file(from).map_err(|e| format!("tidak bisa menghapus {}: {e}", from.display()))
}

/// Move every payload file present in `from_dir` into `to_dir`.
/// Returns how many files moved. Missing optional files are
/// skipped; the shell exe itself is checked by the caller.
fn move_payload(from_dir: &Path, to_dir: &Path) -> Result<usize, String> {
    let mut moved = 0;
    for name in PAYLOAD_FILES {
        let source = from_dir.join(name);
        if source.is_file() {
            move_file(&source, &to_dir.join(name))?;
            moved += 1;
        }
    }
    Ok(moved)
}

fn cmd_apply(args: &[String]) -> Result<(), String> {
    let paths = swap_paths(args)?;
    let health_timeout = flag(args, "--health-timeout-secs")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(30);
    let no_relaunch = args.iter().any(|a| a == "--no-relaunch");
    let mut journal = read_journal(&paths.journal)?;
    if journal.phase != JournalPhase::Staged {
        return Err(format!(
            "jurnal fase {:?}, bukan staged; jalankan recover dulu",
            journal.phase
        ));
    }
    if !paths.staging.join("zylunara.exe").is_file() {
        return Err("staging tidak berisi zylunara.exe; pembaruan dibatalkan".to_string());
    }

    // Wait for the shell to exit (its single-instance mutex is
    // released on exit). Holding the mutex during the swap also
    // stops a manual relaunch racing the file moves.
    let _mutex_guard = wait_for_shell_exit(Duration::from_secs(15));

    journal.phase = JournalPhase::Swapping;
    write_journal(&paths.journal, &journal)?;
    log_line(
        &paths.journal,
        &format!("menukar {} -> {}", journal.from, journal.to),
    );

    let backup_dir = paths.backup.join(journal.from.to_string());
    let swap_result = (|| -> Result<(), String> {
        std::fs::create_dir_all(&paths.install_dir)
            .map_err(|e| format!("tidak bisa membuat folder instalasi: {e}"))?;
        move_payload(&paths.install_dir, &backup_dir)?;
        move_payload(&paths.staging, &paths.install_dir)?;
        if !paths.install_dir.join("zylunara.exe").is_file() {
            return Err("zylunara.exe hilang setelah penukaran".to_string());
        }
        Ok(())
    })();
    if let Err(message) = swap_result {
        // Roll back immediately: restore whatever backup exists.
        let _ = move_payload(&backup_dir, &paths.install_dir);
        journal.phase = JournalPhase::RolledBack;
        let _ = write_journal(&paths.journal, &journal);
        log_line(
            &paths.journal,
            &format!("penukaran gagal, rollback: {message}"),
        );
        return Err(message);
    }

    journal.phase = JournalPhase::AwaitingHealth;
    write_journal(&paths.journal, &journal)?;

    let marker = flag(args, "--health-marker")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            paths
                .journal
                .parent()
                .map(|dir| dir.join(format!("healthy-{}", journal.to)))
                .unwrap_or_else(|| PathBuf::from(format!("healthy-{}", journal.to)))
        });
    let _ = std::fs::remove_file(&marker);

    let mut child = None;
    if !no_relaunch {
        release_shell_mutex(_mutex_guard);
        let exe = paths.install_dir.join("zylunara.exe");
        child = std::process::Command::new(&exe)
            .arg("--after-update")
            .arg(journal.from.to_string())
            .spawn()
            .map_err(|e| format!("tidak bisa menjalankan shell baru: {e}"))
            .ok();
        if child.is_none() {
            log_line(&paths.journal, "shell baru gagal dijalankan");
        }
    }

    let deadline = Instant::now() + Duration::from_secs(health_timeout);
    let mut healthy = false;
    while Instant::now() < deadline {
        if marker.is_file() {
            healthy = true;
            break;
        }
        if let Some(child) = child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                log_line(
                    &paths.journal,
                    &format!("shell baru keluar sebelum sehat ({status})"),
                );
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if marker.is_file() {
        healthy = true;
    }

    if healthy {
        journal.phase = JournalPhase::Done;
        write_journal(&paths.journal, &journal)?;
        let _ = std::fs::remove_dir_all(&backup_dir);
        let _ = std::fs::remove_file(&marker);
        let _ = std::fs::remove_file(&paths.journal);
        log_line(
            &paths.journal,
            &format!("pembaruan ke {} berhasil dan sehat", journal.to),
        );
        return Ok(());
    }

    // Unhealthy: stop the new build, restore the backup, relaunch.
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    move_payload(&paths.install_dir, &paths.staging)?;
    move_payload(&backup_dir, &paths.install_dir)?;
    journal.phase = JournalPhase::RolledBack;
    write_journal(&paths.journal, &journal)?;
    log_line(
        &paths.journal,
        &format!(
            "shell {} tidak sehat dalam {health_timeout} dtk; rollback ke {}",
            journal.to, journal.from
        ),
    );
    if !no_relaunch {
        let exe = paths.install_dir.join("zylunara.exe");
        let _ = std::process::Command::new(exe).spawn();
    }
    Err(format!(
        "pembaruan ke {} di-rollback ke {}",
        journal.to, journal.from
    ))
}

fn cmd_recover(args: &[String]) -> Result<(), String> {
    let paths = swap_paths(args)?;
    if !paths.journal.is_file() {
        println!("tidak ada jurnal pembaruan; tidak ada yang dipulihkan");
        return Ok(());
    }
    let journal = read_journal(&paths.journal)?;
    let backup_dir = paths.backup.join(journal.from.to_string());
    let marker = paths
        .journal
        .parent()
        .map(|dir| dir.join(format!("healthy-{}", journal.to)))
        .unwrap_or_else(|| PathBuf::from(format!("healthy-{}", journal.to)));
    let action = recovery_action(
        &journal,
        backup_dir.is_dir(),
        paths.staging.join("zylunara.exe").is_file(),
        marker.is_file(),
    );
    println!("jurnal {:?} -> {action:?}", journal.phase);
    match action {
        Recovery::CleanUp => {
            let _ = std::fs::remove_file(&paths.journal);
            let _ = std::fs::remove_file(&marker);
            Ok(())
        }
        Recovery::AwaitHealth => Err(
            "shell baru belum menulis penanda sehat; tunggu helper/shell memutuskan".to_string(),
        ),
        Recovery::RollBack => {
            move_payload(&paths.install_dir, &paths.staging)?;
            move_payload(&backup_dir, &paths.install_dir)?;
            let mut journal = journal;
            journal.phase = JournalPhase::RolledBack;
            write_journal(&paths.journal, &journal)?;
            log_line(&paths.journal, "recover: rollback selesai");
            Ok(())
        }
        Recovery::ResumeSwap => {
            // Re-enter apply from the staged state.
            let mut journal = journal;
            journal.phase = JournalPhase::Staged;
            write_journal(&paths.journal, &journal)?;
            cmd_apply(args)
        }
    }
}

/// Wait until the shell's single-instance mutex is free, then
/// hold it for the swap. On non-Windows (tests) this is a no-op.
#[cfg(target_os = "windows")]
fn wait_for_shell_exit(timeout: Duration) -> Option<isize> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\ZylunaraShell\0".encode_utf16().collect();
    let deadline = Instant::now() + timeout;
    loop {
        // SAFETY: name buffer outlives the call; handle owned by us.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: reading last-error right after CreateMutexW.
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Some(handle as isize);
        }
        // SAFETY: closing our handle to the existing mutex.
        unsafe { CloseHandle(handle) };
        if Instant::now() >= deadline {
            eprintln!("zylunara-updater: shell belum keluar; lanjut menukar berkas");
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_shell_exit(_timeout: Duration) -> Option<isize> {
    None
}

#[cfg(target_os = "windows")]
fn release_shell_mutex(guard: Option<isize>) {
    if let Some(handle) = guard {
        // SAFETY: handle came from CreateMutexW above, closed once.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(
                handle as windows_sys::Win32::Foundation::HANDLE,
            )
        };
    }
}

#[cfg(not(target_os = "windows"))]
fn release_shell_mutex(_guard: Option<isize>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Both apply tests drive cmd_apply, which on Windows waits on the
    /// machine-global Local\ZylunaraShell mutex. Running them in parallel
    /// makes one test look like a still-running shell to the other, so
    /// serialize them.
    static APPLY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn apply_test_guard() -> std::sync::MutexGuard<'static, ()> {
        APPLY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zylunara-updater-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, contents).expect("write fixture");
    }

    fn fixture(tag: &str) -> (PathBuf, Vec<String>) {
        let root = temp_dir(tag);
        let install = root.join("install");
        let staging = root.join("update").join("staging");
        let backup = root.join("update").join("backup");
        let journal = root.join("update").join("journal.toml");
        write(&install.join("zylunara.exe"), "old-shell");
        write(&install.join("zylunara-files.exe"), "old-files");
        write(&staging.join("zylunara.exe"), "new-shell");
        write(&staging.join("zylunara-files.exe"), "new-files");
        write(
            &journal,
            &Journal {
                from: Version::parse("0.8.0").unwrap(),
                to: Version::parse("0.9.0").unwrap(),
                phase: JournalPhase::Staged,
            }
            .to_toml(),
        );
        let args = vec![
            "--install-dir".into(),
            install.to_string_lossy().into_owned(),
            "--staging".into(),
            staging.to_string_lossy().into_owned(),
            "--backup".into(),
            backup.to_string_lossy().into_owned(),
            "--journal".into(),
            journal.to_string_lossy().into_owned(),
            "--no-relaunch".into(),
        ];
        (root, args)
    }

    #[test]
    fn apply_swaps_and_cleans_up_when_healthy() {
        let _guard = apply_test_guard();
        let (root, mut args) = fixture("healthy");
        let marker = root.join("update").join("healthy-0.9.0");
        // The helper deletes any stale marker before relaunch; the new
        // shell writes it once up. Simulate a shell that keeps the
        // marker present until told to stop: a single timed write races
        // the helper's stale-marker deletion (on Windows the mutex wait
        // can delay the swap past the write, the marker gets deleted,
        // and the apply rolls back).
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let marker_thread = marker.clone();
        let stop_thread = stop.clone();
        let writer = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                write(&marker_thread, "ok");
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        args.push("--health-marker".into());
        args.push(marker.to_string_lossy().into_owned());
        args.push("--health-timeout-secs".into());
        args.push("5".into());
        let result = cmd_apply(&args);
        stop.store(true, Ordering::Relaxed);
        writer.join().expect("marker writer");
        result.expect("healthy apply");
        assert_eq!(
            std::fs::read_to_string(root.join("install/zylunara.exe")).unwrap(),
            "new-shell"
        );
        assert!(!root.join("update/journal.toml").exists());
        assert!(!root.join("update/backup/0.8.0").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_rolls_back_without_health_marker() {
        let _guard = apply_test_guard();
        let (root, mut args) = fixture("rollback");
        args.push("--health-timeout-secs".into());
        args.push("1".into());
        let result = cmd_apply(&args);
        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("install/zylunara.exe")).unwrap(),
            "old-shell"
        );
        let journal = read_journal(&root.join("update/journal.toml")).unwrap();
        assert_eq!(journal.phase, JournalPhase::RolledBack);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recover_without_journal_is_noop() {
        let root = temp_dir("recover-none");
        let args = vec![
            "--install-dir".into(),
            root.to_string_lossy().into_owned(),
            "--staging".into(),
            root.to_string_lossy().into_owned(),
            "--backup".into(),
            root.to_string_lossy().into_owned(),
            "--journal".into(),
            root.join("journal.toml").to_string_lossy().into_owned(),
        ];
        cmd_recover(&args).expect("noop recover");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn verify_rejects_unsigned_manifest() {
        let root = temp_dir("verify");
        write(&root.join("manifest.toml"), "version = \"0.9.0\"\n");
        std::fs::write(root.join("manifest.sig"), [0u8; 64]).unwrap();
        let args = vec![
            "--manifest".into(),
            root.join("manifest.toml").to_string_lossy().into_owned(),
            "--signature".into(),
            root.join("manifest.sig").to_string_lossy().into_owned(),
        ];
        assert!(cmd_verify(&args).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
