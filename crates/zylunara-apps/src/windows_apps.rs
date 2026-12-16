//! Zylunara built-in apps host (Phase 7): Pengaturan Sistem, Catatan,
//! Kalkulator, Jam, Terminal, Monitor Aktivitas.
//!
//! One multi-call binary, separate process per app, normal overlapped
//! windows painted into an opaque DIB back buffer via `zylunara-ui`
//! (native EDIT controls where text editing matters: Catatan editor
//! and search/filter boxes). All decisions — settings binding, calc
//! engine, clock state machines, notes model, process math, VT grid —
//! come from `zylunara-core`; this file samples, draws, and forwards
//! input. User data is written atomically (temp + flush + rename,
//! previous copy kept as `.bak`).
//!
//! IPC: the app registers its menu with the shell and accepts
//! MenuAction/SettingsChanged only after authenticating the pipe
//! server as the sibling `zylunara.exe` (Phase 6 audit M1). Without
//! the shell every app still works standalone.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, EndPaint, InvalidateRect, ScreenToClient, PAINTSTRUCT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, TokenUser, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, FILE_FLAG_FIRST_PIPE_INSTANCE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, CreatePipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GetSystemInfo, GetSystemTime, GetTickCount64, GlobalMemoryStatusEx,
    MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcessId,
    GetExitCodeProcess, GetProcessHandleCount, GetProcessTimes, GetSystemTimes,
    InitializeProcThreadAttributeList, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    STARTUPINFOEXW,
};
use windows_sys::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETREADONLY};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
    VK_F12, VK_F5, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, KillTimer, LoadCursorW, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowTextW,
    ShowWindow, TranslateMessage, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, EN_CHANGE,
    ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_LEFT, ES_MULTILINE, ES_WANTRETURN, IDC_ARROW,
    MB_ICONASTERISK, MSG, SW_SHOWNORMAL, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WM_USER,
    WNDCLASSW, WS_BORDER, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

use zylunara_core::app::{app_by_argv, app_menu, parse_argv, usage, wants_help, BuiltinApp};
use zylunara_core::calc::Calculator;
use zylunara_core::clock::BrokenDownTime;
use zylunara_core::clock_app::{
    clock_to_toml, day_stamp, format_countdown_ms, format_hm, format_offset_minutes,
    format_stopwatch_ms, minutes_of_day, parse_clock_toml, weekday_mon0_from_win32, Alarm,
    AlarmScheduler, ClockPersist, Countdown, CountdownState, Stopwatch, StopwatchState, WorldZone,
    MASK_EVERY_DAY, MASK_ONCE, MASK_WEEKDAYS, MASK_WEEKEND, MAX_ALARMS,
};
use zylunara_core::geometry::Rect;
use zylunara_core::i18n::{self, Locale};
use zylunara_core::notes::{
    count_note_text, empty_trash_ids, initial_note_seq, is_valid_note_id, mint_note_id,
    parse_notes_index, search_notes, serialize_notes_index, sort_notes, title_from_body,
    AutosaveGate, NoteBody, NoteMeta, NOTE_BODY_MAX_BYTES,
};
use zylunara_core::proc::{
    compute_rows, filter_rows, format_bytes, format_percent, is_protected_for,
    kill_identity_matches, protected_reason_for, sort_rows, summarize_system, system_cpu_percent,
    ProcRow, ProcSample, ProcSort, SystemSummary,
};
use zylunara_core::settings_file::{
    changed_fields, merge_for_save, parse_settings_toml, settings_to_toml,
};
use zylunara_core::settings_ui::{
    descriptor, FieldKind, FieldValue, SettingsDraft, FIELDS, GROUPS,
};
use zylunara_core::term::{
    assess_paste, truncate_paste, MouseAction, MouseButton, MouseEvent, TermColor, TermGrid,
    TermKey, MAX_PASTE_BYTES,
};
use zylunara_core::theme::Color;
use zylunara_core::{Settings, ThemeTokens};
use zylunara_ipc::{decode, encode, frame_len, MenuItemWire, Message};
use zylunara_ui::{wide, Align, Canvas};

const WM_IPC_APP: u32 = WM_USER + 21;
const WM_FOCUS_APP: u32 = WM_USER + 22;
const TIMER_TICK: usize = 1;
const ERROR_ALREADY_EXISTS: u32 = 183;
const INVALID_HANDLE_VALUE: isize = -1;
const HEADER_H: f32 = 52.0;

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

fn session_id() -> u32 {
    let mut session: u32 = 0;
    // SAFETY: session is writable; failure leaves 0, still consistent
    // between shell and apps in the same session.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    session
}

fn shell_pipe_name() -> String {
    format!(r"\\.\pipe\Zylunara-{}", session_id())
}

fn app_pipe_name(app: &BuiltinApp) -> String {
    format!("{}-{}", app.pipe_name, session_id())
}

fn owner_only_sd() -> *mut c_void {
    let sddl = wide("D:P(A;;GA;;;OW)(A;;GA;;;SY)");
    let mut sd: *mut c_void = ptr::null_mut();
    // SAFETY: sddl outlives the call; sd is LocalAlloc'd, freed by caller.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut sd,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        ptr::null_mut()
    } else {
        sd
    }
}

fn local_free(p: *mut c_void) {
    if !p.is_null() {
        // SAFETY: p came from ConvertStringSecurityDescriptor (LocalAlloc).
        unsafe {
            windows_sys::Win32::Foundation::LocalFree(p as windows_sys::Win32::Foundation::HLOCAL);
        }
    }
}

/// Full image path of an already-open process handle, if readable.
/// The kill path reads identity from the same handle it will
/// terminate, so a reused PID cannot slip a different process in
/// between check and kill (audit M3).
fn process_image_path_from_handle(handle: HANDLE) -> Option<PathBuf> {
    if handle.is_null() {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: handle is the caller's open process handle; buffer and
    // length are writable and sized consistently.
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 || len as usize > buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

/// Full image path of a process, if readable.
fn process_image_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    // SAFETY: handle checked and closed on every path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let path = process_image_path_from_handle(handle);
        CloseHandle(handle);
        path
    }
}

/// Directory this Zylunara install runs from, for the monitor kill
/// policy: `zylunara*.exe` images inside it are protected, impostors
/// elsewhere are not (audit H2).
fn install_dir() -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.to_string_lossy().into_owned()))
}

/// Protection verdict for one monitor row. The snapshot carries bare
/// names, which protect fail-safe; when a bare name is protected,
/// resolve the real image path and re-check, so an impostor
/// `lsass.exe`/`zylunara-files.exe` in Downloads is still endable
/// while the real system/install binaries stay protected (H2/M3).
/// An unresolvable path keeps the fail-safe verdict.
fn row_protected_reason(
    row: &ProcRow,
    own_pid: u32,
    install: Option<&str>,
) -> Option<zylunara_core::proc::ProtectedReason> {
    let bare = protected_reason_for(&row.name, row.pid, own_pid, install)?;
    if row.pid == own_pid || row.pid == 0 || row.pid == 4 {
        return Some(bare);
    }
    match process_image_path(row.pid) {
        Some(path) => protected_reason_for(&path.to_string_lossy(), row.pid, own_pid, install),
        None => Some(bare),
    }
}

/// Phase 6 audit M1: authenticate a pipe peer as an exact sibling
/// binary (same directory as this exe, exact file name). Used for
/// the shell pipe server (must be `zylunara.exe`) and for the
/// single-instance focus pipe client (must be `zylunara-apps.exe`).
fn peer_is_sibling(pid: u32, exact_name: &str) -> bool {
    let Some(peer) = process_image_path(pid) else {
        return false;
    };
    let Ok(own) = std::env::current_exe() else {
        return false;
    };
    let (Some(peer_dir), Some(own_dir)) = (peer.parent(), own.parent()) else {
        return false;
    };
    peer_dir
        .to_string_lossy()
        .eq_ignore_ascii_case(&own_dir.to_string_lossy())
        && peer
            .file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case(exact_name))
            .unwrap_or(false)
}

fn appdata_zylunara() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Zylunara"))
}

fn settings_path() -> Option<PathBuf> {
    appdata_zylunara().map(|d| d.join("settings.toml"))
}

/// Load settings like the shell does: capped read, damaged file is
/// never overwritten (writable=false then), defaults on first run.
fn load_settings() -> (Settings, Option<PathBuf>, bool) {
    let Some(path) = settings_path() else {
        return (Settings::default(), None, false);
    };
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return (Settings::default(), Some(path), false);
        }
    }
    let read = std::fs::metadata(&path).and_then(|meta| {
        if meta.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "settings.toml terlalu besar",
            ));
        }
        std::fs::read_to_string(&path)
    });
    match read {
        Ok(text) => (parse_settings_toml(&text).settings, Some(path), true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let settings = Settings::default();
            let writable = atomic_write(&path, settings_to_toml(&settings).as_bytes(), false);
            (settings, Some(path), writable)
        }
        Err(_) => (Settings::default(), Some(path), false),
    }
}

/// `<file>.bak` sibling path (`index.txt` -> `index.txt.bak`,
/// `note.md` -> `note.md.bak`).
fn bak_path(path: &Path) -> PathBuf {
    path.with_extension(
        path.extension()
            .map(|e| format!("{}.bak", e.to_string_lossy()))
            .unwrap_or_else(|| "bak".to_string()),
    )
}

/// Second-generation backup (`index.txt.bak.1`).
fn bak1_path(path: &Path) -> PathBuf {
    let bak = bak_path(path);
    let name = bak
        .file_name()
        .map(|n| format!("{}.1", n.to_string_lossy()))
        .unwrap_or_else(|| "bak.1".to_string());
    bak.with_file_name(name)
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Create a fresh temp file next to `path` with an unpredictable
/// suffix and `CREATE_NEW` semantics (audit M7): a pre-planted file
/// or symlink/junction at a guessed name is never followed or
/// truncated — creation simply fails and another suffix is tried.
/// Returns the temp path and the open file.
fn create_tmp_file(path: &Path) -> Option<(PathBuf, std::fs::File)> {
    let dir = path.parent()?;
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".to_string());
    for _ in 0..16 {
        let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        // Mix pid, a per-process counter, and the clock so the name
        // is not guessable in advance; CREATE_NEW is the real guard.
        let mut mix = nanos
            ^ (u64::from(std::process::id()) << 32)
            ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        mix ^= mix >> 29;
        mix = mix.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mix ^= mix >> 32;
        let tmp = dir.join(format!(".{base}.tmp-{mix:016x}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => return Some((tmp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Rename `from` over `to` durably (MoveFileExW write-through, std
/// rename as fallback).
fn rename_over(from: &Path, to: &Path) -> bool {
    let from_wide = wide(&from.to_string_lossy());
    let to_wide = wide(&to.to_string_lossy());
    // SAFETY: buffers outlive the call.
    let ok = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    ok != 0 || std::fs::rename(from, to).is_ok()
}

/// Atomic write: temp file in the same directory, flush to disk,
/// rename over the target, then read the target back and verify it
/// holds exactly `bytes`. A crash leaves old or new, never torn.
///
/// With `keep_bak`, the previous content is preserved as
/// `<file>.bak` — but the `.bak` is only replaced *after* the new
/// main file is written and verified (audit M7), and the old `.bak`
/// rotates to `<file>.bak.1` first, so two bad saves in a row cannot
/// erase the last good copy. A failed write leaves both the target
/// and the `.bak` untouched and returns false; callers must surface
/// that (audit H4), never assume the save happened.
fn atomic_write(path: &Path, bytes: &[u8], keep_bak: bool) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    // Stage the new content in a CREATE_NEW temp file.
    let Some((tmp, mut file)) = create_tmp_file(path) else {
        return false;
    };
    let staged = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if staged.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    // Stage the previous content as the future .bak, without
    // touching the current .bak yet. A symlinked target is not
    // followed for the backup copy.
    let mut bak_tmp: Option<PathBuf> = None;
    if keep_bak {
        let is_plain_file = std::fs::symlink_metadata(path)
            .map(|meta| meta.is_file())
            .unwrap_or(false);
        if is_plain_file {
            if let Ok(previous) = std::fs::read(path) {
                if let Some((tmp_bak, mut bak_file)) = create_tmp_file(path) {
                    let copied = bak_file
                        .write_all(&previous)
                        .and_then(|()| bak_file.sync_all());
                    drop(bak_file);
                    if copied.is_ok() {
                        bak_tmp = Some(tmp_bak);
                    } else {
                        let _ = std::fs::remove_file(&tmp_bak);
                    }
                }
            }
        }
    }
    // Replace the target, then verify by reading it back.
    if !rename_over(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        if let Some(tmp_bak) = &bak_tmp {
            let _ = std::fs::remove_file(tmp_bak);
        }
        return false;
    }
    let verified = std::fs::read(path)
        .map(|read_back| read_back == bytes)
        .unwrap_or(false);
    if !verified {
        if let Some(tmp_bak) = &bak_tmp {
            let _ = std::fs::remove_file(tmp_bak);
        }
        return false;
    }
    // Main write verified: now rotate .bak -> .bak.1 and install
    // the staged previous content as the new .bak. Backup rotation
    // is best-effort — the save itself already succeeded.
    if let Some(tmp_bak) = bak_tmp {
        let bak = bak_path(path);
        if bak.is_file() {
            let _ = rename_over(&bak, &bak1_path(path));
        }
        if !rename_over(&tmp_bak, &bak) {
            let _ = std::fs::remove_file(&tmp_bak);
        }
    }
    true
}

/// Outcome of a capped text read. `Missing` is kept distinct from
/// `Failed` (audit H1/M2): a missing file may be created fresh,
/// while a failed read (over cap, not UTF-8, locked, I/O error)
/// means real content exists but is unknown and must not be
/// overwritten with defaults/empty text.
enum ReadCapped {
    Text(String),
    Missing,
    Failed,
}

/// Read at most `cap` bytes of UTF-8 text. The cap is enforced on
/// the bytes actually read (not just the metadata), so a file that
/// grows between stat and read cannot blow past it.
fn read_capped_result(path: &Path, cap: u64) -> ReadCapped {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ReadCapped::Missing,
        Err(_) => return ReadCapped::Failed,
    };
    let mut bytes = Vec::new();
    // Read one byte past the cap so "exactly at cap" and "over cap"
    // are distinguishable.
    if Read::by_ref(&mut file)
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .is_err()
    {
        return ReadCapped::Failed;
    }
    if bytes.len() as u64 > cap {
        return ReadCapped::Failed;
    }
    match String::from_utf8(bytes) {
        Ok(text) => ReadCapped::Text(text),
        Err(_) => ReadCapped::Failed,
    }
}

fn read_capped(path: &Path, cap: u64) -> Option<String> {
    match read_capped_result(path, cap) {
        ReadCapped::Text(text) => Some(text),
        ReadCapped::Missing | ReadCapped::Failed => None,
    }
}

fn os_prefers_dark() -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = wide("AppsUseLightTheme");
    // SAFETY: buffers outlive calls; key closed on every opened path.
    unsafe {
        let mut key: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return true;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut kind: u32 = 0;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            &mut kind,
            &mut data as *mut u32 as *mut u8,
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 || kind != 4 {
            return true;
        }
        data == 0
    }
}

fn now_wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn mono_ms() -> u64 {
    // SAFETY: plain query.
    unsafe { GetTickCount64() }
}

fn broken_down(utc: bool) -> BrokenDownTime {
    // SAFETY: SYSTEMTIME is a plain out struct.
    let st: SYSTEMTIME = unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        if utc {
            GetSystemTime(&mut st);
        } else {
            GetLocalTime(&mut st);
        }
        st
    };
    BrokenDownTime {
        year: st.wYear as i32,
        month: st.wMonth as u32,
        day: st.wDay as u32,
        weekday: st.wDayOfWeek as u32,
        hour: st.wHour as u32,
        minute: st.wMinute as u32,
        second: st.wSecond as u32,
    }
}

fn shell_open(target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let verb = wide("open");
    let command = wide(target);
    // SAFETY: buffers outlive the call.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            command.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

fn clipboard_set_text(text: &str) -> bool {
    let wide_text = wide(text);
    // SAFETY: standard clipboard sequence; every handle checked,
    // ownership of the global block passes to the system on success.
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let bytes = wide_text.len() * 2;
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(mem) as *mut u16;
        if dst.is_null() {
            windows_sys::Win32::Foundation::GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide_text.as_ptr(), dst, wide_text.len());
        GlobalUnlock(mem);
        // CF_UNICODETEXT = 13.
        let ok = SetClipboardData(13, mem);
        CloseClipboard();
        !ok.is_null()
    }
}

fn clipboard_get_text() -> Option<String> {
    // SAFETY: standard clipboard sequence; data copied out before close.
    unsafe {
        if IsClipboardFormatAvailable(13) == 0 || OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let mem = GetClipboardData(13);
        if mem.is_null() {
            CloseClipboard();
            return None;
        }
        let size = GlobalSize(mem);
        let src = GlobalLock(mem) as *const u16;
        if src.is_null() || size < 2 {
            CloseClipboard();
            return None;
        }
        let units = size / 2;
        let slice = std::slice::from_raw_parts(src, units);
        let end = slice.iter().position(|&c| c == 0).unwrap_or(units);
        let text = String::from_utf16_lossy(&slice[..end]);
        GlobalUnlock(mem);
        CloseClipboard();
        Some(text)
    }
}

fn beep() {
    // SAFETY: plain notification sound.
    unsafe {
        MessageBeep(MB_ICONASTERISK);
    }
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum UiAction {
    Button(String),
    SettingsField(String),
    SettingsSlider(String, f32),
    CalcKey(char),
    CalcHistory(usize),
    ClockTab(usize),
    ClockButton(String),
    AlarmToggle(usize),
    AlarmHour(usize, i32),
    AlarmMinute(usize, i32),
    AlarmMask(usize),
    AlarmDelete(usize),
    NoteSelect(String),
    NoteButton(String),
    MonitorSort(ProcSort),
    MonitorSelect(u32),
    MonitorButton(String),
    TerminalButton(String),
    ConfirmYes,
    ConfirmNo,
}

#[derive(Debug, Clone)]
struct HitRect {
    rect: Rect,
    action: UiAction,
}

struct ConfirmState {
    message: String,
    action: String,
    payload: String,
}

struct SettingsUi {
    draft: SettingsDraft,
    scroll: f32,
    notice: String,
}

struct CalcUi {
    calc: Calculator,
    /// Save-failure notice (audit H4); empty when all is well.
    notice: String,
    /// History write failed and must be retried on a later tick.
    history_save_failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockTab {
    World,
    Stopwatch,
    Timer,
    Alarm,
}

struct ClockUi {
    tab: ClockTab,
    stopwatch: Stopwatch,
    countdown: Countdown,
    alarms: Vec<Alarm>,
    scheduler: AlarmScheduler,
    zones: Vec<WorldZone>,
    notice: String,
    next_alarm_id: u64,
    /// False when the clock file (and its .bak) could not be read or
    /// parsed cleanly: the on-disk data is never overwritten with
    /// defaults (audit M2).
    writable: bool,
    /// A save failed and must be retried on a later tick (audit H4).
    save_failed: bool,
}

struct NotesUi {
    dir: PathBuf,
    notes: Vec<NoteMeta>,
    /// Per-note body state. `NoteBody::Unreadable` notes are shown
    /// read-only and never saved over (audit H1).
    bodies: HashMap<String, NoteBody>,
    selected: Option<String>,
    show_trash: bool,
    gate: AutosaveGate,
    seq: u32,
    /// Notice code: "", "recovered", "save_failed", "index_failed",
    /// or "trash_failed". Mapped to localized text when painting.
    notice: String,
    loading_editor: bool,
    /// Index write failed; retry on a later tick (audit H4).
    index_dirty: bool,
    /// Wall-ms of the last failed save attempt, throttling retries.
    last_save_fail_ms: i64,
}

struct MonitorUi {
    prev: Vec<ProcSample>,
    rows: Vec<ProcRow>,
    summary: SystemSummary,
    sort: ProcSort,
    ascending: bool,
    selected_pid: Option<u32>,
    last_sample: Instant,
    prev_idle: u64,
    prev_total: u64,
    notice: String,
    scroll: f32,
    /// Owner cache keyed by (pid, creation ticks): PID reuse can
    /// never inherit the previous process's user.
    user_cache: HashMap<(u32, u64), String>,
    /// SID string -> account name cache (bounded, cleared when full).
    sid_cache: HashMap<String, String>,
}

struct TerminalSession {
    grid: TermGrid,
    /// Bounded channel from the reader thread (audit M4): a flooding
    /// shell blocks the reader instead of growing memory unbounded.
    rx: Option<Receiver<Vec<u8>>>,
    /// Bytes received but not yet fed to the grid because the
    /// per-tick poll budget ran out (audit M4).
    pending: Vec<u8>,
    input: Option<std::fs::File>,
    hpc: HPCON,
    process: HANDLE,
    /// Kill-on-close job owning the whole ConPTY process tree
    /// (Phase 7 audit M5): closing it ends background children
    /// too, and if this app dies the OS closes it for us.
    job: HANDLE,
    exited: bool,
    scroll_offset: usize,
    shell_name: String,
    mouse_down: Option<MouseButton>,
    last_mouse_cell: Option<(usize, usize)>,
}

impl TerminalSession {
    fn new() -> Self {
        TerminalSession {
            grid: TermGrid::new(100, 30),
            rx: None,
            pending: Vec::new(),
            input: None,
            hpc: 0,
            process: ptr::null_mut(),
            job: ptr::null_mut(),
            exited: false,
            scroll_offset: 0,
            shell_name: String::new(),
            mouse_down: None,
            last_mouse_cell: None,
        }
    }
}

const MAX_TERMINAL_TABS: usize = 8;

/// Terminal tabs: each tab is an independent ConPTY session.
/// Deref targets the active session so existing single-session code
/// keeps working; tab-aware code uses `tabs`/`active` directly.
struct TerminalUi {
    tabs: Vec<TerminalSession>,
    active: usize,
}

impl TerminalUi {
    fn new() -> Self {
        TerminalUi {
            tabs: vec![TerminalSession::new()],
            active: 0,
        }
    }
    fn active_index(&self) -> usize {
        self.active.min(self.tabs.len().saturating_sub(1))
    }
}

impl std::ops::Deref for TerminalUi {
    type Target = TerminalSession;
    fn deref(&self) -> &TerminalSession {
        &self.tabs[self.active_index()]
    }
}

impl std::ops::DerefMut for TerminalUi {
    fn deref_mut(&mut self) -> &mut TerminalSession {
        let index = self.active_index();
        &mut self.tabs[index]
    }
}

enum AppData {
    Settings(Box<SettingsUi>),
    Notes(Box<NotesUi>),
    Calculator(CalcUi),
    Clock(Box<ClockUi>),
    Terminal(Box<TerminalUi>),
    Monitor(Box<MonitorUi>),
}

struct AppState {
    app: &'static BuiltinApp,
    settings: Settings,
    settings_path: Option<PathBuf>,
    settings_writable: bool,
    os_dark: bool,
    tokens: ThemeTokens,
    hwnd: isize,
    scale: f32,
    width: f32,
    height: f32,
    hits: Vec<HitRect>,
    confirm: Option<ConfirmState>,
    /// Native EDIT children (notes editor/search, monitor filter).
    edit_main: isize,
    edit_search: isize,
    edit_brush: isize,
    ipc_writer: Arc<Mutex<Option<std::fs::File>>>,
    ipc_queue: Arc<Mutex<Vec<Message>>>,
    tick: u64,
    data: AppData,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

impl AppState {
    fn locale(&self) -> Locale {
        self.settings.locale
    }
    fn t(&self, key: &str) -> String {
        i18n::t(self.locale(), key).into_owned()
    }
}

fn invalidate() {
    STATE.with(|cell| {
        if let Some(state) = cell.borrow().as_ref() {
            // SAFETY: plain repaint request for our window.
            unsafe {
                InvalidateRect(hwnd(state.hwnd), ptr::null(), 0);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// IPC client (shell pipe, authenticated server — audit M1) and
// single-instance focus pipe (authenticated client, bounded — M2)
// ---------------------------------------------------------------------------

fn menu_wire(app: &BuiltinApp) -> Vec<MenuItemWire> {
    let id_menu = app_menu(app, Locale::Id);
    let en_menu = app_menu(app, Locale::En);
    id_menu
        .items
        .iter()
        .zip(en_menu.items.iter())
        .map(|(id_item, en_item)| MenuItemWire {
            id: id_item.id.clone(),
            label_id: id_item.label.clone(),
            label_en: en_item.label.clone(),
            enabled: id_item.enabled,
            separator: id_item.is_separator(),
            shortcut: id_item.shortcut.clone().unwrap_or_default(),
        })
        .collect()
}

/// Connect to the shell, authenticate it, register our menu, then
/// forward incoming frames to the UI thread. Any failure = standalone
/// mode; the app never depends on the shell.
fn spawn_ipc_client(
    app: &'static BuiltinApp,
    window: isize,
    writer_slot: Arc<Mutex<Option<std::fs::File>>>,
    queue: Arc<Mutex<Vec<Message>>>,
) {
    std::thread::spawn(move || loop {
        let pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(shell_pipe_name());
        let Ok(mut file) = pipe else {
            std::thread::sleep(Duration::from_secs(3));
            continue;
        };
        // M1: authenticate the server before trusting a single frame.
        // The pipe handle is the File's raw handle.
        use std::os::windows::io::AsRawHandle;
        let mut server_pid: u32 = 0;
        // SAFETY: handle is a connected pipe; pid is a stack out-param.
        let ok =
            unsafe { GetNamedPipeServerProcessId(file.as_raw_handle() as HANDLE, &mut server_pid) };
        if ok == 0 || !peer_is_sibling(server_pid, "zylunara.exe") {
            eprintln!("Zylunara Apps: server pipe tidak terverifikasi, mode mandiri");
            std::thread::sleep(Duration::from_secs(5));
            continue;
        }
        let register = Message::RegisterApp {
            app_id: app.id.to_string(),
            pid: std::process::id(),
            menu: menu_wire(app),
        };
        if let Some(frame) = encode(&register) {
            if file.write_all(&frame).is_err() || file.flush().is_err() {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }
        }
        if let Ok(clone) = file.try_clone() {
            if let Ok(mut slot) = writer_slot.lock() {
                *slot = Some(clone);
            }
        }
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buffer.extend_from_slice(&chunk[..n]);
                    loop {
                        let Some(total) = frame_len(&buffer) else {
                            if buffer.len() > zylunara_ipc::MAX_FRAME_BYTES {
                                buffer.clear();
                            }
                            break;
                        };
                        if buffer.len() < total {
                            break;
                        }
                        let frame: Vec<u8> = buffer.drain(..total).collect();
                        if let Ok(message) = decode(&frame) {
                            // Only shell->app kinds are acted on; a
                            // spoofed RegisterApp/OpenPath from the
                            // server side is ignored by the handler.
                            if matches!(
                                message,
                                Message::MenuAction { .. } | Message::SettingsChanged { .. }
                            ) {
                                if let Ok(mut q) = queue.lock() {
                                    while q.len() >= 64 {
                                        q.remove(0);
                                    }
                                    q.push(message);
                                }
                                // SAFETY: posting to our window.
                                unsafe {
                                    PostMessageW(hwnd(window), WM_IPC_APP, 0, 0);
                                }
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if let Ok(mut slot) = writer_slot.lock() {
            *slot = None;
        }
        std::thread::sleep(Duration::from_secs(3));
    });
}

fn ipc_send(message: &Message) {
    let Some(frame) = encode(message) else {
        return;
    };
    let writer = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| Arc::clone(&state.ipc_writer))
    });
    if let Some(writer) = writer {
        if let Ok(mut slot) = writer.lock() {
            if let Some(file) = slot.as_mut() {
                let _ = file.write_all(&frame);
                let _ = file.flush();
            }
        }
    }
}

/// Single-instance focus server (audit M2): owner-only pipe,
/// peer must be the sibling `zylunara-apps.exe`, one bounded read
/// per connection on its own thread, capped concurrent handlers so
/// a silent client can never wedge forwarding.
fn spawn_focus_server(app: &'static BuiltinApp, window: isize) {
    let pending = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        let mut first = true;
        loop {
            let name = wide(&app_pipe_name(app));
            let sd = owner_only_sd();
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let flags = if first {
                0x0000_0003 | FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0x0000_0003
            };
            // SAFETY: name/attrs outlive creation; handle wrapped below.
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    flags,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    8,
                    4096,
                    4096,
                    0,
                    &attrs,
                )
            };
            local_free(sd);
            if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
            first = false;
            // SAFETY: blocking connect on this dedicated thread.
            let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) };
            if connected == 0 {
                let err = unsafe { GetLastError() };
                if err != 535 {
                    // SAFETY: closing our pipe handle.
                    unsafe {
                        CloseHandle(handle);
                    }
                    continue;
                }
            }
            if pending.load(Ordering::SeqCst) >= 4 {
                // SAFETY: closing our pipe handle disconnects the peer.
                unsafe {
                    CloseHandle(handle);
                }
                continue;
            }
            pending.fetch_add(1, Ordering::SeqCst);
            let pending = Arc::clone(&pending);
            let handle_raw = handle as isize;
            std::thread::spawn(move || {
                let handle = handle_raw as HANDLE;
                // Validate peer before reading (M2).
                let mut peer_pid: u32 = 0;
                // SAFETY: connected pipe handle; stack out-param.
                let ok = unsafe {
                    windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId(
                        handle,
                        &mut peer_pid,
                    )
                };
                if ok != 0 && peer_is_sibling(peer_pid, "zylunara-apps.exe") {
                    // SAFETY: handle owned by us; wrapped as File.
                    let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
                    let mut buf = [0u8; 64];
                    // One bounded message-mode read; a silent client
                    // only occupies its own capped handler thread.
                    let _ = file.read(&mut buf);
                    // SAFETY: posting to our window.
                    unsafe {
                        PostMessageW(hwnd(window), WM_FOCUS_APP, 0, 0);
                    }
                } else {
                    // SAFETY: closing our pipe handle.
                    unsafe {
                        CloseHandle(handle);
                    }
                }
                pending.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// Ask the already-running instance to focus. Returns true when the
/// focus pipe accepted the message.
fn signal_focus(app: &BuiltinApp) -> bool {
    match std::fs::OpenOptions::new()
        .write(true)
        .open(app_pipe_name(app))
    {
        Ok(mut file) => file.write_all(b"focus").is_ok(),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// Entry point + window host
// ---------------------------------------------------------------------------

pub fn run(args: &[String]) -> i32 {
    if wants_help(args) {
        println!("{}", usage(Locale::Id));
        return 0;
    }
    let app = match parse_argv(args) {
        Ok(Some(app)) => app,
        Ok(None) => {
            // No app named: default to Pengaturan Sistem, the app a
            // bare double-click most plausibly wants.
            match app_by_argv("pengaturan") {
                Some(app) => app,
                None => return 2,
            }
        }
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };

    // Single instance per app: named mutex; second launch focuses
    // the first through its authenticated focus pipe and exits.
    let mutex_name = wide(app.mutex_name);
    // SAFETY: name buffer outlives the call; handle intentionally
    // leaked for the process lifetime (released by the OS at exit).
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            signal_focus(app);
            return 0;
        }
    }

    // SAFETY: process-wide DPI awareness, set once before windows.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let (settings, settings_path, settings_writable) = load_settings();
    let os_dark = os_prefers_dark();
    let tokens = ThemeTokens::from_settings(&settings, os_dark);
    let locale = settings.locale;

    let class_name = wide("ZylunaraAppWindow");
    // SAFETY: standard class registration; wnd_proc is 'static.
    let instance = unsafe { GetModuleHandleW(ptr::null()) } as HINSTANCE;
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    // SAFETY: wc outlives registration.
    unsafe {
        RegisterClassW(&wc);
    }

    let (win_w, win_h) = match app.argv {
        "kalkulator" => (560, 640),
        "jam" => (640, 560),
        "terminal" => (900, 560),
        "monitor" => (960, 620),
        "catatan" => (920, 620),
        _ => (760, 640),
    };
    let title = wide(&app.label(locale));
    // SAFETY: class registered above; buffers outlive creation.
    let window = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        )
    };
    if window.is_null() {
        eprintln!("Zylunara Apps: gagal membuat jendela");
        return 1;
    }
    // SAFETY: window is live; DPI 0 = unknown, treated as 96.
    let dpi = unsafe { GetDpiForWindow(window) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let (width, height) = client_size(window, scale);

    let data = initial_data(app, &settings);
    let ipc_writer: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
    let ipc_queue: Arc<Mutex<Vec<Message>>> = Arc::new(Mutex::new(Vec::new()));
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            app,
            settings,
            settings_path,
            settings_writable,
            os_dark,
            tokens,
            hwnd: window as isize,
            scale,
            width,
            height,
            hits: Vec::new(),
            confirm: None,
            edit_main: 0,
            edit_search: 0,
            edit_brush: 0,
            ipc_writer: Arc::clone(&ipc_writer),
            ipc_queue: Arc::clone(&ipc_queue),
            tick: 0,
            data,
        });
    });
    create_edit_controls(window, app);
    layout_edit_controls();
    spawn_focus_server(app, window as isize);
    spawn_ipc_client(app, window as isize, ipc_writer, ipc_queue);
    // SAFETY: window live; timer drives clock/monitor/autosave polls.
    unsafe {
        SetTimer(window, TIMER_TICK, 100, None);
        ShowWindow(window, SW_SHOWNORMAL);
        SetForegroundWindow(window);
    }
    on_app_start();

    // SAFETY: standard message loop on this thread.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let got = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
            if got == 0 || got == -1 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    on_app_exit();
    0
}

fn client_size(window: HWND, scale: f32) -> (f32, f32) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: rc is a writable out struct.
    unsafe {
        GetClientRect(window, &mut rc);
    }
    (
        (rc.right - rc.left) as f32 / scale,
        (rc.bottom - rc.top) as f32 / scale,
    )
}

fn create_edit_controls(window: HWND, app: &BuiltinApp) {
    let needs_main = app.argv == "catatan";
    let needs_search = matches!(app.argv, "catatan" | "monitor");
    let make = |multiline: bool| -> isize {
        let class = wide("EDIT");
        let style = WS_CHILD
            | WS_VISIBLE
            | WS_BORDER
            | (ES_LEFT as u32)
            | if multiline {
                (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32 | WS_VSCROLL
            } else {
                ES_AUTOHSCROLL as u32
            };
        // SAFETY: EDIT is a system class; parent is our window.
        let edit = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                style,
                0,
                0,
                100,
                30,
                window,
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()) as HINSTANCE,
                ptr::null(),
            )
        };
        if multiline && !edit.is_null() {
            // Align the editor limit with the note-body read cap
            // (audit H1): the user cannot type a note the loader
            // would later refuse. EM_LIMITTEXT counts UTF-16 units;
            // the byte-exact guard lives in notes_save_now, since a
            // multibyte body reaches the byte cap first.
            // SAFETY: edit is the control just created.
            unsafe {
                SendMessageW(edit, EM_SETLIMITTEXT, NOTE_BODY_MAX_BYTES, 0);
            }
        }
        edit as isize
    };
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if needs_main {
                state.edit_main = make(true);
            }
            if needs_search {
                state.edit_search = make(false);
            }
        }
    });
}

fn layout_edit_controls() {
    STATE.with(|cell| {
        let Some(state) = cell.borrow().as_ref().map(|s| {
            (
                s.app.argv,
                s.edit_main,
                s.edit_search,
                s.width,
                s.height,
                s.scale,
            )
        }) else {
            return;
        };
        let (argv, edit_main, edit_search, w, h, scale) = state;
        let place = |edit: isize, x: f32, y: f32, ew: f32, eh: f32| {
            if edit != 0 {
                // SAFETY: edit is our child control.
                unsafe {
                    MoveWindow(
                        hwnd(edit),
                        (x * scale) as i32,
                        (y * scale) as i32,
                        (ew * scale).max(10.0) as i32,
                        (eh * scale).max(10.0) as i32,
                        1,
                    );
                }
            }
        };
        match argv {
            "catatan" => {
                place(edit_search, 16.0, HEADER_H + 8.0, 260.0, 30.0);
                place(
                    edit_main,
                    292.0,
                    HEADER_H + 8.0,
                    (w - 308.0).max(120.0),
                    (h - HEADER_H - 56.0).max(80.0),
                );
            }
            "monitor" => {
                place(edit_search, 16.0, HEADER_H + 8.0, 280.0, 30.0);
            }
            _ => {}
        }
    });
}

fn edit_text(edit: isize) -> String {
    if edit == 0 {
        return String::new();
    }
    // SAFETY: standard EDIT text query; buffer sized from length.
    unsafe {
        let len = GetWindowTextLengthW(hwnd(edit));
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let got = GetWindowTextW(hwnd(edit), buf.as_mut_ptr(), buf.len() as i32);
        if got <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..got as usize])
    }
}

fn set_edit_text(edit: isize, text: &str) {
    if edit == 0 {
        return;
    }
    let wide_text = wide(&text.replace('\n', "\r\n"));
    // SAFETY: buffer outlives the call.
    unsafe {
        SetWindowTextW(hwnd(edit), wide_text.as_ptr());
    }
}

/// Toggle the EDIT control's read-only state (unreadable notes,
/// audit H1).
fn set_edit_readonly(edit: isize, readonly: bool) {
    if edit == 0 {
        return;
    }
    // SAFETY: edit is our child control.
    unsafe {
        SendMessageW(hwnd(edit), EM_SETREADONLY, usize::from(readonly), 0);
    }
}

fn app_dir(argv: &str) -> PathBuf {
    appdata_zylunara()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(argv)
}

fn initial_data(app: &BuiltinApp, settings: &Settings) -> AppData {
    match app.argv {
        "catatan" => AppData::Notes(Box::new(load_notes())),
        "kalkulator" => {
            let mut calc = Calculator::new(settings.locale);
            if let Some(text) = read_capped(&app_dir("kalkulator").join("history.txt"), 256 * 1024)
            {
                calc.load_history(&text);
            }
            AppData::Calculator(CalcUi {
                calc,
                notice: String::new(),
                history_save_failed: false,
            })
        }
        "jam" => AppData::Clock(Box::new(load_clock(settings.locale))),
        "terminal" => AppData::Terminal(Box::new(TerminalUi::new())),
        "monitor" => AppData::Monitor(Box::new(MonitorUi {
            prev: Vec::new(),
            rows: Vec::new(),
            summary: SystemSummary::default(),
            sort: ProcSort::Cpu,
            ascending: false,
            selected_pid: None,
            last_sample: Instant::now() - Duration::from_secs(2),
            prev_idle: 0,
            prev_total: 0,
            notice: String::new(),
            scroll: 0.0,
            user_cache: HashMap::new(),
            sid_cache: HashMap::new(),
        })),
        _ => AppData::Settings(Box::new(SettingsUi {
            draft: SettingsDraft::new(settings.clone()),
            scroll: 0.0,
            notice: String::new(),
        })),
    }
}

fn load_notes() -> NotesUi {
    let dir = app_dir("catatan");
    let _ = std::fs::create_dir_all(&dir);
    let index_path = dir.join("index.txt");
    let mut notes: Vec<NoteMeta> = Vec::new();
    let mut notice = String::new();
    // Index: a failed read (over cap / non-UTF-8 / I/O) tries the
    // .bak just like a corrupt parse does; bodies on disk are merged
    // in below either way, so no note is ever discarded.
    let index_read = read_capped_result(&index_path, 1024 * 1024);
    let parsed_index = match &index_read {
        ReadCapped::Text(text) => Some(parse_notes_index(text)),
        ReadCapped::Missing | ReadCapped::Failed => None,
    };
    let index_needs_bak = match &parsed_index {
        Some(parsed) => !parsed.warnings.is_empty(),
        // Missing or unreadable index: the .bak may still hold the
        // pin/trash state (bodies are merged from disk regardless).
        None => true,
    };
    if let Some(parsed) = &parsed_index {
        notes = parsed.notes.clone();
    }
    if index_needs_bak {
        if let ReadCapped::Text(bak) = read_capped_result(&bak_path(&index_path), 1024 * 1024) {
            let bak_parsed = parse_notes_index(&bak);
            let main_warnings = parsed_index
                .as_ref()
                .map(|parsed| parsed.warnings.len())
                .unwrap_or(usize::MAX);
            if bak_parsed.warnings.len() < main_warnings {
                notes = bak_parsed.notes;
                notice = "recovered".to_string();
            }
        }
    }
    // Rebuild/merge from note files actually on disk: a note body
    // without an index entry is recovered, never discarded.
    let mut known: std::collections::HashSet<String> = notes.iter().map(|n| n.id.clone()).collect();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().map(|e| e == "md").unwrap_or(false) {
                if let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) {
                    if is_valid_note_id(&stem) && !known.contains(&stem) {
                        let updated = entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or_else(now_wall_ms);
                        notes.push(NoteMeta::new(stem.clone(), updated));
                        known.insert(stem);
                        if notice.is_empty() {
                            notice = "recovered".to_string();
                        }
                    }
                }
            }
        }
    }
    // Bodies: distinguish "empty" from "could not be read" (audit
    // H1). An unreadable body (over the cap, non-UTF-8, locked, I/O
    // error) is kept as NoteBody::Unreadable and opened read-only;
    // it is never replaced by an empty editor buffer that autosave
    // would write over the real file. A genuinely missing body file
    // (index entry only) starts empty and may be recreated.
    let mut bodies = HashMap::new();
    for note in &notes {
        let body = match read_capped_result(
            &dir.join(format!("{}.md", note.id)),
            NOTE_BODY_MAX_BYTES as u64,
        ) {
            ReadCapped::Text(text) => NoteBody::Loaded(text),
            ReadCapped::Missing => NoteBody::Loaded(String::new()),
            ReadCapped::Failed => NoteBody::Unreadable,
        };
        bodies.insert(note.id.clone(), body);
    }
    sort_notes(&mut notes);
    let selected = notes.iter().find(|n| !n.trashed).map(|n| n.id.clone());
    // M9: start the id sequence past every existing id so a restart
    // or backwards clock cannot re-mint one.
    let seq = initial_note_seq(notes.iter().map(|n| n.id.as_str()));
    NotesUi {
        dir,
        notes,
        bodies,
        selected,
        show_trash: false,
        gate: AutosaveGate::new(),
        seq,
        notice,
        loading_editor: false,
        index_dirty: false,
        last_save_fail_ms: 0,
    }
}

/// Body text for display/search; `""` for unreadable or unknown ids.
/// Never write this back for an unreadable note.
fn note_body_text<'a>(ui: &'a NotesUi, id: &str) -> &'a str {
    ui.bodies.get(id).map(|body| body.text()).unwrap_or("")
}

fn note_is_unreadable(ui: &NotesUi, id: &str) -> bool {
    ui.bodies.get(id).is_some_and(|body| body.is_unreadable())
}

fn load_clock(locale: Locale) -> ClockUi {
    let path = app_dir("jam").join("clock.toml");
    // M2: a corrupt/oversized/non-UTF-8 clock file falls back to
    // clock.toml.bak; if neither reads cleanly the file is marked
    // not writable so defaults are never written over real alarms.
    let mut writable = true;
    let mut notice = String::new();
    let persist = match read_capped_result(&path, 256 * 1024) {
        ReadCapped::Text(text) => {
            let parsed = parse_clock_toml(&text);
            if parsed.warnings.is_empty() {
                parsed.data
            } else {
                match read_capped_result(&bak_path(&path), 256 * 1024) {
                    ReadCapped::Text(bak) => {
                        let bak_parsed = parse_clock_toml(&bak);
                        if bak_parsed.warnings.len() < parsed.warnings.len() {
                            notice = match locale {
                                Locale::Id => "Data Jam dipulihkan dari cadangan".to_string(),
                                Locale::En => "Clock data recovered from backup".to_string(),
                            };
                            bak_parsed.data
                        } else {
                            writable = false;
                            parsed.data
                        }
                    }
                    ReadCapped::Missing | ReadCapped::Failed => {
                        writable = false;
                        parsed.data
                    }
                }
            }
        }
        ReadCapped::Missing => match read_capped_result(&bak_path(&path), 256 * 1024) {
            // Main file gone but a backup remains: recover it
            // instead of starting from defaults.
            ReadCapped::Text(bak) => {
                let bak_parsed = parse_clock_toml(&bak);
                notice = match locale {
                    Locale::Id => "Data Jam dipulihkan dari cadangan".to_string(),
                    Locale::En => "Clock data recovered from backup".to_string(),
                };
                if !bak_parsed.warnings.is_empty() {
                    writable = false;
                }
                bak_parsed.data
            }
            ReadCapped::Missing | ReadCapped::Failed => ClockPersist::default(),
        },
        ReadCapped::Failed => match read_capped_result(&bak_path(&path), 256 * 1024) {
            ReadCapped::Text(bak) => {
                let bak_parsed = parse_clock_toml(&bak);
                notice = match locale {
                    Locale::Id => "Data Jam dipulihkan dari cadangan".to_string(),
                    Locale::En => "Clock data recovered from backup".to_string(),
                };
                if !bak_parsed.warnings.is_empty() {
                    writable = false;
                }
                bak_parsed.data
            }
            ReadCapped::Missing | ReadCapped::Failed => {
                writable = false;
                ClockPersist::default()
            }
        },
    };
    if !writable {
        notice = match locale {
            Locale::Id => "File Jam rusak dan tidak akan ditimpa; periksa clock.toml".to_string(),
            Locale::En => {
                "Clock file is damaged and will not be overwritten; check clock.toml".to_string()
            }
        };
    }
    let mut countdown = Countdown::new(if persist.countdown_duration_ms > 0 {
        persist.countdown_duration_ms
    } else {
        5 * 60 * 1000
    });
    if let Some(saved) = &persist.countdown {
        countdown = Countdown::restore(saved, now_wall_ms(), mono_ms());
    }
    let next_alarm_id = persist
        .alarms
        .iter()
        .map(|a| a.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    // M8: seed last-fired stamps from the file so a restart inside
    // the alarm minute/grace window does not ring again.
    let scheduler = AlarmScheduler::from_alarms(&persist.alarms);
    ClockUi {
        tab: ClockTab::World,
        stopwatch: Stopwatch::new(),
        countdown,
        alarms: persist.alarms,
        scheduler,
        zones: if persist.zones.is_empty() {
            WorldZone::presets()
        } else {
            persist.zones
        },
        notice,
        next_alarm_id,
        writable,
        save_failed: false,
    }
}

/// Save the clock file; returns whether it was written (audit H4).
/// On failure a notice is shown and `save_failed` stays set so a
/// later tick retries. A not-writable (corrupt) clock file is never
/// overwritten (audit M2).
fn save_clock(ui: &mut ClockUi, locale: Locale) -> bool {
    if !ui.writable {
        ui.notice = match locale {
            Locale::Id => "File Jam rusak dan tidak akan ditimpa; periksa clock.toml".to_string(),
            Locale::En => {
                "Clock file is damaged and will not be overwritten; check clock.toml".to_string()
            }
        };
        return false;
    }
    let mut alarms = ui.alarms.clone();
    ui.scheduler.sync_last_fired(&mut alarms);
    let persist = ClockPersist::capture(alarms, &ui.countdown, mono_ms(), ui.zones.clone());
    let saved = atomic_write(
        &app_dir("jam").join("clock.toml"),
        clock_to_toml(&persist).as_bytes(),
        true,
    );
    if saved {
        if ui.save_failed {
            ui.notice.clear();
        }
        ui.save_failed = false;
    } else {
        ui.save_failed = true;
        ui.notice = match locale {
            Locale::Id => "Gagal menyimpan data Jam; akan dicoba lagi".to_string(),
            Locale::En => "Could not save clock data; will retry".to_string(),
        };
    }
    saved
}

/// Save calculator history; returns whether it was written (audit
/// H4). On failure a notice is shown and the retry flag stays set.
fn save_calc_history(ui: &mut CalcUi, locale: Locale) -> bool {
    let saved = atomic_write(
        &app_dir("kalkulator").join("history.txt"),
        ui.calc.serialize_history().as_bytes(),
        true,
    );
    if saved {
        if ui.history_save_failed {
            ui.notice.clear();
        }
        ui.history_save_failed = false;
    } else {
        ui.history_save_failed = true;
        ui.notice = match locale {
            Locale::Id => "Gagal menyimpan riwayat; akan dicoba lagi".to_string(),
            Locale::En => "Could not save history; will retry".to_string(),
        };
    }
    saved
}

/// Show the selected note in the editor. An unreadable note (audit
/// H1) shows an explanation instead of its (unknown) content and the
/// editor is read-only, so nothing can autosave over the real file.
fn notes_show_selected(edit_main: isize, ui: &mut NotesUi, locale: Locale) {
    let (text, readonly) = match ui.selected.as_deref() {
        Some(id) if note_is_unreadable(ui, id) => (
            match locale {
                Locale::Id => "Catatan ini tidak bisa dibaca (terlalu besar, bukan teks UTF-8, atau terkunci).\n\nIsi aslinya tetap aman di disk dan tidak akan ditimpa. Buka berkasnya dari folder data Catatan untuk memeriksanya.".to_string(),
                Locale::En => "This note could not be read (too large, not UTF-8 text, or locked).\n\nIts original content is safe on disk and will not be overwritten. Open the file from the Notes data folder to inspect it.".to_string(),
            },
            true,
        ),
        Some(id) => (note_body_text(ui, id).to_string(), false),
        None => (String::new(), true),
    };
    ui.loading_editor = true;
    set_edit_text(edit_main, &text);
    set_edit_readonly(edit_main, readonly);
    ui.loading_editor = false;
}

fn on_app_start() {
    STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return;
        };
        let locale = state.locale();
        let edit_main = state.edit_main;
        let edit_search = state.edit_search;
        match &mut state.data {
            AppData::Notes(ui) => {
                notes_show_selected(edit_main, ui, locale);
                if edit_search != 0 {
                    // SAFETY: focusing our own search box.
                    unsafe {
                        SetFocus(hwnd(edit_main));
                    }
                }
            }
            AppData::Terminal(_) => {
                terminal_start(state);
            }
            AppData::Monitor(_) => {
                monitor_sample(state, true);
            }
            _ => {}
        }
    });
    invalidate();
}

fn on_app_exit() {
    STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return;
        };
        let locale = state.locale();
        match &mut state.data {
            AppData::Notes(ui) => {
                let _ = notes_save_now(state.edit_main, ui);
                if ui.index_dirty {
                    let _ = notes_save_index(ui);
                }
            }
            AppData::Clock(ui) => {
                let _ = save_clock(ui, locale);
            }
            AppData::Calculator(ui) => {
                let _ = save_calc_history(ui, locale);
            }
            AppData::Terminal(ui) => {
                for tab in &mut ui.tabs {
                    terminal_stop(tab);
                }
            }
            _ => {}
        }
        ipc_send(&Message::AppExiting {
            app_id: state.app.id.to_string(),
        });
    });
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn button(
    canvas: &mut Canvas,
    state: &AppState,
    hits: &mut Vec<HitRect>,
    rect: Rect,
    label: &str,
    action: UiAction,
    primary: bool,
    enabled: bool,
) {
    let fill = if !enabled {
        state.tokens.border
    } else if primary {
        state.tokens.accent
    } else {
        state.tokens.glass_fill
    };
    canvas.fill_rounded(rect, 8.0, fill);
    let color = if primary && enabled {
        Color::rgba(255, 255, 255, 255)
    } else if enabled {
        state.tokens.foreground
    } else {
        state.tokens.foreground_secondary
    };
    canvas.draw_text(label, rect, 13.0, false, color, Align::Center);
    if enabled {
        hits.push(HitRect { rect, action });
    }
}

fn paint(state: &mut AppState) {
    let mut canvas = match Canvas::new(state.width.max(50.0), state.height.max(50.0), state.scale) {
        Some(c) => c,
        None => return,
    };
    canvas.clear(state.tokens.window_background);
    let mut hits: Vec<HitRect> = Vec::new();
    // Header: tile glyph + app name.
    let tile = Rect::new(16.0, 10.0, 32.0, 32.0);
    canvas.fill_rounded(tile, 8.0, state.app.tile_color);
    canvas.draw_text(
        state.app.glyph,
        tile,
        13.0,
        true,
        Color::rgba(255, 255, 255, 255),
        Align::Center,
    );
    let title = if state.app.argv == "pengaturan" {
        state.t("settings.system.title")
    } else {
        state.app.label(state.locale()).into_owned()
    };
    canvas.draw_text(
        &title,
        Rect::new(58.0, 10.0, state.width - 74.0, 32.0),
        17.0,
        true,
        state.tokens.foreground,
        Align::Left,
    );
    canvas.fill_rect(
        Rect::new(0.0, HEADER_H - 1.0, state.width, 1.0),
        state.tokens.border,
    );

    match state.app.argv {
        "pengaturan" => paint_settings(&mut canvas, state, &mut hits),
        "kalkulator" => paint_calc(&mut canvas, state, &mut hits),
        "jam" => paint_clock(&mut canvas, state, &mut hits),
        "catatan" => paint_notes(&mut canvas, state, &mut hits),
        "monitor" => paint_monitor(&mut canvas, state, &mut hits),
        "terminal" => paint_terminal(&mut canvas, state, &mut hits),
        _ => {}
    }

    if let Some(confirm) = &state.confirm {
        let overlay = Rect::new(
            state.width / 2.0 - 220.0,
            state.height / 2.0 - 80.0,
            440.0,
            160.0,
        );
        canvas.fill_rounded(overlay, 14.0, state.tokens.glass_fill);
        canvas.draw_text_wrapped(
            &confirm.message.clone(),
            Rect::new(overlay.x + 20.0, overlay.y + 16.0, 400.0, 80.0),
            14.0,
            state.tokens.foreground,
            false,
        );
        let cancel = state.t("apps.cancel");
        let yes = state.t("apps.confirm");
        button(
            &mut canvas,
            state,
            &mut hits,
            Rect::new(overlay.x + 90.0, overlay.y + 108.0, 120.0, 36.0),
            &cancel,
            UiAction::ConfirmNo,
            false,
            true,
        );
        button(
            &mut canvas,
            state,
            &mut hits,
            Rect::new(overlay.x + 230.0, overlay.y + 108.0, 120.0, 36.0),
            &yes,
            UiAction::ConfirmYes,
            true,
            true,
        );
    }
    state.hits = hits;

    // SAFETY: BeginPaint/EndPaint pair on our window.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd(state.hwnd), &mut ps);
        if !dc.is_null() {
            canvas.blit_to(dc as isize);
            EndPaint(hwnd(state.hwnd), &ps);
        }
    }
}

fn paint_settings(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Settings(ui) = &state.data else {
        return;
    };
    let locale = state.locale();
    let mut y = HEADER_H + 12.0 - ui.scroll;
    for group in GROUPS {
        if y > HEADER_H - 30.0 && y < state.height {
            canvas.draw_text(
                &i18n::t(locale, group),
                Rect::new(20.0, y, 400.0, 24.0),
                14.0,
                true,
                state.tokens.foreground_secondary,
                Align::Left,
            );
        }
        y += 30.0;
        for field in FIELDS.iter().filter(|f| f.group == *group) {
            let row = Rect::new(20.0, y, state.width - 40.0, 40.0);
            if y > HEADER_H - 44.0 && y < state.height {
                canvas.fill_rounded(row, 10.0, state.tokens.glass_fill);
                canvas.draw_text(
                    &i18n::t(locale, field.label_key),
                    Rect::new(36.0, y, 300.0, 40.0),
                    14.0,
                    false,
                    if field.supported {
                        state.tokens.foreground
                    } else {
                        state.tokens.foreground_secondary
                    },
                    Align::Left,
                );
                let value = ui.draft.get(field.id);
                let control = Rect::new(state.width - 300.0, y + 6.0, 264.0, 28.0);
                match (&field.kind, value) {
                    (FieldKind::Toggle, Some(FieldValue::Bool(on))) => {
                        button(
                            canvas,
                            state,
                            hits,
                            Rect::new(control.right() - 76.0, control.y, 76.0, 28.0),
                            if on { "ON" } else { "OFF" },
                            UiAction::SettingsField(field.id.to_string()),
                            on,
                            field.supported,
                        );
                    }
                    (FieldKind::Choice { options }, Some(FieldValue::Choice(idx))) => {
                        let label = options
                            .get(idx)
                            .map(|k| i18n::t(locale, k).into_owned())
                            .unwrap_or_default();
                        button(
                            canvas,
                            state,
                            hits,
                            control,
                            &format!("{label}  ›"),
                            UiAction::SettingsField(field.id.to_string()),
                            false,
                            field.supported,
                        );
                    }
                    (
                        FieldKind::Slider {
                            min, max, integer, ..
                        },
                        Some(FieldValue::Float(v)),
                    ) => {
                        paint_slider(
                            canvas, state, hits, field.id, control, *min, *max, v, *integer,
                        );
                    }
                    (
                        FieldKind::Slider {
                            min, max, integer, ..
                        },
                        Some(FieldValue::Int(v)),
                    ) => {
                        paint_slider(
                            canvas, state, hits, field.id, control, *min, *max, v as f32, *integer,
                        );
                    }
                    (FieldKind::Text, Some(FieldValue::Text(text))) => {
                        let shown = if field.id == "search_hotkey" {
                            format!("{text}  ›")
                        } else {
                            i18n::t(
                                locale,
                                field.unsupported_reason_key.unwrap_or("settings.soon"),
                            )
                            .into_owned()
                        };
                        button(
                            canvas,
                            state,
                            hits,
                            control,
                            &shown,
                            UiAction::SettingsField(field.id.to_string()),
                            false,
                            field.supported && field.id == "search_hotkey",
                        );
                    }
                    _ => {}
                }
                if !field.supported {
                    if let Some(reason) = field.unsupported_reason_key {
                        canvas.draw_text(
                            &i18n::t(locale, reason),
                            Rect::new(36.0, y + 22.0, 420.0, 16.0),
                            11.0,
                            false,
                            state.tokens.foreground_secondary,
                            Align::Left,
                        );
                    }
                }
            }
            y += 46.0;
        }
        y += 10.0;
    }
    let footer_y = state.height - 52.0;
    canvas.fill_rect(
        Rect::new(0.0, footer_y - 6.0, state.width, 1.0),
        state.tokens.border,
    );
    let reset = state.t("settings.reset");
    let open_file = state.t("settings.open_file");
    button(
        canvas,
        state,
        hits,
        Rect::new(20.0, footer_y, 180.0, 36.0),
        &reset,
        UiAction::Button("settings.reset".into()),
        false,
        true,
    );
    button(
        canvas,
        state,
        hits,
        Rect::new(212.0, footer_y, 200.0, 36.0),
        &open_file,
        UiAction::Button("settings.open_file".into()),
        false,
        true,
    );
    if !ui.notice.is_empty() {
        canvas.draw_text(
            &ui.notice.clone(),
            Rect::new(428.0, footer_y, state.width - 448.0, 36.0),
            12.0,
            false,
            state.tokens.foreground_secondary,
            Align::Left,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_slider(
    canvas: &mut Canvas,
    state: &AppState,
    hits: &mut Vec<HitRect>,
    id: &str,
    control: Rect,
    min: f32,
    max: f32,
    value: f32,
    integer: bool,
) {
    let track = Rect::new(control.x, control.y + 11.0, control.width - 64.0, 6.0);
    canvas.fill_rounded(track, 3.0, state.tokens.border);
    let frac = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    canvas.fill_rounded(
        Rect::new(track.x, track.y, track.width * frac, 6.0),
        3.0,
        state.tokens.accent,
    );
    let label = if integer {
        format!("{}", value.round() as i64)
    } else {
        format!("{:.0}%", value * 100.0)
    };
    canvas.draw_text(
        &label,
        Rect::new(control.right() - 56.0, control.y, 56.0, 28.0),
        13.0,
        false,
        state.tokens.foreground,
        Align::Right,
    );
    hits.push(HitRect {
        rect: Rect::new(control.x, control.y, control.width - 64.0, 28.0),
        action: UiAction::SettingsSlider(id.to_string(), frac),
    });
}

fn paint_calc(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Calculator(ui) = &state.data else {
        return;
    };
    let locale = state.locale();
    let display = Rect::new(16.0, HEADER_H + 12.0, state.width - 32.0, 84.0);
    canvas.fill_rounded(display, 12.0, state.tokens.glass_fill);
    let text = if ui.calc.display.is_empty() {
        "0".to_string()
    } else {
        ui.calc.display.clone()
    };
    canvas.draw_text(
        &text,
        Rect::new(display.x + 16.0, display.y, display.width - 32.0, 52.0),
        30.0,
        true,
        state.tokens.foreground,
        Align::Right,
    );
    if let Some(error) = ui.calc.error() {
        canvas.draw_text(
            &error.message(locale),
            Rect::new(
                display.x + 16.0,
                display.y + 54.0,
                display.width - 32.0,
                24.0,
            ),
            13.0,
            false,
            Color::rgba(220, 60, 60, 255),
            Align::Right,
        );
    }
    let keys: [[&str; 5]; 5] = [
        ["C", "CE", "⌫", "(", ")"],
        ["7", "8", "9", "÷", "%"],
        ["4", "5", "6", "×", "±"],
        ["1", "2", "3", "−", ""],
        ["0", ",", "=", "+", ""],
    ];
    let key_w = (state.width - 32.0 - 4.0 * 8.0) / 5.0;
    let key_h = 56.0;
    let start_y = HEADER_H + 108.0;
    for (row, row_keys) in keys.iter().enumerate() {
        for (col, key) in row_keys.iter().enumerate() {
            if key.is_empty() {
                continue;
            }
            let rect = Rect::new(
                16.0 + col as f32 * (key_w + 8.0),
                start_y + row as f32 * (key_h + 8.0),
                key_w,
                key_h,
            );
            let primary = *key == "=";
            button(
                canvas,
                state,
                hits,
                rect,
                key,
                UiAction::CalcKey(if *key == "CE" {
                    'E'
                } else {
                    key.chars().next().unwrap_or(' ')
                }),
                primary,
                true,
            );
        }
    }
    let hist_y = start_y + 5.0 * (key_h + 8.0) + 4.0;
    canvas.draw_text(
        &state.t("calc.history"),
        Rect::new(16.0, hist_y, 200.0, 22.0),
        13.0,
        true,
        state.tokens.foreground_secondary,
        Align::Left,
    );
    let clear = state.t("calc.clear_history");
    button(
        canvas,
        state,
        hits,
        Rect::new(state.width - 176.0, hist_y - 4.0, 160.0, 28.0),
        &clear,
        UiAction::Button("calc.clear_history".into()),
        false,
        true,
    );
    for (i, entry) in ui.calc.history.iter().rev().take(4).enumerate() {
        let rect = Rect::new(
            16.0,
            hist_y + 26.0 + i as f32 * 26.0,
            state.width - 32.0,
            24.0,
        );
        canvas.draw_text(
            &format!(
                "{} = {}",
                entry.expression,
                zylunara_core::calc::format_number(entry.result, locale)
            ),
            rect,
            13.0,
            false,
            state.tokens.foreground_secondary,
            Align::Right,
        );
        let index = ui.calc.history.len() - 1 - i;
        hits.push(HitRect {
            rect,
            action: UiAction::CalcHistory(index),
        });
    }
    if !ui.notice.is_empty() {
        canvas.draw_text(
            &ui.notice.clone(),
            Rect::new(16.0, state.height - 30.0, state.width - 32.0, 22.0),
            13.0,
            true,
            state.tokens.accent,
            Align::Left,
        );
    }
}

fn paint_clock(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Clock(ui) = &state.data else {
        return;
    };
    let locale = state.locale();
    let tabs = [
        (ClockTab::World, state.t("clock.world")),
        (ClockTab::Stopwatch, state.t("clock.stopwatch")),
        (ClockTab::Timer, state.t("clock.timer")),
        (ClockTab::Alarm, state.t("clock.alarm")),
    ];
    let tab_w = (state.width - 32.0 - 3.0 * 8.0) / 4.0;
    for (i, (tab, label)) in tabs.iter().enumerate() {
        button(
            canvas,
            state,
            hits,
            Rect::new(
                16.0 + i as f32 * (tab_w + 8.0),
                HEADER_H + 10.0,
                tab_w,
                34.0,
            ),
            label,
            UiAction::ClockTab(i),
            ui.tab == *tab,
            true,
        );
    }
    let top = HEADER_H + 58.0;
    match ui.tab {
        ClockTab::World => {
            let utc = broken_down(true);
            let mut y = top;
            for zone in &ui.zones {
                let zoned = zone.local_time(&utc);
                canvas.fill_rounded(
                    Rect::new(16.0, y, state.width - 32.0, 44.0),
                    10.0,
                    state.tokens.glass_fill,
                );
                canvas.draw_text(
                    &zone.label,
                    Rect::new(32.0, y, 240.0, 44.0),
                    15.0,
                    false,
                    state.tokens.foreground,
                    Align::Left,
                );
                canvas.draw_text(
                    &format!("UTC{}", format_offset_minutes(zone.utc_offset_minutes)),
                    Rect::new(280.0, y, 110.0, 44.0),
                    12.0,
                    false,
                    state.tokens.foreground_secondary,
                    Align::Left,
                );
                canvas.draw_text(
                    &format_hm(locale, zoned.time.hour, zoned.time.minute),
                    Rect::new(state.width - 196.0, y, 164.0, 44.0),
                    20.0,
                    true,
                    state.tokens.foreground,
                    Align::Right,
                );
                y += 52.0;
            }
            canvas.draw_text(
                &state.t("clock.no_dst"),
                Rect::new(16.0, y + 4.0, state.width - 32.0, 20.0),
                12.0,
                false,
                state.tokens.foreground_secondary,
                Align::Left,
            );
        }
        ClockTab::Stopwatch => {
            canvas.draw_text(
                &format_stopwatch_ms(ui.stopwatch.elapsed_ms(mono_ms())),
                Rect::new(16.0, top, state.width - 32.0, 72.0),
                44.0,
                true,
                state.tokens.foreground,
                Align::Center,
            );
            let running = ui.stopwatch.state() == StopwatchState::Running;
            let labels = [
                if running {
                    state.t("clock.pause")
                } else if ui.stopwatch.state() == StopwatchState::Paused {
                    state.t("clock.resume")
                } else {
                    state.t("clock.start")
                },
                state.t("clock.lap"),
                state.t("clock.reset"),
            ];
            for (i, label) in labels.iter().enumerate() {
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(16.0 + i as f32 * 140.0, top + 84.0, 128.0, 38.0),
                    label,
                    UiAction::ClockButton(["sw.toggle", "sw.lap", "sw.reset"][i].to_string()),
                    i == 0,
                    true,
                );
            }
            let mut y = top + 140.0;
            for lap in ui.stopwatch.laps().iter().rev().take(8) {
                canvas.draw_text(
                    &format!(
                        "#{}  {}  (+{})",
                        lap.index,
                        format_stopwatch_ms(lap.split_ms),
                        format_stopwatch_ms(lap.delta_ms)
                    ),
                    Rect::new(16.0, y, state.width - 32.0, 24.0),
                    14.0,
                    false,
                    state.tokens.foreground_secondary,
                    Align::Left,
                );
                y += 26.0;
            }
        }
        ClockTab::Timer => {
            canvas.draw_text(
                &format_countdown_ms(ui.countdown.remaining_ms(mono_ms())),
                Rect::new(16.0, top, state.width - 32.0, 72.0),
                44.0,
                true,
                state.tokens.foreground,
                Align::Center,
            );
            // Progress bar.
            let track = Rect::new(16.0, top + 80.0, state.width - 32.0, 8.0);
            canvas.fill_rounded(track, 4.0, state.tokens.border);
            canvas.fill_rounded(
                Rect::new(
                    track.x,
                    track.y,
                    track.width * ui.countdown.progress(mono_ms()),
                    8.0,
                ),
                4.0,
                state.tokens.accent,
            );
            for (i, minutes) in [1u64, 5, 10, 25].iter().enumerate() {
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(16.0 + i as f32 * 92.0, top + 104.0, 84.0, 34.0),
                    &format!("{minutes}m"),
                    UiAction::ClockButton(format!("timer.preset.{minutes}")),
                    ui.countdown.duration_ms() == minutes * 60_000,
                    true,
                );
            }
            button(
                canvas,
                state,
                hits,
                Rect::new(396.0, top + 104.0, 52.0, 34.0),
                "−1m",
                UiAction::ClockButton("timer.minus".into()),
                false,
                true,
            );
            button(
                canvas,
                state,
                hits,
                Rect::new(456.0, top + 104.0, 52.0, 34.0),
                "+1m",
                UiAction::ClockButton("timer.plus".into()),
                false,
                true,
            );
            let running = ui.countdown.is_running(mono_ms());
            let paused = ui.countdown.state_at(mono_ms()) == CountdownState::Paused;
            let main_label = if running {
                state.t("clock.pause")
            } else if paused {
                state.t("clock.resume")
            } else {
                state.t("clock.start")
            };
            button(
                canvas,
                state,
                hits,
                Rect::new(16.0, top + 152.0, 140.0, 40.0),
                &main_label,
                UiAction::ClockButton("timer.toggle".into()),
                true,
                true,
            );
            button(
                canvas,
                state,
                hits,
                Rect::new(168.0, top + 152.0, 140.0, 40.0),
                &state.t("clock.reset"),
                UiAction::ClockButton("timer.reset".into()),
                false,
                true,
            );
        }
        ClockTab::Alarm => {
            let mut y = top;
            for (i, alarm) in ui.alarms.iter().enumerate() {
                canvas.fill_rounded(
                    Rect::new(16.0, y, state.width - 32.0, 52.0),
                    10.0,
                    state.tokens.glass_fill,
                );
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(28.0, y + 10.0, 34.0, 32.0),
                    "−",
                    UiAction::AlarmHour(i, -1),
                    false,
                    true,
                );
                canvas.draw_text(
                    &format_hm(locale, alarm.hour, alarm.minute),
                    Rect::new(66.0, y, 110.0, 52.0),
                    19.0,
                    true,
                    state.tokens.foreground,
                    Align::Center,
                );
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(180.0, y + 10.0, 34.0, 32.0),
                    "+",
                    UiAction::AlarmHour(i, 1),
                    false,
                    true,
                );
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(220.0, y + 10.0, 44.0, 32.0),
                    "+5m",
                    UiAction::AlarmMinute(i, 5),
                    false,
                    true,
                );
                let mask_label = match alarm.weekday_mask {
                    MASK_ONCE => match locale {
                        Locale::Id => "Sekali",
                        Locale::En => "Once",
                    },
                    MASK_WEEKDAYS => match locale {
                        Locale::Id => "Hari kerja",
                        Locale::En => "Weekdays",
                    },
                    MASK_WEEKEND => match locale {
                        Locale::Id => "Akhir pekan",
                        Locale::En => "Weekend",
                    },
                    MASK_EVERY_DAY => match locale {
                        Locale::Id => "Tiap hari",
                        Locale::En => "Every day",
                    },
                    _ => "…",
                };
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(272.0, y + 10.0, 120.0, 32.0),
                    mask_label,
                    UiAction::AlarmMask(i),
                    false,
                    true,
                );
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(400.0, y + 10.0, 70.0, 32.0),
                    if alarm.enabled { "ON" } else { "OFF" },
                    UiAction::AlarmToggle(i),
                    alarm.enabled,
                    true,
                );
                button(
                    canvas,
                    state,
                    hits,
                    Rect::new(state.width - 84.0, y + 10.0, 52.0, 32.0),
                    "✕",
                    UiAction::AlarmDelete(i),
                    false,
                    true,
                );
                y += 60.0;
                if y > state.height - 120.0 {
                    break;
                }
            }
            button(
                canvas,
                state,
                hits,
                Rect::new(16.0, state.height - 96.0, 180.0, 38.0),
                &state.t("clock.add_alarm"),
                UiAction::ClockButton("alarm.add".into()),
                true,
                ui.alarms.len() < MAX_ALARMS,
            );
            canvas.draw_text(
                &state.t("clock.alarm_note"),
                Rect::new(16.0, state.height - 50.0, state.width - 32.0, 20.0),
                12.0,
                false,
                state.tokens.foreground_secondary,
                Align::Left,
            );
        }
    }
    if !ui.notice.is_empty() {
        canvas.draw_text(
            &ui.notice.clone(),
            Rect::new(16.0, state.height - 30.0, state.width - 32.0, 22.0),
            13.0,
            true,
            state.tokens.accent,
            Align::Left,
        );
    }
}

fn paint_notes(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Notes(ui) = &state.data else {
        return;
    };
    let query = edit_text(state.edit_search);
    let pairs: Vec<(NoteMeta, String)> = ui
        .notes
        .iter()
        .map(|n| (n.clone(), note_body_text(ui, &n.id).to_string()))
        .collect();
    let visible_ids: Vec<String> = if ui.show_trash {
        ui.notes
            .iter()
            .filter(|n| n.trashed)
            .map(|n| n.id.clone())
            .collect()
    } else if query.trim().is_empty() {
        ui.notes
            .iter()
            .filter(|n| !n.trashed)
            .map(|n| n.id.clone())
            .collect()
    } else {
        search_notes(&pairs, &query)
    };
    let mut y = HEADER_H + 48.0;
    if visible_ids.is_empty() {
        canvas.draw_text(
            &state.t("notes.empty"),
            Rect::new(16.0, y, 260.0, 24.0),
            13.0,
            false,
            state.tokens.foreground_secondary,
            Align::Left,
        );
    }
    for id in &visible_ids {
        if y > state.height - 110.0 {
            break;
        }
        let Some(note) = ui.notes.iter().find(|n| &n.id == id) else {
            continue;
        };
        let body = note_body_text(ui, id);
        let title = {
            let t = title_from_body(body);
            if t.is_empty() {
                state.t("notes.untitled")
            } else {
                t
            }
        };
        let rect = Rect::new(16.0, y, 260.0, 44.0);
        if ui.selected.as_deref() == Some(id.as_str()) {
            canvas.fill_rounded(rect, 10.0, state.tokens.accent);
        } else {
            canvas.fill_rounded(rect, 10.0, state.tokens.glass_fill);
        }
        let color = if ui.selected.as_deref() == Some(id.as_str()) {
            Color::rgba(255, 255, 255, 255)
        } else {
            state.tokens.foreground
        };
        canvas.draw_text(
            &format!(
                "{}{}{}",
                if note.pinned { "📌 " } else { "" },
                if note_is_unreadable(ui, id) {
                    "⚠ "
                } else {
                    ""
                },
                title
            ),
            Rect::new(28.0, y + 4.0, 236.0, 22.0),
            14.0,
            true,
            color,
            Align::Left,
        );
        canvas.draw_text(
            &format!(
                "{} {} · {} {}",
                count_note_text(body).words,
                state.t("notes.words"),
                count_note_text(body).chars,
                state.t("notes.chars")
            ),
            Rect::new(28.0, y + 24.0, 236.0, 18.0),
            11.0,
            false,
            state.tokens.foreground_secondary,
            Align::Left,
        );
        hits.push(HitRect {
            rect,
            action: UiAction::NoteSelect(id.clone()),
        });
        y += 50.0;
    }
    let footer = state.height - 52.0;
    let new_label = state.t("notes.new");
    button(
        canvas,
        state,
        hits,
        Rect::new(16.0, footer, 120.0, 36.0),
        &new_label,
        UiAction::NoteButton("new".into()),
        true,
        true,
    );
    let trash_label = if ui.show_trash {
        state.t("notes.restore")
    } else {
        state.t("notes.trash")
    };
    button(
        canvas,
        state,
        hits,
        Rect::new(144.0, footer, 120.0, 36.0),
        &trash_label,
        UiAction::NoteButton("toggle_trash".into()),
        false,
        true,
    );
    if ui.show_trash {
        button(
            canvas,
            state,
            hits,
            Rect::new(272.0, footer, 170.0, 36.0),
            &state.t("notes.empty_trash"),
            UiAction::NoteButton("empty_trash".into()),
            false,
            true,
        );
    } else {
        let selected_pinned = ui
            .selected
            .as_ref()
            .and_then(|id| ui.notes.iter().find(|n| &n.id == id))
            .map(|n| n.pinned)
            .unwrap_or(false);
        button(
            canvas,
            state,
            hits,
            Rect::new(272.0, footer, 120.0, 36.0),
            &if selected_pinned {
                state.t("notes.unpin")
            } else {
                state.t("notes.pin")
            },
            UiAction::NoteButton("pin".into()),
            false,
            ui.selected.is_some(),
        );
        button(
            canvas,
            state,
            hits,
            Rect::new(400.0, footer, 120.0, 36.0),
            &state.t("apps.delete"),
            UiAction::NoteButton("trash".into()),
            false,
            ui.selected.is_some(),
        );
    }
    let locale = state.locale();
    let selected_unreadable = ui
        .selected
        .as_deref()
        .is_some_and(|id| note_is_unreadable(ui, id));
    let status = if selected_unreadable {
        match locale {
            Locale::Id => "⚠ Tidak bisa dibaca — hanya-baca, tidak ditimpa".to_string(),
            Locale::En => "⚠ Unreadable — read-only, will not be overwritten".to_string(),
        }
    } else if ui.notice == "save_failed" {
        match locale {
            Locale::Id => "⚠ Gagal menyimpan; akan dicoba lagi".to_string(),
            Locale::En => "⚠ Save failed; will retry".to_string(),
        }
    } else if ui.notice == "index_failed" {
        match locale {
            Locale::Id => "⚠ Gagal menyimpan indeks; akan dicoba lagi".to_string(),
            Locale::En => "⚠ Could not save the index; will retry".to_string(),
        }
    } else if ui.notice == "trash_failed" {
        match locale {
            Locale::Id => "⚠ Sebagian catatan gagal dihapus permanen".to_string(),
            Locale::En => "⚠ Some notes could not be permanently deleted".to_string(),
        }
    } else if ui.notice == "recovered" {
        state.t("notes.recovered")
    } else if ui.gate.is_dirty() {
        "…".to_string()
    } else {
        state.t("notes.saved")
    };
    canvas.draw_text(
        &status,
        Rect::new(532.0, footer, (state.width - 548.0).max(80.0), 36.0),
        12.0,
        false,
        state.tokens.foreground_secondary,
        Align::Right,
    );
}

fn paint_monitor(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Monitor(ui) = &state.data else {
        return;
    };
    let locale = state.locale();
    let summary = &ui.summary;
    canvas.draw_text(
        &format!(
            "{} CPU {} · {} {} / {} ({}) · {} proses · {} thread · {} handle",
            state.t("monitor.system"),
            format_percent(summary.cpu_percent, locale),
            state.t("monitor.memory"),
            format_bytes(summary.memory_used_bytes, locale),
            format_bytes(summary.memory_total_bytes, locale),
            format_percent(summary.memory_percent, locale),
            summary.process_count,
            summary.thread_count,
            summary.handle_count
        ),
        Rect::new(312.0, HEADER_H + 8.0, state.width - 328.0, 30.0),
        13.0,
        true,
        state.tokens.foreground,
        Align::Left,
    );
    let query = edit_text(state.edit_search);
    let filtered = filter_rows(&ui.rows, &query);
    let cols: [(ProcSort, String, f32); 7] = [
        (ProcSort::Name, state.t("monitor.process"), 16.0),
        (ProcSort::User, state.t("monitor.user"), 300.0),
        (ProcSort::Pid, state.t("monitor.pid"), 490.0),
        (ProcSort::Cpu, state.t("monitor.cpu"), 560.0),
        (ProcSort::Memory, state.t("monitor.memory"), 650.0),
        (ProcSort::Threads, state.t("monitor.threads"), 780.0),
        (ProcSort::Threads, state.t("monitor.handles"), 870.0),
    ];
    let header_y = HEADER_H + 48.0;
    for (sort, label, x) in &cols {
        let arrow = if ui.sort == *sort {
            if ui.ascending {
                " ↑"
            } else {
                " ↓"
            }
        } else {
            ""
        };
        canvas.draw_text(
            &format!("{label}{arrow}"),
            Rect::new(*x, header_y, 120.0, 22.0),
            12.0,
            true,
            state.tokens.foreground_secondary,
            Align::Left,
        );
        hits.push(HitRect {
            rect: Rect::new(*x, header_y, 120.0, 22.0),
            action: UiAction::MonitorSort(*sort),
        });
    }
    let own_pid = std::process::id();
    // H2: explorer.exe and every zylunara*.exe are protected by
    // name/path in core; no guessed shell PID.
    let install = install_dir();
    let mut y = header_y + 26.0 - ui.scroll;
    for row in filtered {
        if y > state.height - 110.0 {
            break;
        }
        if y >= header_y + 20.0 {
            let rect = Rect::new(16.0, y, state.width - 32.0, 26.0);
            let protected = is_protected_for(&row.name, row.pid, own_pid, install.as_deref());
            if ui.selected_pid == Some(row.pid) {
                canvas.fill_rounded(rect, 6.0, state.tokens.accent);
            } else if row.name.to_lowercase().starts_with("zylunara") {
                canvas.fill_rounded(rect, 6.0, state.tokens.glass_fill);
            }
            let color = if ui.selected_pid == Some(row.pid) {
                Color::rgba(255, 255, 255, 255)
            } else if protected {
                state.tokens.foreground_secondary
            } else {
                state.tokens.foreground
            };
            canvas.draw_text(
                &format!("{}{}", row.name, if protected { " 🔒" } else { "" }),
                Rect::new(16.0, y, 280.0, 26.0),
                13.0,
                row.name.to_lowercase().starts_with("zylunara"),
                color,
                Align::Left,
            );
            canvas.draw_text(
                if row.user.is_empty() {
                    "—"
                } else {
                    &row.user
                },
                Rect::new(300.0, y, 185.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            canvas.draw_text(
                &row.pid.to_string(),
                Rect::new(490.0, y, 65.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            canvas.draw_text(
                &format_percent(row.cpu_percent, locale),
                Rect::new(560.0, y, 85.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            canvas.draw_text(
                &format_bytes(row.working_set_bytes, locale),
                Rect::new(650.0, y, 125.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            canvas.draw_text(
                &row.threads.to_string(),
                Rect::new(780.0, y, 85.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            canvas.draw_text(
                &row.handles.to_string(),
                Rect::new(870.0, y, 85.0, 26.0),
                13.0,
                false,
                color,
                Align::Left,
            );
            hits.push(HitRect {
                rect,
                action: UiAction::MonitorSelect(row.pid),
            });
        }
        y += 28.0;
    }
    let footer = state.height - 52.0;
    let selected = ui
        .selected_pid
        .and_then(|pid| ui.rows.iter().find(|r| r.pid == pid));
    let can_end = selected
        .map(|r| row_protected_reason(r, own_pid, install.as_deref()).is_none())
        .unwrap_or(false);
    button(
        canvas,
        state,
        hits,
        Rect::new(16.0, footer, 160.0, 36.0),
        &state.t("monitor.end_task"),
        UiAction::MonitorButton("end".into()),
        false,
        can_end,
    );
    button(
        canvas,
        state,
        hits,
        Rect::new(188.0, footer, 140.0, 36.0),
        &state.t("monitor.refresh"),
        UiAction::MonitorButton("refresh".into()),
        false,
        true,
    );
    let note = if !ui.notice.is_empty() {
        ui.notice.clone()
    } else if let Some(row) = selected {
        match row_protected_reason(row, own_pid, install.as_deref()) {
            Some(reason) => format!("{}: {}", state.t("monitor.protected"), reason.label(locale)),
            None => state.t("monitor.benchmark_hint"),
        }
    } else {
        state.t("monitor.benchmark_hint")
    };
    canvas.draw_text(
        &note,
        Rect::new(344.0, footer, state.width - 360.0, 36.0),
        12.0,
        false,
        state.tokens.foreground_secondary,
        Align::Left,
    );
}

fn term_color(color: TermColor, default: Color, dark: bool) -> Color {
    match color {
        TermColor::Default => default,
        TermColor::Rgb(r, g, b) => Color::rgba(r, g, b, 255),
        TermColor::Ansi(index) => {
            const PALETTE: [(u8, u8, u8); 16] = [
                (0, 0, 0),
                (205, 49, 49),
                (13, 188, 121),
                (229, 229, 16),
                (36, 114, 200),
                (188, 63, 188),
                (17, 168, 205),
                (229, 229, 229),
                (102, 102, 102),
                (241, 76, 76),
                (35, 209, 139),
                (245, 245, 67),
                (59, 142, 234),
                (214, 112, 214),
                (41, 184, 219),
                (255, 255, 255),
            ];
            if index < 16 {
                let (r, g, b) = PALETTE[index as usize];
                // Black on dark / white on light would vanish; the
                // default foreground covers that case in practice.
                if !dark && index == 15 {
                    return Color::rgba(40, 40, 40, 255);
                }
                Color::rgba(r, g, b, 255)
            } else if index < 232 {
                let v = index - 16;
                let conv = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
                Color::rgba(conv(v / 36), conv((v % 36) / 6), conv(v % 6), 255)
            } else {
                let gray = 8 + (index - 232) * 10;
                Color::rgba(gray, gray, gray, 255)
            }
        }
    }
}

fn paint_terminal(canvas: &mut Canvas, state: &mut AppState, hits: &mut Vec<HitRect>) {
    let AppData::Terminal(ui) = &state.data else {
        return;
    };
    let dark = state.tokens.appearance == zylunara_core::Appearance::Dark;
    let bg = state.tokens.window_background;
    let fg = state.tokens.foreground;
    let cell_w = 8.4_f32;
    let cell_h = 17.0_f32;
    // Tab strip: one chip per session plus a "+" chip. Clicking a
    // chip switches; the small x closes that session.
    {
        let tab_y = HEADER_H + 6.0;
        let tab_w = ((state.width - 70.0) / ui.tabs.len().max(1) as f32).clamp(70.0, 170.0);
        for (index, tab) in ui.tabs.iter().enumerate() {
            let rect = Rect::new(12.0 + index as f32 * (tab_w + 6.0), tab_y, tab_w, 26.0);
            let fill = if index == ui.active_index() {
                state.tokens.accent
            } else {
                state.tokens.glass_fill
            };
            canvas.fill_rounded(rect, 7.0, fill);
            let title = tab.grid.title();
            let label = if !title.is_empty() {
                title.chars().take(18).collect::<String>()
            } else if !tab.shell_name.is_empty() {
                format!("{} {}", tab.shell_name, index + 1)
            } else {
                format!("Terminal {}", index + 1)
            };
            let label = if tab.exited {
                format!("{label} (x)")
            } else {
                label
            };
            canvas.draw_text(
                &label,
                Rect::new(rect.x + 8.0, rect.y + 3.0, rect.width - 30.0, 20.0),
                12.0,
                index == ui.active_index(),
                if index == ui.active_index() {
                    Color::rgba(255, 255, 255, 255)
                } else {
                    state.tokens.foreground
                },
                Align::Left,
            );
            hits.push(HitRect {
                rect,
                action: UiAction::TerminalButton(format!("tab:{index}")),
            });
            let close_rect = Rect::new(rect.x + rect.width - 22.0, rect.y + 3.0, 18.0, 20.0);
            canvas.draw_text(
                "x",
                close_rect,
                12.0,
                false,
                if index == ui.active_index() {
                    Color::rgba(255, 255, 255, 255)
                } else {
                    state.tokens.foreground_secondary
                },
                Align::Center,
            );
            hits.push(HitRect {
                rect: close_rect,
                action: UiAction::TerminalButton(format!("tabclose:{index}")),
            });
        }
        let plus_rect = Rect::new(
            12.0 + ui.tabs.len() as f32 * (tab_w + 6.0),
            tab_y,
            34.0,
            26.0,
        );
        canvas.fill_rounded(plus_rect, 7.0, state.tokens.glass_fill);
        canvas.draw_text(
            "+",
            Rect::new(plus_rect.x, plus_rect.y + 2.0, plus_rect.width, 20.0),
            15.0,
            false,
            state.tokens.foreground,
            Align::Center,
        );
        hits.push(HitRect {
            rect: plus_rect,
            action: UiAction::TerminalButton("new".into()),
        });
    }
    let top = HEADER_H + 40.0;
    let cols = ui.grid.cols;
    let rows = ui.grid.rows;
    let scrollback = ui.grid.scrollback_lines();
    let offset = ui.scroll_offset.min(scrollback.len());
    for row in 0..rows {
        let y = top + row as f32 * cell_h;
        if offset > 0 && row < offset {
            let line_index = scrollback.len() - offset + row;
            if let Some(line) = scrollback.get(line_index) {
                canvas.draw_text_mono(
                    line,
                    Rect::new(12.0, y, state.width - 24.0, cell_h),
                    13.0,
                    false,
                    fg,
                );
            }
            continue;
        }
        let grid_row = row - offset;
        if grid_row >= rows {
            break;
        }
        // Paint runs of equal style.
        let mut x = 0usize;
        while x < cols {
            let Some(cell) = ui.grid.cell(x, grid_row) else {
                break;
            };
            let (mut cell_fg, mut cell_bg) =
                (term_color(cell.fg, fg, dark), term_color(cell.bg, bg, dark));
            if cell.inverse {
                std::mem::swap(&mut cell_fg, &mut cell_bg);
            }
            let mut text = String::new();
            let start = x;
            while x < cols {
                let Some(next) = ui.grid.cell(x, grid_row) else {
                    break;
                };
                let (mut nfg, mut nbg) =
                    (term_color(next.fg, fg, dark), term_color(next.bg, bg, dark));
                if next.inverse {
                    std::mem::swap(&mut nfg, &mut nbg);
                }
                if nfg != cell_fg || nbg != cell_bg || next.bold != cell.bold {
                    break;
                }
                if next.width != 0 {
                    text.push(next.ch);
                    if next.combining != '\0' {
                        text.push(next.combining);
                    }
                    if next.width == 2 {
                        // Keep the following spacer column aligned
                        // in the monospace run.
                        text.push(' ');
                    }
                }
                x += 1;
            }
            let run = Rect::new(
                12.0 + start as f32 * cell_w,
                y,
                (x - start) as f32 * cell_w + 1.0,
                cell_h,
            );
            if cell_bg != bg {
                canvas.fill_rect(run, cell_bg);
            }
            canvas.draw_text_mono(&text, run, 13.0, cell.bold, cell_fg);
        }
    }
    if offset == 0 && ui.grid.cursor_visible() {
        let cx = 12.0 + ui.grid.cursor_x as f32 * cell_w;
        let cy = top + ui.grid.cursor_y as f32 * cell_h;
        canvas.fill_rect(
            Rect::new(cx, cy + cell_h - 2.0, cell_w, 2.0),
            state.tokens.accent,
        );
    }
    if ui.exited {
        button(
            canvas,
            state,
            hits,
            Rect::new(16.0, state.height - 52.0, 200.0, 36.0),
            &state.t("terminal.restart"),
            UiAction::TerminalButton("restart".into()),
            true,
            true,
        );
        canvas.draw_text(
            &state.t("terminal.exited"),
            Rect::new(232.0, state.height - 52.0, 400.0, 36.0),
            13.0,
            false,
            state.tokens.foreground_secondary,
            Align::Left,
        );
    } else if !ui.shell_name.is_empty() {
        canvas.draw_text(
            &ui.shell_name.clone(),
            Rect::new(state.width - 260.0, state.height - 30.0, 244.0, 24.0),
            12.0,
            false,
            state.tokens.foreground_secondary,
            Align::Right,
        );
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn settings_apply(state: &mut AppState) {
    let saved_text = state.t("settings.saved");
    let title_text = state.t("settings.system.title");
    let locale = state.locale();
    let (draft_original, draft_current) = {
        let AppData::Settings(ui) = &state.data else {
            return;
        };
        if !ui.draft.is_dirty() {
            return;
        }
        (ui.draft.original.clone(), ui.draft.current.clone())
    };
    // Merge-on-write (Phase 7 audit M1): re-read the file and
    // apply only fields this draft changed, so a shell theme
    // toggle since the draft opened is not clobbered. A file
    // that cannot be re-read is never overwritten.
    let mut new_settings = draft_current.clone();
    let saved = match (&state.settings_path, state.settings_writable) {
        (Some(path), true) => {
            let disk = std::fs::metadata(path).and_then(|meta| {
                if meta.len() > 64 * 1024 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "settings.toml terlalu besar",
                    ));
                }
                std::fs::read_to_string(path)
            });
            match disk {
                Ok(text) => {
                    let parsed = parse_settings_toml(&text);
                    if !parsed.warnings.is_empty() && !bak_path(path).exists() {
                        let _ = std::fs::copy(path, bak_path(path));
                    }
                    let fields = changed_fields(&draft_original, &draft_current);
                    new_settings = merge_for_save(parsed.settings, &draft_current, &fields);
                    atomic_write(path, settings_to_toml(&new_settings).as_bytes(), true)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    atomic_write(path, settings_to_toml(&new_settings).as_bytes(), true)
                }
                Err(_) => false,
            }
        }
        _ => false,
    };
    if saved {
        if let AppData::Settings(ui) = &mut state.data {
            ui.draft.mark_saved();
            ui.notice = saved_text;
        }
        state.settings = new_settings;
        state.tokens = ThemeTokens::from_settings(&state.settings, state.os_dark);
        // Live apply: shell reloads settings.toml itself (audit M5);
        // claimed values are only a hint and must not be trusted.
        ipc_send(&Message::SettingsChanged {
            appearance: format!("{:?}", state.settings.appearance).to_lowercase(),
            locale: match state.settings.locale {
                Locale::Id => "id".to_string(),
                Locale::En => "en".to_string(),
            },
        });
        let title = wide(&title_text);
        // SAFETY: our window.
        unsafe {
            SetWindowTextW(hwnd(state.hwnd), title.as_ptr());
        }
    } else if let AppData::Settings(ui) = &mut state.data {
        ui.notice = match locale {
            Locale::Id => "File pengaturan tidak bisa ditulis".to_string(),
            Locale::En => "Settings file is not writable".to_string(),
        };
    }
}

fn handle_action(state: &mut AppState, action: UiAction) {
    let locale = state.locale();
    match action {
        UiAction::ConfirmNo => {
            state.confirm = None;
        }
        UiAction::ConfirmYes => {
            if let Some(confirm) = state.confirm.take() {
                confirm_action(state, &confirm.action, &confirm.payload);
            }
        }
        UiAction::SettingsField(id) => {
            let AppData::Settings(ui) = &mut state.data else {
                return;
            };
            let Some(desc) = descriptor(&id) else {
                return;
            };
            if !desc.supported {
                return;
            }
            match desc.kind {
                FieldKind::Toggle => {
                    if let Some(FieldValue::Bool(on)) = ui.draft.get(&id) {
                        let _ = ui.draft.set(&id, &FieldValue::Bool(!on));
                    }
                }
                FieldKind::Choice { options } => {
                    if let Some(FieldValue::Choice(idx)) = ui.draft.get(&id) {
                        let next = (idx + 1) % options.len().max(1);
                        let _ = ui.draft.set(&id, &FieldValue::Choice(next));
                    }
                }
                FieldKind::Text if id == "search_hotkey" => {
                    const PRESETS: [&str; 4] = [
                        "Ctrl+Alt+Space",
                        "Ctrl+Shift+Space",
                        "Win+Alt+Space",
                        "Ctrl+Alt+K",
                    ];
                    if let Some(FieldValue::Text(current)) = ui.draft.get(&id) {
                        let idx = PRESETS
                            .iter()
                            .position(|p| p.eq_ignore_ascii_case(&current))
                            .map(|i| (i + 1) % PRESETS.len())
                            .unwrap_or(0);
                        let _ = ui
                            .draft
                            .set(&id, &FieldValue::Text(PRESETS[idx].to_string()));
                    }
                }
                _ => {}
            }
            settings_apply(state);
        }
        UiAction::SettingsSlider(id, _) => {
            // Fraction computed from click position in click handler
            // via stored hit rect; see handle_click.
            let _ = id;
        }
        UiAction::Button(id) => match id.as_str() {
            "settings.reset" => {
                state.confirm = Some(ConfirmState {
                    message: state.t("settings.reset"),
                    action: "settings.reset".into(),
                    payload: String::new(),
                });
            }
            "settings.open_file" => {
                if let Some(path) = &state.settings_path {
                    shell_open(&path.to_string_lossy());
                }
            }
            "calc.clear_history" => {
                if let AppData::Calculator(ui) = &mut state.data {
                    ui.calc.clear_history();
                    let _ = save_calc_history(ui, locale);
                }
            }
            _ => {}
        },
        UiAction::CalcKey(key) => {
            if let AppData::Calculator(ui) = &mut state.data {
                calc_press(ui, key, locale);
            }
        }
        UiAction::CalcHistory(index) => {
            if let AppData::Calculator(ui) = &mut state.data {
                if let Some(entry) = ui.calc.history.get(index).cloned() {
                    ui.calc.display = entry.expression;
                }
            }
        }
        UiAction::ClockTab(index) => {
            if let AppData::Clock(ui) = &mut state.data {
                ui.tab = [
                    ClockTab::World,
                    ClockTab::Stopwatch,
                    ClockTab::Timer,
                    ClockTab::Alarm,
                ][index.min(3)];
            }
        }
        UiAction::ClockButton(id) => clock_button(state, &id),
        UiAction::AlarmToggle(index) => {
            if let AppData::Clock(ui) = &mut state.data {
                if let Some(alarm) = ui.alarms.get_mut(index) {
                    alarm.enabled = !alarm.enabled;
                }
                let _ = save_clock(ui, locale);
            }
        }
        UiAction::AlarmHour(index, delta) => {
            if let AppData::Clock(ui) = &mut state.data {
                if let Some(alarm) = ui.alarms.get_mut(index) {
                    alarm.hour = (alarm.hour as i32 + delta).rem_euclid(24) as u32;
                }
                let _ = save_clock(ui, locale);
            }
        }
        UiAction::AlarmMinute(index, delta) => {
            if let AppData::Clock(ui) = &mut state.data {
                if let Some(alarm) = ui.alarms.get_mut(index) {
                    let total =
                        (alarm.hour as i32 * 60 + alarm.minute as i32 + delta).rem_euclid(24 * 60);
                    alarm.hour = (total / 60) as u32;
                    alarm.minute = (total % 60) as u32;
                }
                let _ = save_clock(ui, locale);
            }
        }
        UiAction::AlarmMask(index) => {
            if let AppData::Clock(ui) = &mut state.data {
                if let Some(alarm) = ui.alarms.get_mut(index) {
                    alarm.weekday_mask = match alarm.weekday_mask {
                        MASK_ONCE => MASK_WEEKDAYS,
                        MASK_WEEKDAYS => MASK_WEEKEND,
                        MASK_WEEKEND => MASK_EVERY_DAY,
                        _ => MASK_ONCE,
                    };
                }
                let _ = save_clock(ui, locale);
            }
        }
        UiAction::AlarmDelete(index) => {
            if let AppData::Clock(ui) = &mut state.data {
                if index < ui.alarms.len() {
                    let removed = ui.alarms.remove(index);
                    ui.scheduler.forget(removed.id);
                }
                let _ = save_clock(ui, locale);
            }
        }
        UiAction::NoteSelect(id) => notes_select(state, &id),
        UiAction::NoteButton(id) => notes_button(state, &id),
        UiAction::MonitorSort(sort) => {
            if let AppData::Monitor(ui) = &mut state.data {
                if ui.sort == sort {
                    ui.ascending = !ui.ascending;
                } else {
                    ui.sort = sort;
                    ui.ascending = matches!(sort, ProcSort::Name | ProcSort::Pid | ProcSort::User);
                }
                sort_rows(&mut ui.rows, ui.sort, ui.ascending);
            }
        }
        UiAction::MonitorSelect(pid) => {
            if let AppData::Monitor(ui) = &mut state.data {
                ui.selected_pid = Some(pid);
            }
        }
        UiAction::MonitorButton(id) => monitor_button(state, &id),
        UiAction::TerminalButton(id) => {
            if id == "restart" {
                terminal_start(state);
            } else if id == "new" {
                terminal_new_tab(state);
            } else if let Some(index) = id
                .strip_prefix("tabclose:")
                .and_then(|n| n.parse::<usize>().ok())
            {
                terminal_close_tab(state, index);
            } else if let Some(index) = id
                .strip_prefix("tab:")
                .and_then(|n| n.parse::<usize>().ok())
            {
                if let AppData::Terminal(ui) = &mut state.data {
                    if index < ui.tabs.len() {
                        ui.active = index;
                    }
                }
            }
        }
    }
    invalidate();
}

fn confirm_action(state: &mut AppState, action: &str, payload: &str) {
    match action {
        "settings.reset" => {
            if let AppData::Settings(ui) = &mut state.data {
                ui.draft = SettingsDraft::new(Settings::default());
                // Draft original must differ so apply writes: mark by
                // resetting against current settings.
                let current = state.settings.clone();
                ui.draft = SettingsDraft::new(current);
                ui.draft.reset();
                // reset() restores original; instead force defaults:
                ui.draft.current = Settings::default();
            }
            settings_apply(state);
        }
        "notes.empty_trash" => {
            let edit_main = state.edit_main;
            let locale = state.locale();
            if let AppData::Notes(ui) = &mut state.data {
                // M10: only index entries whose files were actually
                // deleted are removed; a failed delete keeps the
                // note in the trash (it would otherwise resurrect as
                // an active note on next load) and is reported. The
                // .bak/.bak.1 copies go too, so "permanently deleted"
                // content does not linger on disk.
                let mut deleted: Vec<String> = Vec::new();
                let mut failures = 0usize;
                for id in empty_trash_ids(&ui.notes) {
                    let body_path = ui.dir.join(format!("{id}.md"));
                    let mut ok = true;
                    for path in [
                        body_path.clone(),
                        bak_path(&body_path),
                        bak1_path(&body_path),
                    ] {
                        match std::fs::remove_file(&path) {
                            Ok(()) => {}
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(_) => ok = false,
                        }
                    }
                    if ok {
                        deleted.push(id);
                    } else {
                        failures += 1;
                    }
                }
                for id in &deleted {
                    ui.bodies.remove(id);
                }
                ui.notes.retain(|n| !deleted.contains(&n.id));
                if failures > 0 {
                    ui.notice = "trash_failed".to_string();
                } else if ui.notice == "trash_failed" {
                    ui.notice.clear();
                }
                let _ = notes_save_index(ui);
                // Selection may have pointed at a deleted note;
                // re-select within the current view and refresh the
                // editor so a later autosave cannot recreate it.
                let selected_gone = ui.selected.as_ref().is_some_and(|id| deleted.contains(id));
                if selected_gone {
                    ui.selected = ui
                        .notes
                        .iter()
                        .find(|n| n.trashed == ui.show_trash)
                        .map(|n| n.id.clone());
                    notes_show_selected(edit_main, ui, locale);
                }
            }
        }
        "monitor.end" => {
            if let Ok(pid) = payload.parse::<u32>() {
                monitor_end_task(state, pid);
            }
        }
        "terminal.paste" => {
            terminal_paste(state, payload);
        }
        _ => {}
    }
}

fn calc_press(ui: &mut CalcUi, key: char, locale: Locale) {
    match key {
        '0'..='9' => ui.calc.press_digit(key as u8 - b'0'),
        ',' | '.' => ui.calc.press_decimal(),
        '+' | '−' | '-' | '×' | '*' | '÷' | '/' => ui.calc.press_operator(key),
        '(' => ui.calc.press_open_paren(),
        ')' => ui.calc.press_close_paren(),
        '%' => ui.calc.percent(),
        '±' => ui.calc.toggle_sign(),
        '=' => {
            let _ = ui.calc.press_equals();
            let _ = save_calc_history(ui, locale);
        }
        'C' => ui.calc.clear(),
        'E' => ui.calc.clear_entry(),
        '⌫' => ui.calc.backspace(),
        _ => {
            ui.calc.input_char(key);
        }
    }
}

fn clock_button(state: &mut AppState, id: &str) {
    let locale = state.locale();
    let AppData::Clock(ui) = &mut state.data else {
        return;
    };
    let now = mono_ms();
    match id {
        "sw.toggle" => match ui.stopwatch.state() {
            StopwatchState::Running => {
                ui.stopwatch.pause(now);
            }
            StopwatchState::Paused => {
                ui.stopwatch.resume(now);
            }
            StopwatchState::Idle => {
                ui.stopwatch.start(now);
            }
        },
        "sw.lap" => {
            ui.stopwatch.lap(now);
        }
        "sw.reset" => ui.stopwatch.reset(),
        "timer.toggle" => {
            if ui.countdown.is_running(now) {
                ui.countdown.pause(now);
            } else if ui.countdown.state_at(now) == CountdownState::Paused {
                ui.countdown.resume(now, now_wall_ms());
            } else {
                ui.countdown.start(now, now_wall_ms());
            }
            let _ = save_clock(ui, locale);
        }
        "timer.reset" => {
            ui.countdown.reset();
            let _ = save_clock(ui, locale);
        }
        "timer.plus" | "timer.minus" => {
            let delta: i64 = if id == "timer.plus" { 60_000 } else { -60_000 };
            let next = (ui.countdown.duration_ms() as i64 + delta).clamp(60_000, 24 * 3_600_000);
            ui.countdown.set_duration(next as u64);
            let _ = save_clock(ui, locale);
        }
        "alarm.add" => {
            // M8: UI cap = parse cap, so no alarm is silently
            // dropped on the next load.
            if ui.alarms.len() >= MAX_ALARMS {
                ui.notice = match locale {
                    Locale::Id => format!("Maksimal {MAX_ALARMS} alarm"),
                    Locale::En => format!("At most {MAX_ALARMS} alarms"),
                };
                return;
            }
            let id = ui.next_alarm_id;
            ui.next_alarm_id = ui.next_alarm_id.saturating_add(1);
            ui.alarms.push(Alarm::new(id, 7, 0, ""));
            let _ = save_clock(ui, locale);
        }
        _ => {
            if let Some(minutes) = id
                .strip_prefix("timer.preset.")
                .and_then(|m| m.parse::<u64>().ok())
            {
                ui.countdown.set_duration(minutes * 60_000);
                let _ = save_clock(ui, locale);
            }
        }
    }
}

/// Write the notes index; returns whether it was written (audit
/// H4). Failure sets the notice and `index_dirty` so a later tick
/// retries instead of silently losing pin/trash state.
fn notes_save_index(ui: &mut NotesUi) -> bool {
    let saved = atomic_write(
        &ui.dir.join("index.txt"),
        serialize_notes_index(&ui.notes).as_bytes(),
        true,
    );
    if saved {
        ui.index_dirty = false;
        if ui.notice == "index_failed" {
            ui.notice.clear();
        }
    } else {
        ui.index_dirty = true;
        ui.notice = "index_failed".to_string();
    }
    saved
}

/// Save the selected note's editor content. Returns true when there
/// is nothing unsaved left (written, or nothing to write), false
/// when the write failed and the caller must not navigate away.
///
/// Audit H1/H4 rules:
/// * An unreadable note is never written — the editor placeholder is
///   not its content.
/// * A body over [`NOTE_BODY_MAX_BYTES`] is refused, so the app
///   never writes a note it would refuse to read back.
/// * On write failure the autosave gate stays dirty (a later tick
///   or explicit save retries), `updated_ms` is not touched, and
///   the index is not written as if the body had saved.
fn notes_save_now(edit_main: isize, ui: &mut NotesUi) -> bool {
    let Some(id) = ui.selected.clone() else {
        ui.gate.mark_saved();
        return true;
    };
    if note_is_unreadable(ui, &id) {
        ui.gate.mark_saved();
        return true;
    }
    let body = edit_text(edit_main).replace("\r\n", "\n");
    if body.len() > NOTE_BODY_MAX_BYTES {
        ui.notice = "save_failed".to_string();
        ui.last_save_fail_ms = now_wall_ms();
        ui.gate.mark_dirty(now_wall_ms());
        return false;
    }
    ui.bodies.insert(id.clone(), NoteBody::Loaded(body.clone()));
    let saved = atomic_write(
        ui.dir.join(format!("{id}.md")).as_path(),
        body.as_bytes(),
        true,
    );
    if !saved {
        ui.notice = "save_failed".to_string();
        ui.last_save_fail_ms = now_wall_ms();
        // Gate stays dirty: should_save keeps firing, so the tick
        // (throttled) and any explicit save retry the write.
        if !ui.gate.is_dirty() {
            ui.gate.mark_dirty(now_wall_ms());
        }
        return false;
    }
    if ui.notice == "save_failed" {
        ui.notice.clear();
    }
    if let Some(note) = ui.notes.iter_mut().find(|n| n.id == id) {
        note.touch(now_wall_ms());
    }
    sort_notes(&mut ui.notes);
    let index_saved = notes_save_index(ui);
    ui.gate.mark_saved();
    // Body is safe on disk; an index failure is retried via
    // index_dirty and does not block navigation.
    let _ = index_saved;
    true
}

fn notes_select(state: &mut AppState, id: &str) {
    let edit_main = state.edit_main;
    let locale = state.locale();
    let AppData::Notes(ui) = &mut state.data else {
        return;
    };
    if ui.selected.as_deref() == Some(id) {
        return;
    }
    // Do not navigate away from unsaved edits that failed to write.
    if !notes_save_now(edit_main, ui) {
        return;
    }
    ui.selected = Some(id.to_string());
    notes_show_selected(edit_main, ui, locale);
}

fn notes_button(state: &mut AppState, id: &str) {
    let edit_main = state.edit_main;
    let locale = state.locale();
    if id == "empty_trash" {
        state.confirm = Some(ConfirmState {
            message: state.t("notes.empty_trash"),
            action: "notes.empty_trash".into(),
            payload: String::new(),
        });
        return;
    }
    let AppData::Notes(ui) = &mut state.data else {
        return;
    };
    match id {
        "new" => {
            if !notes_save_now(edit_main, ui) {
                return;
            }
            // M9: mint against every known id (index + bodies) and
            // create the file with CREATE_NEW, retrying on collision
            // instead of truncating an existing note.
            let mut taken: std::collections::HashSet<String> =
                ui.notes.iter().map(|n| n.id.clone()).collect();
            taken.extend(ui.bodies.keys().cloned());
            let mut created: Option<String> = None;
            for _ in 0..16 {
                let note_id = mint_note_id(now_wall_ms(), &mut ui.seq, &taken);
                let path = ui.dir.join(format!("{note_id}.md"));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(file) => {
                        let _ = file.sync_all();
                        created = Some(note_id);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        taken.insert(note_id);
                        continue;
                    }
                    Err(_) => break,
                }
            }
            let Some(note_id) = created else {
                ui.notice = "save_failed".to_string();
                return;
            };
            let meta = NoteMeta::new(note_id.clone(), now_wall_ms());
            ui.notes.insert(0, meta);
            ui.bodies
                .insert(note_id.clone(), NoteBody::Loaded(String::new()));
            ui.selected = Some(note_id);
            ui.show_trash = false;
            sort_notes(&mut ui.notes);
            let _ = notes_save_index(ui);
            notes_show_selected(edit_main, ui, locale);
            // SAFETY: focusing our editor.
            unsafe {
                SetFocus(hwnd(edit_main));
            }
        }
        "toggle_trash" => {
            if !notes_save_now(edit_main, ui) {
                return;
            }
            ui.show_trash = !ui.show_trash;
            ui.selected = ui
                .notes
                .iter()
                .find(|n| n.trashed == ui.show_trash)
                .map(|n| n.id.clone());
            notes_show_selected(edit_main, ui, locale);
        }
        "pin" => {
            if let Some(selected) = ui.selected.clone() {
                if let Some(note) = ui.notes.iter_mut().find(|n| n.id == selected) {
                    note.pinned = !note.pinned;
                }
                sort_notes(&mut ui.notes);
                let _ = notes_save_index(ui);
            }
        }
        "trash" => {
            if !notes_save_now(edit_main, ui) {
                return;
            }
            if let Some(selected) = ui.selected.clone() {
                if let Some(note) = ui.notes.iter_mut().find(|n| n.id == selected) {
                    // In trash view the button restores instead.
                    note.trashed = !ui.show_trash;
                }
                sort_notes(&mut ui.notes);
                let _ = notes_save_index(ui);
                ui.selected = ui
                    .notes
                    .iter()
                    .find(|n| n.trashed == ui.show_trash)
                    .map(|n| n.id.clone());
                notes_show_selected(edit_main, ui, locale);
            }
        }
        _ => {}
    }
}

fn filetime_ticks(ft: &windows_sys::Win32::Foundation::FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn filetime_ms(ft: &windows_sys::Win32::Foundation::FILETIME) -> u64 {
    filetime_ticks(ft) / 10_000
}

/// Resolve a process owner account (`DOMAIN\name`, `SYSTEM`, or the
/// raw SID when the account no longer exists). Empty when access is
/// denied — never fabricated. Results are cached per process
/// instance (pid + creation ticks) and per SID, so the per-second
/// refresh does not repeat account lookups.
fn resolve_process_user(
    process: HANDLE,
    pid: u32,
    creation_time_ticks: u64,
    user_cache: &mut HashMap<(u32, u64), String>,
    sid_cache: &mut HashMap<String, String>,
) -> String {
    if creation_time_ticks != 0 {
        if let Some(cached) = user_cache.get(&(pid, creation_time_ticks)) {
            return cached.clone();
        }
    }
    let resolved = process_owner_sid_string(process)
        .map(|sid| {
            if let Some(cached) = sid_cache.get(&sid) {
                return cached.clone();
            }
            let name = lookup_account_name(&sid).unwrap_or_else(|| sid.clone());
            if sid_cache.len() >= 512 {
                sid_cache.clear();
            }
            sid_cache.insert(sid, name.clone());
            name
        })
        .unwrap_or_default();
    if creation_time_ticks != 0 {
        if user_cache.len() >= 8192 {
            user_cache.clear();
        }
        user_cache.insert((pid, creation_time_ticks), resolved.clone());
    }
    resolved
}

fn process_owner_sid_string(process: HANDLE) -> Option<String> {
    // SAFETY: token handle is closed on every path; the SID pointer
    // borrows the token-information buffer that outlives its use.
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 || token.is_null() {
            return None;
        }
        let mut needed: u32 = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        if needed == 0 || needed > 4096 {
            CloseHandle(token);
            return None;
        }
        let mut buffer = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut c_void,
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 || (needed as usize) < std::mem::size_of::<TOKEN_USER>() {
            return None;
        }
        let token_user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let sid = token_user.User.Sid;
        if sid.is_null() {
            return None;
        }
        let mut sid_text: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut sid_text) == 0 || sid_text.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < 256 && *sid_text.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(sid_text, len));
        LocalFree(sid_text as *mut c_void);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

fn lookup_account_name(sid_string: &str) -> Option<String> {
    // Re-resolve through the SID string is not possible without
    // converting back; instead this helper is only called with a
    // SID string and uses ConvertStringSidToSidW via the shell of
    // LookupAccountSidW on the parsed SID.
    let sid = string_to_sid(sid_string)?;
    // SAFETY: sid buffer outlives the lookup; name/domain buffers
    // are bounded and length-checked by the API contract.
    unsafe {
        let mut name = vec![0u16; 256];
        let mut name_len = name.len() as u32;
        let mut domain = vec![0u16; 256];
        let mut domain_len = domain.len() as u32;
        let mut use_kind: SID_NAME_USE = 0;
        let ok = LookupAccountSidW(
            ptr::null(),
            sid.as_ptr() as *mut c_void,
            name.as_mut_ptr(),
            &mut name_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut use_kind,
        );
        if ok == 0 {
            return None;
        }
        let name = String::from_utf16_lossy(&name[..(name_len as usize).min(name.len())]);
        let domain = String::from_utf16_lossy(&domain[..(domain_len as usize).min(domain.len())]);
        if name.is_empty() {
            return None;
        }
        if domain.is_empty()
            || domain == "."
            || domain.eq_ignore_ascii_case("NT AUTHORITY") && name.eq_ignore_ascii_case("SYSTEM")
        {
            Some(name)
        } else {
            Some(format!("{domain}\\{name}"))
        }
    }
}

/// Parse a textual SID (`S-1-5-...`) into its binary form without
/// extra APIs: revision, authority, and sub-authorities, all
/// bounds-checked. Returns None on any malformed input.
fn string_to_sid(text: &str) -> Option<Vec<u8>> {
    let mut parts = text.split('-');
    if parts.next()? != "S" {
        return None;
    }
    let revision: u8 = parts.next()?.parse().ok()?;
    let authority: u64 = parts.next()?.parse().ok()?;
    if authority > 0xffff_ffff_ffff {
        return None;
    }
    let subs: Vec<u32> = parts
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if subs.len() > 15 {
        return None;
    }
    let mut sid = Vec::with_capacity(8 + subs.len() * 4);
    sid.push(revision);
    sid.push(subs.len() as u8);
    sid.extend_from_slice(&authority.to_be_bytes()[2..]);
    for sub in subs {
        sid.extend_from_slice(&sub.to_le_bytes());
    }
    Some(sid)
}

fn sample_processes(
    user_cache: &mut HashMap<(u32, u64), String>,
    sid_cache: &mut HashMap<String, String>,
) -> Vec<ProcSample> {
    let mut samples = Vec::new();
    // SAFETY: snapshot handle checked and closed; entries bounded.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot as isize == INVALID_HANDLE_VALUE {
            return samples;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 && samples.len() < 4096 {
            let pid = entry.th32ProcessID;
            let name = {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                String::from_utf16_lossy(&entry.szExeFile[..end])
            };
            let mut cpu_time_ms = 0u64;
            let mut creation_time_ticks = 0u64;
            let mut working_set = 0u64;
            let mut handles = 0u32;
            let mut user_name = if pid == 0 || pid == 4 {
                "SYSTEM".to_string()
            } else {
                String::new()
            };
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !handle.is_null() {
                let mut creation = std::mem::zeroed();
                let mut exit = std::mem::zeroed();
                let mut kernel = std::mem::zeroed();
                let mut user = std::mem::zeroed();
                if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                    cpu_time_ms = filetime_ms(&kernel) + filetime_ms(&user);
                    creation_time_ticks = filetime_ticks(&creation);
                }
                let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                if GetProcessMemoryInfo(
                    handle,
                    &mut counters,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                ) != 0
                {
                    working_set = counters.WorkingSetSize as u64;
                }
                GetProcessHandleCount(handle, &mut handles);
                if user_name.is_empty() {
                    user_name = resolve_process_user(
                        handle,
                        pid,
                        creation_time_ticks,
                        user_cache,
                        sid_cache,
                    );
                }
                CloseHandle(handle);
            }
            samples.push(ProcSample {
                pid,
                name,
                cpu_time_ms,
                working_set_bytes: working_set,
                threads: entry.cntThreads,
                handles,
                user: user_name,
                creation_time_ticks,
            });
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    samples
}

fn system_times() -> (u64, u64) {
    // SAFETY: plain out structs.
    unsafe {
        let mut idle = std::mem::zeroed();
        let mut kernel = std::mem::zeroed();
        let mut user = std::mem::zeroed();
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
            return (0, 0);
        }
        (
            filetime_ms(&idle),
            filetime_ms(&kernel) + filetime_ms(&user),
        )
    }
}

fn logical_cpus() -> u32 {
    // SAFETY: plain out struct.
    unsafe {
        let mut info: SYSTEM_INFO = std::mem::zeroed();
        GetSystemInfo(&mut info);
        info.dwNumberOfProcessors.max(1)
    }
}

fn monitor_sample(state: &mut AppState, force: bool) {
    let AppData::Monitor(ui) = &mut state.data else {
        return;
    };
    if !force && ui.last_sample.elapsed() < Duration::from_millis(1000) {
        return;
    }
    let wall_ms = ui.last_sample.elapsed().as_millis() as u64;
    ui.last_sample = Instant::now();
    let curr = sample_processes(&mut ui.user_cache, &mut ui.sid_cache);
    // Prune owner cache to live process instances.
    let live: std::collections::HashSet<(u32, u64)> = curr
        .iter()
        .map(|sample| (sample.pid, sample.creation_time_ticks))
        .collect();
    ui.user_cache.retain(|key, _| live.contains(key));
    let (idle, total) = system_times();
    let cpu = system_cpu_percent(ui.prev_idle, ui.prev_total, idle, total);
    ui.prev_idle = idle;
    ui.prev_total = total;
    let mut rows = compute_rows(&ui.prev, &curr, wall_ms, logical_cpus());
    sort_rows(&mut rows, ui.sort, ui.ascending);
    ui.prev = curr;
    ui.rows = rows;
    let (mem_total, mem_used) = {
        // SAFETY: plain out struct.
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) != 0 {
                (
                    status.ullTotalPhys,
                    status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
                )
            } else {
                (0, 0)
            }
        }
    };
    ui.summary = summarize_system(&ui.rows, cpu, mem_total, mem_used);
}

fn monitor_button(state: &mut AppState, id: &str) {
    match id {
        "refresh" => monitor_sample(state, true),
        "end" => {
            let AppData::Monitor(ui) = &state.data else {
                return;
            };
            let Some(pid) = ui.selected_pid else {
                return;
            };
            let Some(row) = ui.rows.iter().find(|r| r.pid == pid) else {
                return;
            };
            // H2: explorer.exe and all zylunara*.exe are protected
            // by name/path in core — no guessed shell PID.
            let install = install_dir();
            if row_protected_reason(row, std::process::id(), install.as_deref()).is_some() {
                return;
            }
            let message = state
                .t("monitor.confirm_end")
                .replace("{name}", &row.name)
                .replace("{pid}", &pid.to_string());
            state.confirm = Some(ConfirmState {
                message,
                action: "monitor.end".into(),
                payload: pid.to_string(),
            });
        }
        _ => {}
    }
}

/// Creation-time ticks of an open process handle, 0 when unreadable.
fn process_creation_ticks(handle: HANDLE) -> u64 {
    // SAFETY: plain out structs; handle is the caller's.
    unsafe {
        let mut creation = std::mem::zeroed();
        let mut exit = std::mem::zeroed();
        let mut kernel = std::mem::zeroed();
        let mut user = std::mem::zeroed();
        if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) == 0 {
            return 0;
        }
        filetime_ticks(&creation)
    }
}

fn monitor_end_task(state: &mut AppState, pid: u32) {
    let locale = state.locale();
    // The confirmed row: name + creation time identify the process
    // instance the user agreed to end.
    let expected = match &state.data {
        AppData::Monitor(ui) => ui
            .rows
            .iter()
            .find(|r| r.pid == pid)
            .map(|r| (r.name.clone(), r.creation_time_ticks)),
        _ => None,
    };
    let Some((expected_name, expected_creation)) = expected else {
        return;
    };
    let install = install_dir();
    // M3: open the handle FIRST, then verify image path + creation
    // time from that same handle, then terminate that handle. A PID
    // reused since the snapshot (even by a protected process) fails
    // the identity check instead of being killed.
    // SAFETY: handle checked and closed on every path;
    // TerminateProcess is the documented end-task primitive (the
    // unsaved-data loss was confirmed by the user in the dialog).
    let outcome = unsafe {
        let handle = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            MonitorKill::Denied
        } else {
            let image_path = process_image_path_from_handle(handle);
            let creation = process_creation_ticks(handle);
            let outcome = match image_path {
                None => MonitorKill::Denied,
                Some(path) => {
                    let path_text = path.to_string_lossy().into_owned();
                    if !kill_identity_matches(
                        &expected_name,
                        expected_creation,
                        &path_text,
                        creation,
                    ) {
                        MonitorKill::Changed
                    } else if is_protected_for(
                        &path_text,
                        pid,
                        std::process::id(),
                        install.as_deref(),
                    ) {
                        MonitorKill::Protected
                    } else if TerminateProcess(handle, 1) != 0 {
                        MonitorKill::Ended
                    } else {
                        MonitorKill::Denied
                    }
                }
            };
            CloseHandle(handle);
            outcome
        }
    };
    if let AppData::Monitor(ui) = &mut state.data {
        ui.notice = match (outcome, locale) {
            (MonitorKill::Ended, Locale::Id) => {
                format!("{expected_name} (PID {pid}) diakhiri")
            }
            (MonitorKill::Ended, Locale::En) => {
                format!("{expected_name} (PID {pid}) ended")
            }
            (MonitorKill::Protected, Locale::Id) => {
                format!("Dilindungi: {expected_name} tidak bisa diakhiri")
            }
            (MonitorKill::Protected, Locale::En) => {
                format!("Protected: {expected_name} cannot be ended")
            }
            (MonitorKill::Changed, Locale::Id) => {
                "Proses berubah sejak dipilih; tidak diakhiri".to_string()
            }
            (MonitorKill::Changed, Locale::En) => {
                "Process changed since it was selected; not ended".to_string()
            }
            (MonitorKill::Denied, Locale::Id) => {
                "Tidak bisa mengakhiri proses itu (akses ditolak)".to_string()
            }
            (MonitorKill::Denied, Locale::En) => {
                "Could not end that process (access denied)".to_string()
            }
        };
    }
    monitor_sample(state, true);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonitorKill {
    Ended,
    Protected,
    Changed,
    Denied,
}

fn terminal_dimensions(state: &AppState) -> (usize, usize) {
    let cols = (((state.width - 24.0) / 8.4).floor() as usize).clamp(20, 300);
    let rows = (((state.height - HEADER_H - 48.0) / 17.0).floor() as usize).clamp(5, 120);
    (cols, rows)
}

fn terminal_start(state: &mut AppState) {
    let (cols, rows) = terminal_dimensions(state);
    let AppData::Terminal(ui) = &mut state.data else {
        return;
    };
    terminal_stop(ui);
    ui.grid = TermGrid::new(cols, rows);
    ui.exited = false;
    ui.scroll_offset = 0;

    // ConPTY pipes: input (we write -> shell reads), output (shell
    // writes -> we read).
    let mut input_read: HANDLE = ptr::null_mut();
    let mut input_write: HANDLE = ptr::null_mut();
    let mut output_read: HANDLE = ptr::null_mut();
    let mut output_write: HANDLE = ptr::null_mut();
    // SAFETY: standard pipe creation; handles checked.
    let pipes_ok = unsafe {
        CreatePipe(&mut input_read, &mut input_write, ptr::null(), 0) != 0
            && CreatePipe(&mut output_read, &mut output_write, ptr::null(), 0) != 0
    };
    if !pipes_ok {
        ui.exited = true;
        return;
    }
    let size = COORD {
        X: cols as i16,
        Y: rows as i16,
    };
    let mut hpc: HPCON = 0;
    // SAFETY: ConPTY creation with our pipe ends.
    let hr = unsafe { CreatePseudoConsole(size, input_read, output_write, 0, &mut hpc) };
    // SAFETY: ConPTY duplicated what it needs; our copies close.
    unsafe {
        CloseHandle(input_read);
        CloseHandle(output_write);
    }
    if hr < 0 {
        // SAFETY: closing remaining pipe ends.
        unsafe {
            CloseHandle(input_write);
            CloseHandle(output_read);
        }
        ui.exited = true;
        return;
    }

    // Attribute list carrying the pseudoconsole.
    let mut attr_size: usize = 0;
    // SAFETY: size query first, then allocation.
    unsafe {
        InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let mut attr_buf = vec![0u8; attr_size.max(8)];
    let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: buffer sized by the query above.
    let attr_ok = unsafe {
        InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) != 0
            && UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                std::mem::size_of::<HPCON>(),
                ptr::null_mut(),
                ptr::null(),
            ) != 0
    };
    if !attr_ok {
        // SAFETY: cleanup of what we created.
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
            ClosePseudoConsole(hpc);
            CloseHandle(input_write);
            CloseHandle(output_read);
        }
        ui.exited = true;
        return;
    }

    let windows_dir = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let powershell = windows_dir.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let cmd = windows_dir.join(r"System32\cmd.exe");
    let (exe, name) = if powershell.is_file() {
        (powershell, "PowerShell")
    } else {
        (cmd, "cmd")
    };
    ui.shell_name = name.to_string();
    let mut command_line = wide(&format!("\"{}\"", exe.to_string_lossy()));
    let cwd = std::env::var_os("USERPROFILE")
        .map(|p| wide(&PathBuf::from(p).to_string_lossy()))
        .unwrap_or_default();
    // SAFETY: STARTUPINFOEXW zeroed then filled; buffers outlive call.
    let (created, process) = unsafe {
        let mut startup: STARTUPINFOEXW = std::mem::zeroed();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attr_list;
        let mut info: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            ptr::null(),
            command_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            ptr::null(),
            if cwd.is_empty() {
                ptr::null()
            } else {
                cwd.as_ptr()
            },
            &startup.StartupInfo,
            &mut info,
        );
        if ok != 0 {
            CloseHandle(info.hThread);
            (true, info.hProcess)
        } else {
            (false, ptr::null_mut())
        }
    };
    // SAFETY: attribute list no longer needed after creation.
    unsafe {
        DeleteProcThreadAttributeList(attr_list);
    }
    if !created {
        // SAFETY: cleanup.
        unsafe {
            ClosePseudoConsole(hpc);
            CloseHandle(input_write);
            CloseHandle(output_read);
        }
        ui.exited = true;
        return;
    }
    ui.hpc = hpc;
    ui.process = process;
    // M5: put the shell (and everything it spawns) in a
    // kill-on-close job. Failure is non-fatal: terminal_stop
    // still terminates the shell itself.
    // SAFETY: anonymous job; limit struct zeroed then flagged.
    ui.job = unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        if !job.is_null() {
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if set == 0 || AssignProcessToJobObject(job, process) == 0 {
                CloseHandle(job);
                ptr::null_mut()
            } else {
                job
            }
        } else {
            job
        }
    };
    // SAFETY: pipe write end owned by us now.
    ui.input = Some(unsafe { std::fs::File::from_raw_handle(input_write) });
    let (tx, rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) = std::sync::mpsc::sync_channel(64);
    ui.rx = Some(rx);
    let output_read_raw = output_read as isize;
    std::thread::spawn(move || {
        // SAFETY: pipe read end owned by this thread.
        let mut file = unsafe { std::fs::File::from_raw_handle(output_read_raw as HANDLE) };
        let mut buf = vec![0u8; 8192];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn terminal_stop(ui: &mut TerminalSession) {
    ui.input = None;
    ui.rx = None;
    ui.pending.clear();
    if !ui.process.is_null() {
        // SAFETY: our child process handle.
        unsafe {
            let mut code: u32 = 0;
            if GetExitCodeProcess(ui.process, &mut code) != 0 && code == 259 {
                TerminateProcess(ui.process, 0);
                WaitForSingleObject(ui.process, 500);
            }
            CloseHandle(ui.process);
        }
        ui.process = ptr::null_mut();
    }
    if !ui.job.is_null() {
        // SAFETY: closing the kill-on-close job ends any
        // background children the shell left behind (M5).
        unsafe {
            CloseHandle(ui.job);
        }
        ui.job = ptr::null_mut();
    }
    if ui.hpc != 0 {
        // SAFETY: pseudoconsole we created.
        unsafe {
            ClosePseudoConsole(ui.hpc);
        }
        ui.hpc = 0;
    }
}

fn terminal_new_tab(state: &mut AppState) {
    let can_add = if let AppData::Terminal(ui) = &state.data {
        ui.tabs.len() < MAX_TERMINAL_TABS
    } else {
        false
    };
    if !can_add {
        return;
    }
    if let AppData::Terminal(ui) = &mut state.data {
        ui.tabs.push(TerminalSession::new());
        ui.active = ui.tabs.len() - 1;
    }
    terminal_start(state);
}

fn terminal_close_tab(state: &mut AppState, index: usize) {
    let mut restart_fresh = false;
    if let AppData::Terminal(ui) = &mut state.data {
        if index >= ui.tabs.len() {
            return;
        }
        let mut tab = ui.tabs.remove(index);
        terminal_stop(&mut tab);
        if ui.tabs.is_empty() {
            ui.tabs.push(TerminalSession::new());
            ui.active = 0;
            restart_fresh = true;
        } else if ui.active >= ui.tabs.len() {
            ui.active = ui.tabs.len() - 1;
        } else if index < ui.active {
            ui.active -= 1;
        }
    }
    if restart_fresh {
        terminal_start(state);
    }
}

fn terminal_send(state: &mut AppState, bytes: &[u8]) {
    if let AppData::Terminal(ui) = &mut state.data {
        ui.scroll_offset = 0;
        if let Some(input) = ui.input.as_mut() {
            let _ = input.write_all(bytes);
            let _ = input.flush();
        }
    }
}

/// Paste already-confirmed (or confirmation-free) clipboard text.
/// Core caps the size and sanitizes control bytes for non-bracketed
/// paste (audit H3/M4); the confirmation decision itself is made by
/// the caller via `assess_paste`.
fn terminal_paste(state: &mut AppState, text: &str) {
    let bytes = if let AppData::Terminal(ui) = &state.data {
        ui.grid.paste_bytes(text)
    } else {
        Vec::new()
    };
    if !bytes.is_empty() {
        terminal_send(state, &bytes);
    }
}

/// Max PTY output fed to the grid per UI tick (audit M4), so a
/// flooding shell cannot freeze the UI; the rest stays queued in
/// the bounded channel / pending buffer for the next tick.
const TERMINAL_POLL_BUDGET: usize = 256 * 1024;

fn terminal_poll(state: &mut AppState) -> bool {
    let AppData::Terminal(ui) = &mut state.data else {
        return false;
    };
    let active = ui.active_index();
    let mut changed = false;
    for (index, tab) in ui.tabs.iter_mut().enumerate() {
        if terminal_poll_session(tab) && index == active {
            changed = true;
        }
    }
    changed
}

fn terminal_poll_session(ui: &mut TerminalSession) -> bool {
    let mut changed = false;
    let mut budget = TERMINAL_POLL_BUDGET;
    // Leftover from a chunk that straddled the previous budget.
    if !ui.pending.is_empty() {
        let take = ui.pending.len().min(budget);
        let chunk: Vec<u8> = ui.pending.drain(..take).collect();
        ui.grid.feed(&chunk);
        budget -= take;
        changed = true;
    }
    if budget > 0 {
        if let Some(rx) = &ui.rx {
            while budget > 0 {
                match rx.try_recv() {
                    Ok(chunk) => {
                        if chunk.len() <= budget {
                            budget -= chunk.len();
                            ui.grid.feed(&chunk);
                        } else {
                            ui.grid.feed(&chunk[..budget]);
                            ui.pending.extend_from_slice(&chunk[budget..]);
                            budget = 0;
                        }
                        changed = true;
                    }
                    Err(_) => break,
                }
            }
        }
    }
    if ui.grid.take_bell() {
        beep();
    }
    if !ui.exited && !ui.process.is_null() {
        // SAFETY: our child handle; 0 timeout poll.
        let wait = unsafe { WaitForSingleObject(ui.process, 0) };
        if wait == 0 {
            ui.exited = true;
            changed = true;
        }
    }
    changed
}

/// Map a logical point to a terminal cell, or None outside the grid.
fn terminal_cell_at(state: &AppState, x: f32, y: f32) -> Option<(usize, usize)> {
    let AppData::Terminal(ui) = &state.data else {
        return None;
    };
    let top = HEADER_H + 40.0;
    if x < 12.0 || y < top {
        return None;
    }
    let col = ((x - 12.0) / 8.4).floor() as usize;
    let row = ((y - top) / 17.0).floor() as usize;
    if col < ui.grid.cols && row < ui.grid.rows {
        Some((col, row))
    } else {
        None
    }
}

/// Forward a mouse event to the PTY when the program enabled mouse
/// reporting. Returns true when consumed (host selection/scroll
/// behaviour is then skipped). Shift always bypasses reporting so
/// the user can still select/scroll locally, like xterm.
fn terminal_mouse(
    state: &mut AppState,
    button: MouseButton,
    action: MouseAction,
    x: f32,
    y: f32,
) -> bool {
    if key_down(VK_SHIFT) {
        return false;
    }
    let Some((col, row)) = terminal_cell_at(state, x, y) else {
        return false;
    };
    let bytes = if let AppData::Terminal(ui) = &mut state.data {
        if !ui.grid.mouse_reporting_enabled() {
            return false;
        }
        if matches!(action, MouseAction::Drag | MouseAction::Motion)
            && ui.last_mouse_cell == Some((col, row))
        {
            return true; // coalesce motion within one cell
        }
        ui.last_mouse_cell = Some((col, row));
        ui.grid.encode_mouse(MouseEvent {
            button,
            action,
            x: col,
            y: row,
            shift: false,
            alt: key_down(VK_MENU),
            ctrl: key_down(VK_CONTROL),
        })
    } else {
        None
    };
    match bytes {
        Some(bytes) => {
            terminal_send(state, &bytes);
            true
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// Window procedure + input
// ---------------------------------------------------------------------------

fn key_down(vk: u16) -> bool {
    // SAFETY: plain key state query.
    unsafe { GetKeyState(vk as i32) < 0 }
}

fn handle_menu_action(state: &mut AppState, action_id: &str) {
    use zylunara_core::app::*;
    match action_id {
        ACTION_APP_CLOSE | ACTION_APP_QUIT => {
            // SAFETY: closing our window.
            unsafe {
                DestroyWindow(hwnd(state.hwnd));
            }
        }
        ACTION_APP_ABOUT => {
            state.confirm = Some(ConfirmState {
                message: format!(
                    "Zylunara — {}\n{}",
                    state.app.label(state.locale()),
                    i18n::t(state.locale(), "about.line2")
                ),
                action: "about".into(),
                payload: String::new(),
            });
        }
        ACTION_SETTINGS_RESET => handle_action(state, UiAction::Button("settings.reset".into())),
        ACTION_SETTINGS_SEARCH => {}
        ACTION_NOTES_NEW => notes_button(state, "new"),
        ACTION_NOTES_SAVE => {
            let edit_main = state.edit_main;
            if let AppData::Notes(ui) = &mut state.data {
                let _ = notes_save_now(edit_main, ui);
            }
        }
        ACTION_NOTES_OPEN => {}
        ACTION_CALCULATOR_CLEAR => {
            if let AppData::Calculator(ui) = &mut state.data {
                ui.calc.clear();
            }
        }
        ACTION_CALCULATOR_COPY_RESULT => {
            if let AppData::Calculator(ui) = &state.data {
                let text = ui
                    .calc
                    .history
                    .last()
                    .map(|e| zylunara_core::calc::format_number(e.result, state.locale()))
                    .unwrap_or_else(|| ui.calc.display.clone());
                clipboard_set_text(&text);
            }
        }
        ACTION_CLOCK_WORLD => {
            if let AppData::Clock(ui) = &mut state.data {
                ui.tab = ClockTab::World;
            }
        }
        ACTION_CLOCK_STOPWATCH => {
            if let AppData::Clock(ui) = &mut state.data {
                ui.tab = ClockTab::Stopwatch;
            }
        }
        ACTION_CLOCK_TIMER => {
            if let AppData::Clock(ui) = &mut state.data {
                ui.tab = ClockTab::Timer;
            }
        }
        ACTION_TERMINAL_NEW_TAB => terminal_new_tab(state),
        ACTION_TERMINAL_CLEAR => {
            if let AppData::Terminal(ui) = &mut state.data {
                ui.grid.clear();
            }
            terminal_send(state, &[0x0C]);
        }
        ACTION_TERMINAL_COPY => {
            if let AppData::Terminal(ui) = &state.data {
                clipboard_set_text(&ui.grid.lines().join("\n"));
            }
        }
        ACTION_MONITOR_REFRESH => monitor_sample(state, true),
        ACTION_MONITOR_SORT_CPU => handle_action(state, UiAction::MonitorSort(ProcSort::Cpu)),
        ACTION_MONITOR_SORT_MEMORY => handle_action(state, UiAction::MonitorSort(ProcSort::Memory)),
        _ => {}
    }
    invalidate();
}

fn reload_settings(state: &mut AppState) {
    let (settings, path, writable) = load_settings();
    // Audit M1: a failed re-read must not replace live settings
    // with defaults, and a dirty draft keeps the user's edits.
    if writable || state.settings_path.is_none() {
        state.settings = settings;
    }
    state.settings_path = path;
    state.settings_writable = writable;
    state.os_dark = os_prefers_dark();
    state.tokens = ThemeTokens::from_settings(&state.settings, state.os_dark);
    if let AppData::Settings(ui) = &mut state.data {
        if !ui.draft.is_dirty() {
            ui.draft = SettingsDraft::new(state.settings.clone());
        }
    }
    if let AppData::Calculator(ui) = &mut state.data {
        ui.calc.set_locale(state.settings.locale);
    }
    let title = wide(&state.app.label(state.locale()));
    // SAFETY: our window.
    unsafe {
        SetWindowTextW(hwnd(state.hwnd), title.as_ptr());
    }
    invalidate();
}

fn on_tick(state: &mut AppState) {
    state.tick += 1;
    match state.app.argv {
        "jam" => {
            let mut changed = false;
            let locale = state.locale();
            let timer_done = state.t("clock.timer_done");
            let alarm_text = state.t("clock.alarm");
            if let AppData::Clock(ui) = &mut state.data {
                if ui.countdown.update(mono_ms()) {
                    ui.notice = timer_done.clone();
                    beep();
                    let _ = save_clock(ui, locale);
                    changed = true;
                }
                if state.tick % 5 == 0 {
                    let local = broken_down(false);
                    let fired = ui.scheduler.poll_with_grace(
                        &mut ui.alarms,
                        weekday_mon0_from_win32(local.weekday),
                        minutes_of_day(&local),
                        day_stamp(&local),
                        2,
                    );
                    if !fired.is_empty() {
                        ui.notice = format!("{} ⏰", alarm_text);
                        beep();
                        // Persists last-fired stamps + one-time
                        // alarm disabling; on failure save_failed
                        // keeps the retry below armed (H4/M8).
                        let _ = save_clock(ui, locale);
                        changed = true;
                    }
                }
                // H4: retry a failed save about once a second.
                if ui.save_failed && state.tick % 10 == 0 {
                    let _ = save_clock(ui, locale);
                    changed = true;
                }
                if ui.stopwatch.is_running()
                    || ui.countdown.is_running(mono_ms())
                    || ui.tab == ClockTab::World && state.tick % 10 == 0
                {
                    changed = true;
                }
            }
            if changed {
                invalidate();
            }
        }
        "catatan" => {
            let edit_main = state.edit_main;
            if let AppData::Notes(ui) = &mut state.data {
                let now = now_wall_ms();
                // H4: the gate stays dirty after a failed save, so
                // should_save keeps firing; throttle the retry to
                // about once a second instead of every 100 ms tick.
                let retry_due = now.saturating_sub(ui.last_save_fail_ms) >= 1_000;
                if ui.gate.should_save(now, 700) && retry_due {
                    let _ = notes_save_now(edit_main, ui);
                    invalidate();
                } else if ui.index_dirty && state.tick % 10 == 0 {
                    let _ = notes_save_index(ui);
                    invalidate();
                }
            }
        }
        "kalkulator" => {
            let locale = state.locale();
            if let AppData::Calculator(ui) = &mut state.data {
                if ui.history_save_failed && state.tick % 10 == 0 {
                    let _ = save_calc_history(ui, locale);
                    invalidate();
                }
            }
        }
        "monitor" => {
            if state.tick % 10 == 0 {
                monitor_sample(state, false);
                invalidate();
            }
        }
        "terminal" => {
            let changed = terminal_poll(state);
            if changed {
                invalidate();
            }
        }
        _ => {}
    }
}

fn handle_click(state: &mut AppState, x: f32, y: f32) {
    if state.confirm.is_some() {
        for hit in state.hits.clone() {
            if hit.rect.contains(x, y)
                && matches!(hit.action, UiAction::ConfirmYes | UiAction::ConfirmNo)
            {
                handle_action(state, hit.action);
                return;
            }
        }
        return;
    }
    for hit in state.hits.clone() {
        if hit.rect.contains(x, y) {
            if let UiAction::SettingsSlider(id, _) = &hit.action {
                let frac = ((x - hit.rect.x) / hit.rect.width.max(1.0)).clamp(0.0, 1.0);
                if let Some(desc) = descriptor(id) {
                    if let FieldKind::Slider {
                        min,
                        max,
                        step,
                        integer,
                    } = desc.kind
                    {
                        let raw = min + frac * (max - min);
                        let stepped = if step > 0.0 {
                            (raw / step).round() * step
                        } else {
                            raw
                        };
                        if let AppData::Settings(ui) = &mut state.data {
                            let value = if integer {
                                FieldValue::Int(stepped.round().max(0.0) as u32)
                            } else {
                                FieldValue::Float(stepped)
                            };
                            let _ = ui.draft.set(id, &value);
                        }
                        settings_apply(state);
                    }
                }
                invalidate();
                return;
            }
            handle_action(state, hit.action);
            return;
        }
    }
}

fn handle_key(state: &mut AppState, vk: u16) {
    let ctrl = key_down(VK_CONTROL);
    let shift = key_down(VK_SHIFT);
    let alt = key_down(VK_MENU);
    match state.app.argv {
        "kalkulator" => {
            let locale = state.locale();
            if let AppData::Calculator(ui) = &mut state.data {
                match vk {
                    x if x == VK_RETURN => calc_press(ui, '=', locale),
                    x if x == VK_BACK => ui.calc.backspace(),
                    x if x == VK_ESCAPE => ui.calc.clear(),
                    _ => {}
                }
                if ctrl && vk == b'C' as u16 {
                    let text = ui
                        .calc
                        .history
                        .last()
                        .map(|e| zylunara_core::calc::format_number(e.result, locale))
                        .unwrap_or_else(|| ui.calc.display.clone());
                    clipboard_set_text(&text);
                }
            }
            invalidate();
        }
        "catatan" => {
            if ctrl && vk == b'N' as u16 {
                notes_button(state, "new");
            } else if ctrl && vk == b'F' as u16 {
                // SAFETY: focusing our search box.
                unsafe {
                    SetFocus(hwnd(state.edit_search));
                }
            } else if ctrl && vk == b'S' as u16 {
                let edit_main = state.edit_main;
                if let AppData::Notes(ui) = &mut state.data {
                    let _ = notes_save_now(edit_main, ui);
                }
            }
            invalidate();
        }
        "monitor" => {
            if vk == VK_F5 {
                monitor_sample(state, true);
            } else if vk == VK_DELETE {
                monitor_button(state, "end");
            }
            invalidate();
        }
        "terminal" => {
            if ctrl && shift && vk == b'T' as u16 {
                terminal_new_tab(state);
                invalidate();
                return;
            }
            if ctrl && shift && vk == b'W' as u16 {
                let index = if let AppData::Terminal(ui) = &state.data {
                    ui.active_index()
                } else {
                    0
                };
                terminal_close_tab(state, index);
                invalidate();
                return;
            }
            if ctrl && vk == VK_TAB {
                if let AppData::Terminal(ui) = &mut state.data {
                    let len = ui.tabs.len();
                    if len > 1 {
                        ui.active = if shift {
                            (ui.active_index() + len - 1) % len
                        } else {
                            (ui.active_index() + 1) % len
                        };
                    }
                }
                invalidate();
                return;
            }
            if ctrl && shift && vk == b'C' as u16 {
                if let AppData::Terminal(ui) = &state.data {
                    clipboard_set_text(&ui.grid.lines().join("\n"));
                }
                return;
            }
            if ctrl && shift && vk == b'V' as u16 {
                if let Some(text) = clipboard_get_text() {
                    let bracketed = if let AppData::Terminal(ui) = &state.data {
                        ui.grid.bracketed_paste_enabled()
                    } else {
                        false
                    };
                    // H3/M4: confirm on CR, LF, or any control
                    // other than tab (non-bracketed), and on
                    // truncation past the paste cap. The payload is
                    // pre-truncated so a giant clipboard is not kept
                    // whole in the confirm state.
                    let assessment = assess_paste(&text, bracketed);
                    if assessment.needs_confirmation {
                        let locale = state.locale();
                        let message = if assessment.truncated {
                            match locale {
                                Locale::Id => format!(
                                    "Tempel teks besar? Hanya {} KiB pertama yang dikirim, dan perintah bisa langsung berjalan.",
                                    MAX_PASTE_BYTES / 1024
                                ),
                                Locale::En => format!(
                                    "Paste large text? Only the first {} KiB will be sent, and commands may run immediately.",
                                    MAX_PASTE_BYTES / 1024
                                ),
                            }
                        } else {
                            match locale {
                                Locale::Id => "Tempel teks berisi baris baru/karakter kontrol? Perintah bisa langsung berjalan.".to_string(),
                                Locale::En => "Paste text with line breaks/control characters? Commands may run immediately.".to_string(),
                            }
                        };
                        state.confirm = Some(ConfirmState {
                            message,
                            action: "terminal.paste".into(),
                            payload: truncate_paste(&text).to_string(),
                        });
                        invalidate();
                    } else {
                        terminal_paste(state, &text);
                    }
                }
                return;
            }
            let key = match vk {
                x if x == VK_RETURN => Some(TermKey::Enter),
                x if x == VK_BACK => Some(TermKey::Backspace),
                x if x == VK_TAB => Some(TermKey::Tab),
                x if x == VK_ESCAPE => Some(TermKey::Esc),
                x if x == VK_UP => Some(TermKey::Up),
                x if x == VK_DOWN => Some(TermKey::Down),
                x if x == VK_LEFT => Some(TermKey::Left),
                x if x == VK_RIGHT => Some(TermKey::Right),
                x if x == VK_HOME => Some(TermKey::Home),
                x if x == VK_END => Some(TermKey::End),
                x if x == VK_DELETE => Some(TermKey::Delete),
                x if x == VK_PRIOR => Some(TermKey::PageUp),
                x if x == VK_NEXT => Some(TermKey::PageDown),
                x if (VK_F1..=VK_F12).contains(&x) => Some(match x - VK_F1 {
                    0 => TermKey::F1,
                    1 => TermKey::F2,
                    2 => TermKey::F3,
                    3 => TermKey::F4,
                    4 => TermKey::F5,
                    5 => TermKey::F6,
                    6 => TermKey::F7,
                    7 => TermKey::F8,
                    8 => TermKey::F9,
                    9 => TermKey::F10,
                    10 => TermKey::F11,
                    _ => TermKey::F12,
                }),
                _ => None,
            };
            if let Some(key) = key {
                if matches!(key, TermKey::PageUp | TermKey::PageDown) && shift {
                    if let AppData::Terminal(ui) = &mut state.data {
                        if key == TermKey::PageUp {
                            ui.scroll_offset = (ui.scroll_offset + ui.grid.rows)
                                .min(ui.grid.scrollback_lines().len());
                        } else {
                            ui.scroll_offset = ui.scroll_offset.saturating_sub(ui.grid.rows);
                        }
                    }
                    invalidate();
                    return;
                }
                let bytes = if let AppData::Terminal(ui) = &state.data {
                    ui.grid.key_bytes(key, ctrl, alt)
                } else {
                    Vec::new()
                };
                terminal_send(state, &bytes);
            } else if ctrl && (b'A' as u16..=b'Z' as u16).contains(&vk) {
                let bytes = if let AppData::Terminal(ui) = &state.data {
                    ui.grid
                        .key_bytes(TermKey::Char((vk as u8) as char), true, alt)
                } else {
                    Vec::new()
                };
                terminal_send(state, &bytes);
            }
        }
        _ => {}
    }
}

fn handle_char(state: &mut AppState, ch: char) {
    match state.app.argv {
        "kalkulator" => {
            let locale = state.locale();
            if let AppData::Calculator(ui) = &mut state.data {
                if ch == '=' || ch == '\r' {
                    calc_press(ui, '=', locale);
                } else {
                    ui.calc.input_char(ch);
                }
            }
            invalidate();
        }
        "terminal" if ch >= ' ' && ch != '\u{7f}' => {
            let bytes = if let AppData::Terminal(ui) = &state.data {
                ui.grid.key_bytes(TermKey::Char(ch), false, false)
            } else {
                Vec::new()
            };
            terminal_send(state, &bytes);
        }
        _ => {}
    }
}

extern "system" fn wnd_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled: Option<LRESULT> = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        match msg {
            WM_PAINT => {
                paint(state);
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_SIZE => {
                let (w, h) = client_size(window, state.scale);
                state.width = w;
                state.height = h;
                drop(borrowed);
                layout_edit_controls();
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        if state.app.argv == "terminal" {
                            let (cols, rows) = terminal_dimensions(state);
                            if let AppData::Terminal(ui) = &mut state.data {
                                for tab in &mut ui.tabs {
                                    if tab.grid.cols != cols || tab.grid.rows != rows {
                                        tab.grid.resize(cols, rows);
                                        if tab.hpc != 0 {
                                            // SAFETY: our pseudoconsole.
                                            unsafe {
                                                ResizePseudoConsole(
                                                    tab.hpc,
                                                    COORD {
                                                        X: cols as i16,
                                                        Y: rows as i16,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
                invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                let dpi = (wparam & 0xffff) as u32;
                if dpi > 0 {
                    state.scale = dpi as f32 / 96.0;
                }
                let (w, h) = client_size(window, state.scale);
                state.width = w;
                state.height = h;
                drop(borrowed);
                layout_edit_controls();
                invalidate();
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam & 0xffff) as i16 as f32 / state.scale;
                let y = ((lparam >> 16) & 0xffff) as i16 as f32 / state.scale;
                // SAFETY: keyboard focus to our window for shortcuts.
                unsafe {
                    SetFocus(window);
                }
                if state.app.argv == "terminal"
                    && y >= HEADER_H + 40.0
                    && terminal_mouse(state, MouseButton::Left, MouseAction::Press, x, y)
                {
                    if let AppData::Terminal(ui) = &mut state.data {
                        ui.mouse_down = Some(MouseButton::Left);
                    }
                    return Some(0);
                }
                handle_click(state, x, y);
                Some(0)
            }
            WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP
            | WM_MOUSEMOVE => {
                if state.app.argv != "terminal" {
                    return Some(0);
                }
                let x = (lparam & 0xffff) as i16 as f32 / state.scale;
                let y = ((lparam >> 16) & 0xffff) as i16 as f32 / state.scale;
                let (button, action) = match msg {
                    WM_LBUTTONUP => (MouseButton::Left, MouseAction::Release),
                    WM_RBUTTONDOWN => (MouseButton::Right, MouseAction::Press),
                    WM_RBUTTONUP => (MouseButton::Right, MouseAction::Release),
                    WM_MBUTTONDOWN => (MouseButton::Middle, MouseAction::Press),
                    WM_MBUTTONUP => (MouseButton::Middle, MouseAction::Release),
                    _ => {
                        let down = if let AppData::Terminal(ui) = &state.data {
                            ui.mouse_down
                        } else {
                            None
                        };
                        match down {
                            Some(button) => (button, MouseAction::Drag),
                            None => (MouseButton::Left, MouseAction::Motion),
                        }
                    }
                };
                if terminal_mouse(state, button, action, x, y) {
                    if let AppData::Terminal(ui) = &mut state.data {
                        match action {
                            MouseAction::Press => ui.mouse_down = Some(button),
                            MouseAction::Release => ui.mouse_down = None,
                            _ => {}
                        }
                    }
                } else if action == MouseAction::Release {
                    if let AppData::Terminal(ui) = &mut state.data {
                        ui.mouse_down = None;
                    }
                }
                Some(0)
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                if state.app.argv == "terminal" {
                    let bytes = if let AppData::Terminal(ui) = &state.data {
                        ui.grid.focus_bytes(msg == WM_SETFOCUS)
                    } else {
                        None
                    };
                    if let Some(bytes) = bytes {
                        terminal_send(state, &bytes);
                    }
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam >> 16) & 0xffff) as i16 as f32 / 120.0;
                match &mut state.data {
                    AppData::Settings(ui) => {
                        ui.scroll = (ui.scroll - delta * 46.0).clamp(0.0, 900.0);
                    }
                    AppData::Monitor(ui) => {
                        ui.scroll = (ui.scroll - delta * 84.0).clamp(0.0, 4000.0);
                    }
                    AppData::Terminal(_) => {
                        // Mouse reporting wins over local scrollback
                        // unless Shift is held (handled inside).
                        // Wheel lparam is in screen coordinates.
                        let mut point = POINT {
                            x: (lparam & 0xffff) as i16 as i32,
                            y: ((lparam >> 16) & 0xffff) as i16 as i32,
                        };
                        // SAFETY: converting to our client area.
                        unsafe {
                            ScreenToClient(window, &mut point);
                        }
                        let mx = point.x as f32 / state.scale;
                        let my = point.y as f32 / state.scale;
                        let button = if delta > 0.0 {
                            MouseButton::WheelUp
                        } else {
                            MouseButton::WheelDown
                        };
                        if !terminal_mouse(state, button, MouseAction::Press, mx, my) {
                            if let AppData::Terminal(ui) = &mut state.data {
                                if delta > 0.0 {
                                    ui.scroll_offset = (ui.scroll_offset + 3)
                                        .min(ui.grid.scrollback_lines().len());
                                } else {
                                    ui.scroll_offset = ui.scroll_offset.saturating_sub(3);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                invalidate();
                Some(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                handle_key(state, (wparam & 0xffff) as u16);
                Some(0)
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32((wparam & 0xffff) as u32) {
                    handle_char(state, ch);
                }
                Some(0)
            }
            WM_COMMAND => {
                let code = ((wparam >> 16) & 0xffff) as u32;
                let control = lparam;
                if code == EN_CHANGE {
                    if control == state.edit_main && state.app.argv == "catatan" {
                        if let AppData::Notes(ui) = &mut state.data {
                            // H1: an unreadable note's editor holds
                            // a placeholder, not content — never mark
                            // it dirty or cache the placeholder.
                            let selected_unreadable = ui
                                .selected
                                .as_deref()
                                .is_some_and(|id| note_is_unreadable(ui, id));
                            if !ui.loading_editor && !selected_unreadable {
                                ui.gate.mark_dirty(now_wall_ms());
                                // Keep body cache fresh for search.
                                if let Some(id) = ui.selected.clone() {
                                    let body = edit_text(state.edit_main).replace("\r\n", "\n");
                                    ui.bodies.insert(id, NoteBody::Loaded(body));
                                }
                            }
                        }
                    } else if control == state.edit_search {
                        invalidate();
                    }
                }
                Some(0)
            }
            WM_CTLCOLOREDIT => {
                // Theme the native EDIT controls to match.
                if state.edit_brush == 0 {
                    let bg = state.tokens.window_background;
                    let colorref = (bg.r as u32) | ((bg.g as u32) << 8) | ((bg.b as u32) << 16);
                    // SAFETY: brush kept for process lifetime.
                    state.edit_brush = unsafe { CreateSolidBrush(colorref) } as isize;
                }
                Some(state.edit_brush as LRESULT)
            }
            WM_TIMER => {
                if wparam == TIMER_TICK {
                    on_tick(state);
                }
                Some(0)
            }
            WM_IPC_APP => {
                let messages: Vec<Message> = state
                    .ipc_queue
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                for message in messages {
                    match message {
                        Message::MenuAction { action_id, .. } => {
                            handle_menu_action(state, &action_id);
                        }
                        Message::SettingsChanged { .. } => {
                            reload_settings(state);
                        }
                        _ => {}
                    }
                }
                Some(0)
            }
            WM_FOCUS_APP => {
                // SAFETY: bringing our window forward.
                unsafe {
                    ShowWindow(window, SW_SHOWNORMAL);
                    SetForegroundWindow(window);
                }
                Some(0)
            }
            WM_CLOSE => {
                // SAFETY: destroying our window ends the loop.
                unsafe {
                    DestroyWindow(window);
                }
                Some(0)
            }
            WM_DESTROY => {
                // SAFETY: timer/window teardown.
                unsafe {
                    KillTimer(window, TIMER_TICK);
                    PostQuitMessage(0);
                }
                Some(0)
            }
            _ => None,
        }
    });
    match handled {
        Some(result) => result,
        // SAFETY: default handling for unhandled messages.
        None => unsafe { DefWindowProcW(window, msg, wparam, lparam) },
    }
}
