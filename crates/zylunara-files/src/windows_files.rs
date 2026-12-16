//! Zylunara Files window (Phase 4): separate-process file manager.
//!
//! Normal overlapped window (Alt-Tab, taskbar, snap) painted into an
//! opaque DIB back buffer via `zylunara-ui`. All decisions — sorting,
//! filtering, virtualization ranges, selection, name validation,
//! preview classification, error categories — come from
//! `zylunara-core`; this file enumerates, draws, and forwards input.
//!
//! Safety rules that cannot be traded away: delete goes to the
//! Recycle Bin by default behind a custom confirmation whose default
//! button is Cancel (Enter never confirms), permanent delete is a
//! separate explicit path, copy/move collisions are decided by the
//! Windows dialog (never silent overwrite), and cloud placeholders
//! are never previewed in a way that triggers a download. Image
//! thumbnails come from the shell thumbnail cache asynchronously
//! (bounded workers/cache, icon fallback, never for placeholders or
//! reparse points). Drag-in copies by default (Shift moves, Ctrl
//! copies, Alt/link rejected); drag-out is OLE CF_HDROP offering
//! copy/move only, and the drop target performs any move.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint, GetDC, GetDIBits, GetObjectW,
    InvalidateRect, ReleaseDC, ValidateRect, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    HBITMAP, PAINTSTRUCT, RGBQUAD,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, MoveFileExW,
    ReadDirectoryChangesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, DATADIR_GET, DVASPECT_CONTENT, FORMATETC,
    STGMEDIUM, TYMED_HGLOBAL,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{
    DoDragDrop, OleInitialize, OleUninitialize, CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2, VK_F5,
    VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows_sys::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, FOLDERID_Desktop,
    FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_Videos, SHCreateItemFromParsingName, SHFileOperationW, SHGetFileInfoW,
    SHGetKnownFolderPath, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR,
    FOF_WANTNUKEWARNING, FO_COPY, FO_DELETE, FO_MOVE, SHFILEINFOW, SHFILEOPSTRUCTW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
    SIIGBF_THUMBNAILONLY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, SetTimer, SetWindowTextW, ShowWindow, TranslateMessage,
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, IDC_ARROW, MSG, SM_CXDRAG, SM_CYDRAG,
    SW_SHOWNORMAL, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES,
    WM_ENDSESSION, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_SETTINGCHANGE,
    WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WM_USER, WNDCLASSW, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_VISIBLE,
};

use zylunara_core::files::{
    extension_of, filter_indices, format_datetime, format_size, sort_entries, FileEntry, SortKey,
};
use zylunara_core::files_nav::{breadcrumb_segments, normalize_path_text, parent_path};
use zylunara_core::files_ops::{
    categorize_win32, double_nul_wide, unique_name, validate_file_name, validate_op_paths,
};
use zylunara_core::files_preview::{
    aspect_fit, classify, decode_text_preview, drop_decision, image_dimensions, looks_binary,
    thumbnail_cache_key, thumbnail_eligible, DropDecision, PreviewKind,
};
use zylunara_core::files_view::{Selection, ViewLayout, ViewMode};
use zylunara_core::geometry::Rect;
use zylunara_core::i18n::{self, Locale};
use zylunara_core::settings_file::parse_settings_toml;
use zylunara_core::tabs::Tabs;
use zylunara_core::theme::Color;
use zylunara_core::{Settings, ThemeTokens};
use zylunara_ipc::{decode, encode, frame_len, MenuItemWire, Message};
use zylunara_ui::{destroy_icon, measure_text, wide, Align, Canvas};

const WM_SCAN: u32 = WM_USER + 10;
const WM_WATCH: u32 = WM_USER + 11;
const WM_OP_DONE: u32 = WM_USER + 12;
const WM_PREVIEW: u32 = WM_USER + 13;
const WM_IPC: u32 = WM_USER + 14;
const WM_OPEN_PATH: u32 = WM_USER + 15;
const WM_THUMBNAIL: u32 = WM_USER + 16;
const THUMBNAIL_CACHE_CAP: usize = 128;
const THUMBNAIL_MAX_WORKERS: usize = 4;
const THUMBNAIL_REQUEST_SIZE: i32 = 256;
const MAX_DROP_PATHS: usize = 512;
const TIMER_WATCH_DEBOUNCE: usize = 1;
const ERROR_ALREADY_EXISTS: u32 = 183;
const INVALID_HANDLE_VALUE: isize = -1;
const TOOLBAR_H: f32 = 46.0;
const TABBAR_H: f32 = 34.0;
const STATUS_H: f32 = 28.0;
const SIDEBAR_W: f32 = 208.0;
const PREVIEW_W: f32 = 272.0;
const PREVIEW_MAX_BYTES: usize = 64 * 1024;

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

fn session_id() -> u32 {
    let mut session: u32 = 0;
    // SAFETY: session is writable; failure leaves 0, still consistent
    // between shell and files in the same session.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    session
}

pub fn shell_pipe_name() -> String {
    format!(r"\\.\pipe\Zylunara-{}", session_id())
}

fn files_pipe_name() -> String {
    format!(r"\\.\pipe\ZylunaraFiles-{}", session_id())
}

/// Owner-only security descriptor for named pipes (current user +
/// LocalSystem), so other local users cannot squat or talk to the
/// shell/app channel. Returns the descriptor pointer to LocalFree.
fn owner_only_sd() -> *mut c_void {
    let sddl = wide("D:P(A;;GA;;;OW)(A;;GA;;;SY)");
    let mut sd: *mut c_void = ptr::null_mut();
    // SAFETY: sddl outlives the call; sd receives a LocalAlloc'd
    // descriptor the caller frees with LocalFree after pipe creation.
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
        // SAFETY: p came from ConvertStringSecurityDescriptor... (LocalAlloc).
        unsafe {
            windows_sys::Win32::Foundation::LocalFree(p as windows_sys::Win32::Foundation::HLOCAL);
        }
    }
}

/// Phase 6 audit M1/M2: authenticate a pipe peer as an exact
/// sibling binary (same directory as this exe, exact file name).
/// Used for the shell pipe server (must be `zylunara.exe`) and
/// forwarding clients (must be `zylunara-files.exe` or the shell).
fn peer_is_sibling(pid: u32, exact_names: &[&str]) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: handle checked and closed on every path.
    let peer = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 || len == 0 {
            return false;
        }
        PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))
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
            .map(|n| {
                exact_names
                    .iter()
                    .any(|name| n.to_string_lossy().eq_ignore_ascii_case(name))
            })
            .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Settings (same file as the shell; read-only here)
// ---------------------------------------------------------------------------

fn load_settings() -> Settings {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Settings::default();
    };
    let path = PathBuf::from(appdata)
        .join("Zylunara")
        .join("settings.toml");
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() <= 64 * 1024 => match std::fs::read_to_string(&path) {
            Ok(text) => parse_settings_toml(&text).settings,
            Err(_) => Settings::default(),
        },
        _ => Settings::default(),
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

// ---------------------------------------------------------------------------
// Locations: known folders + drives
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SidebarItem {
    label: String,
    path: String,
    /// Recycle Bin opens through Explorer (virtual folder, honest v1).
    shell_uri: Option<&'static str>,
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<String> {
    let mut raw: *mut u16 = ptr::null_mut();
    // SAFETY: raw receives a CoTaskMemAlloc'd string we free below.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return None;
    }
    // SAFETY: raw is a NUL-terminated wide string from the shell.
    let text = unsafe {
        let mut len = 0usize;
        while *raw.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(raw, len))
    };
    // SAFETY: paired with SHGetKnownFolderPath allocation.
    unsafe { CoTaskMemFree(raw as *const c_void) };
    Some(text)
}

fn sidebar_items(locale: Locale) -> Vec<SidebarItem> {
    let mut items = Vec::new();
    let known: [(&str, &windows_sys::core::GUID); 7] = [
        ("files.home", &FOLDERID_Profile),
        ("files.desktop", &FOLDERID_Desktop),
        ("files.documents", &FOLDERID_Documents),
        ("files.downloads", &FOLDERID_Downloads),
        ("files.pictures", &FOLDERID_Pictures),
        ("files.music", &FOLDERID_Music),
        ("files.videos", &FOLDERID_Videos),
    ];
    for (key, id) in known {
        if let Some(path) = known_folder(id) {
            items.push(SidebarItem {
                label: i18n::t(locale, key).into_owned(),
                path,
                shell_uri: None,
            });
        }
    }
    items.push(SidebarItem {
        label: i18n::t(locale, "files.recycle").into_owned(),
        path: String::new(),
        shell_uri: Some("shell:RecycleBinFolder"),
    });
    // Drives (enumerated synchronously: GetLogicalDrives is cheap and
    // volume labels for absent media return quickly with an error).
    // SAFETY: plain queries with sized buffers.
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            let root_w = wide(&root);
            let drive_type = GetDriveTypeW(root_w.as_ptr());
            if drive_type == 1 {
                continue; // DRIVE_NO_ROOT_DIR
            }
            let mut label_buf = [0u16; 64];
            let ok = GetVolumeInformationW(
                root_w.as_ptr(),
                label_buf.as_mut_ptr(),
                label_buf.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            );
            let label = if ok != 0 {
                let end = label_buf.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&label_buf[..end])
            } else {
                String::new()
            };
            items.push(SidebarItem {
                label: if label.is_empty() {
                    format!("{letter}:")
                } else {
                    format!("{label} ({letter}:)")
                },
                path: root,
                shell_uri: None,
            });
        }
    }
    items
}

fn home_path() -> String {
    known_folder(&FOLDERID_Profile)
        .or_else(|| std::env::var("USERPROFILE").ok())
        .unwrap_or_else(|| "C:\\".to_string())
}

// ---------------------------------------------------------------------------
// Folder scanning (worker thread, generation counter, batches)
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum ScanMsg {
    Batch {
        generation: u64,
        entries: Vec<FileEntry>,
    },
    Done {
        generation: u64,
        /// Raw Win32 error code; UI maps it to a human category.
        error: Option<u32>,
    },
}

fn filetime_to_unix(ft: u64) -> i64 {
    // 100ns ticks since 1601 -> seconds since 1970.
    (ft / 10_000_000) as i64 - 11_644_473_600
}

fn entry_from_dirent(_dir: &Path, dent: &std::fs::DirEntry) -> Option<FileEntry> {
    let name = dent.file_name().to_string_lossy().into_owned();
    // dent.path() preserves the real OsString name; joining the lossy
    // display name could point at a different file for names with
    // unpaired surrogates. (FileEntry.path is still a String, so the
    // stored path remains lossy for such names — full OsString paths
    // are a documented deferral, see ARCHITECTURE.md.)
    let path = dent.path();
    // symlink_metadata: never follow links for metadata, never trigger
    // cloud recall by opening the file.
    let meta = std::fs::symlink_metadata(&path).ok()?;
    let attrs = meta.file_attributes();
    let is_dir = meta.is_dir();
    Some(FileEntry {
        name,
        path: path.to_string_lossy().into_owned(),
        is_dir,
        size: if is_dir { 0 } else { meta.len() },
        modified_unix: filetime_to_unix(meta.last_write_time()),
        created_unix: filetime_to_unix(meta.creation_time()),
        hidden: attrs & FILE_ATTRIBUTE_HIDDEN != 0,
        system: attrs & FILE_ATTRIBUTE_SYSTEM != 0,
        readonly: attrs & FILE_ATTRIBUTE_READONLY != 0,
        reparse: attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0,
        placeholder: attrs
            & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_OFFLINE)
            != 0,
    })
}

fn spawn_scan(
    window: isize,
    generation: u64,
    path: String,
    queue: Arc<Mutex<Vec<ScanMsg>>>,
    current_generation: Arc<AtomicU64>,
) {
    std::thread::spawn(move || {
        let dir = PathBuf::from(&path);
        let mut error: Option<u32> = None;
        match std::fs::read_dir(&dir) {
            Ok(read) => {
                let mut batch: Vec<FileEntry> = Vec::with_capacity(512);
                for dent in read {
                    if current_generation.load(Ordering::Relaxed) != generation {
                        return; // superseded navigation; drop silently
                    }
                    match dent {
                        Ok(dent) => {
                            if let Some(entry) = entry_from_dirent(&dir, &dent) {
                                batch.push(entry);
                                if batch.len() >= 512 {
                                    push_scan(
                                        &queue,
                                        window,
                                        ScanMsg::Batch {
                                            generation,
                                            entries: std::mem::take(&mut batch),
                                        },
                                    );
                                }
                            }
                        }
                        Err(_) => continue,
                    }
                }
                if !batch.is_empty() {
                    push_scan(
                        &queue,
                        window,
                        ScanMsg::Batch {
                            generation,
                            entries: batch,
                        },
                    );
                }
            }
            Err(e) => {
                error = Some(e.raw_os_error().unwrap_or(0).max(0) as u32);
                eprintln!("Zylunara Files: scan {path} gagal: {e}");
            }
        }
        push_scan(&queue, window, ScanMsg::Done { generation, error });
    });
}

fn push_scan(queue: &Arc<Mutex<Vec<ScanMsg>>>, window: isize, msg: ScanMsg) {
    if let Ok(mut q) = queue.lock() {
        q.push(msg);
    }
    // SAFETY: posting to our own window; failure just delays pickup
    // until the next message.
    unsafe {
        PostMessageW(hwnd(window), WM_SCAN, 0, 0);
    }
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditMode {
    None,
    Path,
    Filter,
    Rename,
}

#[derive(Debug, Clone)]
struct PreviewData {
    path: String,
    type_name: String,
    text: Option<String>,
    truncated: bool,
    dimensions: Option<(u32, u32, &'static str)>,
    note_key: Option<&'static str>,
}

type ThumbnailQueue = Arc<Mutex<Vec<(String, Option<ThumbnailImage>)>>>;

#[derive(Debug, Clone)]
struct ThumbnailImage {
    width: u32,
    height: u32,
    bgra_premultiplied: Arc<Vec<u8>>,
}

struct App {
    window: isize,
    settings: Settings,
    tokens: ThemeTokens,
    scale: f32,
    tabs: Tabs,
    sidebar: Vec<SidebarItem>,
    entries: Vec<FileEntry>,
    /// Indices into entries after hidden/filter, in display order.
    visible: Vec<usize>,
    selection: Selection,
    mode: ViewMode,
    sort_key: SortKey,
    show_hidden: bool,
    preview_on: bool,
    scroll_y: f32,
    generation: u64,
    generation_atomic: Arc<AtomicU64>,
    scanning: bool,
    status: String,
    edit_mode: EditMode,
    edit_text: String,
    filter_text: String,
    hover: Option<usize>,
    sidebar_hover: Option<usize>,
    rubber: Option<(f32, f32, f32, f32)>, // start x,y current x,y (content coords)
    scrollbar_drag: Option<f32>,
    drag_candidate: Option<(f32, f32, Vec<String>)>,
    preview: Option<PreviewData>,
    preview_generation: u64,
    icon_cache: HashMap<String, isize>,
    type_cache: HashMap<String, String>,
    thumbnail_cache: HashMap<String, Option<ThumbnailImage>>,
    thumbnail_order: VecDeque<String>,
    thumbnail_pending: HashSet<String>,
    thumbnail_queue: ThumbnailQueue,
    thumbnail_workers: Arc<AtomicUsize>,
    scan_queue: Arc<Mutex<Vec<ScanMsg>>>,
    op_queue: Arc<Mutex<Vec<String>>>,
    preview_queue: Arc<Mutex<Vec<(u64, PreviewData)>>>,
    ipc_queue: Arc<Mutex<Vec<Message>>>,
    open_queue: Arc<Mutex<Vec<String>>>,
    ipc_writer: Arc<Mutex<Option<File>>>,
    watch_handle: isize,
    watch_generation: u64,
    type_ahead: String,
    type_ahead_at: Instant,
    op_running: bool,
    /// Clipboard cut paths of the running move; cleared from the
    /// clipboard on completion so a second paste cannot re-move.
    cut_pending: Option<Vec<String>>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

impl App {
    fn locale(&self) -> Locale {
        self.settings.locale
    }
    fn current_path(&self) -> String {
        self.tabs.active_tab().path.clone()
    }
    fn invalidate(&self) {
        // SAFETY: our own window.
        unsafe {
            InvalidateRect(hwnd(self.window), ptr::null(), 0);
        }
    }
    fn set_status(&mut self, status: String) {
        self.status = status;
    }
    fn status_default(&self) -> String {
        let locale = self.locale();
        if self.scanning {
            return i18n::t(locale, "files.loading").into_owned();
        }
        let mut s = format!("{} {}", self.visible.len(), i18n::t(locale, "files.items"));
        if !self.selection.is_empty() {
            s.push_str(&format!(
                " · {} {}",
                self.selection.len(),
                i18n::t(locale, "files.selected")
            ));
        }
        s
    }
    fn visible_paths(&self) -> Vec<String> {
        self.visible
            .iter()
            .filter_map(|&ei| self.entries.get(ei))
            .map(|e| e.path.clone())
            .collect()
    }
    fn rebuild_visible(&mut self) {
        // Selection follows path identity across filter/hidden
        // changes, never raw positions (audit H1).
        let old_paths = self.visible_paths();
        self.rebuild_visible_inner();
        let new_paths = self.visible_paths();
        self.selection.remap(&old_paths, &new_paths);
    }
    fn rebuild_visible_inner(&mut self) {
        let mut idx: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.show_hidden || !e.hidden)
            .map(|(i, _)| i)
            .collect();
        if !self.filter_text.is_empty() {
            let subset: Vec<FileEntry> = idx.iter().map(|&i| self.entries[i].clone()).collect();
            let hits = filter_indices(&subset, &self.filter_text);
            idx = hits.into_iter().map(|h| idx[h]).collect();
        }
        self.visible = idx;
    }
    fn resort(&mut self) {
        // Capture identity BEFORE sorting: afterwards the old visible
        // indices point into a differently ordered entries vec.
        let old_paths = self.visible_paths();
        sort_entries(&mut self.entries, self.sort_key, true);
        self.rebuild_visible_inner();
        let new_paths = self.visible_paths();
        self.selection.remap(&old_paths, &new_paths);
    }
    fn selected_paths(&self) -> Vec<String> {
        self.selection
            .indices()
            .into_iter()
            .filter_map(|vi| self.visible.get(vi))
            .filter_map(|&ei| self.entries.get(ei))
            .map(|e| e.path.clone())
            .collect()
    }
    fn focused_entry(&self) -> Option<&FileEntry> {
        let vi = self.selection.focus()?;
        let ei = *self.visible.get(vi)?;
        self.entries.get(ei)
    }
}

// Layout rectangles (logical px) for a client size.
struct Layout {
    toolbar: Rect,
    tabbar: Rect,
    sidebar: Rect,
    main: Rect,
    preview: Option<Rect>,
    status: Rect,
}

fn compute_layout(app: &App, w: f32, h: f32) -> Layout {
    let preview_w = if app.preview_on && w > 760.0 {
        PREVIEW_W
    } else {
        0.0
    };
    let content_y = TOOLBAR_H + TABBAR_H;
    let content_h = (h - content_y - STATUS_H).max(0.0);
    Layout {
        toolbar: Rect::new(0.0, 0.0, w, TOOLBAR_H),
        tabbar: Rect::new(0.0, TOOLBAR_H, w, TABBAR_H),
        sidebar: Rect::new(0.0, content_y, SIDEBAR_W, content_h),
        main: Rect::new(
            SIDEBAR_W,
            content_y,
            (w - SIDEBAR_W - preview_w).max(0.0),
            content_h,
        ),
        preview: if preview_w > 0.0 {
            Some(Rect::new(w - preview_w, content_y, preview_w, content_h))
        } else {
            None
        },
        status: Rect::new(0.0, h - STATUS_H, w, STATUS_H),
    }
}

fn client_logical(window: isize, scale: f32) -> (f32, f32) {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: rc writable.
    unsafe {
        GetClientRect(hwnd(window), &mut rc);
    }
    (
        (rc.right - rc.left) as f32 / scale,
        (rc.bottom - rc.top) as f32 / scale,
    )
}

// Toolbar button ids in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Back,
    Forward,
    Up,
    NewFolder,
    ViewToggle,
    HiddenToggle,
    PreviewToggle,
    SortCycle,
}

fn tool_buttons(app: &App) -> Vec<(Tool, String, bool)> {
    let locale = app.locale();
    vec![
        (
            Tool::Back,
            "←".into(),
            app.tabs.active_tab().history.can_back(),
        ),
        (
            Tool::Forward,
            "→".into(),
            app.tabs.active_tab().history.can_forward(),
        ),
        (
            Tool::Up,
            "↑".into(),
            parent_path(&app.current_path()).is_some(),
        ),
        (Tool::NewFolder, "+".into(), true),
        (
            Tool::ViewToggle,
            i18n::t(
                locale,
                if app.mode == ViewMode::Grid {
                    "files.view_list"
                } else {
                    "files.view_grid"
                },
            )
            .into_owned(),
            true,
        ),
        (
            Tool::HiddenToggle,
            i18n::t(locale, "files.show_hidden").into_owned(),
            true,
        ),
        (
            Tool::PreviewToggle,
            i18n::t(locale, "files.preview").into_owned(),
            true,
        ),
        (
            Tool::SortCycle,
            i18n::t(
                locale,
                match app.sort_key {
                    SortKey::Name => "files.sort_name",
                    SortKey::Size => "files.sort_size",
                    SortKey::Modified => "files.sort_modified",
                    SortKey::Kind => "files.sort_kind",
                },
            )
            .into_owned(),
            true,
        ),
    ]
}

fn toolbar_rects(app: &App, layout: &Layout) -> Vec<(Tool, Rect, String, bool)> {
    let mut out = Vec::new();
    let mut x = 8.0;
    for (tool, label, enabled) in tool_buttons(app) {
        let w = if label.chars().count() <= 1 {
            34.0
        } else {
            measure_text(&label, 12.5, false, app.scale) + 20.0
        };
        out.push((tool, Rect::new(x, 7.0, w, TOOLBAR_H - 14.0), label, enabled));
        x += w + 6.0;
    }
    let _ = layout;
    out
}

fn breadcrumb_rect(app: &App, layout: &Layout) -> Rect {
    let tools = toolbar_rects(app, layout);
    let left = tools
        .last()
        .map(|(_, r, _, _)| r.right() + 10.0)
        .unwrap_or(8.0);
    let filter_w = 200.0;
    Rect::new(
        left,
        7.0,
        (layout.toolbar.width - left - filter_w - 18.0).max(60.0),
        TOOLBAR_H - 14.0,
    )
}

fn filter_rect(layout: &Layout) -> Rect {
    Rect::new(layout.toolbar.width - 208.0, 7.0, 200.0, TOOLBAR_H - 14.0)
}

fn tab_rects(app: &App, layout: &Layout) -> Vec<Rect> {
    let titles = app.tabs.titles();
    let mut out = Vec::new();
    let mut x = 8.0;
    for title in &titles {
        let w = (measure_text(title, 12.5, false, app.scale) + 44.0).clamp(90.0, 220.0);
        out.push(Rect::new(x, layout.tabbar.y + 4.0, w, TABBAR_H - 8.0));
        x += w + 6.0;
    }
    out
}

fn sidebar_row_rect(layout: &Layout, index: usize) -> Rect {
    Rect::new(
        layout.sidebar.x + 8.0,
        layout.sidebar.y + 10.0 + index as f32 * 32.0,
        layout.sidebar.width - 16.0,
        30.0,
    )
}

fn main_view_layout(app: &App, layout: &Layout) -> ViewLayout {
    ViewLayout::compute(
        app.visible.len(),
        layout.main.width,
        layout.main.height,
        app.mode,
        app.scroll_y,
    )
}

fn clamp_scroll(app: &mut App, layout: &Layout) {
    let view = main_view_layout(app, layout);
    let max = (view.total_height - layout.main.height).max(0.0);
    app.scroll_y = app.scroll_y.clamp(0.0, max);
}

// ---------------------------------------------------------------------------
// Icons / type names (SHGetFileInfoW, cached per extension)
// ---------------------------------------------------------------------------

fn icon_for(app: &mut App, entry: &FileEntry, large: bool) -> isize {
    let key = if entry.is_dir {
        format!("dir:{}", large)
    } else {
        format!("{}:{}", extension_of(&entry.name), large)
    };
    if let Some(&icon) = app.icon_cache.get(&key) {
        return icon;
    }
    let dummy = if entry.is_dir {
        "folder".to_string()
    } else {
        let ext = extension_of(&entry.name);
        if ext.is_empty() {
            "file".to_string()
        } else {
            format!("file.{ext}")
        }
    };
    let dummy_w = wide(&dummy);
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let attrs = if entry.is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0x80 // FILE_ATTRIBUTE_NORMAL
    };
    let flags = SHGFI_ICON
        | SHGFI_USEFILEATTRIBUTES
        | if large {
            SHGFI_LARGEICON
        } else {
            SHGFI_SMALLICON
        };
    // SAFETY: info sized correctly; dummy name only, no disk access
    // thanks to SHGFI_USEFILEATTRIBUTES.
    let ok = unsafe {
        SHGetFileInfoW(
            dummy_w.as_ptr(),
            attrs,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    let icon = if ok != 0 { info.hIcon as isize } else { 0 };
    app.icon_cache.insert(key, icon);
    icon
}

fn type_name_for(app: &mut App, entry: &FileEntry) -> String {
    let locale = app.locale();
    if entry.is_dir {
        return i18n::t(locale, "files.kind_folder").into_owned();
    }
    let ext = extension_of(&entry.name);
    if let Some(name) = app.type_cache.get(&ext) {
        return name.clone();
    }
    let dummy = if ext.is_empty() {
        "file".to_string()
    } else {
        format!("file.{ext}")
    };
    let dummy_w = wide(&dummy);
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    // SAFETY: as icon_for; type name written into info.szTypeName.
    let ok = unsafe {
        SHGetFileInfoW(
            dummy_w.as_ptr(),
            0x80,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        )
    };
    let name = if ok != 0 {
        let end = info
            .szTypeName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szTypeName.len());
        String::from_utf16_lossy(&info.szTypeName[..end])
    } else {
        String::new()
    };
    let name = if name.is_empty() {
        i18n::t(locale, "files.kind_file").into_owned()
    } else {
        name
    };
    app.type_cache.insert(ext, name.clone());
    name
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

fn mix(a: Color, b: Color, t: f32) -> Color {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::rgba(lerp(a.r, b.r), lerp(a.g, b.g), lerp(a.b, b.b), 255)
}

fn paint(app: &mut App, target_dc: isize) {
    let (w, h) = client_logical(app.window, app.scale);
    if w < 10.0 || h < 10.0 {
        return;
    }
    let layout = compute_layout(app, w, h);
    clamp_scroll(app, &layout);
    let tokens = app.tokens;
    let locale = app.locale();
    let Some(mut canvas) = Canvas::new(w, h, app.scale) else {
        return;
    };
    canvas.clear(tokens.window_background);
    let sidebar_bg = mix(tokens.window_background, tokens.foreground, 0.045);
    let chrome_bg = mix(tokens.window_background, tokens.foreground, 0.03);
    canvas.fill_rect(layout.toolbar, chrome_bg);
    canvas.fill_rect(layout.tabbar, chrome_bg);
    canvas.fill_rect(layout.sidebar, sidebar_bg);
    canvas.fill_rect(layout.status, chrome_bg);
    if let Some(preview) = layout.preview {
        canvas.fill_rect(preview, sidebar_bg);
    }
    // Hairlines
    canvas.fill_rect(
        Rect::new(0.0, layout.tabbar.bottom() - 1.0, w, 1.0),
        tokens.border,
    );
    canvas.fill_rect(
        Rect::new(
            layout.sidebar.right() - 1.0,
            layout.sidebar.y,
            1.0,
            layout.sidebar.height,
        ),
        tokens.border,
    );
    canvas.fill_rect(Rect::new(0.0, layout.status.y, w, 1.0), tokens.border);

    // Toolbar buttons
    for (tool, rect, label, enabled) in toolbar_rects(app, &layout) {
        let active = (tool == Tool::HiddenToggle && app.show_hidden)
            || (tool == Tool::PreviewToggle && app.preview_on);
        if active {
            canvas.fill_rounded(
                rect,
                7.0,
                mix(tokens.accent, tokens.window_background, 0.78),
            );
        }
        canvas.draw_text(
            &label,
            rect,
            13.0,
            false,
            if enabled {
                tokens.foreground
            } else {
                tokens.foreground_secondary
            },
            Align::Center,
        );
    }
    // Breadcrumb / path edit
    let crumb = breadcrumb_rect(app, &layout);
    canvas.panel(
        crumb,
        8.0,
        mix(tokens.window_background, tokens.foreground, 0.06),
        tokens.border,
    );
    if app.edit_mode == EditMode::Path {
        canvas.draw_text(
            &format!("{}▏", app.edit_text),
            Rect::new(crumb.x + 10.0, crumb.y, crumb.width - 20.0, crumb.height),
            13.0,
            false,
            tokens.foreground,
            Align::Left,
        );
    } else {
        let segments = breadcrumb_segments(&app.current_path());
        let mut x = crumb.x + 10.0;
        for (i, (label, _)) in segments.iter().enumerate() {
            if i > 0 {
                canvas.draw_text(
                    "›",
                    Rect::new(x, crumb.y, 14.0, crumb.height),
                    13.0,
                    false,
                    tokens.foreground_secondary,
                    Align::Center,
                );
                x += 14.0;
            }
            let lw = measure_text(label, 13.0, i + 1 == segments.len(), app.scale);
            if x + lw > crumb.right() - 8.0 {
                break;
            }
            canvas.draw_text(
                label,
                Rect::new(x, crumb.y, lw + 4.0, crumb.height),
                13.0,
                i + 1 == segments.len(),
                tokens.foreground,
                Align::Left,
            );
            x += lw + 6.0;
        }
    }
    // Filter box
    let filter = filter_rect(&layout);
    canvas.panel(
        filter,
        8.0,
        mix(tokens.window_background, tokens.foreground, 0.06),
        tokens.border,
    );
    let filter_label = if app.edit_mode == EditMode::Filter {
        format!("{}▏", app.edit_text)
    } else if app.filter_text.is_empty() {
        i18n::t(locale, "files.search_placeholder").into_owned()
    } else {
        app.filter_text.clone()
    };
    canvas.draw_text(
        &filter_label,
        Rect::new(
            filter.x + 10.0,
            filter.y,
            filter.width - 20.0,
            filter.height,
        ),
        13.0,
        false,
        if app.filter_text.is_empty() && app.edit_mode != EditMode::Filter {
            tokens.foreground_secondary
        } else {
            tokens.foreground
        },
        Align::Left,
    );

    // Tabs
    let titles = app.tabs.titles();
    for (i, rect) in tab_rects(app, &layout).into_iter().enumerate() {
        let active = i == app.tabs.active_index();
        canvas.panel(
            rect,
            8.0,
            if active {
                tokens.window_background
            } else {
                mix(tokens.window_background, tokens.foreground, 0.05)
            },
            tokens.border,
        );
        canvas.draw_text(
            titles.get(i).map(|s| s.as_str()).unwrap_or(""),
            Rect::new(rect.x + 10.0, rect.y, rect.width - 34.0, rect.height),
            12.5,
            active,
            tokens.foreground,
            Align::Left,
        );
        if app.tabs.len() > 1 {
            canvas.draw_text(
                "✕",
                Rect::new(rect.right() - 26.0, rect.y, 22.0, rect.height),
                11.0,
                false,
                tokens.foreground_secondary,
                Align::Center,
            );
        }
    }
    let plus_x = tab_rects(app, &layout)
        .last()
        .map(|r| r.right() + 8.0)
        .unwrap_or(8.0);
    canvas.draw_text(
        "+",
        Rect::new(plus_x, layout.tabbar.y + 4.0, 30.0, TABBAR_H - 8.0),
        16.0,
        false,
        tokens.foreground,
        Align::Center,
    );

    // Sidebar
    let current = app.current_path();
    for (i, item) in app.sidebar.iter().enumerate() {
        let rect = sidebar_row_rect(&layout, i);
        if rect.bottom() > layout.sidebar.bottom() {
            break;
        }
        let selected = item.shell_uri.is_none()
            && item
                .path
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(current.trim_end_matches('\\'));
        if selected {
            canvas.fill_rounded(
                rect,
                8.0,
                mix(tokens.accent, tokens.window_background, 0.80),
            );
        } else if app.sidebar_hover == Some(i) {
            canvas.fill_rounded(
                rect,
                8.0,
                mix(tokens.foreground, tokens.window_background, 0.92),
            );
        }
        canvas.draw_text(
            &item.label,
            Rect::new(rect.x + 12.0, rect.y, rect.width - 24.0, rect.height),
            13.0,
            selected,
            tokens.foreground,
            Align::Left,
        );
    }

    // Main area
    paint_main(app, &mut canvas, &layout);

    // Preview
    if let Some(preview_rect) = layout.preview {
        paint_preview(app, &mut canvas, preview_rect);
    }

    // Status
    let status = if app.status.is_empty() {
        app.status_default()
    } else {
        app.status.clone()
    };
    canvas.draw_text(
        &status,
        Rect::new(
            12.0,
            layout.status.y,
            layout.status.width - 24.0,
            layout.status.height,
        ),
        12.0,
        false,
        tokens.foreground_secondary,
        Align::Left,
    );

    canvas.blit_to(target_dc);
}

fn paint_main(app: &mut App, canvas: &mut Canvas, layout: &Layout) {
    let tokens = app.tokens;
    let locale = app.locale();
    if app.visible.is_empty() {
        let msg = if app.scanning {
            i18n::t(locale, "files.loading").into_owned()
        } else if app.filter_text.is_empty() {
            i18n::t(locale, "files.empty").into_owned()
        } else {
            i18n::t(locale, "files.no_match").into_owned()
        };
        canvas.draw_text(
            &msg,
            layout.main,
            14.0,
            false,
            tokens.foreground_secondary,
            Align::Center,
        );
        return;
    }
    let view = main_view_layout(app, layout);
    // List header
    let header_h = if app.mode == ViewMode::List {
        26.0
    } else {
        0.0
    };
    if app.mode == ViewMode::List {
        let hy = layout.main.y;
        let cols = list_columns(layout);
        for (label_key, rect, key) in cols {
            let label = format!(
                "{}{}",
                i18n::t(locale, label_key),
                if app.sort_key == key { " ↓" } else { "" }
            );
            canvas.draw_text(
                &label,
                Rect::new(rect.x, hy, rect.width, header_h),
                12.0,
                true,
                tokens.foreground_secondary,
                Align::Left,
            );
        }
        canvas.fill_rect(
            Rect::new(layout.main.x, hy + header_h - 1.0, layout.main.width, 1.0),
            tokens.border,
        );
    }
    let indonesian = locale == Locale::Id;
    for vi in view.visible_start..view.visible_end.min(app.visible.len()) {
        let Some(&ei) = app.visible.get(vi) else {
            continue;
        };
        let Some(entry) = app.entries.get(ei).cloned() else {
            continue;
        };
        let cell = view.rect_of(vi);
        let rect = Rect::new(
            layout.main.x + cell.x,
            layout.main.y + header_h + cell.y - app.scroll_y,
            cell.width,
            cell.height,
        );
        if rect.bottom() < layout.main.y || rect.y > layout.main.bottom() {
            continue;
        }
        let selected = app.selection.contains(vi);
        if selected {
            canvas.fill_rounded(
                Rect::new(
                    rect.x + 2.0,
                    rect.y + 2.0,
                    rect.width - 4.0,
                    rect.height - 4.0,
                ),
                8.0,
                mix(tokens.accent, tokens.window_background, 0.78),
            );
        } else if app.hover == Some(vi) {
            canvas.fill_rounded(
                Rect::new(
                    rect.x + 2.0,
                    rect.y + 2.0,
                    rect.width - 4.0,
                    rect.height - 4.0,
                ),
                8.0,
                mix(tokens.foreground, tokens.window_background, 0.94),
            );
        }
        let renaming = app.edit_mode == EditMode::Rename && app.selection.focus() == Some(vi);
        match app.mode {
            ViewMode::Grid => {
                let icon_rect = Rect::new(rect.center_x() - 24.0, rect.y + 8.0, 48.0, 48.0);
                if let Some(thumbnail) = request_thumbnail(app, &entry) {
                    draw_thumbnail(canvas, &thumbnail, icon_rect);
                } else {
                    let icon = icon_for(app, &entry, true);
                    if icon != 0 {
                        canvas.draw_icon(icon, icon_rect);
                    } else {
                        canvas.fill_rounded(
                            icon_rect,
                            10.0,
                            mix(tokens.accent, tokens.window_background, 0.6),
                        );
                    }
                }
                let label = if renaming {
                    format!("{}▏", app.edit_text)
                } else {
                    entry.name.clone()
                };
                canvas.draw_text_wrapped(
                    &label,
                    Rect::new(rect.x + 4.0, rect.y + 58.0, rect.width - 8.0, 34.0),
                    12.0,
                    tokens.foreground,
                    false,
                );
            }
            ViewMode::List => {
                let icon_rect = Rect::new(rect.x + 10.0, rect.y + 6.0, 16.0, 16.0);
                if let Some(thumbnail) = cached_thumbnail(app, &entry) {
                    draw_thumbnail(canvas, &thumbnail, icon_rect);
                } else {
                    let icon = icon_for(app, &entry, false);
                    if icon != 0 {
                        canvas.draw_icon(icon, icon_rect);
                    }
                }
                let cols = list_columns(layout);
                let label = if renaming {
                    format!("{}▏", app.edit_text)
                } else {
                    entry.name.clone()
                };
                canvas.draw_text(
                    &label,
                    Rect::new(
                        cols[0].1.x + 26.0,
                        rect.y,
                        cols[0].1.width - 26.0,
                        rect.height,
                    ),
                    12.5,
                    false,
                    tokens.foreground,
                    Align::Left,
                );
                let size = if entry.is_dir {
                    "—".to_string()
                } else {
                    format_size(entry.size, indonesian)
                };
                canvas.draw_text(
                    &size,
                    cols[1].1,
                    12.5,
                    false,
                    tokens.foreground_secondary,
                    Align::Left,
                );
                canvas.draw_text(
                    &format_datetime(entry.modified_unix, indonesian),
                    Rect::new(cols[2].1.x, rect.y, cols[2].1.width, rect.height),
                    12.5,
                    false,
                    tokens.foreground_secondary,
                    Align::Left,
                );
                let kind = type_name_for(app, &entry);
                canvas.draw_text(
                    &kind,
                    Rect::new(cols[3].1.x, rect.y, cols[3].1.width, rect.height),
                    12.5,
                    false,
                    tokens.foreground_secondary,
                    Align::Left,
                );
            }
        }
    }
    // Rubber band
    if let Some((x0, y0, x1, y1)) = app.rubber {
        let rect = Rect::new(
            layout.main.x + x0.min(x1),
            layout.main.y + header_h + y0.min(y1) - app.scroll_y,
            (x1 - x0).abs(),
            (y1 - y0).abs(),
        );
        canvas.fill_rounded(rect, 4.0, tokens.accent.with_alpha(0.18));
    }
    // Scrollbar
    let total = view.total_height + header_h;
    if total > layout.main.height && layout.main.height > 0.0 {
        let track = Rect::new(
            layout.main.right() - 10.0,
            layout.main.y + 4.0,
            6.0,
            layout.main.height - 8.0,
        );
        let thumb_h = (track.height * layout.main.height / total).max(30.0);
        let max_scroll = (total - layout.main.height).max(1.0);
        let thumb_y = track.y + (track.height - thumb_h) * (app.scroll_y / max_scroll);
        canvas.fill_rounded(
            Rect::new(track.x, thumb_y, track.width, thumb_h),
            3.0,
            mix(tokens.foreground, tokens.window_background, 0.55),
        );
    }
}

fn list_columns(layout: &Layout) -> [(&'static str, Rect, SortKey); 4] {
    let x = layout.main.x + 8.0;
    let w = layout.main.width - 16.0;
    let name_w = (w * 0.44).max(140.0);
    let size_w = 100.0;
    let date_w = 170.0;
    let kind_w = (w - name_w - size_w - date_w).max(80.0);
    [
        (
            "files.sort_name",
            Rect::new(x, 0.0, name_w, 26.0),
            SortKey::Name,
        ),
        (
            "files.sort_size",
            Rect::new(x + name_w, 0.0, size_w, 26.0),
            SortKey::Size,
        ),
        (
            "files.sort_modified",
            Rect::new(x + name_w + size_w, 0.0, date_w, 26.0),
            SortKey::Modified,
        ),
        (
            "files.sort_kind",
            Rect::new(x + name_w + size_w + date_w, 0.0, kind_w, 26.0),
            SortKey::Kind,
        ),
    ]
}

fn paint_preview(app: &mut App, canvas: &mut Canvas, rect: Rect) {
    let tokens = app.tokens;
    let locale = app.locale();
    let indonesian = locale == Locale::Id;
    canvas.fill_rect(Rect::new(rect.x, rect.y, 1.0, rect.height), tokens.border);
    if app.selection.len() > 1 {
        let selected: Vec<&FileEntry> = app
            .selection
            .indices()
            .into_iter()
            .filter_map(|vi| app.visible.get(vi))
            .filter_map(|&ei| app.entries.get(ei))
            .collect();
        let total_size: u64 = selected.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
        let folders = selected.iter().filter(|e| e.is_dir).count();
        let title = format!("{} {}", selected.len(), i18n::t(locale, "files.selected"));
        canvas.draw_text_wrapped(
            &title,
            Rect::new(rect.x + 16.0, rect.y + 24.0, rect.width - 32.0, 44.0),
            16.0,
            tokens.foreground,
            false,
        );
        let summary = if indonesian {
            format!(
                "{folders} folder · total berkas {}",
                format_size(total_size, true)
            )
        } else {
            format!(
                "{folders} folders · total file size {}",
                format_size(total_size, false)
            )
        };
        canvas.draw_text_wrapped(
            &summary,
            Rect::new(rect.x + 16.0, rect.y + 76.0, rect.width - 32.0, 60.0),
            13.0,
            tokens.foreground_secondary,
            false,
        );
        return;
    }
    let Some(entry) = app.focused_entry().cloned() else {
        canvas.draw_text(
            &i18n::t(locale, "files.preview"),
            rect,
            13.0,
            false,
            tokens.foreground_secondary,
            Align::Center,
        );
        return;
    };
    let mut y = rect.y + 18.0;
    if let Some(thumbnail) = request_thumbnail(app, &entry) {
        let box_rect = Rect::new(rect.x + 16.0, y, rect.width - 32.0, 132.0);
        canvas.panel(
            box_rect,
            10.0,
            mix(tokens.window_background, tokens.foreground, 0.04),
            tokens.border,
        );
        draw_thumbnail(canvas, &thumbnail, box_rect);
        y += 144.0;
    } else if thumbnail_reserved(app, &entry) {
        let box_rect = Rect::new(rect.x + 16.0, y, rect.width - 32.0, 132.0);
        canvas.panel(
            box_rect,
            10.0,
            mix(tokens.window_background, tokens.foreground, 0.04),
            tokens.border,
        );
        y += 144.0;
    } else {
        let icon = icon_for(app, &entry, true);
        if icon != 0 {
            canvas.draw_icon(icon, Rect::new(rect.center_x() - 32.0, y, 64.0, 64.0));
        }
        y += 76.0;
    }
    canvas.draw_text_wrapped(
        &entry.name,
        Rect::new(rect.x + 16.0, y, rect.width - 32.0, 44.0),
        14.0,
        tokens.foreground,
        false,
    );
    y += 48.0;
    let preview = app
        .preview
        .as_ref()
        .filter(|p| p.path == entry.path)
        .cloned();
    let kind = preview
        .as_ref()
        .map(|p| p.type_name.clone())
        .unwrap_or_else(|| type_name_for(app, &entry));
    let mut rows: Vec<(String, String)> = vec![
        (i18n::t(locale, "files.sort_kind").into_owned(), kind),
        (
            i18n::t(locale, "files.size").into_owned(),
            if entry.is_dir {
                "—".into()
            } else {
                format_size(entry.size, indonesian)
            },
        ),
        (
            i18n::t(locale, "files.modified").into_owned(),
            format_datetime(entry.modified_unix, indonesian),
        ),
        (
            i18n::t(locale, "files.created").into_owned(),
            format_datetime(entry.created_unix, indonesian),
        ),
        (
            i18n::t(locale, "files.path").into_owned(),
            entry.path.clone(),
        ),
    ];
    if let Some(p) = &preview {
        if let Some((dw, dh, fmt)) = p.dimensions {
            rows.push((
                i18n::t(locale, "files.dimensions").into_owned(),
                format!("{dw} × {dh} ({fmt})"),
            ));
        }
    }
    for (label, value) in rows {
        canvas.draw_text(
            &label,
            Rect::new(rect.x + 16.0, y, 76.0, 20.0),
            12.0,
            true,
            tokens.foreground_secondary,
            Align::Left,
        );
        canvas.draw_text_wrapped(
            &value,
            Rect::new(rect.x + 96.0, y, rect.width - 112.0, 36.0),
            12.0,
            tokens.foreground,
            false,
        );
        y += if value.chars().count() > 34 {
            38.0
        } else {
            22.0
        };
        if y > rect.bottom() - 60.0 {
            break;
        }
    }
    if let Some(p) = preview {
        if let Some(note) = p.note_key {
            canvas.draw_text_wrapped(
                &i18n::t(locale, note),
                Rect::new(rect.x + 16.0, y + 8.0, rect.width - 32.0, 70.0),
                12.0,
                tokens.foreground_secondary,
                false,
            );
        } else if let Some(text) = p.text {
            let text_rect = Rect::new(
                rect.x + 12.0,
                y + 8.0,
                rect.width - 24.0,
                (rect.bottom() - y - 40.0).max(0.0),
            );
            canvas.panel(
                text_rect,
                8.0,
                mix(tokens.window_background, tokens.foreground, 0.04),
                tokens.border,
            );
            canvas.draw_text_wrapped(
                &text,
                Rect::new(
                    text_rect.x + 10.0,
                    text_rect.y + 8.0,
                    text_rect.width - 20.0,
                    text_rect.height - 16.0,
                ),
                11.5,
                tokens.foreground,
                true,
            );
            if p.truncated {
                canvas.draw_text(
                    &i18n::t(locale, "files.preview_truncated"),
                    Rect::new(rect.x + 16.0, rect.bottom() - 26.0, rect.width - 32.0, 20.0),
                    11.5,
                    false,
                    tokens.foreground_secondary,
                    Align::Left,
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Navigation + scanning control
// ---------------------------------------------------------------------------

fn navigate(app: &mut App, path: String, push_history: bool) {
    let path = normalize_path_text(&path);
    if path.is_empty() {
        return;
    }
    if !Path::new(&path).is_dir() {
        let msg = i18n::t(app.locale(), "files.path_not_found").into_owned();
        app.set_status(msg);
        app.invalidate();
        return;
    }
    {
        let tab = app.tabs.active_tab_mut();
        tab.path = path.clone();
        if push_history {
            tab.history.push(path.clone());
        }
    }
    app.selection.clear();
    app.scroll_y = 0.0;
    app.filter_text.clear();
    app.edit_mode = EditMode::None;
    app.entries.clear();
    app.visible.clear();
    app.preview = None;
    app.status.clear();
    start_scan(app);
    start_watch(app);
    update_title(app);
    app.invalidate();
}

fn start_scan(app: &mut App) {
    app.generation += 1;
    app.generation_atomic
        .store(app.generation, Ordering::Relaxed);
    app.scanning = true;
    spawn_scan(
        app.window,
        app.generation,
        app.current_path(),
        app.scan_queue.clone(),
        app.generation_atomic.clone(),
    );
}

fn rescan_preserving_selection(app: &mut App) {
    let selected: HashSet<String> = app.selected_paths().into_iter().collect();
    // Clear now, restore by path on scan completion: keeping indices
    // into a half-rebuilt listing would let Delete/Cut/Rename map
    // them onto unrelated files (audit H1).
    app.selection.clear();
    app.entries.clear();
    app.visible.clear();
    start_scan(app);
    // Selection restored by path when scan completes (stored in status
    // channel via thread-local pending set).
    PENDING_SELECTION.with(|cell| *cell.borrow_mut() = selected);
    app.invalidate();
}

thread_local! {
    static PENDING_SELECTION: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn update_title(app: &App) {
    let title = format!(
        "{} — {}",
        app.tabs
            .titles()
            .get(app.tabs.active_index())
            .cloned()
            .unwrap_or_default(),
        i18n::t(app.locale(), "app.files")
    );
    let title_w = wide(&title);
    // SAFETY: our window; buffer outlives call.
    unsafe {
        SetWindowTextW(hwnd(app.window), title_w.as_ptr());
    }
}

fn open_entry(app: &mut App, entry: &FileEntry) {
    if entry.is_dir {
        navigate(app, entry.path.clone(), true);
    } else {
        shell_open(&entry.path, "open");
    }
}

fn shell_open(path: &str, verb: &str) -> bool {
    let verb_w = wide(verb);
    let path_w = wide(path);
    // SAFETY: buffers outlive call; result >32 means success.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb_w.as_ptr(),
            path_w.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

// ---------------------------------------------------------------------------
// Directory watch (debounced rescan)
// ---------------------------------------------------------------------------

fn start_watch(app: &mut App) {
    stop_watch(app);
    app.watch_generation += 1;
    let generation = app.watch_generation;
    let path = app.current_path();
    let window = app.window;
    let path_w = wide(&path);
    // SAFETY: directory handle for change notifications; stored in
    // App so stop_watch can close it to unblock the thread.
    let handle = unsafe {
        CreateFileW(
            path_w.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle as isize == INVALID_HANDLE_VALUE || handle.is_null() {
        app.watch_handle = 0;
        return;
    }
    app.watch_handle = handle as isize;
    let handle_raw = handle as isize;
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 32 * 1024];
        loop {
            let mut returned: u32 = 0;
            // SAFETY: handle owned by this watch; buffer sized.
            let ok = unsafe {
                ReadDirectoryChangesW(
                    handle_raw as HANDLE,
                    buffer.as_mut_ptr() as *mut c_void,
                    buffer.len() as u32,
                    0,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_SIZE,
                    &mut returned,
                    ptr::null_mut(),
                    None,
                )
            };
            if ok == 0 {
                return; // handle closed (navigation) or error
            }
            // SAFETY: posting to our window with the watch generation.
            unsafe {
                PostMessageW(hwnd(window), WM_WATCH, generation as WPARAM, 0);
            }
        }
    });
}

fn stop_watch(app: &mut App) {
    if app.watch_handle != 0 {
        // SAFETY: closing our watch handle unblocks ReadDirectoryChangesW.
        unsafe {
            CloseHandle(app.watch_handle as HANDLE);
        }
        app.watch_handle = 0;
    }
}

// ---------------------------------------------------------------------------
// Preview loading (worker thread, bounded read, no cloud recall)
// ---------------------------------------------------------------------------

fn request_preview(app: &mut App) {
    app.preview_generation += 1;
    let generation = app.preview_generation;
    let Some(entry) = app.focused_entry().cloned() else {
        app.preview = None;
        return;
    };
    if entry.is_dir {
        app.preview = Some(PreviewData {
            path: entry.path.clone(),
            type_name: type_name_for(app, &entry),
            text: None,
            truncated: false,
            dimensions: None,
            note_key: None,
        });
        return;
    }
    let type_name = type_name_for(app, &entry);
    if entry.reparse {
        // Following a link could recall a cloud placeholder or block
        // on a device; preview the link itself as metadata only.
        app.preview = Some(PreviewData {
            path: entry.path.clone(),
            type_name,
            text: None,
            truncated: false,
            dimensions: None,
            note_key: Some("files.preview_placeholder"),
        });
        return;
    }
    if entry.placeholder {
        app.preview = Some(PreviewData {
            path: entry.path.clone(),
            type_name,
            text: None,
            truncated: false,
            dimensions: None,
            note_key: Some("files.preview_placeholder"),
        });
        return;
    }
    let queue = app.preview_queue.clone();
    let window = app.window;
    std::thread::spawn(move || {
        let kind = classify(&entry.name);
        let mut data = PreviewData {
            path: entry.path.clone(),
            type_name,
            text: None,
            truncated: false,
            dimensions: None,
            note_key: None,
        };
        if matches!(kind, PreviewKind::Text | PreviewKind::Image) {
            if let Ok(mut file) = File::open(&entry.path) {
                let mut buf = vec![0u8; PREVIEW_MAX_BYTES + 1];
                let mut read = 0usize;
                loop {
                    match file.read(&mut buf[read..]) {
                        Ok(0) => break,
                        Ok(n) => {
                            read += n;
                            if read > PREVIEW_MAX_BYTES {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                data.truncated = read > PREVIEW_MAX_BYTES;
                buf.truncate(read.min(PREVIEW_MAX_BYTES));
                match kind {
                    PreviewKind::Text => {
                        if looks_binary(&buf) {
                            data.note_key = Some("files.preview_binary");
                        } else {
                            data.text = Some(decode_text_preview(&buf));
                        }
                    }
                    PreviewKind::Image => {
                        data.dimensions = image_dimensions(&buf);
                    }
                    _ => {}
                }
            }
        }
        if let Ok(mut q) = queue.lock() {
            q.push((generation, data));
        }
        // SAFETY: posting to our window.
        unsafe {
            PostMessageW(hwnd(window), WM_PREVIEW, 0, 0);
        }
    });
}

// ---------------------------------------------------------------------------
// File operations (SHFileOperationW on a serial worker thread)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Copy,
    Move,
    DeleteToBin,
    DeletePermanent,
}

static OP_SERIAL: Mutex<()> = Mutex::new(());

/// Mirror of `App::op_running` readable without borrowing APP —
/// the modal guard and end-session handler need it while the APP
/// RefCell is borrowed by the popup caller (audit H3/M6).
static OP_RUNNING: AtomicBool = AtomicBool::new(false);

/// True while a modal popup loop runs. Sent messages (broadcasts,
/// taskbar close, DPI change) bypass the popup's queue filtering
/// and call the main wnd_proc synchronously while APP is borrowed;
/// the guard at the top of wnd_proc defers them instead of letting
/// a second borrow_mut abort the process (audit H3).
static MODAL_POPUP: AtomicBool = AtomicBool::new(false);

fn run_op(app: &mut App, kind: OpKind, sources: Vec<String>, dest_dir: Option<String>) {
    if sources.is_empty() || validate_op_paths(&sources).is_err() {
        return;
    }
    if let Some(dest) = &dest_dir {
        if validate_op_paths(std::slice::from_ref(dest)).is_err() {
            return;
        }
    }
    if app.op_running {
        // One shell operation at a time: overlapping copy/move/delete
        // dialogs are how files get lost. The worker mutex below is
        // the hard guarantee; this gives immediate feedback.
        app.set_status(match app.locale() {
            Locale::Id => "Operasi berkas lain masih berjalan…".to_string(),
            Locale::En => "Another file operation is still running…".to_string(),
        });
        app.invalidate();
        return;
    }
    app.op_running = true;
    OP_RUNNING.store(true, Ordering::SeqCst);
    send_badge(app, 1);
    let queue = app.op_queue.clone();
    let window = app.window;
    let locale = app.locale();
    std::thread::spawn(move || {
        // Serialize shell operations even if the UI gate is bypassed.
        let _serial = OP_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // COM apartment for shell dialogs on this thread, balanced
        // by CoUninitialize at thread end when init succeeded
        // (audit M6: COM requires per-thread uninitialize).
        // SAFETY: dedicated thread; result checked.
        let com_hr = unsafe { CoInitializeEx(ptr::null(), 0x2) }; // COINIT_APARTMENTTHREADED
        let from = double_nul_wide(&sources);
        let to = dest_dir
            .as_ref()
            .map(|d| double_nul_wide(std::slice::from_ref(d)));
        let (func, flags) = match kind {
            OpKind::Copy => (FO_COPY, FOF_NOCONFIRMMKDIR),
            OpKind::Move => (FO_MOVE, FOF_NOCONFIRMMKDIR),
            // Custom confirmation already happened; recycle via undo.
            // FOF_WANTNUKEWARNING partially overrides NOCONFIRMATION:
            // if an item cannot enter the Bin (too large, no bin on
            // the drive) Windows must warn before destroying it
            // permanently instead of silently nuking it (audit H4).
            OpKind::DeleteToBin => (
                FO_DELETE,
                FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING,
            ),
            OpKind::DeletePermanent => (FO_DELETE, FOF_NOCONFIRMATION),
        };
        let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
        op.hwnd = hwnd(window);
        op.wFunc = func;
        op.pFrom = from.as_ptr();
        op.pTo = to.as_ref().map(|t| t.as_ptr()).unwrap_or(ptr::null());
        op.fFlags = flags as u16;
        // SAFETY: op fully initialized; buffers outlive the call.
        // Collision dialogs are Windows' own (no silent overwrite).
        let result = unsafe { SHFileOperationW(&mut op) };
        let message = if result == 0 && op.fAnyOperationsAborted == 0 {
            i18n::t(locale, "files.op_done").into_owned()
        } else if op.fAnyOperationsAborted != 0 {
            String::new() // user cancelled in the Windows dialog
        } else {
            let category = categorize_win32(result as u32);
            format!(
                "{}: {}",
                i18n::t(locale, "files.op_failed"),
                i18n::t(locale, category.message_key())
            )
        };
        if let Ok(mut q) = queue.lock() {
            q.push(message);
        }
        // SAFETY: posting to our window.
        unsafe {
            PostMessageW(hwnd(window), WM_OP_DONE, 0, 0);
        }
        if com_hr >= 0 {
            // SAFETY: balances CoInitializeEx on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    });
}

fn send_badge(app: &App, count: u32) {
    ipc_send(
        app,
        &Message::SetBadge {
            app_id: "app.files".into(),
            count,
        },
    );
}

fn ipc_send(app: &App, message: &Message) {
    let Some(frame) = encode(message) else { return };
    if let Ok(mut writer) = app.ipc_writer.lock() {
        if let Some(file) = writer.as_mut() {
            let _ = file.write_all(&frame);
            let _ = file.flush();
        }
    }
}

// ---------------------------------------------------------------------------
// Real image thumbnails (shell thumbnail cache, async + bounded)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_ISHELL_ITEM_IMAGE_FACTORY: Guid = Guid {
    data1: 0xbcc1_8b79,
    data2: 0xba16,
    data3: 0x442f,
    data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
};
const IID_IUNKNOWN: Guid = Guid {
    data1: 0,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_IDATA_OBJECT: Guid = Guid {
    data1: 0x0000_010e,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_IDROP_SOURCE: Guid = Guid {
    data1: 0x0000_0121,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_IENUM_FORMAT_ETC: Guid = Guid {
    data1: 0x0000_0103,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};

const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_POINTER: i32 = 0x8000_4003u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;
const E_OUTOFMEMORY: i32 = 0x8007_000eu32 as i32;
const DV_E_FORMATETC: i32 = 0x8004_0064u32 as i32;
const OLE_E_ADVISENOTSUPPORTED: i32 = 0x8004_0003u32 as i32;
const DRAGDROP_S_DROP: i32 = 0x0004_0100;
const DRAGDROP_S_CANCEL: i32 = 0x0004_0101;
const DRAGDROP_S_USEDEFAULTCURSORS: i32 = 0x0004_0102;

type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct ShellImageFactoryVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> i32,
}

fn thumbnail_key(entry: &FileEntry) -> String {
    thumbnail_cache_key(&entry.path, entry.modified_unix, entry.size)
}

fn entry_thumbnail_eligible(entry: &FileEntry) -> bool {
    thumbnail_eligible(&entry.name, entry.is_dir, entry.reparse, entry.placeholder)
}

fn cached_thumbnail(app: &App, entry: &FileEntry) -> Option<ThumbnailImage> {
    if !entry_thumbnail_eligible(entry) {
        return None;
    }
    app.thumbnail_cache
        .get(&thumbnail_key(entry))
        .cloned()
        .flatten()
}

fn thumbnail_reserved(app: &App, entry: &FileEntry) -> bool {
    entry_thumbnail_eligible(entry)
        && !matches!(app.thumbnail_cache.get(&thumbnail_key(entry)), Some(None))
}

/// Return a cached thumbnail or start one bounded async extraction.
/// Paint never blocks: the icon fallback is drawn until WM_THUMBNAIL.
fn request_thumbnail(app: &mut App, entry: &FileEntry) -> Option<ThumbnailImage> {
    if !entry_thumbnail_eligible(entry) {
        return None;
    }
    let key = thumbnail_key(entry);
    if let Some(cached) = app.thumbnail_cache.get(&key) {
        return cached.clone();
    }
    if app.thumbnail_pending.contains(&key)
        || app.thumbnail_workers.load(Ordering::SeqCst) >= THUMBNAIL_MAX_WORKERS
    {
        return None;
    }
    app.thumbnail_pending.insert(key.clone());
    app.thumbnail_workers.fetch_add(1, Ordering::SeqCst);
    let queue = app.thumbnail_queue.clone();
    let workers = app.thumbnail_workers.clone();
    let window = app.window;
    let path = entry.path.clone();
    std::thread::spawn(move || {
        // SAFETY: dedicated worker thread; COM is balanced below when
        // initialization succeeds (including S_FALSE).
        let com_hr = unsafe { CoInitializeEx(ptr::null(), 0x2) };
        let image = if com_hr >= 0 {
            extract_thumbnail(&path)
        } else {
            None
        };
        if com_hr >= 0 {
            // SAFETY: balances CoInitializeEx on this thread.
            unsafe {
                CoUninitialize();
            }
        }
        if let Ok(mut q) = queue.lock() {
            q.push((key, image));
        }
        workers.fetch_sub(1, Ordering::SeqCst);
        // SAFETY: posting to our window; if it is gone the post fails
        // harmlessly and the queued result is dropped with the app.
        unsafe {
            PostMessageW(hwnd(window), WM_THUMBNAIL, 0, 0);
        }
    });
    None
}

fn draw_thumbnail(canvas: &mut Canvas, thumbnail: &ThumbnailImage, rect: Rect) {
    let (width, height) = aspect_fit(thumbnail.width, thumbnail.height, rect.width, rect.height);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let fitted = Rect::new(
        rect.center_x() - width / 2.0,
        rect.y + rect.height / 2.0 - height / 2.0,
        width,
        height,
    );
    canvas.draw_bgra_premultiplied(
        &thumbnail.bgra_premultiplied,
        thumbnail.width,
        thumbnail.height,
        fitted,
    );
}

/// Ask the shell thumbnail cache for a real image thumbnail. The
/// caller has already excluded directories, reparse points, and cloud
/// placeholders, so this cannot recall an offline file.
fn extract_thumbnail(path: &str) -> Option<ThumbnailImage> {
    let wide_path = wide(path);
    let iid = IID_ISHELL_ITEM_IMAGE_FACTORY;
    let mut factory: *mut c_void = ptr::null_mut();
    // SAFETY: wide_path and the IID outlive the call; factory is only
    // used after a success HRESULT and a non-null check.
    let hr = unsafe {
        SHCreateItemFromParsingName(
            wide_path.as_ptr(),
            ptr::null_mut(),
            ptr::addr_of!(iid).cast(),
            &mut factory,
        )
    };
    if hr < 0 || factory.is_null() {
        return None;
    }
    // SAFETY: factory is an IShellItemImageFactory COM object; its
    // first word is the vtable documented for that interface.
    let (image_hr, bitmap) = unsafe {
        let vtbl = *(factory as *const *const ShellImageFactoryVtbl);
        let mut bitmap: HBITMAP = ptr::null_mut();
        let image_hr = ((*vtbl).get_image)(
            factory,
            SIZE {
                cx: THUMBNAIL_REQUEST_SIZE,
                cy: THUMBNAIL_REQUEST_SIZE,
            },
            SIIGBF_THUMBNAILONLY,
            &mut bitmap,
        );
        ((*vtbl).release)(factory);
        (image_hr, bitmap)
    };
    if image_hr < 0 || bitmap.is_null() {
        return None;
    }
    let image = convert_hbitmap(bitmap);
    // SAFETY: GetImage transferred ownership of the bitmap to us.
    unsafe {
        DeleteObject(bitmap);
    }
    image
}

fn convert_hbitmap(bitmap: HBITMAP) -> Option<ThumbnailImage> {
    // SAFETY: bitmap is a shell-owned-transfer HBITMAP checked by the
    // caller; every GDI handle acquired here is released before return.
    unsafe {
        let mut info: BITMAP = std::mem::zeroed();
        let written = GetObjectW(
            bitmap,
            std::mem::size_of::<BITMAP>() as i32,
            &mut info as *mut BITMAP as *mut c_void,
        );
        if written == 0 {
            return None;
        }
        let width = info.bmWidth;
        let height = (info.bmHeight as i64).unsigned_abs() as i32;
        if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
            return None;
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if byte_len > 4 * 1024 * 1024 {
            return None;
        }
        let screen_dc = GetDC(ptr::null_mut());
        if screen_dc.is_null() {
            return None;
        }
        let dc = CreateCompatibleDC(screen_dc);
        ReleaseDC(ptr::null_mut(), screen_dc);
        if dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        bmi.bmiColors = [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }];
        let mut pixels = vec![0u8; byte_len];
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        DeleteDC(dc);
        if lines != height {
            return None;
        }
        normalize_thumbnail_alpha(&mut pixels);
        Some(ThumbnailImage {
            width: width as u32,
            height: height as u32,
            bgra_premultiplied: Arc::new(pixels),
        })
    }
}

fn normalize_thumbnail_alpha(pixels: &mut [u8]) {
    let mut any_alpha = false;
    let mut needs_premultiply = false;
    for px in pixels.chunks_exact(4) {
        let alpha = px[3];
        any_alpha |= alpha != 0;
        needs_premultiply |= px[0] > alpha || px[1] > alpha || px[2] > alpha;
    }
    if !any_alpha {
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
    } else if needs_premultiply {
        for px in pixels.chunks_exact_mut(4) {
            let alpha = px[3] as u32;
            px[0] = ((px[0] as u32 * alpha) / 255) as u8;
            px[1] = ((px[1] as u32 * alpha) / 255) as u8;
            px[2] = ((px[2] as u32 * alpha) / 255) as u8;
        }
    }
}

// ---------------------------------------------------------------------------
// Drag-and-drop in (Explorer WM_DROPFILES) + OLE drag-out (CF_HDROP)
// ---------------------------------------------------------------------------

fn normalized_path(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn drop_destination(app: &App, x: f32, y: f32) -> String {
    let (w, h) = client_logical(app.window, app.scale);
    let layout = compute_layout(app, w, h);
    if layout.sidebar.contains(x, y) {
        for (i, item) in app.sidebar.iter().enumerate() {
            if sidebar_row_rect(&layout, i).contains(x, y) && item.shell_uri.is_none() {
                return item.path.clone();
            }
        }
    }
    if layout.main.contains(x, y) {
        let header_h = if app.mode == ViewMode::List {
            26.0
        } else {
            0.0
        };
        let view = main_view_layout(app, &layout);
        let hit = view.index_at(
            app.visible.len(),
            x - layout.main.x,
            y - layout.main.y - header_h + app.scroll_y,
        );
        if let Some(index) = hit {
            if let Some(entry) = app.visible.get(index).and_then(|&ei| app.entries.get(ei)) {
                if entry.is_dir && !entry.reparse {
                    return entry.path.clone();
                }
            }
        }
    }
    app.current_path()
}

fn handle_drop_files(app: &mut App, hdrop: isize) {
    if hdrop == 0 {
        return;
    }
    let mut paths: Vec<String> = Vec::new();
    let mut dest = app.current_path();
    let mut valid = true;
    // SAFETY: hdrop came from WM_DROPFILES; DragFinish is called
    // exactly once on every path through this block.
    unsafe {
        let count = DragQueryFileW(hdrop as *mut c_void, u32::MAX, ptr::null_mut(), 0);
        if count == 0 || count as usize > MAX_DROP_PATHS {
            valid = false;
        } else {
            let mut point = POINT { x: 0, y: 0 };
            if DragQueryPoint(hdrop as *mut c_void, &mut point) != 0 {
                dest =
                    drop_destination(app, point.x as f32 / app.scale, point.y as f32 / app.scale);
            }
            for index in 0..count {
                let len = DragQueryFileW(hdrop as *mut c_void, index, ptr::null_mut(), 0);
                if len == 0 || len > 32767 {
                    valid = false;
                    break;
                }
                let mut buffer = vec![0u16; len as usize + 1];
                let copied = DragQueryFileW(
                    hdrop as *mut c_void,
                    index,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                );
                if copied == 0 || copied > len {
                    valid = false;
                    break;
                }
                paths.push(String::from_utf16_lossy(&buffer[..copied as usize]));
            }
        }
        DragFinish(hdrop as *mut c_void);
    }
    if !valid || paths.is_empty() || validate_op_paths(&paths).is_err() {
        app.set_status(match app.locale() {
            Locale::Id => "Drop ditolak: daftar berkas tidak valid / terlalu banyak.".into(),
            Locale::En => "Drop rejected: invalid or oversized file list.".into(),
        });
        app.invalidate();
        return;
    }
    if app.scanning || app.op_running {
        app.set_status(i18n::t(app.locale(), "files.loading").into_owned());
        app.invalidate();
        return;
    }
    let dest_norm = normalized_path(&dest);
    let same_folder = paths.iter().all(|path| {
        Path::new(path)
            .parent()
            .map(|parent| normalized_path(&parent.to_string_lossy()) == dest_norm)
            .unwrap_or(false)
    });
    let mut into_own_subtree = false;
    let mut reparse = false;
    for path in &paths {
        let source_norm = normalized_path(path);
        into_own_subtree |=
            dest_norm == source_norm || dest_norm.starts_with(&format!("{source_norm}\\"));
        reparse |= std::fs::symlink_metadata(path)
            .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            .unwrap_or(false);
    }
    let decision = drop_decision(
        key_down(VK_CONTROL),
        key_down(VK_SHIFT),
        key_down(VK_MENU),
        same_folder,
        into_own_subtree,
        reparse,
    );
    match decision {
        DropDecision::Copy => run_op(app, OpKind::Copy, paths, Some(dest)),
        DropDecision::Move => run_op(app, OpKind::Move, paths, Some(dest)),
        DropDecision::Reject => {
            app.set_status(match app.locale() {
                Locale::Id => {
                    "Drop ditolak demi keamanan (tautan/subfolder sendiri/Alt). Tahan Shift untuk pindah, Ctrl untuk salin.".into()
                }
                Locale::En => {
                    "Drop rejected for safety (link/own subfolder/Alt). Hold Shift to move, Ctrl to copy.".into()
                }
            });
            app.invalidate();
        }
    }
}

fn make_hdrop_global(paths: &[String]) -> *mut c_void {
    if paths.is_empty() || paths.len() > MAX_DROP_PATHS {
        return ptr::null_mut();
    }
    let wide_paths = double_nul_wide(paths);
    let Some(bytes) =
        std::mem::size_of::<DropFiles>().checked_add(wide_paths.len().saturating_mul(2))
    else {
        return ptr::null_mut();
    };
    // SAFETY: ownership of the returned HGLOBAL passes to the caller
    // (clipboard, OLE medium, or GlobalFree on failure paths).
    unsafe {
        let mem = GlobalAlloc(0x0002 | 0x0040, bytes); // MOVEABLE|ZEROINIT
        if mem.is_null() {
            return ptr::null_mut();
        }
        let ptr_bytes = GlobalLock(mem) as *mut u8;
        if ptr_bytes.is_null() {
            GlobalFree(mem);
            return ptr::null_mut();
        }
        let header = DropFiles {
            p_files: std::mem::size_of::<DropFiles>() as u32,
            pt_x: 0,
            pt_y: 0,
            f_nc: 0,
            f_wide: 1,
        };
        ptr::copy_nonoverlapping(
            &header as *const DropFiles as *const u8,
            ptr_bytes,
            std::mem::size_of::<DropFiles>(),
        );
        ptr::copy_nonoverlapping(
            wide_paths.as_ptr() as *const u8,
            ptr_bytes.add(std::mem::size_of::<DropFiles>()),
            wide_paths.len() * 2,
        );
        GlobalUnlock(mem);
        mem
    }
}

#[repr(C)]
struct DragDataObject {
    vtbl: *const DataObjectVtbl,
    ref_count: AtomicU32,
    paths: Vec<String>,
}

#[repr(C)]
struct DataObjectVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> i32,
    get_data_here: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> i32,
    query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> i32,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut FORMATETC) -> i32,
    set_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM, i32) -> i32,
    enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    d_advise:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, u32, *mut c_void, *mut u32) -> i32,
    d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct EnumFormatEtc {
    vtbl: *const EnumFormatEtcVtbl,
    ref_count: AtomicU32,
    index: AtomicUsize,
}

#[repr(C)]
struct EnumFormatEtcVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut FORMATETC, *mut u32) -> i32,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    reset: unsafe extern "system" fn(*mut c_void) -> i32,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct DragDropSource {
    vtbl: *const DropSourceVtbl,
    ref_count: AtomicU32,
}

#[repr(C)]
struct DropSourceVtbl {
    query_interface: QueryInterfaceFn,
    add_ref: AddRefFn,
    release: ReleaseFn,
    query_continue_drag: unsafe extern "system" fn(*mut c_void, i32, u32) -> i32,
    give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> i32,
}

unsafe fn com_query_interface(
    this: *mut c_void,
    iid: *const Guid,
    ppv: *mut *mut c_void,
    own_iid: Guid,
    add_ref: AddRefFn,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();
    if this.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if *iid == IID_IUNKNOWN || *iid == own_iid {
        *ppv = this;
        add_ref(this);
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn data_query_interface(
    this: *mut c_void,
    iid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    com_query_interface(this, iid, ppv, IID_IDATA_OBJECT, data_add_ref)
}
unsafe extern "system" fn data_add_ref(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    (*(this as *const DragDataObject))
        .ref_count
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn data_release(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    let object = this as *mut DragDataObject;
    let remaining = (*object).ref_count.fetch_sub(1, Ordering::SeqCst) - 1;
    if remaining == 0 {
        drop(Box::from_raw(object));
    }
    remaining
}

fn format_is_hdrop(format: *const FORMATETC) -> bool {
    if format.is_null() {
        return false;
    }
    // SAFETY: caller passes a FORMATETC pointer for the duration of
    // the OLE callback; null was checked above.
    let format = unsafe { &*format };
    format.cfFormat == CF_HDROP
        && format.dwAspect == DVASPECT_CONTENT
        && format.tymed & (TYMED_HGLOBAL as u32) != 0
}

unsafe extern "system" fn data_get_data(
    this: *mut c_void,
    format: *const FORMATETC,
    medium: *mut STGMEDIUM,
) -> i32 {
    if this.is_null() || medium.is_null() {
        return E_POINTER;
    }
    if !format_is_hdrop(format) {
        return DV_E_FORMATETC;
    }
    let paths = &(*(this as *const DragDataObject)).paths;
    let mem = make_hdrop_global(paths);
    if mem.is_null() {
        return E_OUTOFMEMORY;
    }
    (*medium).tymed = TYMED_HGLOBAL as u32;
    (*medium).u.hGlobal = mem;
    (*medium).pUnkForRelease = ptr::null_mut();
    S_OK
}
unsafe extern "system" fn data_get_data_here(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _medium: *mut STGMEDIUM,
) -> i32 {
    E_NOTIMPL
}
unsafe extern "system" fn data_query_get_data(_this: *mut c_void, format: *const FORMATETC) -> i32 {
    if format_is_hdrop(format) {
        S_OK
    } else {
        DV_E_FORMATETC
    }
}
unsafe extern "system" fn data_get_canonical_format_etc(
    _this: *mut c_void,
    _format_in: *const FORMATETC,
    _format_out: *mut FORMATETC,
) -> i32 {
    E_NOTIMPL
}
unsafe extern "system" fn data_set_data(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _medium: *mut STGMEDIUM,
    _release: i32,
) -> i32 {
    E_NOTIMPL
}
unsafe extern "system" fn data_enum_format_etc(
    _this: *mut c_void,
    direction: u32,
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    *ppv = ptr::null_mut();
    if direction != DATADIR_GET as u32 {
        return E_NOTIMPL;
    }
    *ppv = Box::into_raw(Box::new(EnumFormatEtc {
        vtbl: &ENUM_FORMAT_ETC_VTBL,
        ref_count: AtomicU32::new(1),
        index: AtomicUsize::new(0),
    })) as *mut c_void;
    S_OK
}
unsafe extern "system" fn data_d_advise(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _advf: u32,
    _sink: *mut c_void,
    _connection: *mut u32,
) -> i32 {
    OLE_E_ADVISENOTSUPPORTED
}
unsafe extern "system" fn data_d_unadvise(_this: *mut c_void, _connection: u32) -> i32 {
    OLE_E_ADVISENOTSUPPORTED
}
unsafe extern "system" fn data_enum_d_advise(_this: *mut c_void, ppv: *mut *mut c_void) -> i32 {
    if !ppv.is_null() {
        *ppv = ptr::null_mut();
    }
    OLE_E_ADVISENOTSUPPORTED
}

static DATA_OBJECT_VTBL: DataObjectVtbl = DataObjectVtbl {
    query_interface: data_query_interface,
    add_ref: data_add_ref,
    release: data_release,
    get_data: data_get_data,
    get_data_here: data_get_data_here,
    query_get_data: data_query_get_data,
    get_canonical_format_etc: data_get_canonical_format_etc,
    set_data: data_set_data,
    enum_format_etc: data_enum_format_etc,
    d_advise: data_d_advise,
    d_unadvise: data_d_unadvise,
    enum_d_advise: data_enum_d_advise,
};

unsafe extern "system" fn enum_query_interface(
    this: *mut c_void,
    iid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    com_query_interface(this, iid, ppv, IID_IENUM_FORMAT_ETC, enum_add_ref)
}
unsafe extern "system" fn enum_add_ref(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    (*(this as *const EnumFormatEtc))
        .ref_count
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn enum_release(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    let object = this as *mut EnumFormatEtc;
    let remaining = (*object).ref_count.fetch_sub(1, Ordering::SeqCst) - 1;
    if remaining == 0 {
        drop(Box::from_raw(object));
    }
    remaining
}
unsafe extern "system" fn enum_next(
    this: *mut c_void,
    count: u32,
    formats: *mut FORMATETC,
    fetched: *mut u32,
) -> i32 {
    if this.is_null() || formats.is_null() || count == 0 {
        return E_POINTER;
    }
    let object = &*(this as *const EnumFormatEtc);
    let index = object.index.load(Ordering::SeqCst);
    if index >= 1 {
        if !fetched.is_null() {
            *fetched = 0;
        }
        return S_FALSE;
    }
    *formats = FORMATETC {
        cfFormat: CF_HDROP,
        ptd: ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL as u32,
    };
    object.index.store(1, Ordering::SeqCst);
    if !fetched.is_null() {
        *fetched = 1;
    }
    if count == 1 {
        S_OK
    } else {
        S_FALSE
    }
}
unsafe extern "system" fn enum_skip(this: *mut c_void, count: u32) -> i32 {
    if this.is_null() {
        return E_POINTER;
    }
    let object = &*(this as *const EnumFormatEtc);
    let index = object.index.load(Ordering::SeqCst);
    object.index.store(1, Ordering::SeqCst);
    if index == 0 && count == 1 {
        S_OK
    } else {
        S_FALSE
    }
}
unsafe extern "system" fn enum_reset(this: *mut c_void) -> i32 {
    if this.is_null() {
        return E_POINTER;
    }
    (*(this as *const EnumFormatEtc))
        .index
        .store(0, Ordering::SeqCst);
    S_OK
}
unsafe extern "system" fn enum_clone(this: *mut c_void, ppv: *mut *mut c_void) -> i32 {
    if this.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    let index = (*(this as *const EnumFormatEtc))
        .index
        .load(Ordering::SeqCst);
    *ppv = Box::into_raw(Box::new(EnumFormatEtc {
        vtbl: &ENUM_FORMAT_ETC_VTBL,
        ref_count: AtomicU32::new(1),
        index: AtomicUsize::new(index),
    })) as *mut c_void;
    S_OK
}

static ENUM_FORMAT_ETC_VTBL: EnumFormatEtcVtbl = EnumFormatEtcVtbl {
    query_interface: enum_query_interface,
    add_ref: enum_add_ref,
    release: enum_release,
    next: enum_next,
    skip: enum_skip,
    reset: enum_reset,
    clone: enum_clone,
};

unsafe extern "system" fn source_query_interface(
    this: *mut c_void,
    iid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    com_query_interface(this, iid, ppv, IID_IDROP_SOURCE, source_add_ref)
}
unsafe extern "system" fn source_add_ref(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    (*(this as *const DragDropSource))
        .ref_count
        .fetch_add(1, Ordering::SeqCst)
        + 1
}
unsafe extern "system" fn source_release(this: *mut c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    let object = this as *mut DragDropSource;
    let remaining = (*object).ref_count.fetch_sub(1, Ordering::SeqCst) - 1;
    if remaining == 0 {
        drop(Box::from_raw(object));
    }
    remaining
}
unsafe extern "system" fn source_query_continue_drag(
    _this: *mut c_void,
    escape_pressed: i32,
    key_state: u32,
) -> i32 {
    if escape_pressed != 0 {
        DRAGDROP_S_CANCEL
    } else if key_state & 0x0001 == 0 {
        // MK_LBUTTON released: perform the drop.
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}
unsafe extern "system" fn source_give_feedback(_this: *mut c_void, _effect: u32) -> i32 {
    DRAGDROP_S_USEDEFAULTCURSORS
}

static DROP_SOURCE_VTBL: DropSourceVtbl = DropSourceVtbl {
    query_interface: source_query_interface,
    add_ref: source_add_ref,
    release: source_release,
    query_continue_drag: source_query_continue_drag,
    give_feedback: source_give_feedback,
};

/// Start an OLE CF_HDROP drag-out. The caller must not hold the APP
/// borrow: DoDragDrop pumps messages in a modal loop.
fn start_drag_out(window: isize, paths: Vec<String>) {
    if paths.is_empty() || paths.len() > MAX_DROP_PATHS || validate_op_paths(&paths).is_err() {
        return;
    }
    let data = Box::into_raw(Box::new(DragDataObject {
        vtbl: &DATA_OBJECT_VTBL,
        ref_count: AtomicU32::new(1),
        paths,
    })) as *mut c_void;
    let source = Box::into_raw(Box::new(DragDropSource {
        vtbl: &DROP_SOURCE_VTBL,
        ref_count: AtomicU32::new(1),
    })) as *mut c_void;
    let mut effect: u32 = 0;
    // SAFETY: both COM objects start with one caller-owned reference;
    // DoDragDrop may AddRef/Release its own references. We release
    // exactly our initial references after it returns. A target that
    // kept a reference keeps the object alive through the refcount.
    let hr = unsafe { DoDragDrop(data, source, DROPEFFECT_COPY | DROPEFFECT_MOVE, &mut effect) };
    // SAFETY: balances the initial references created above.
    unsafe {
        data_release(data);
        source_release(source);
    }
    if hr >= 0 && effect == DROPEFFECT_MOVE {
        // The target performed the move; refresh our listing.
        APP.with(|cell| {
            if let Ok(mut borrowed) = cell.try_borrow_mut() {
                if let Some(app) = borrowed.as_mut() {
                    if app.window == window && !app.op_running {
                        rescan_preserving_selection(app);
                    }
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Clipboard CF_HDROP (Explorer interop)
// ---------------------------------------------------------------------------

#[repr(C)]
struct DropFiles {
    p_files: u32,
    pt_x: i32,
    pt_y: i32,
    f_nc: i32,
    f_wide: i32,
}

fn clipboard_set_files(window: isize, paths: &[String], cut: bool) -> bool {
    if paths.is_empty() {
        return false;
    }
    let wide_paths = double_nul_wide(paths);
    let bytes = std::mem::size_of::<DropFiles>() + wide_paths.len() * 2;
    // SAFETY: clipboard ownership rules followed: on successful
    // SetClipboardData the system owns the global memory; on failure
    // we free it via GlobalFree through the same handle path.
    unsafe {
        if OpenClipboard(hwnd(window)) == 0 {
            return false;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(0x0002 | 0x0040, bytes); // MOVEABLE|ZEROINIT
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        let header = DropFiles {
            p_files: std::mem::size_of::<DropFiles>() as u32,
            pt_x: 0,
            pt_y: 0,
            f_nc: 0,
            f_wide: 1,
        };
        std::ptr::copy_nonoverlapping(
            &header as *const DropFiles as *const u8,
            ptr,
            std::mem::size_of::<DropFiles>(),
        );
        std::ptr::copy_nonoverlapping(
            wide_paths.as_ptr() as *const u8,
            ptr.add(std::mem::size_of::<DropFiles>()),
            wide_paths.len() * 2,
        );
        GlobalUnlock(mem);
        let ok = !SetClipboardData(CF_HDROP as u32, mem as HANDLE).is_null();
        if !ok {
            // System did not take ownership; free it ourselves.
            GlobalFree(mem);
        }
        // Preferred DropEffect: copy vs move, as Explorer writes it.
        let format_name = wide("Preferred DropEffect");
        let format = RegisterClipboardFormatW(format_name.as_ptr());
        if format != 0 {
            let effect_mem = GlobalAlloc(0x0002 | 0x0040, 4);
            if !effect_mem.is_null() {
                let effect_ptr = GlobalLock(effect_mem) as *mut u32;
                if effect_ptr.is_null() {
                    GlobalFree(effect_mem);
                } else {
                    *effect_ptr = if cut {
                        DROPEFFECT_MOVE
                    } else {
                        DROPEFFECT_COPY
                    };
                    GlobalUnlock(effect_mem);
                    if SetClipboardData(format, effect_mem as HANDLE).is_null() {
                        GlobalFree(effect_mem);
                    }
                }
            }
        }
        CloseClipboard();
        ok
    }
}

fn clipboard_get_files(window: isize) -> Option<(Vec<String>, bool)> {
    // SAFETY: clipboard read under OpenClipboard; global memory locked
    // only while copying paths out. Every offset/length from the
    // clipboard is untrusted (any process can write CF_HDROP), so all
    // reads are bounded by GlobalSize (audit H5).
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP as u32) == 0 {
            return None;
        }
        if OpenClipboard(hwnd(window)) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_HDROP as u32);
        if handle.is_null() {
            CloseClipboard();
            return None;
        }
        let total = GlobalSize(handle);
        let base = GlobalLock(handle) as *const u8;
        if base.is_null() || total < std::mem::size_of::<DropFiles>() {
            if !base.is_null() {
                GlobalUnlock(handle);
            }
            CloseClipboard();
            return None;
        }
        let header = &*(base as *const DropFiles);
        let mut paths = Vec::new();
        let offset = header.p_files as usize;
        // Odd offset would make the u16 slice unaligned (formal UB,
        // audit M7); hostile clipboard data is rejected wholesale.
        if header.f_wide != 0
            && offset >= std::mem::size_of::<DropFiles>()
            && offset < total
            && offset % 2 == 0
            && total <= 8 * 1024 * 1024
        {
            // UTF-16 units available from offset to end of allocation.
            let units = (total - offset) / 2;
            let data = std::slice::from_raw_parts(base.add(offset) as *const u16, units);
            let mut total_chars = 0usize;
            let mut cursor = 0usize;
            while cursor < units {
                let start = cursor;
                while cursor < units && data[cursor] != 0 {
                    cursor += 1;
                    if cursor - start > 32768 {
                        break;
                    }
                }
                if cursor >= units {
                    // No NUL terminator inside the allocation: hostile
                    // or truncated clipboard; discard everything.
                    paths.clear();
                    break;
                }
                if cursor == start {
                    break; // empty string = end of list
                }
                total_chars += cursor - start;
                if total_chars > 2 * 1024 * 1024 {
                    // Cumulative cap: per-string caps alone let a
                    // giant clipboard force hundreds of MB of
                    // allocations (audit M7).
                    paths.clear();
                    break;
                }
                paths.push(String::from_utf16_lossy(&data[start..cursor]));
                cursor += 1;
                if paths.len() > 10000 {
                    break;
                }
            }
        }
        GlobalUnlock(handle);
        let mut cut = false;
        let format_name = wide("Preferred DropEffect");
        let format = RegisterClipboardFormatW(format_name.as_ptr());
        if format != 0 {
            let effect_handle = GetClipboardData(format);
            if !effect_handle.is_null() && GlobalSize(effect_handle) >= 4 {
                let effect_ptr = GlobalLock(effect_handle) as *const u32;
                if !effect_ptr.is_null() {
                    cut = *effect_ptr & DROPEFFECT_MOVE != 0;
                    GlobalUnlock(effect_handle);
                }
            }
        }
        CloseClipboard();
        if paths.is_empty() {
            None
        } else {
            Some((paths, cut))
        }
    }
}

/// Clear the clipboard only if it still holds exactly `paths` as a
/// cut, so a completed move cannot be pasted again elsewhere (M4)
/// without clobbering something the user copied in the meantime.
fn clipboard_clear_cut_if(window: isize, paths: &[String]) {
    if let Some((current, cut)) = clipboard_get_files(window) {
        if cut && current == paths {
            // SAFETY: standard clipboard ownership sequence.
            unsafe {
                if OpenClipboard(hwnd(window)) != 0 {
                    EmptyClipboard();
                    CloseClipboard();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Custom confirmation + context menu popups (default = Cancel)
// ---------------------------------------------------------------------------

struct PopupState {
    items: Vec<String>,
    message: String,
    confirm_label: String,
    cancel_label: String,
    danger: bool,
    /// None = confirmation dialog; Some = context menu.
    is_menu: bool,
    result: Option<Option<usize>>,
    hover: Option<usize>,
    tokens: ThemeTokens,
    scale: f32,
    width: f32,
    height: f32,
}

thread_local! {
    static POPUP: RefCell<Option<PopupState>> = const { RefCell::new(None) };
}

fn popup_item_rect(state: &PopupState, index: usize) -> Rect {
    if state.is_menu {
        Rect::new(6.0, 6.0 + index as f32 * 32.0, state.width - 12.0, 30.0)
    } else {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    }
}

fn popup_buttons(state: &PopupState) -> (Rect, Rect) {
    // (cancel, confirm) — cancel first/left and default.
    let bw = 118.0;
    let y = state.height - 52.0;
    (
        Rect::new(state.width - bw * 2.0 - 28.0, y, bw, 36.0),
        Rect::new(state.width - bw - 16.0, y, bw, 36.0),
    )
}

unsafe extern "system" fn popup_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(window, &mut ps);
            POPUP.with(|cell| {
                let borrowed = cell.borrow();
                if let Some(state) = borrowed.as_ref() {
                    if let Some(mut canvas) = Canvas::new(state.width, state.height, state.scale) {
                        let tokens = state.tokens;
                        canvas.clear(tokens.window_background);
                        canvas.panel(
                            Rect::new(0.0, 0.0, state.width, state.height),
                            12.0,
                            tokens.window_background,
                            tokens.border,
                        );
                        if state.is_menu {
                            for (i, item) in state.items.iter().enumerate() {
                                let rect = popup_item_rect(state, i);
                                if state.hover == Some(i) {
                                    canvas.fill_rounded(
                                        rect,
                                        7.0,
                                        mix(tokens.accent, tokens.window_background, 0.80),
                                    );
                                }
                                canvas.draw_text(
                                    item,
                                    Rect::new(
                                        rect.x + 12.0,
                                        rect.y,
                                        rect.width - 24.0,
                                        rect.height,
                                    ),
                                    13.0,
                                    false,
                                    tokens.foreground,
                                    Align::Left,
                                );
                            }
                        } else {
                            canvas.draw_text_wrapped(
                                &state.message,
                                Rect::new(20.0, 20.0, state.width - 40.0, state.height - 90.0),
                                14.0,
                                tokens.foreground,
                                false,
                            );
                            let (cancel, confirm) = popup_buttons(state);
                            canvas.panel(
                                cancel,
                                8.0,
                                mix(tokens.window_background, tokens.foreground, 0.08),
                                tokens.accent,
                            );
                            canvas.draw_text(
                                &state.cancel_label,
                                cancel,
                                13.0,
                                true,
                                tokens.foreground,
                                Align::Center,
                            );
                            canvas.fill_rounded(
                                confirm,
                                8.0,
                                if state.danger {
                                    Color::rgba(200, 48, 48, 255)
                                } else {
                                    tokens.accent
                                },
                            );
                            canvas.draw_text(
                                &state.confirm_label,
                                confirm,
                                13.0,
                                true,
                                Color::rgba(255, 255, 255, 255),
                                Align::Center,
                            );
                        }
                        canvas.blit_to(dc as isize);
                    }
                }
            });
            EndPaint(window, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_logical(lparam, popup_scale());
            POPUP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(state) = borrowed.as_mut() {
                    if state.is_menu {
                        let hover = (0..state.items.len())
                            .find(|&i| popup_item_rect(state, i).contains(x, y));
                        if hover != state.hover {
                            state.hover = hover;
                            InvalidateRect(window, ptr::null(), 0);
                        }
                    }
                }
            });
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_logical(lparam, popup_scale());
            let mut result: Option<Option<usize>> = None;
            POPUP.with(|cell| {
                let borrowed = cell.borrow();
                if let Some(state) = borrowed.as_ref() {
                    if state.is_menu {
                        result = Some(
                            (0..state.items.len())
                                .find(|&i| popup_item_rect(state, i).contains(x, y)),
                        );
                    } else {
                        let (cancel, confirm) = popup_buttons(state);
                        if confirm.contains(x, y) {
                            result = Some(Some(1));
                        } else if cancel.contains(x, y) {
                            result = Some(Some(0));
                        }
                    }
                }
            });
            if let Some(r) = result {
                POPUP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.result = Some(r);
                    }
                });
                DestroyWindow(window);
            }
            0
        }
        WM_KEYDOWN => {
            let vk = wparam as u16;
            // Enter NEVER confirms a destructive dialog: it activates
            // the default button, which is Cancel. Esc cancels too.
            let result = POPUP.with(|cell| {
                let borrowed = cell.borrow();
                borrowed.as_ref().and_then(|state| {
                    if state.is_menu {
                        if vk == VK_ESCAPE {
                            Some(None)
                        } else if vk == VK_RETURN {
                            Some(state.hover)
                        } else {
                            None
                        }
                    } else if vk == VK_ESCAPE || vk == VK_RETURN {
                        Some(Some(0))
                    } else {
                        None
                    }
                })
            });
            if let Some(r) = result {
                POPUP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.result = Some(r);
                    }
                });
                DestroyWindow(window);
            }
            0
        }
        WM_CLOSE => {
            POPUP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if state.result.is_none() {
                        state.result = Some(None);
                    }
                }
            });
            DestroyWindow(window);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

fn popup_scale() -> f32 {
    POPUP.with(|cell| cell.borrow().as_ref().map(|s| s.scale).unwrap_or(1.0))
}

fn mouse_logical(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam & 0xFFFF) as i16 as f32 / scale;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as f32 / scale;
    (x, y)
}

/// Show a modal popup at a screen position (logical px) and run a
/// nested message loop. Returns the chosen index.
///
/// Reentrancy rule (audit H2): the caller typically holds the APP
/// RefCell borrow, so this loop must NEVER dispatch main-window
/// messages — WM_SCAN/WM_TIMER/WM_IPC/WM_PAINT handlers would take a
/// second borrow_mut and abort the process. Only popup-window
/// messages are dispatched; queued work messages for the main window
/// are deferred and reposted after the popup closes, other main
/// input is dropped (the popup is modal; parent is also disabled).
fn run_popup(parent: isize, state: PopupState, screen_x: f32, screen_y: f32) -> Option<usize> {
    MODAL_POPUP.store(true, Ordering::SeqCst);
    let result = run_popup_inner(parent, state, screen_x, screen_y);
    MODAL_POPUP.store(false, Ordering::SeqCst);
    // The main window may have been validated (not painted) during
    // the modal loop; repaint it now that APP is free again.
    // SAFETY: parent is our main window.
    unsafe {
        InvalidateRect(hwnd(parent), ptr::null(), 0);
    }
    result
}

fn run_popup_inner(
    parent: isize,
    state: PopupState,
    screen_x: f32,
    screen_y: f32,
) -> Option<usize> {
    let scale = state.scale;
    let (w, h) = (state.width, state.height);
    POPUP.with(|cell| *cell.borrow_mut() = Some(state));
    // SAFETY: class registered once in run(); window is ours.
    unsafe {
        let class_name = wide("ZylunaraFilesPopup");
        let instance = GetModuleHandleW(ptr::null());
        let window = CreateWindowExW(
            0,
            class_name.as_ptr(),
            ptr::null(),
            WS_POPUP | WS_VISIBLE,
            (screen_x * scale) as i32,
            (screen_y * scale) as i32,
            (w * scale) as i32,
            (h * scale) as i32,
            hwnd(parent),
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        if window.is_null() {
            POPUP.with(|cell| *cell.borrow_mut() = None);
            return None;
        }
        EnableWindow(hwnd(parent), 0);
        SetForegroundWindow(window);
        SetFocus(window);
        SetCapture(window);
        let mut deferred: Vec<MSG> = Vec::new();
        let mut quit = false;
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let done = POPUP.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.result.is_some())
                    .unwrap_or(true)
            });
            if done {
                break;
            }
            let got = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
            if got < 0 {
                break;
            }
            if got == 0 {
                quit = true; // WM_QUIT: reposted below, not swallowed
                break;
            }
            if msg.hwnd == window {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            } else if msg.hwnd == hwnd(parent) && msg.message == WM_PAINT {
                // Validate instead of dropping: an invalid region
                // left in place makes GetMessageW return WM_PAINT
                // forever and the modal loop spins a core (H3).
                ValidateRect(hwnd(parent), ptr::null());
            } else if matches!(
                msg.message,
                WM_SCAN
                    | WM_WATCH
                    | WM_OP_DONE
                    | WM_PREVIEW
                    | WM_IPC
                    | WM_OPEN_PATH
                    | WM_THUMBNAIL
                    | WM_DROPFILES
                    | WM_TIMER
                    | WM_CLOSE
                    | WM_SIZE
                    | WM_DPICHANGED
                    | WM_SETTINGCHANGE
            ) {
                // Work for the main window: queue, do not dispatch
                // while APP is borrowed by our caller. Coalesce per
                // kind (handlers drain whole queues, so one copy is
                // enough) — completion messages are NEVER dropped
                // by a blind cap, which used to wedge op_running
                // and make the window unclosable (audit M5).
                let duplicate = msg.message != WM_DROPFILES
                    && deferred.iter().any(|m: &MSG| {
                        m.hwnd == msg.hwnd
                            && m.message == msg.message
                            && (msg.message != WM_TIMER && msg.message != WM_WATCH
                                || m.wParam == msg.wParam)
                    });
                if !duplicate && deferred.len() < 1024 {
                    deferred.push(msg);
                } else if msg.message == WM_DROPFILES {
                    // Deferred queue full: release the HDROP instead
                    // of leaking it; the drop is refused, not lost
                    // silently into an invalid handle.
                    DragFinish(msg.wParam as *mut c_void);
                }
            }
            // Everything else (main-window input while modal) is
            // dropped; the parent repaints after we return.
        }
        ReleaseCapture();
        EnableWindow(hwnd(parent), 1);
        SetForegroundWindow(hwnd(parent));
        for msg in deferred {
            PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
        }
        if quit {
            PostQuitMessage(0);
        }
    }
    let result = POPUP.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        borrowed.take().and_then(|s| s.result).flatten()
    });
    result
}

fn confirm_dialog(app: &App, message: String, confirm_label: String, danger: bool) -> bool {
    let locale = app.locale();
    let (w, h) = client_logical(app.window, app.scale);
    // Grow with the affected-name list so it stays readable.
    let height = (150.0 + message.lines().count() as f32 * 20.0).clamp(190.0, 380.0);
    let state = PopupState {
        items: Vec::new(),
        message,
        confirm_label,
        cancel_label: i18n::t(locale, "files.cancel").into_owned(),
        danger,
        is_menu: false,
        result: None,
        hover: None,
        tokens: app.tokens,
        scale: app.scale,
        width: 420.0,
        height,
    };
    // Center over the main window (screen coords approximated from
    // client size; popup is a child so coordinates are screen-based —
    // use cursor-centered placement via GetCursorPos in caller-free way).
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: pt writable.
    unsafe {
        GetCursorPos(&mut pt);
    }
    let _ = (w, h);
    let x = pt.x as f32 / app.scale - 210.0;
    let y = pt.y as f32 / app.scale - 95.0;
    run_popup(app.window, state, x.max(0.0), y.max(0.0)) == Some(1)
}

fn context_menu(app: &App, items: Vec<String>, screen_x: f32, screen_y: f32) -> Option<usize> {
    let height = items.len() as f32 * 32.0 + 12.0;
    let state = PopupState {
        items,
        message: String::new(),
        confirm_label: String::new(),
        cancel_label: String::new(),
        danger: false,
        is_menu: true,
        result: None,
        hover: None,
        tokens: app.tokens,
        scale: app.scale,
        width: 240.0,
        height,
    };
    run_popup(app.window, state, screen_x, screen_y)
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn delete_selected(app: &mut App, permanent: bool) {
    if app.scanning {
        // Listing is still being rebuilt; never act on a partial view.
        app.set_status(i18n::t(app.locale(), "files.loading").into_owned());
        app.invalidate();
        return;
    }
    let paths = app.selected_paths();
    if paths.is_empty() {
        return;
    }
    let locale = app.locale();
    let template = i18n::t(
        locale,
        if permanent {
            "files.confirm_permanent"
        } else {
            "files.confirm_trash"
        },
    )
    .replace("{n}", &paths.len().to_string());
    // List the affected names (bounded) so a shifted selection would
    // be visible before confirming, not just a count (audit H1).
    let mut names: Vec<String> = paths
        .iter()
        .take(8)
        .map(|p| {
            Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.clone())
        })
        .collect();
    if paths.len() > names.len() {
        names.push(match locale {
            Locale::Id => format!("…dan {} lainnya", paths.len() - names.len()),
            Locale::En => format!("…and {} more", paths.len() - names.len()),
        });
    }
    let message = format!("{template}\n\n{}", names.join("\n"));
    let confirm_label = i18n::t(
        locale,
        if permanent {
            "files.delete_permanent"
        } else {
            "files.delete"
        },
    )
    .into_owned();
    if confirm_dialog(app, message, confirm_label, permanent) {
        run_op(
            app,
            if permanent {
                OpKind::DeletePermanent
            } else {
                OpKind::DeleteToBin
            },
            paths,
            None,
        );
    }
}

fn paste(app: &mut App) {
    if app.scanning || app.op_running {
        app.set_status(i18n::t(app.locale(), "files.loading").into_owned());
        app.invalidate();
        return;
    }
    if let Some((paths, cut)) = clipboard_get_files(app.window) {
        let dest = app.current_path();
        let norm = |p: &str| {
            p.replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        };
        let dest_norm = norm(&dest);
        // Pasting into the same folder with cut is a no-op in Explorer;
        // SHFileOperation would error, so guard it here.
        let same = paths.iter().all(|p| {
            Path::new(p)
                .parent()
                .map(|parent| norm(&parent.to_string_lossy()) == dest_norm)
                .unwrap_or(false)
        });
        if cut && same {
            return;
        }
        // Never copy/move a folder into itself or its own subfolder,
        // and refuse reparse-point sources whose target would be
        // followed recursively (junction to an ancestor can loop).
        // Deleting a link itself still works via delete_selected.
        for path in &paths {
            let source_norm = norm(path);
            let into_own_subtree =
                dest_norm == source_norm || dest_norm.starts_with(&format!("{source_norm}\\"));
            let is_reparse = std::fs::symlink_metadata(path)
                .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
                .unwrap_or(false);
            if into_own_subtree || is_reparse {
                app.set_status(match app.locale() {
                    Locale::Id => {
                        "Tidak bisa menempel folder ke subfoldernya sendiri / tautan.".into()
                    }
                    Locale::En => "Cannot paste a folder into its own subfolder / a link.".into(),
                });
                app.invalidate();
                return;
            }
        }
        if cut {
            app.cut_pending = Some(paths.clone());
        }
        run_op(
            app,
            if cut { OpKind::Move } else { OpKind::Copy },
            paths,
            Some(dest),
        );
    }
}

fn new_item(app: &mut App, folder: bool) {
    if app.scanning || app.op_running {
        app.set_status(i18n::t(app.locale(), "files.loading").into_owned());
        app.invalidate();
        return;
    }
    let locale = app.locale();
    let desired = if folder {
        i18n::t(locale, "files.new_folder").into_owned()
    } else {
        format!("{}.txt", i18n::t(locale, "files.new_text_file"))
    };
    let existing: Vec<String> = app.entries.iter().map(|e| e.name.clone()).collect();
    let name = unique_name(&existing, &desired);
    let path = PathBuf::from(app.current_path()).join(&name);
    let result = if folder {
        std::fs::create_dir(&path)
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map(|_| ())
    };
    match result {
        Ok(()) => {
            PENDING_SELECTION.with(|cell| {
                let mut set = HashSet::new();
                set.insert(path.to_string_lossy().into_owned());
                *cell.borrow_mut() = set;
            });
            rescan_preserving_selection(app);
            // Enter rename mode once the entry appears (flag via edit
            // text prefilled; applied in scan-done handler).
            app.edit_mode = EditMode::Rename;
            app.edit_text = name;
        }
        Err(e) => {
            let category = categorize_win32(e.raw_os_error().unwrap_or(0) as u32);
            app.set_status(format!(
                "{}: {}",
                i18n::t(locale, "files.op_failed"),
                i18n::t(locale, category.message_key())
            ));
            app.invalidate();
        }
    }
}

fn commit_rename(app: &mut App) {
    let Some(entry) = app.focused_entry().cloned() else {
        app.edit_mode = EditMode::None;
        return;
    };
    let new_name = app.edit_text.trim().to_string();
    app.edit_mode = EditMode::None;
    if new_name == entry.name {
        app.invalidate();
        return;
    }
    if let Err(error) = validate_file_name(&new_name) {
        app.set_status(i18n::t(app.locale(), error.message_key()).into_owned());
        app.invalidate();
        return;
    }
    if app.scanning || app.op_running {
        app.set_status(i18n::t(app.locale(), "files.loading").into_owned());
        app.invalidate();
        return;
    }
    // Destination is a sibling of the entry itself, never rebuilt
    // from the currently displayed folder (stale entry safety).
    let Some(parent) = Path::new(&entry.path).parent() else {
        app.invalidate();
        return;
    };
    let dest = parent.join(&new_name);
    let case_only = dest.to_string_lossy().eq_ignore_ascii_case(&entry.path);
    if !case_only && dest.symlink_metadata().is_ok() {
        app.set_status(i18n::t(app.locale(), "files.error.already_exists").into_owned());
        app.invalidate();
        return;
    }
    // MoveFileExW without MOVEFILE_REPLACE_EXISTING: atomic-ish
    // no-overwrite, closing the check-then-rename TOCTOU where
    // std::fs::rename would silently replace a file that appeared
    // in between (audit M3). Case-only renames go through the same
    // call; if Windows refuses, the error is shown, nothing is lost.
    let from_w = wide(&entry.path);
    let to_w = wide(&dest.to_string_lossy());
    // SAFETY: buffers outlive the call; flags = 0 (no replace).
    let moved = unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), 0) };
    let rename_result: Result<(), std::io::Error> = if moved != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    };
    match rename_result {
        Ok(()) => {
            PENDING_SELECTION.with(|cell| {
                let mut set = HashSet::new();
                set.insert(dest.to_string_lossy().into_owned());
                *cell.borrow_mut() = set;
            });
            rescan_preserving_selection(app);
        }
        Err(e) => {
            let category = categorize_win32(e.raw_os_error().unwrap_or(0) as u32);
            app.set_status(format!(
                "{}: {}",
                i18n::t(app.locale(), "files.op_failed"),
                i18n::t(app.locale(), category.message_key())
            ));
            app.invalidate();
        }
    }
}

fn handle_action(app: &mut App, action: &str) {
    match action {
        "files.new_folder" => new_item(app, true),
        "files.new_text" => new_item(app, false),
        "files.copy" => {
            let paths = app.selected_paths();
            clipboard_set_files(app.window, &paths, false);
        }
        "files.cut" => {
            let paths = app.selected_paths();
            clipboard_set_files(app.window, &paths, true);
        }
        "files.paste" => paste(app),
        "files.delete" => delete_selected(app, false),
        "files.delete_permanent" => delete_selected(app, true),
        "files.rename" => {
            if let Some(entry) = app.focused_entry().cloned() {
                app.edit_mode = EditMode::Rename;
                app.edit_text = entry.name;
                app.invalidate();
            }
        }
        "files.select_all" => {
            app.selection.select_all(app.visible.len());
            app.status.clear();
            request_preview(app);
            app.invalidate();
        }
        "files.open" => {
            if let Some(entry) = app.focused_entry().cloned() {
                open_entry(app, &entry);
            }
        }
        "files.open_with" => {
            if let Some(entry) = app.focused_entry().cloned() {
                if !entry.is_dir {
                    shell_open(&entry.path, "openas");
                }
            }
        }
        "files.view_grid" => {
            app.mode = ViewMode::Grid;
            app.invalidate();
        }
        "files.view_list" => {
            app.mode = ViewMode::List;
            app.invalidate();
        }
        "files.show_hidden" => {
            app.show_hidden = !app.show_hidden;
            app.rebuild_visible();
            app.selection.clear();
            app.invalidate();
        }
        "files.preview" => {
            app.preview_on = !app.preview_on;
            if app.preview_on {
                request_preview(app);
            }
            app.invalidate();
        }
        "files.new_tab" => {
            let path = app.current_path();
            app.tabs.open(path);
            navigate(app, app.current_path(), false);
        }
        "files.close_tab" => {
            let index = app.tabs.active_index();
            if app.tabs.close(index) {
                navigate(app, app.current_path(), false);
            }
        }
        "files.close_window" => {
            // Through WM_CLOSE so the op-running gate applies.
            // SAFETY: posting to our own window.
            unsafe {
                PostMessageW(hwnd(app.window), WM_CLOSE, 0, 0);
            }
        }
        "files.refresh" => rescan_preserving_selection(app),
        _ => {}
    }
}

fn registered_menu(locale: Locale) -> Vec<MenuItemWire> {
    // Groups separated by separator items: File / Edit / View / Window.
    let item = |id: &str, key: &str, shortcut: &str| MenuItemWire {
        id: id.into(),
        label_id: i18n::t(Locale::Id, key).into_owned(),
        label_en: i18n::t(Locale::En, key).into_owned(),
        enabled: true,
        separator: false,
        shortcut: shortcut.into(),
    };
    let sep = MenuItemWire {
        id: String::new(),
        label_id: String::new(),
        label_en: String::new(),
        enabled: false,
        separator: true,
        shortcut: String::new(),
    };
    let _ = locale;
    vec![
        item("files.new_folder", "files.new_folder", "Ctrl+Shift+N"),
        item("files.new_text", "files.new_text_file", ""),
        item("files.open", "files.open", "Enter"),
        item("files.rename", "files.rename", "F2"),
        item("files.delete", "files.delete", "Delete"),
        sep.clone(),
        item("files.cut", "files.cut", "Ctrl+X"),
        item("files.copy", "files.copy", "Ctrl+C"),
        item("files.paste", "files.paste", "Ctrl+V"),
        item("files.select_all", "files.select_all", "Ctrl+A"),
        sep.clone(),
        item("files.view_grid", "files.view_grid", ""),
        item("files.view_list", "files.view_list", ""),
        item("files.show_hidden", "files.show_hidden", ""),
        item("files.preview", "files.preview", ""),
        item("files.refresh", "files.refresh", "F5"),
        sep,
        item("files.new_tab", "files.new_tab", "Ctrl+T"),
        item("files.close_tab", "files.close_tab", "Ctrl+W"),
        item("files.close_window", "shell.quit", ""),
    ]
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

fn key_down(vk: u16) -> bool {
    // SAFETY: plain state query.
    unsafe { GetKeyState(vk as i32) < 0 }
}

fn ensure_focus_visible(app: &mut App, layout: &Layout) {
    let Some(focus) = app.selection.focus() else {
        return;
    };
    let view = main_view_layout(app, layout);
    let cell = view.rect_of(focus);
    let header_h = if app.mode == ViewMode::List {
        26.0
    } else {
        0.0
    };
    let view_h = layout.main.height - header_h;
    if cell.y < app.scroll_y {
        app.scroll_y = cell.y;
    } else if cell.y + cell.height > app.scroll_y + view_h {
        app.scroll_y = cell.y + cell.height - view_h;
    }
    clamp_scroll(app, layout);
}

fn on_mouse_down(app: &mut App, x: f32, y: f32, right: bool, double: bool) {
    let (w, h) = client_logical(app.window, app.scale);
    let layout = compute_layout(app, w, h);
    // Toolbar
    if layout.toolbar.contains(x, y) && !right {
        for (tool, rect, _, enabled) in toolbar_rects(app, &layout) {
            if rect.contains(x, y) && enabled {
                match tool {
                    Tool::Back => {
                        if let Some(path) = app
                            .tabs
                            .active_tab_mut()
                            .history
                            .back()
                            .map(|s| s.to_string())
                        {
                            navigate(app, path, false);
                        }
                    }
                    Tool::Forward => {
                        if let Some(path) = app
                            .tabs
                            .active_tab_mut()
                            .history
                            .forward()
                            .map(|s| s.to_string())
                        {
                            navigate(app, path, false);
                        }
                    }
                    Tool::Up => {
                        if let Some(parent) = parent_path(&app.current_path()) {
                            navigate(app, parent, true);
                        }
                    }
                    Tool::NewFolder => new_item(app, true),
                    Tool::ViewToggle => {
                        app.mode = if app.mode == ViewMode::Grid {
                            ViewMode::List
                        } else {
                            ViewMode::Grid
                        };
                        app.invalidate();
                    }
                    Tool::HiddenToggle => handle_action(app, "files.show_hidden"),
                    Tool::PreviewToggle => handle_action(app, "files.preview"),
                    Tool::SortCycle => {
                        app.sort_key = match app.sort_key {
                            SortKey::Name => SortKey::Size,
                            SortKey::Size => SortKey::Modified,
                            SortKey::Modified => SortKey::Kind,
                            SortKey::Kind => SortKey::Name,
                        };
                        app.resort();
                        app.invalidate();
                    }
                }
                return;
            }
        }
        let crumb = breadcrumb_rect(app, &layout);
        if crumb.contains(x, y) {
            // Segment click navigates; empty area edits the path.
            let segments = breadcrumb_segments(&app.current_path());
            let mut sx = crumb.x + 10.0;
            for (i, (label, path)) in segments.iter().enumerate() {
                if i > 0 {
                    sx += 14.0;
                }
                let lw = measure_text(label, 13.0, i + 1 == segments.len(), app.scale);
                if x >= sx && x <= sx + lw + 6.0 {
                    if path != &app.current_path() {
                        navigate(app, path.clone(), true);
                    }
                    return;
                }
                sx += lw + 6.0;
            }
            app.edit_mode = EditMode::Path;
            app.edit_text = app.current_path();
            app.invalidate();
            return;
        }
        if filter_rect(&layout).contains(x, y) {
            app.edit_mode = EditMode::Filter;
            app.edit_text = app.filter_text.clone();
            app.invalidate();
        }
        return;
    }
    // Tabs
    if layout.tabbar.contains(x, y) && !right {
        for (i, rect) in tab_rects(app, &layout).into_iter().enumerate() {
            if rect.contains(x, y) {
                if app.tabs.len() > 1 && x > rect.right() - 28.0 {
                    if app.tabs.close(i) {
                        navigate(app, app.current_path(), false);
                    }
                } else if i != app.tabs.active_index() {
                    app.tabs.activate(i);
                    navigate(app, app.current_path(), false);
                }
                return;
            }
        }
        let plus_x = tab_rects(app, &layout)
            .last()
            .map(|r| r.right() + 8.0)
            .unwrap_or(8.0);
        if x >= plus_x && x <= plus_x + 30.0 {
            handle_action(app, "files.new_tab");
        }
        return;
    }
    // Sidebar
    if layout.sidebar.contains(x, y) && !right {
        for i in 0..app.sidebar.len() {
            if sidebar_row_rect(&layout, i).contains(x, y) {
                let item = app.sidebar[i].clone();
                if let Some(uri) = item.shell_uri {
                    shell_open(uri, "open");
                } else {
                    navigate(app, item.path, true);
                }
                return;
            }
        }
        return;
    }
    // Main
    if layout.main.contains(x, y) {
        app.edit_mode = EditMode::None;
        let header_h = if app.mode == ViewMode::List {
            26.0
        } else {
            0.0
        };
        if app.mode == ViewMode::List && y < layout.main.y + header_h && !right {
            for (_, rect, key) in list_columns(&layout) {
                if x >= rect.x && x < rect.right() {
                    app.sort_key = key;
                    app.resort();
                    app.invalidate();
                    return;
                }
            }
            return;
        }
        // Scrollbar
        if x > layout.main.right() - 14.0 && !right {
            app.scrollbar_drag = Some(y);
            return;
        }
        let view = main_view_layout(app, &layout);
        let content_x = x - layout.main.x;
        let content_y = y - layout.main.y - header_h + app.scroll_y;
        let hit = view.index_at(app.visible.len(), content_x, content_y);
        if right {
            if let Some(index) = hit {
                if !app.selection.contains(index) {
                    app.selection.click(index, false, false);
                }
                app.invalidate();
            }
            show_context_menu(app, x, y);
            return;
        }
        match hit {
            Some(index) => {
                app.selection
                    .click(index, key_down(VK_CONTROL), key_down(VK_SHIFT));
                app.status.clear();
                request_preview(app);
                if !double && app.selection.contains(index) {
                    app.drag_candidate = Some((x, y, app.selected_paths()));
                }
                if double {
                    if let Some(entry) = app.focused_entry().cloned() {
                        open_entry(app, &entry);
                        return;
                    }
                }
                app.invalidate();
            }
            None => {
                if !key_down(VK_CONTROL) {
                    app.selection.clear();
                }
                app.rubber = Some((content_x, content_y, content_x, content_y));
                // SAFETY: capture for drag tracking.
                unsafe {
                    SetCapture(hwnd(app.window));
                }
                app.invalidate();
            }
        }
    }
}

fn show_context_menu(app: &mut App, x: f32, y: f32) {
    let locale = app.locale();
    let has_selection = !app.selection.is_empty();
    let mut items: Vec<(String, &'static str)> = Vec::new();
    if has_selection {
        items.push((i18n::t(locale, "files.open").into_owned(), "files.open"));
        items.push((
            i18n::t(locale, "files.open_with").into_owned(),
            "files.open_with",
        ));
        items.push((i18n::t(locale, "files.cut").into_owned(), "files.cut"));
        items.push((i18n::t(locale, "files.copy").into_owned(), "files.copy"));
        items.push((i18n::t(locale, "files.rename").into_owned(), "files.rename"));
        items.push((i18n::t(locale, "files.delete").into_owned(), "files.delete"));
    }
    items.push((i18n::t(locale, "files.paste").into_owned(), "files.paste"));
    items.push((
        i18n::t(locale, "files.new_folder").into_owned(),
        "files.new_folder",
    ));
    items.push((
        i18n::t(locale, "files.new_text_file").into_owned(),
        "files.new_text",
    ));
    items.push((
        i18n::t(locale, "files.select_all").into_owned(),
        "files.select_all",
    ));
    let labels: Vec<String> = items.iter().map(|(label, _)| label.clone()).collect();
    // Convert client logical to screen logical via cursor position.
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: pt writable.
    unsafe {
        GetCursorPos(&mut pt);
    }
    let _ = (x, y);
    if let Some(choice) = context_menu(
        app,
        labels,
        pt.x as f32 / app.scale,
        pt.y as f32 / app.scale,
    ) {
        if let Some((_, action)) = items.get(choice) {
            let action = *action;
            handle_action(app, action);
        }
    }
}

fn on_key(app: &mut App, vk: u16) {
    let ctrl = key_down(VK_CONTROL);
    let shift = key_down(VK_SHIFT);
    let alt = key_down(VK_MENU);
    if app.edit_mode != EditMode::None {
        match vk {
            VK_RETURN => match app.edit_mode {
                EditMode::Path => {
                    let path = normalize_path_text(&app.edit_text);
                    app.edit_mode = EditMode::None;
                    navigate(app, path, true);
                }
                EditMode::Filter => {
                    app.filter_text = app.edit_text.clone();
                    app.edit_mode = EditMode::None;
                    app.rebuild_visible();
                    app.selection.clear();
                    app.invalidate();
                }
                EditMode::Rename => commit_rename(app),
                EditMode::None => {}
            },
            VK_ESCAPE => {
                if app.edit_mode == EditMode::Filter {
                    app.filter_text.clear();
                    app.rebuild_visible();
                }
                app.edit_mode = EditMode::None;
                app.invalidate();
            }
            VK_BACK => {
                app.edit_text.pop();
                if app.edit_mode == EditMode::Filter {
                    app.filter_text = app.edit_text.clone();
                    app.rebuild_visible();
                    app.selection.clear();
                }
                app.invalidate();
            }
            _ => {}
        }
        return;
    }
    if alt && vk == VK_LEFT {
        if let Some(path) = app
            .tabs
            .active_tab_mut()
            .history
            .back()
            .map(|s| s.to_string())
        {
            navigate(app, path, false);
        }
        return;
    }
    if alt && vk == VK_RIGHT {
        if let Some(path) = app
            .tabs
            .active_tab_mut()
            .history
            .forward()
            .map(|s| s.to_string())
        {
            navigate(app, path, false);
        }
        return;
    }
    if alt && vk == VK_UP {
        if let Some(parent) = parent_path(&app.current_path()) {
            navigate(app, parent, true);
        }
        return;
    }
    if ctrl {
        match vk {
            0x43 => handle_action(app, "files.copy"),       // C
            0x58 => handle_action(app, "files.cut"),        // X
            0x56 => handle_action(app, "files.paste"),      // V
            0x41 => handle_action(app, "files.select_all"), // A
            0x54 => handle_action(app, "files.new_tab"),    // T
            0x57 => handle_action(app, "files.close_tab"),  // W
            0x46 => {
                // F: filter
                app.edit_mode = EditMode::Filter;
                app.edit_text = app.filter_text.clone();
                app.invalidate();
            }
            0x4E if shift => new_item(app, true), // Ctrl+Shift+N
            VK_TAB => {
                let next = (app.tabs.active_index() + 1) % app.tabs.len().max(1);
                app.tabs.activate(next);
                navigate(app, app.current_path(), false);
            }
            _ => {}
        }
        return;
    }
    let (w, h) = client_logical(app.window, app.scale);
    let layout = compute_layout(app, w, h);
    let view = main_view_layout(app, &layout);
    let count = app.visible.len();
    match vk {
        VK_RETURN => {
            if let Some(entry) = app.focused_entry().cloned() {
                open_entry(app, &entry);
            }
        }
        VK_BACK => {
            if let Some(parent) = parent_path(&app.current_path()) {
                navigate(app, parent, true);
            }
        }
        VK_DELETE => delete_selected(app, shift),
        VK_F2 => handle_action(app, "files.rename"),
        VK_F5 => rescan_preserving_selection(app),
        VK_SPACE => {
            if !app.preview_on {
                app.preview_on = true;
            }
            request_preview(app);
            app.invalidate();
        }
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
            if count == 0 {
                return;
            }
            let current = app.selection.focus().unwrap_or(0);
            let (dx, dy) = match vk {
                VK_LEFT => (-1, 0),
                VK_RIGHT => (1, 0),
                VK_UP => (0, -1),
                _ => (0, 1),
            };
            let next = view.move_index(count, current, dx, dy);
            app.selection.click(next, false, shift);
            ensure_focus_visible(app, &layout);
            app.status.clear();
            request_preview(app);
            app.invalidate();
        }
        VK_HOME => {
            if count > 0 {
                app.selection.click(0, false, shift);
                ensure_focus_visible(app, &layout);
                request_preview(app);
                app.invalidate();
            }
        }
        VK_END => {
            if count > 0 {
                app.selection.click(count - 1, false, shift);
                ensure_focus_visible(app, &layout);
                request_preview(app);
                app.invalidate();
            }
        }
        VK_PRIOR | VK_NEXT => {
            let page = (layout.main.height * 0.9).max(60.0);
            app.scroll_y += if vk == VK_PRIOR { -page } else { page };
            clamp_scroll(app, &layout);
            app.invalidate();
        }
        _ => {}
    }
}

fn on_char(app: &mut App, ch: char) {
    if app.edit_mode != EditMode::None {
        if !ch.is_control() {
            app.edit_text.push(ch);
            if app.edit_mode == EditMode::Filter {
                app.filter_text = app.edit_text.clone();
                app.rebuild_visible();
                app.selection.clear();
            }
            app.invalidate();
        }
        return;
    }
    // Type-ahead: jump to first entry starting with the typed prefix.
    if ch.is_control() || key_down(VK_CONTROL) || key_down(VK_MENU) {
        return;
    }
    if app.type_ahead_at.elapsed() > Duration::from_millis(900) {
        app.type_ahead.clear();
    }
    app.type_ahead_at = Instant::now();
    app.type_ahead.push(ch.to_ascii_lowercase());
    let prefix = app.type_ahead.clone();
    for (vi, &ei) in app.visible.iter().enumerate() {
        if let Some(entry) = app.entries.get(ei) {
            if entry.name.to_lowercase().starts_with(&prefix) {
                app.selection.click(vi, false, false);
                let (w, h) = client_logical(app.window, app.scale);
                let layout = compute_layout(app, w, h);
                ensure_focus_visible(app, &layout);
                request_preview(app);
                app.invalidate();
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Queue draining (scan / ops / preview / IPC / open-path)
// ---------------------------------------------------------------------------

fn drain_scan(app: &mut App) {
    let messages: Vec<ScanMsg> = app
        .scan_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    let mut finished = false;
    for msg in messages {
        match msg {
            ScanMsg::Batch {
                generation,
                entries,
            } => {
                if generation == app.generation {
                    app.entries.extend(entries);
                    app.resort();
                }
            }
            ScanMsg::Done { generation, error } => {
                if generation == app.generation {
                    app.scanning = false;
                    finished = true;
                    if let Some(error) = error {
                        let category = categorize_win32(error);
                        app.set_status(format!(
                            "{}: {}",
                            i18n::t(app.locale(), "files.op_failed"),
                            i18n::t(app.locale(), category.message_key())
                        ));
                    } else {
                        app.status.clear();
                    }
                }
            }
        }
    }
    if finished {
        // Restore selection by path (watch rescan / rename / new item).
        let pending = PENDING_SELECTION.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
        if !pending.is_empty() {
            app.selection.clear();
            let mut first = true;
            for (vi, &ei) in app.visible.iter().enumerate() {
                if let Some(entry) = app.entries.get(ei) {
                    if pending.contains(&entry.path) {
                        app.selection.click(vi, !first, false);
                        first = false;
                    }
                }
            }
            if app.edit_mode == EditMode::Rename {
                // New item flow: rename the freshly created entry.
                if let Some(entry) = app.focused_entry().cloned() {
                    app.edit_text = entry.name;
                } else {
                    app.edit_mode = EditMode::None;
                }
            }
            request_preview(app);
        }
    }
    app.invalidate();
}

fn drain_queues(app: &mut App) {
    let thumbnails: Vec<(String, Option<ThumbnailImage>)> = app
        .thumbnail_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for (key, image) in thumbnails {
        app.thumbnail_pending.remove(&key);
        if !app.thumbnail_cache.contains_key(&key) {
            app.thumbnail_order.push_back(key.clone());
        }
        app.thumbnail_cache.insert(key, image);
        while app.thumbnail_cache.len() > THUMBNAIL_CACHE_CAP {
            let Some(oldest) = app.thumbnail_order.pop_front() else {
                break;
            };
            app.thumbnail_cache.remove(&oldest);
        }
        app.invalidate();
    }
    let ops: Vec<String> = app
        .op_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for message in ops {
        app.op_running = false;
        OP_RUNNING.store(false, Ordering::SeqCst);
        if let Some(cut_paths) = app.cut_pending.take() {
            clipboard_clear_cut_if(app.window, &cut_paths);
        }
        send_badge(app, 0);
        if !message.is_empty() {
            app.set_status(message);
        }
        rescan_preserving_selection(app);
    }
    let previews: Vec<(u64, PreviewData)> = app
        .preview_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for (generation, data) in previews {
        if generation == app.preview_generation {
            app.preview = Some(data);
            app.invalidate();
        }
    }
    let ipc: Vec<Message> = app
        .ipc_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for message in ipc {
        match message {
            Message::MenuAction { action_id } => handle_action(app, &action_id),
            Message::OpenPath { path } => open_path_arg(app, &path),
            Message::SettingsChanged { .. } => {
                app.settings = load_settings();
                app.tokens = ThemeTokens::from_settings(&app.settings, os_prefers_dark());
                app.sidebar = sidebar_items(app.locale());
                update_title(app);
                app.invalidate();
            }
            _ => {}
        }
    }
    let opens: Vec<String> = app
        .open_queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for path in opens {
        open_path_arg(app, &path);
        // SAFETY: bring our window forward for the forwarded request.
        unsafe {
            ShowWindow(hwnd(app.window), SW_SHOWNORMAL);
            SetForegroundWindow(hwnd(app.window));
        }
    }
}

fn open_path_arg(app: &mut App, arg: &str) {
    let path = PathBuf::from(normalize_path_text(arg));
    if path.is_dir() {
        app.tabs.open(path.to_string_lossy().into_owned());
        navigate(app, app.current_path(), false);
    } else if path.is_file() {
        if let Some(parent) = path.parent() {
            app.tabs.open(parent.to_string_lossy().into_owned());
            PENDING_SELECTION.with(|cell| {
                let mut set = HashSet::new();
                set.insert(path.to_string_lossy().into_owned());
                *cell.borrow_mut() = set;
            });
            navigate(app, app.current_path(), false);
        }
    } else {
        app.set_status(i18n::t(app.locale(), "files.path_not_found").into_owned());
        app.invalidate();
    }
}

// ---------------------------------------------------------------------------
// IPC client (shell pipe) + single-instance forwarding pipe
// ---------------------------------------------------------------------------

fn spawn_ipc_client(
    window: isize,
    queue: Arc<Mutex<Vec<Message>>>,
    writer_slot: Arc<Mutex<Option<File>>>,
    locale: Locale,
) {
    std::thread::spawn(move || {
        // Reconnect forever (slowly): the shell may start after
        // Files, or restart while Files stays open. Standalone
        // operation is unaffected between connections.
        loop {
            let mut file = match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(shell_pipe_name())
            {
                Ok(file) => file,
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
            // Audit M1: authenticate the pipe server as the sibling
            // shell before registering or accepting a single frame.
            // A squatted pipe gets nothing and can send nothing.
            {
                use std::os::windows::io::AsRawHandle;
                let mut server_pid: u32 = 0;
                // SAFETY: connected pipe handle; stack out-param.
                let ok = unsafe {
                    GetNamedPipeServerProcessId(file.as_raw_handle() as HANDLE, &mut server_pid)
                };
                if ok == 0 || !peer_is_sibling(server_pid, &["zylunara.exe"]) {
                    eprintln!("Zylunara Files: server pipe tidak terverifikasi, mode mandiri");
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
            }
            if let Ok(clone) = file.try_clone() {
                if let Ok(mut slot) = writer_slot.lock() {
                    *slot = Some(clone);
                }
            }
            let register = Message::RegisterApp {
                app_id: "app.files".into(),
                pid: std::process::id(),
                menu: registered_menu(locale),
            };
            if let Some(frame) = encode(&register) {
                let _ = file.write_all(&frame);
                let _ = file.flush();
            }
            let mut buffer: Vec<u8> = Vec::new();
            // 64 KiB chunk: message-mode pipes fail reads smaller
            // than the message (ERROR_MORE_DATA), so the buffer must
            // cover a whole max-size frame (audit M9).
            let mut chunk = [0u8; 64 * 1024];
            'read: loop {
                match file.read(&mut chunk) {
                    Ok(0) => break 'read,
                    Ok(n) => {
                        buffer.extend_from_slice(&chunk[..n]);
                        loop {
                            let Some(total) = frame_len(&buffer) else {
                                if buffer.len() > zylunara_ipc::MAX_FRAME_BYTES {
                                    break 'read; // hostile/broken stream
                                }
                                break;
                            };
                            if buffer.len() < total {
                                break;
                            }
                            let frame: Vec<u8> = buffer.drain(..total).collect();
                            if let Ok(message) = decode(&frame) {
                                // Only shell->app kinds are acted on.
                                if !matches!(
                                    message,
                                    Message::MenuAction { .. }
                                        | Message::OpenPath { .. }
                                        | Message::SettingsChanged { .. }
                                ) {
                                    continue;
                                }
                                if let Ok(mut q) = queue.lock() {
                                    while q.len() >= 64 {
                                        q.remove(0);
                                    }
                                    q.push(message);
                                }
                                // SAFETY: posting to our window.
                                unsafe {
                                    PostMessageW(hwnd(window), WM_IPC, 0, 0);
                                }
                            }
                        }
                    }
                    Err(_) => break 'read,
                }
            }
            if let Ok(mut slot) = writer_slot.lock() {
                *slot = None;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Single-instance forwarding server (audit M2): owner-only pipe,
/// peer must be the sibling `zylunara-files.exe` (second launch)
/// or `zylunara.exe`, one bounded message-mode read per connection
/// on its own capped handler thread, bounded queue with
/// drop-oldest. A silent or flooding client can neither wedge
/// forwarding nor grow memory.
fn spawn_forward_server(window: isize, queue: Arc<Mutex<Vec<String>>>) {
    use std::sync::atomic::AtomicUsize;
    let pending = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        let mut first = true;
        loop {
            let name = wide(&files_pipe_name());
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
            // SAFETY: name/attrs outlive creation; handle wrapped in
            // the handler thread and closed when it drops.
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    flags,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    8,
                    8192,
                    8192,
                    0,
                    &attrs,
                )
            };
            local_free(sd);
            if handle as isize == INVALID_HANDLE_VALUE || handle.is_null() {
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
                // SAFETY: closing our pipe handle disconnects peer.
                unsafe {
                    CloseHandle(handle);
                }
                continue;
            }
            pending.fetch_add(1, Ordering::SeqCst);
            let pending = Arc::clone(&pending);
            let queue = Arc::clone(&queue);
            let handle_raw = handle as isize;
            std::thread::spawn(move || {
                let handle = handle_raw as HANDLE;
                // Validate peer before reading (M2).
                let mut peer_pid: u32 = 0;
                // SAFETY: connected pipe handle; stack out-param.
                let ok = unsafe { GetNamedPipeClientProcessId(handle, &mut peer_pid) };
                if ok == 0 || !peer_is_sibling(peer_pid, &["zylunara-files.exe", "zylunara.exe"]) {
                    // SAFETY: closing our pipe handle.
                    unsafe {
                        CloseHandle(handle);
                    }
                    pending.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
                // SAFETY: handle is a valid pipe handle owned by us.
                let mut file = unsafe { File::from_raw_handle(handle) };
                // One bounded message read (32 KiB path cap); the
                // client writes once and closes.
                let mut buf = vec![0u8; 32 * 1024];
                let path = match file.read(&mut buf) {
                    Ok(n) => String::from_utf8_lossy(&buf[..n]).trim().to_string(),
                    Err(_) => String::new(),
                };
                if !path.is_empty() {
                    if let Ok(mut q) = queue.lock() {
                        while q.len() >= 16 {
                            q.remove(0);
                        }
                        q.push(path);
                    }
                    // SAFETY: posting to our window.
                    unsafe {
                        PostMessageW(hwnd(window), WM_OPEN_PATH, 0, 0);
                    }
                }
                pending.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

// ---------------------------------------------------------------------------
// Window procedure + run
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Modal guard (audit H3): while a popup loop runs, the caller
    // holds the APP borrow. Sent messages bypass the popup queue
    // and land here synchronously — a second borrow_mut would
    // panic inside extern "system" and abort. Defer instead:
    // paint is validated, close/resize/DPI/setting changes are
    // reposted (the popup loop defers them past the modal), and
    // end-session is answered from the atomic mirror.
    if MODAL_POPUP.load(Ordering::SeqCst) {
        match message {
            WM_PAINT => {
                ValidateRect(window, ptr::null());
                return 0;
            }
            WM_DROPFILES => {
                // The HDROP handle in lparam must survive the deferral;
                // DragFinish happens in the real handler.
                PostMessageW(window, message, wparam, lparam);
                return 0;
            }
            WM_CLOSE | WM_SIZE | WM_DPICHANGED | WM_SETTINGCHANGE | WM_THUMBNAIL => {
                // lparam is dropped on purpose: our handlers for
                // these messages do not read it (the DPICHANGED
                // RECT pointer would dangle anyway).
                PostMessageW(window, message, wparam, 0);
                return 0;
            }
            WM_QUERYENDSESSION => {
                return if OP_RUNNING.load(Ordering::SeqCst) {
                    0
                } else {
                    1
                };
            }
            WM_ENDSESSION => return 0,
            WM_ERASEBKGND => return 1,
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    match message {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(window, &mut ps);
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    paint(app, dc as isize);
                }
            });
            EndPaint(window, &ps);
            0
        }
        WM_SIZE | WM_DPICHANGED => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    let dpi = GetDpiForWindow(window);
                    if dpi > 0 {
                        app.scale = dpi as f32 / 96.0;
                    }
                    app.invalidate();
                }
            });
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let scale = APP.with(|cell| cell.borrow().as_ref().map(|a| a.scale).unwrap_or(1.0));
            let (x, y) = mouse_logical(lparam, scale);
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    on_mouse_down(app, x, y, false, message == WM_LBUTTONDBLCLK);
                }
            });
            0
        }
        WM_RBUTTONDOWN => {
            let scale = APP.with(|cell| cell.borrow().as_ref().map(|a| a.scale).unwrap_or(1.0));
            let (x, y) = mouse_logical(lparam, scale);
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    on_mouse_down(app, x, y, true, false);
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let scale = APP.with(|cell| cell.borrow().as_ref().map(|a| a.scale).unwrap_or(1.0));
            let (x, y) = mouse_logical(lparam, scale);
            // OLE drag-out runs a modal loop, so it must start after
            // the APP borrow is released; otherwise messages pumped by
            // DoDragDrop could re-enter wnd_proc and double-borrow.
            let drag_paths = APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                let app = borrowed.as_mut()?;
                if wparam & 0x0001 == 0 {
                    // MK_LBUTTON released (possibly outside the
                    // window): a stale candidate must never start a
                    // drag on a later plain hover.
                    app.drag_candidate = None;
                    return None;
                }
                let (start_x, start_y, paths) = app.drag_candidate.clone()?;
                let threshold_x = (GetSystemMetrics(SM_CXDRAG) as f32 / scale).max(4.0);
                let threshold_y = (GetSystemMetrics(SM_CYDRAG) as f32 / scale).max(4.0);
                if (x - start_x).abs() >= threshold_x || (y - start_y).abs() >= threshold_y {
                    app.drag_candidate = None;
                    Some(paths)
                } else {
                    None
                }
            });
            if let Some(paths) = drag_paths {
                start_drag_out(window as isize, paths);
                return 0;
            }
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    let (w, h) = client_logical(app.window, app.scale);
                    let layout = compute_layout(app, w, h);
                    // Sidebar hover
                    let mut sidebar_hover = None;
                    if layout.sidebar.contains(x, y) {
                        for i in 0..app.sidebar.len() {
                            if sidebar_row_rect(&layout, i).contains(x, y) {
                                sidebar_hover = Some(i);
                            }
                        }
                    }
                    // Main hover / rubber band / scrollbar
                    let header_h = if app.mode == ViewMode::List {
                        26.0
                    } else {
                        0.0
                    };
                    let view = main_view_layout(app, &layout);
                    let content_x = x - layout.main.x;
                    let content_y = y - layout.main.y - header_h + app.scroll_y;
                    let hover = if layout.main.contains(x, y) {
                        view.index_at(app.visible.len(), content_x, content_y)
                    } else {
                        None
                    };
                    let mut dirty = false;
                    if hover != app.hover || sidebar_hover != app.sidebar_hover {
                        app.hover = hover;
                        app.sidebar_hover = sidebar_hover;
                        dirty = true;
                    }
                    if let Some((x0, y0, _, _)) = app.rubber {
                        app.rubber = Some((x0, y0, content_x, content_y));
                        let (rx0, ry0, rx1, ry1) = (
                            x0.min(content_x),
                            y0.min(content_y),
                            x0.max(content_x),
                            y0.max(content_y),
                        );
                        app.selection.clear();
                        let mut first = true;
                        for vi in view.visible_start..view.visible_end.min(app.visible.len()) {
                            let cell = view.rect_of(vi);
                            if cell.x < rx1
                                && cell.x + cell.width > rx0
                                && cell.y < ry1
                                && cell.y + cell.height > ry0
                            {
                                app.selection.click(vi, !first, false);
                                first = false;
                            }
                        }
                        dirty = true;
                    }
                    if let Some(last_y) = app.scrollbar_drag {
                        let total = view.total_height + header_h;
                        if total > layout.main.height {
                            let ratio = total / layout.main.height;
                            app.scroll_y += (y - last_y) * ratio;
                            clamp_scroll(app, &layout);
                        }
                        app.scrollbar_drag = Some(y);
                        dirty = true;
                    }
                    if dirty {
                        app.invalidate();
                    }
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                }
            });
            0
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    if app.rubber.take().is_some() {
                        request_preview(app);
                    }
                    app.drag_candidate = None;
                    app.scrollbar_drag = None;
                    app.invalidate();
                }
            });
            ReleaseCapture();
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as f32;
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    app.scroll_y -= delta * 0.6;
                    let (w, h) = client_logical(app.window, app.scale);
                    let layout = compute_layout(app, w, h);
                    clamp_scroll(app, &layout);
                    app.invalidate();
                }
            });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    on_key(app, wparam as u16);
                }
            });
            0
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam as u32) {
                APP.with(|cell| {
                    let mut borrowed = cell.borrow_mut();
                    if let Some(app) = borrowed.as_mut() {
                        on_char(app, ch);
                    }
                });
            }
            0
        }
        WM_SCAN => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    drain_scan(app);
                }
            });
            0
        }
        WM_WATCH => {
            APP.with(|cell| {
                let borrowed = cell.borrow();
                if let Some(app) = borrowed.as_ref() {
                    if wparam as u64 == app.watch_generation {
                        // Debounce: restart the timer on each event.
                        SetTimer(window, TIMER_WATCH_DEBOUNCE, 300, None);
                    }
                }
            });
            0
        }
        WM_TIMER => {
            if wparam == TIMER_WATCH_DEBOUNCE {
                KillTimer(window, TIMER_WATCH_DEBOUNCE);
                APP.with(|cell| {
                    let mut borrowed = cell.borrow_mut();
                    if let Some(app) = borrowed.as_mut() {
                        if !app.op_running {
                            rescan_preserving_selection(app);
                        }
                    }
                });
            }
            0
        }
        WM_OP_DONE | WM_PREVIEW | WM_IPC | WM_OPEN_PATH | WM_THUMBNAIL => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    drain_queues(app);
                }
            });
            0
        }
        WM_DROPFILES => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    handle_drop_files(app, wparam as isize);
                } else {
                    // SAFETY: no app state exists to own the drop; the
                    // shell still requires DragFinish exactly once.
                    DragFinish(wparam as *mut c_void);
                }
            });
            0
        }
        WM_QUERYENDSESSION => {
            // Logoff/shutdown gets the same protection as WM_CLOSE
            // (audit M6): refuse while a file operation runs.
            // Windows may still force it after its own timeout —
            // that is the user's explicit override, not ours.
            if OP_RUNNING.load(Ordering::SeqCst) {
                APP.with(|cell| {
                    if let Ok(mut borrowed) = cell.try_borrow_mut() {
                        if let Some(app) = borrowed.as_mut() {
                            app.set_status(match app.locale() {
                                Locale::Id => {
                                    "Operasi berkas masih berjalan — logoff ditunda.".to_string()
                                }
                                Locale::En => {
                                    "A file operation is still running — logoff deferred."
                                        .to_string()
                                }
                            });
                            app.invalidate();
                        }
                    }
                });
                0
            } else {
                1
            }
        }
        WM_ENDSESSION => 0,
        WM_CLOSE => {
            // Never kill a running copy/move/delete mid-operation:
            // cross-volume move is copy+delete and interruption can
            // lose data (audit H3). Block the close, say why; the
            // user can close again once the operation finishes.
            let blocked = APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                match borrowed.as_mut() {
                    Some(app) if app.op_running => {
                        app.set_status(match app.locale() {
                            Locale::Id => {
                                "Operasi berkas masih berjalan — tunggu selesai sebelum menutup."
                                    .to_string()
                            }
                            Locale::En => {
                                "A file operation is still running — wait for it before closing."
                                    .to_string()
                            }
                        });
                        app.invalidate();
                        true
                    }
                    _ => false,
                }
            });
            if !blocked {
                DestroyWindow(window);
            }
            0
        }
        WM_DESTROY => {
            APP.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                if let Some(app) = borrowed.as_mut() {
                    stop_watch(app);
                    ipc_send(
                        app,
                        &Message::AppExiting {
                            app_id: "app.files".into(),
                        },
                    );
                    DragAcceptFiles(window, 0);
                    let icons: Vec<isize> = app.icon_cache.values().copied().collect();
                    for icon in icons {
                        destroy_icon(icon);
                    }
                    app.icon_cache.clear();
                }
            });
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

pub fn run(arg: Option<String>) -> Result<(), String> {
    // SAFETY: DPI awareness + OLE apartment for shell APIs and OLE
    // drag-drop on the UI thread. OleInitialize also initializes COM.
    let ole_hr = unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(ptr::null())
    };
    let session = session_id();
    // Single instance: second launch forwards its path and exits.
    let mutex_name = wide(&format!(r"Local\ZylunaraFiles-{session}"));
    // SAFETY: named mutex; handle intentionally kept for process life.
    let mutex = unsafe { CreateMutexW(ptr::null(), 1, mutex_name.as_ptr()) };
    if mutex.is_null() {
        return Err("tidak bisa membuat mutex satu-instance".into());
    }
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already {
        let path = arg.clone().unwrap_or_else(home_path);
        if let Ok(mut pipe) = std::fs::OpenOptions::new()
            .write(true)
            .open(files_pipe_name())
        {
            let _ = pipe.write_all(path.as_bytes());
            let _ = pipe.flush();
        }
        return Ok(());
    }
    // SAFETY: we own the mutex; wait is satisfied immediately. The
    // handle is deliberately leaked (process-lifetime guard).
    unsafe {
        WaitForSingleObject(mutex, 0);
    }

    let settings = load_settings();
    let tokens = ThemeTokens::from_settings(&settings, os_prefers_dark());
    let locale = settings.locale;
    let start_path = arg
        .as_deref()
        .map(|a| {
            let p = PathBuf::from(normalize_path_text(a));
            if p.is_dir() {
                p.to_string_lossy().into_owned()
            } else if let Some(parent) = p.parent() {
                parent.to_string_lossy().into_owned()
            } else {
                home_path()
            }
        })
        .filter(|p| Path::new(p).is_dir())
        .unwrap_or_else(home_path);
    let select_file = arg
        .as_deref()
        .map(|a| PathBuf::from(normalize_path_text(a)))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());

    // SAFETY: class registration + window creation with checked results.
    let window = unsafe {
        let instance: HINSTANCE = GetModuleHandleW(ptr::null());
        let class_name = wide("ZylunaraFilesWindow");
        let popup_class = wide("ZylunaraFilesPopup");
        let cursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: ptr::null_mut(),
            hCursor: cursor,
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        if RegisterClassW(&class) == 0 {
            return Err("RegisterClassW gagal".into());
        }
        let popup = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: ptr::null_mut(),
            hCursor: cursor,
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: popup_class.as_ptr(),
        };
        RegisterClassW(&popup);
        let title = wide(&format!(
            "{} — {}",
            Path::new(&start_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| start_path.clone()),
            i18n::t(locale, "app.files")
        ));
        let window = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1180,
            760,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        );
        if window.is_null() {
            return Err("CreateWindowExW gagal".into());
        }
        window
    };
    let window_raw = window as isize;
    let dpi = unsafe { GetDpiForWindow(window) };
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

    let app = App {
        window: window_raw,
        settings,
        tokens,
        scale,
        tabs: Tabs::new(start_path),
        sidebar: sidebar_items(locale),
        entries: Vec::new(),
        visible: Vec::new(),
        selection: Selection::new(),
        mode: ViewMode::Grid,
        sort_key: SortKey::Name,
        show_hidden: false,
        preview_on: true,
        scroll_y: 0.0,
        generation: 0,
        generation_atomic: Arc::new(AtomicU64::new(0)),
        scanning: false,
        status: String::new(),
        edit_mode: EditMode::None,
        edit_text: String::new(),
        filter_text: String::new(),
        hover: None,
        sidebar_hover: None,
        rubber: None,
        scrollbar_drag: None,
        drag_candidate: None,
        preview: None,
        preview_generation: 0,
        icon_cache: HashMap::new(),
        type_cache: HashMap::new(),
        thumbnail_cache: HashMap::new(),
        thumbnail_order: VecDeque::new(),
        thumbnail_pending: HashSet::new(),
        thumbnail_queue: Arc::new(Mutex::new(Vec::new())),
        thumbnail_workers: Arc::new(AtomicUsize::new(0)),
        scan_queue: Arc::new(Mutex::new(Vec::new())),
        op_queue: Arc::new(Mutex::new(Vec::new())),
        preview_queue: Arc::new(Mutex::new(Vec::new())),
        ipc_queue: Arc::new(Mutex::new(Vec::new())),
        open_queue: Arc::new(Mutex::new(Vec::new())),
        ipc_writer: Arc::new(Mutex::new(None)),
        watch_handle: 0,
        watch_generation: 0,
        type_ahead: String::new(),
        type_ahead_at: Instant::now(),
        op_running: false,
        cut_pending: None,
    };
    let scan_queue = app.scan_queue.clone();
    let _ = scan_queue;
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    APP.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        if let Some(app) = borrowed.as_mut() {
            if let Some(file) = select_file {
                PENDING_SELECTION.with(|pending| {
                    let mut set = HashSet::new();
                    set.insert(file);
                    *pending.borrow_mut() = set;
                });
            }
            start_scan(app);
            start_watch(app);
            spawn_forward_server(app.window, app.open_queue.clone());
            spawn_ipc_client(
                app.window,
                app.ipc_queue.clone(),
                app.ipc_writer.clone(),
                locale,
            );
        }
    });

    // SAFETY: accept Explorer file drops, show + focus our window,
    // then run the message loop.
    unsafe {
        DragAcceptFiles(window, 1);
        ShowWindow(window, SW_SHOWNORMAL);
        SetForegroundWindow(window);
        SetFocus(window);
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let got = GetMessageW(&mut msg, ptr::null_mut(), 0, 0);
            if got <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if ole_hr >= 0 {
            OleUninitialize();
        }
    }
    Ok(())
}
