//! Windows host: Phase 6 menu bar + Dock + quick search + control
//! center + Files IPC + safe title bars alongside the taskbar.
//!
//! Two borderless, topmost, layered tool windows float *alongside*
//! the existing desktop: a full-width top bar and a Dock centered
//! above the taskbar. Phase 2b adds: real dropdown menus (Zylunara
//! menu with About / theme toggle / Exit; other menus present with
//! honestly disabled items), a Dock tile context menu, running-app
//! indicators, settings persisted to `%APPDATA%\Zylunara\settings.toml`,
//! light/dark theme applied from settings, and AppBar registration so
//! maximized windows reserve space below the bar. Nothing is hidden
//! permanently, Explorer is not replaced, and there is no DLL
//! injection and no in-context/global hook: only out-of-context
//! WinEvent notifications (running indicators always-on since
//! 0.9.1 with a 2 s polling fallback if hook install fails;
//! title-bar events only while that opt-in feature is enabled).
//!
//! Exit paths (always available): "Keluar dari Zylunara" in the
//! Zylunara menu, any Dock context menu, or the tray icon's
//! right-click menu (0.20.0), or Esc while a surface
//! has focus and no menu is open (0.19.0 removed the bar ✕).
//! Right-click on
//! the bar opens the Zylunara menu (it no longer exits directly, as
//! it did in 2a); right-click on a Dock tile opens its context menu;
//! right-click on empty Dock opens the Zylunara menu above the Dock.
//!
//! Rendering (Phase 9): two paths behind one `Canvas` scene API.
//! GPU (default `renderer = auto`): `zylunara-render` DirectComposition
//! visual layers + Direct2D/DirectWrite content (proper text alpha),
//! DWM acrylic backdrop on bar/panels, compositor-clock vsync pacing
//! while animating. CPU fallback (permanent): per-pixel-alpha layered
//! windows (`UpdateLayeredWindow`, software DIB, GDI text with alpha
//! fixup). GPU failure gets at most one device recreation (only
//! when a present then succeeds); otherwise windows are restyled
//! layered with every step checked and a verified test present,
//! and the shell never dies for rendering. Dock magnification is
//! transform-only on GPU (tiles rasterized once at max size,
//! downscale-only); the CPU path applies the same transform at
//! record time so geometry is identical.
//! The Dock pill never gets acrylic (it fills window bounds); it
//! stays translucent glass over GPU layers.
//!
//! All decisions (layout, menus, settings parsing, running-app
//! matching, AppBar geometry, clock text) come from `zylunara-core`;
//! this file measures text, draws, enumerates windows, and forwards
//! input.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, RECT, SIZE, SYSTEMTIME, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
    DWMWA_CLOAKED, DWMWA_COLOR_DEFAULT, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TEXT_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, GetObjectW,
    GetTextExtentPoint32W, MonitorFromWindow, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FW_BOLD, FW_NORMAL, HBITMAP, HDC, HFONT, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    RGBQUAD, TRANSPARENT,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    SECURITY_ATTRIBUTES, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, SetEvent, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent,
    UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, TME_LEAVE,
    TRACKMOUSEEVENT, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_UP,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Profile, SHAppBarMessage,
    SHCreateItemFromParsingName, SHDefExtractIconW, SHGetDesktopFolder, SHGetFileInfoW,
    SHGetKnownFolderPath, ShellExecuteW, Shell_NotifyIconW, ABE_TOP, ABM_NEW, ABM_QUERYPOS,
    ABM_REMOVE, ABM_SETPOS, APPBARDATA, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHFILEINFOW, SHGDN_FORPARSING,
    SHGDN_NORMAL, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowW, GetAncestor,
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetIconInfo, GetMessageW, GetSystemMetrics,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TrackPopupMenu, TranslateMessage, UpdateLayeredWindow, CHILDID_SELF,
    CS_HREDRAW, CS_VREDRAW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HICON, HTCLIENT,
    HTTRANSPARENT, HWND_TOPMOST, ICONINFO, IDC_ARROW, MF_SEPARATOR, MF_STRING, MSG, OBJID_WINDOW,
    SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXPADDEDBORDER, SM_CXSCREEN, SM_CYCAPTION,
    SM_CYSCREEN, SPI_GETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    ULW_ALPHA, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_ACTIVATE, WM_CHAR, WM_CLOSE,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SYSCOMMAND, WM_TIMER, WM_USER, WNDCLASSW, WS_CAPTION,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use zylunara_core::allowlist::{
    decide, eligible_for_opt_in, is_allowlisted, AllowlistEntry, Decision, ExcludeReason,
    Integrity, WindowFacts,
};
use zylunara_core::animation::{ease_out_cubic, Spring};
use zylunara_core::appbar::{approved_bar_rect, proposed_appbar_rect, ScreenEdge};
use zylunara_core::bar::{BarZoneKind, TopBarLayout, BAR_HEIGHT};
use zylunara_core::caption_theme::{colorref, CaptionTheme};
use zylunara_core::clock::{format_clock, BrokenDownTime};
use zylunara_core::control::{
    change_timeout_ms, ControlId, ControlSnapshot, ControlState, UnavailableReason, VolumeState,
};
use zylunara_core::control_panel::{ControlHit, ControlPanelLayout, ControlTab};
use zylunara_core::dock::{
    auto_hide_offset, choose_active_monitor, dock_placement_position,
    dock_window_metrics_with_separator, DockPosition, DockWindowMetrics, MonitorGeometry,
    DOCK_MAGNIFICATION, DOCK_SPACING,
};
use zylunara_core::geometry::Rect;
use zylunara_core::hotkey::Hotkey;
use zylunara_core::i18n;
use zylunara_core::launch::{
    entry_from_pin_id, is_entry_process, running_flags_entries, select_default_dock,
    title_matches_any_entry, DockCandidate, DockEntry, DockLaunch, RunningRefreshGate,
    RunningWindow, DEFAULT_TARGETS, MAX_DOCK_ITEMS,
};
use zylunara_core::menu::{Menu, MenuItem};
use zylunara_core::notifications::{
    CaptureState, NotificationCenter, NotificationItem, NotificationSource,
};
use zylunara_core::render::{
    clamp_dt, decide_blur_detailed, decide_frame_request, decide_pacing, decide_renderer,
    ActiveRenderer, BlurPreference, FallbackAction, FrameRequest, GpuFallbackGate, PacingMode,
    PresentErrorKind, RendererPreference, SurfaceKind,
};
use zylunara_core::search::{EntryKind, SearchEntry, UsageStats};
use zylunara_core::search_session::{
    dedupe_entries, index_skip_name, is_uninstaller_title, kind_glyph, RefreshGate,
    SearchPanelLayout, SearchSession, INDEX_DEADLINE_SECONDS, INDEX_REFRESH_MIN_SECONDS,
    MAX_APP_ENTRIES, MAX_ENTRIES_PER_ROOT, MAX_FILE_ENTRIES, MAX_INDEX_DEPTH, MAX_SCANNED_PER_DIR,
    MAX_WALK_STACK,
};
use zylunara_core::settings::Appearance;
use zylunara_core::settings_entries::{SettingsTarget, SETTINGS_ENTRIES};
use zylunara_core::settings_file::{merge_for_save, parse_settings_toml, settings_to_toml};
use zylunara_core::shell_menus::{
    about_lines, action_for_id, active_app_menu, bar_menu, bar_menu_with_titlebar,
    dock_context_menu, ActiveAppState, PanelLayout, ShellAction, TitlebarMenuState,
};
use zylunara_core::theme::Color;
use zylunara_core::titlebar::{
    action_for, OverlayEvent, OverlayState, TitlebarAction, TrafficButton, TrafficLayout,
    TRAFFIC_BUTTONS,
};
use zylunara_core::{Locale, Settings, ThemeTokens};

use crate::windows_control::{ControlCommand, ControlEvent, ControlWorkers};
use zylunara_ipc::{decode, encode, frame_len, open_path_is_safe, IpcRole, MenuItemWire, Message};
use zylunara_render::{DeviceKind, DrawCmd, GpuRenderer, Layer, PacingWait, RenderError};

const TIMER_CLOCK: usize = 1;
const TIMER_RUNNING: usize = 2;
const TIMER_ANIM: usize = 3;
const TIMER_CARET: usize = 4;
/// Optimistic-change timeout ticker; runs only while a control
/// change is unconfirmed, then stops (idle CPU ~0).
const TIMER_CONTROL: usize = 5;
/// One-shot debounce for WinEvent-driven running refreshes.
const TIMER_RUNNING_DEBOUNCE: usize = 6;
/// Alarm repeat-beep / snooze expiry timer.
const TIMER_ALARM: usize = 7;
/// Global hotkey id (unique within this process).
const HOTKEY_SEARCH_ID: i32 = 1;
/// Posted by the indexer thread when a fresh catalog is ready.
const WM_SEARCH_INDEX_READY: u32 = WM_USER + 2;
/// Posted by the IPC server thread when app messages are queued.
const WM_IPC_READY: u32 = WM_USER + 3;
/// Posted by a second shell instance asking us to open quick search.
const WM_SIGNAL_SEARCH: u32 = WM_USER + 4;
/// Posted by control workers / COM callbacks when events are queued.
const WM_CONTROL_READY: u32 = WM_USER + 5;
/// Posted by the WinEvent callback (Phase 6) with event in wparam
/// and the subject HWND in lparam; handled on the UI thread.
const WM_TITLEBAR_EVENT: u32 = WM_USER + 6;
/// Posted by `zylunara.exe --quit` (installer/updater/uninstaller)
/// asking us to exit gracefully so the AppBar strip is released.
const WM_SIGNAL_QUIT: u32 = WM_USER + 7;
/// Posted by the compositor-clock pacing thread per vsync tick
/// while animating (GPU path only; idle = thread stopped).
const WM_ANIM_FRAME: u32 = WM_USER + 8;
/// Posted when GPU present fails: wparam = fallback generation
/// (stale queued messages are dropped), lparam = error kind slug
/// index (0 device-lost, 1 transient, 2 invalid).
const WM_GPU_FALLBACK: u32 = WM_USER + 9;
/// Posted by the running-indicator WinEvent callback: event in
/// wparam, subject HWND in lparam.
const WM_RUNNING_EVENT: u32 = WM_USER + 10;
/// Tray (notification area) icon callback (0.20.0): lparam carries
/// the mouse message (WM_RBUTTONUP / WM_LBUTTONDBLCLK). The tray
/// icon is an always-findable exit path next to the clock.
const WM_TRAY_ICON: u32 = WM_USER + 11;
/// Bar glass thinning coefficient (0.20.0): one constant for the
/// CPU canvas and the GPU present path so both renderers thin the
/// bar glass identically.
const BAR_GLASS_THIN_COEFF: f32 = 0.88;
/// WinUser.h values windows-sys 0.59 may not export under these
/// names in our feature set.
const WM_POWERBROADCAST: u32 = 0x0218;
const WM_DEVICECHANGE: u32 = 0x0219;
const WM_DWMCOMPOSITIONCHANGED: u32 = 0x031E;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const EVENT_OBJECT_CREATE: u32 = 0x8000;
const EVENT_OBJECT_NAMECHANGE: u32 = 0x800C;
const EVENT_SYSTEM_DESKTOPSWITCH: u32 = 0x0020;
/// WS_EX_NOREDIRECTIONBITMAP (WinUser.h): DComp owns the pixels.
const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
/// SM_REMOTESESSION (WinUser.h).
const SM_REMOTESESSION: i32 = 0x1000;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;
/// Animation frame interval cap (~60 fps). The timer runs only while
/// something is actually animating and stops when settled, so idle
/// CPU stays ~0. True vsync pacing arrives with the GPU renderer.
const ANIM_FRAME_MS: u32 = 16;
/// Panel appear animation duration in seconds.
const PANEL_ANIM_SECONDS: f32 = 0.16;
/// AppBar callback message (ABN_* notifications arrive here).
const APPBAR_CALLBACK: u32 = WM_USER + 1;
/// ABN_POSCHANGED: another AppBar moved; re-negotiate our position.
const ABN_POSCHANGED: usize = 1;
/// ABN_FULLSCREENAPP: lparam TRUE = a fullscreen app is active;
/// bar/Dock hide so games/video are never covered.
const ABN_FULLSCREENAPP: usize = 2;
/// windows-sys 0.59 does not export WM_MOUSELEAVE; value from WinUser.h.
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKind {
    /// Dropdown for bar menu index (0 = Zylunara menu).
    BarMenu(usize),
    /// Context menu for Dock tile index.
    DockContext(usize),
    /// Zylunara menu opened above the Dock (right-click on empty Dock).
    ShellAboveDock,
    About,
}

struct PanelState {
    kind: PanelKind,
    menu: Menu,
    layout: PanelLayout,
    hover: Option<usize>,
    /// Appear animation progress 0..=1 (fade + slight slide).
    progress: f32,
    open_up: bool,
}

/// What activating a search result does. Paths are always absolute
/// (from enumeration or the Windows directory) — never bare exe
/// names resolved through the shell search order.
#[derive(Debug, Clone, PartialEq)]
enum SearchLaunch {
    /// Absolute path or `ms-settings:` URI for ShellExecuteW.
    Shell(String),
    /// Zylunara-internal action slug from settings_entries.
    Action(&'static str),
    /// Built-in app argv for zylunara-apps.exe (Phase 7).
    App(&'static str),
}

#[derive(Debug, Clone)]
struct CatalogEntry {
    entry: SearchEntry,
    launch: SearchLaunch,
    /// Resolved .lnk target (indexer thread, IShellLinkW GetPath),
    /// for Dock icons / running-process matching. `None` for
    /// non-shortcut entries and when resolution failed.
    target_path: Option<String>,
}

struct SearchState {
    session: SearchSession,
    layout: SearchPanelLayout,
    hover: Option<usize>,
    /// Appear animation progress 0..=1 (fade + slight slide).
    progress: f32,
    caret_on: bool,
    /// Inline launch-failure message shown in the footer.
    notice: Option<String>,
}

/// A built-in app (Phase 4: Files) registered over IPC. Its menu is
/// shown in the bar while its process owns the foreground window.
struct RegisteredApp {
    app_id: String,
    pid: u32,
    menu: Vec<MenuItemWire>,
}

/// Control-center panel state while open (Phase 5).
struct ControlUiState {
    tab: ControlTab,
    layout: ControlPanelLayout,
    hover: Option<ControlHit>,
    /// Appear animation progress 0..=1 (fade + slight slide).
    progress: f32,
    /// Slider being dragged, if any: true = volume, false = brightness.
    dragging: Option<bool>,
    /// Last drag value sent to the worker (throttles command spam).
    last_drag_sent: Option<u8>,
}

/// Phase 6 title-bar state. All policy decisions come from core
/// `allowlist::decide`; this only tracks what the host touched so
/// exit/disable can restore it exactly.
#[derive(Default)]
struct TitlebarUi {
    /// Installed WinEvent hooks (empty while the feature is off —
    /// no hooks at all is the idle/AV-friendly default).
    hooks: Vec<isize>,
    /// Windows whose DWM caption attributes we set, with the
    /// original attribute values captured before first touch
    /// (audit M4). The restore-on-exit contract walks this.
    touched: Vec<(isize, u32, OriginalCaption)>,
    /// Current overlay target (hwnd, pid), foreground only.
    target: Option<(isize, u32)>,
    overlay: OverlayState,
    layout: Option<TrafficLayout>,
    /// Last eligible/allowlisted foreground app, for the Zylunara
    /// menu's per-app enable/disable item. Captured before the
    /// panel steals foreground.
    last_foreground: Option<ForegroundApp>,
}

/// DWM caption attributes as they were before harmonisation.
/// `None` = not readable via DwmGetWindowAttribute; restore then
/// falls back to the documented default / OS preference.
#[derive(Debug, Clone, Copy, Default)]
struct OriginalCaption {
    dark_mode: Option<u32>,
    corner: Option<u32>,
    caption: Option<u32>,
    border: Option<u32>,
    text: Option<u32>,
}

#[derive(Debug, Clone)]
struct ForegroundApp {
    hwnd: isize,
    pid: u32,
    exe_name: String,
    exe_path: String,
}

struct AppState {
    settings: Settings,
    settings_path: Option<PathBuf>,
    /// False when settings.toml existed but could not be read (or its
    /// directory could not be created): theme changes then apply in
    /// memory only and the user's file is NEVER overwritten.
    settings_writable: bool,
    os_prefers_dark: bool,
    tokens: ThemeTokens,
    bar_hwnd: isize,
    dock_hwnd: isize,
    panel_hwnd: isize,
    search_hwnd: isize,
    control_hwnd: isize,
    /// Phase 6 traffic-light overlay window (hidden unless an
    /// allowlisted classic-caption app is foreground).
    overlay_hwnd: isize,
    titlebar: TitlebarUi,
    /// DPI scale factor (1.0 = 96 DPI). All core geometry is logical;
    /// physical pixels = logical * scale.
    scale: f32,
    /// Primary screen size in logical pixels.
    screen: Rect,
    /// Primary work area (screen minus taskbar/AppBars) in logical px.
    work_area: Rect,
    /// Where the bar actually sits (AppBar-approved when registered).
    bar_rect: Rect,
    appbar_registered: bool,
    dock_metrics: DockWindowMetrics,
    /// Dock contents (0.19.0): pinned built-ins + real apps,
    /// persisted as ids in `settings.dock_pins`.
    dock_items: Vec<DockEntry>,
    /// Tile under the pointer (tooltip), if any.
    dock_hover_index: Option<usize>,
    /// True once the first full catalog auto-selected the Dock
    /// (only when `settings.dock_pins` was `None`); later catalog
    /// refreshes never reshuffle the Dock.
    dock_auto_selected: bool,
    /// Pointer x over the Dock (logical, window-relative), if present.
    dock_hover_x: Option<f32>,
    bar_hover: Option<BarZoneKind>,
    clock_text: String,
    panel: Option<PanelState>,
    /// Running flags per Dock target, redrawn only when they change.
    running: Vec<bool>,
    /// Animated Dock magnification: smoothed pointer x and strength
    /// (0 = flat, 1 = full), driven by core springs so tiles glide
    /// instead of jumping as the pointer enters/moves/leaves.
    dock_cursor_spring: Spring,
    /// Auto-hide progress 0 shown .. 1 hidden (reveal strip).
    dock_strength_spring: Spring,
    dock_hide_progress: f32,
    anim_timer_running: bool,
    last_anim_tick: Option<Instant>,
    /// Quick-search panel state while open.
    search: Option<SearchState>,
    /// Current search catalog (suggestions-only until first index).
    catalog: Vec<CatalogEntry>,
    /// Launch usage for search ordering (local file only).
    search_usage: UsageStats,
    search_usage_writable: bool,
    /// Fresh catalog delivered by the indexer thread.
    pending_catalog: Arc<Mutex<Option<Vec<CatalogEntry>>>>,
    index_refreshing: bool,
    refresh_gate: RefreshGate,
    started_at: Instant,
    /// Chord actually registered (may be a fallback), if any.
    hotkey_active: Option<Hotkey>,
    /// One-line notice when a fallback chord is in use.
    hotkey_notice: Option<String>,
    /// Window that had focus before search opened (restored on close).
    prev_foreground: isize,
    /// Bar/Dock hidden because a fullscreen app is active.
    fullscreen_hidden: bool,
    /// Fullscreen reported by the AppBar callback (ABN_FULLSCREENAPP).
    appbar_fullscreen: bool,
    /// Fullscreen detected by the slow-timer fallback (used when the
    /// AppBar is not registered, so no callback ever arrives).
    fallback_fullscreen: bool,
    /// PID -> process image path cache for running indicators, pruned
    /// to PIDs seen in the latest enumeration.
    pid_cache: HashMap<u32, String>,
    /// Running-indicator WinEvent hooks (empty = polling fallback).
    running_hooks: Vec<isize>,
    running_gate: RunningRefreshGate,
    /// IPC messages queued by the pipe server threads, tagged with
    /// the pipe role and peer PID for role separation (audit H2).
    ipc_queue: Arc<Mutex<Vec<(IpcRole, u32, Message)>>>,
    /// Writer halves of connected app pipes, keyed by peer pid
    /// (Phase 7: Files + built-in apps can be connected at once).
    ipc_writers: IpcWriters,
    registered_apps: Vec<RegisteredApp>,
    /// Pid of the registered app owning the foreground window, 0 if
    /// none. Its menu groups fill the bar; MenuAction routes to it.
    foreground_app_pid: u32,
    /// Captured foreign foreground window for the best-effort
    /// active-app menu: (hwnd, pid, state). Revalidated before use.
    active_window: Option<(isize, u32, ActiveAppState)>,
    /// Last SettingsChanged reload, for debounce (audit M5).
    last_settings_reload: Option<Instant>,
    /// Dock badge count for the Berkas tile (file op in progress).
    files_badge: u32,
    /// Phase 5: control snapshot the panel draws (worker-fed).
    control_snapshot: ControlSnapshot,
    /// Phase 5: in-memory notification center (never persisted).
    notifications: NotificationCenter,
    /// Phase 5: control panel state while open.
    control_ui: Option<ControlUiState>,
    /// Phase 5: worker command channels + event queue. None only
    /// before run_shell finishes wiring.
    control_workers: Option<ControlWorkers>,
    /// Monotonic ms origin for optimistic-change deadlines.
    control_epoch: Instant,
    /// Ringing alarm (id, label) until snoozed/dismissed.
    ringing_alarm: Option<(u64, String)>,
    alarm_beeps: u32,
    /// Snoozed alarm (id, label, until unix ms), persisted.
    snoozed_alarm: Option<(u64, String, i64)>,
}

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

/// IPC writer map: peer pid -> (connection generation, pipe).
/// The generation stops an old connection's disconnect from
/// removing a newer connection's writer (Phase 7 audit M6).
type IpcWriters = Arc<Mutex<HashMap<u32, (u64, std::fs::File)>>>;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

// ---------------------------------------------------------------------------
// Dock contents (0.19.0): real pinned apps, icon-only pill.
// ---------------------------------------------------------------------------

/// The four built-in tiles, used before the first catalog lands
/// and whenever persisted pins resolve to nothing.
fn default_dock_items(locale: Locale) -> Vec<DockEntry> {
    DEFAULT_TARGETS
        .iter()
        .map(|target| DockEntry::from_target(target, locale))
        .collect()
}

/// Dock contents from settings pins. With persisted pins,
/// built-ins and `app.lnk:` paths resolve (enriched from
/// `candidates` when the catalog is known); unknown ids are
/// dropped, the result is truncated to `MAX_DOCK_ITEMS`, and an
/// empty result falls back to the built-ins so the Dock is never
/// blank. Without pins the built-ins show until a catalog
/// auto-selects real apps.
fn dock_items_from_settings(settings: &Settings, candidates: &[DockCandidate]) -> Vec<DockEntry> {
    match &settings.dock_pins {
        Some(ids) => {
            let mut items: Vec<DockEntry> = ids
                .iter()
                .filter_map(|id| entry_from_pin_id(id, settings.locale, candidates))
                .collect();
            items.truncate(MAX_DOCK_ITEMS);
            if items.is_empty() {
                default_dock_items(settings.locale)
            } else {
                items
            }
        }
        None => default_dock_items(settings.locale),
    }
}

/// Startup Dock contents: pins resolve without a catalog.
fn initial_dock_items(settings: &Settings) -> Vec<DockEntry> {
    dock_items_from_settings(settings, &[])
}

/// Installed-app candidates for Dock auto-selection, derived from
/// the current catalog: Start Menu shortcuts (`app.lnk:`) with
/// their resolved targets and search usage. Shared by the
/// catalog-ready handler and Dock reset, so a reset re-selects
/// from exactly what the last catalog offered.
fn dock_candidates(state: &AppState) -> Vec<DockCandidate> {
    state
        .catalog
        .iter()
        .filter(|c| c.entry.kind == EntryKind::App && c.entry.id.starts_with("app.lnk:"))
        .filter_map(|c| match &c.launch {
            SearchLaunch::Shell(path) => Some(DockCandidate {
                id: c.entry.id.clone(),
                title: c.entry.title.clone(),
                launch_path: path.clone(),
                target_path: c.target_path.clone(),
                usage_count: state.search_usage.count(&c.entry.id),
            }),
            _ => None,
        })
        .collect()
}

/// Effective Dock icon base size: the configured size, lowered
/// (never below 24) so the whole Dock — count, spacing,
/// separator, padding, and full magnification, i.e. exactly
/// `DockWindowMetrics::width` — fits the work area along its
/// axis with 16px to spare (bottom: `work_area.width - 16`;
/// vertical: `work_area.height - 16`). The metrics width is
/// monotonic in the base size, so the largest fitting base is
/// found by bisection against core's own metrics instead of
/// re-deriving the magnification sum here. An unknown work area
/// (0 along the axis) keeps the configured size as-is; a work
/// area too small even for 24px icons keeps 24 (the floor).
fn effective_dock_base(
    count: usize,
    configured: f32,
    magnification: bool,
    position: DockPosition,
    work_area: Rect,
) -> f32 {
    let axis_len = if position.is_vertical() {
        work_area.height
    } else {
        work_area.width
    };
    if axis_len <= 0.0 || axis_len.is_nan() || !configured.is_finite() {
        return configured;
    }
    let limit = axis_len - 16.0;
    let separator_after = if count > 1 { Some(0) } else { None };
    let fits = |base: f32| {
        dock_window_metrics_with_separator(
            count.max(1),
            base,
            base * DOCK_MAGNIFICATION,
            DOCK_SPACING,
            magnification,
            separator_after,
        )
        .width
            <= limit
    };
    if fits(configured) {
        return configured;
    }
    let (mut lo, mut hi) = (24.0f32, configured);
    if hi <= lo || !fits(lo) {
        return lo.min(configured.max(24.0));
    }
    // Invariant: fits(lo), !fits(hi). ~24 halvings pin the base
    // to well under a hundredth of a pixel.
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Recompute Dock window metrics from the current items/settings
/// (separator after the first tile, whatever it is), with the
/// icon base clamped to the current work area. Also keeps the
/// running-flags vector and hover index in range.
fn recompute_dock_metrics(state: &mut AppState) {
    let base = effective_dock_base(
        state.dock_items.len(),
        state.settings.dock_icon_size as f32,
        state.settings.dock_magnification,
        state.settings.dock_position,
        state.work_area,
    );
    state.dock_metrics = dock_window_metrics_with_separator(
        state.dock_items.len().max(1),
        base,
        base * DOCK_MAGNIFICATION,
        DOCK_SPACING,
        state.settings.dock_magnification,
        if state.dock_items.len() > 1 {
            Some(0)
        } else {
            None
        },
    );
    if state.running.len() != state.dock_items.len() {
        state.running = vec![false; state.dock_items.len()];
    }
    if state
        .dock_hover_index
        .is_some_and(|index| index >= state.dock_items.len())
    {
        state.dock_hover_index = None;
    }
}

/// Persist `settings.dock_pins` + `dock_pins_auto` (merge-on-write,
/// only those fields: whether the pins were auto-selected or
/// hand-picked must survive alongside the pins themselves).
/// A failure — settings not writable, no settings path, or the
/// write itself — is logged once per failure, never silent; the
/// in-memory Dock still changes for this session either way.
fn persist_dock_pins() {
    let snapshot = STATE.with(|cell| {
        cell.borrow().as_ref().map(|state| {
            (
                state.settings.clone(),
                state.settings_path.clone(),
                state.settings_writable,
            )
        })
    });
    match snapshot {
        Some((settings, Some(path), true)) => {
            if !save_settings_fields(&settings, &path, &["dock_pins", "dock_pins_auto"]) {
                eprintln!(
                    "Zylunara: pin Dock tidak tersimpan ke {}; perubahan hanya berlaku sesi ini",
                    path.display()
                );
            }
        }
        Some((_, _, false)) => {
            eprintln!(
                "Zylunara: settings.toml tidak bisa ditulis; pin Dock hanya berlaku sesi ini"
            );
        }
        Some((_, None, true)) => {
            eprintln!("Zylunara: jalur settings.toml tidak diketahui; pin Dock tidak tersimpan");
        }
        None => {
            eprintln!("Zylunara: state shell belum siap; pin Dock tidak tersimpan");
        }
    }
}

/// After `dock_items` changed inside a STATE borrow: drop any
/// stale hover (indices/axis no longer describe the tiles),
/// recompute metrics, reposition, redraw, and refresh running
/// indicators.
fn dock_items_changed() {
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.dock_hover_index = None;
            state.dock_hover_x = None;
            recompute_dock_metrics(state);
        }
    });
    place_windows();
    let _ = draw_dock();
    refresh_running();
}

// ---------------------------------------------------------------------------
// Settings persistence (%APPDATA%\Zylunara\settings.toml)
// ---------------------------------------------------------------------------

fn settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| {
        PathBuf::from(appdata)
            .join("Zylunara")
            .join("settings.toml")
    })
}

/// Write settings atomically: temp file in the same directory, then
/// rename over the target, so a crash mid-write cannot truncate the
/// user's settings.
fn save_settings(settings: &Settings, path: &PathBuf) -> bool {
    // Unpredictable-ish tmp name (pid + counter) so a planted
    // symlink at a fixed tmp path is not followed (audit M7).
    static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("toml.tmp-{}-{n}", std::process::id()));
    let result =
        std::fs::write(&tmp, settings_to_toml(settings)).and_then(|_| std::fs::rename(&tmp, path));
    match result {
        Ok(()) => true,
        Err(error) => {
            eprintln!(
                "Zylunara: gagal menyimpan pengaturan ke {}: {error}",
                path.display()
            );
            false
        }
    }
}

/// Merge-on-write save (Phase 7 audit M1): re-read the file,
/// apply only the fields this writer changed, then write
/// atomically. A file that cannot be re-read is never
/// overwritten. If the on-disk file parses with warnings
/// (comments/unknown keys would be lost in canonical rewrite),
/// keep a one-time `.bak` copy first (audit M2).
fn save_settings_fields(settings: &Settings, path: &PathBuf, changed_fields: &[&str]) -> bool {
    const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
    let disk_text = std::fs::metadata(path).and_then(|meta| {
        if meta.len() > MAX_SETTINGS_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "settings.toml terlalu besar",
            ));
        }
        std::fs::read_to_string(path)
    });
    match disk_text {
        Ok(text) => {
            let parsed = parse_settings_toml(&text);
            // Migration rewrites appearance/pins once; keep the
            // pre-migration file recoverable (audit H1).
            if parsed.migrated || !parsed.warnings.is_empty() {
                let backup = path.with_extension("toml.bak");
                if !backup.exists() {
                    let _ = std::fs::copy(path, &backup);
                }
            }
            let merged = merge_for_save(parsed.settings, settings, changed_fields);
            save_settings(&merged, path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => save_settings(settings, path),
        Err(error) => {
            eprintln!("Zylunara: settings.toml tidak bisa dibaca ulang ({error}); tidak ditimpa");
            false
        }
    }
}

/// Load settings, creating the file with defaults on first run.
/// A hand-edited or damaged file never blocks startup: core parsing
/// warns and falls back per-key.
fn load_settings() -> (Settings, Option<PathBuf>, bool) {
    let Some(path) = settings_path() else {
        eprintln!("Zylunara: APPDATA tidak ditemukan, pakai pengaturan bawaan");
        return (Settings::default(), None, false);
    };
    if let Some(dir) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(dir) {
            eprintln!("Zylunara: gagal membuat {}: {error}", dir.display());
            return (Settings::default(), Some(path), false);
        }
    }
    // Cap the read: a planted or accidental huge file must not
    // balloon memory or flood the log at startup.
    const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
    let read_result = std::fs::metadata(&path).and_then(|meta| {
        if meta.len() > MAX_SETTINGS_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "settings.toml terlalu besar",
            ));
        }
        std::fs::read_to_string(&path)
    });
    match read_result {
        Ok(text) => {
            let parsed = parse_settings_toml(&text);
            for warning in parsed.warnings.iter().take(20) {
                eprintln!("Zylunara: settings.toml: {warning}");
            }
            if parsed.warnings.len() > 20 {
                eprintln!(
                    "Zylunara: settings.toml: …dan {} peringatan lain",
                    parsed.warnings.len() - 20
                );
            }
            // 0.20.0 migration (e.g. appearance pinned to the old
            // dark default becomes System): write the migrated
            // fields back once, merge-on-write, so the file on
            // disk matches what the shell now runs with. Only
            // those fields; everything else on disk survives.
            let mut writable = true;
            if parsed.migrated && writable {
                writable = save_settings_fields(
                    &parsed.settings,
                    &path,
                    &[
                        "appearance",
                        "settings_version",
                        "dock_pins",
                        "dock_pins_auto",
                    ],
                );
                if !writable {
                    eprintln!(
                        "Zylunara: migrasi pengaturan tidak tersimpan ke {}; migrasi hanya berlaku sesi ini",
                        path.display()
                    );
                }
            }
            (parsed.settings, Some(path), writable)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // Genuine first run: write defaults so the user has a
            // file to edit, then use them.
            let settings = Settings::default();
            let writable = save_settings(&settings, &path);
            (settings, Some(path), writable)
        }
        Err(error) => {
            // Locked, non-UTF-8, oversized, …: keep defaults in
            // memory and NEVER overwrite the user's file.
            eprintln!(
                "Zylunara: tidak bisa membaca {} ({error}); berkas dibiarkan, pakai bawaan",
                path.display()
            );
            (Settings::default(), Some(path), false)
        }
    }
}

fn registry_dword(subkey_path: &str, value: &str) -> Option<u32> {
    let subkey = wide(subkey_path);
    let value_name = wide(value);
    // SAFETY: buffers outlive calls; key closed on every path.
    unsafe {
        let mut key: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut data as *mut u32 as *mut u8,
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 {
            None
        } else {
            Some(data)
        }
    }
}

/// OS light/dark preference from the registry
/// (`AppsUseLightTheme`: 0 = dark). Defaults to light (false)
/// when the value cannot be read (0.20.0: a missing value on a
/// light Windows must not force the dark shell; appearance
/// itself now defaults to System).
fn os_prefers_dark() -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = wide("AppsUseLightTheme");
    // SAFETY: buffers outlive the calls; the key handle is closed on
    // every path that opened it.
    unsafe {
        let mut key: HKEY = ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return false;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut data as *mut u32 as *mut u8,
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 {
            return false;
        }
        data == 0
    }
}

// ---------------------------------------------------------------------------
// Time / screen geometry
// ---------------------------------------------------------------------------

fn now_broken_down() -> BrokenDownTime {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: st is a valid, writable SYSTEMTIME.
    unsafe { GetLocalTime(&mut st) };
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

/// Primary screen + work area in logical pixels at the given scale.
fn screen_geometry(scale: f32) -> (Rect, Rect) {
    // SAFETY: plain metric queries; SPI_GETWORKAREA writes one RECT.
    unsafe {
        let cx = GetSystemMetrics(SM_CXSCREEN) as f32 / scale;
        let cy = GetSystemMetrics(SM_CYSCREEN) as f32 / scale;
        let screen = Rect::new(0.0, 0.0, cx.max(1.0), cy.max(1.0));
        let mut rc: RECT = std::mem::zeroed();
        let ok = SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut RECT as *mut c_void, 0);
        let work = if ok != 0 {
            Rect::new(
                rc.left as f32 / scale,
                rc.top as f32 / scale,
                (rc.right - rc.left) as f32 / scale,
                (rc.bottom - rc.top) as f32 / scale,
            )
        } else {
            screen
        };
        (screen, work)
    }
}

// ---------------------------------------------------------------------------
// Phase 9 GPU renderer state. Decided once before window creation
// (window style depends on it); settings changes apply on restart,
// except blur which re-applies live. Fallback is permanent and
// one-way per session: a failed GPU path never retries in a loop.
// ---------------------------------------------------------------------------

thread_local! {
    static GPU: RefCell<Option<GpuRenderer>> = const { RefCell::new(None) };
    static GPU_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ACRYLIC_WINDOWS: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    /// Fallback latch (audit C1): one recreation per session,
    /// duplicate failure reports coalesce, then permanent CPU.
    static GPU_FALLBACK_GATE: std::cell::Cell<GpuFallbackGate> =
        const { std::cell::Cell::new(GpuFallbackGate::new()) };
    /// Last presented window rect per HWND (physical px), to skip
    /// redundant SetWindowPos on every present (audit M2).
    static LAST_WINDOW_RECT: RefCell<HashMap<isize, (i32, i32, i32, i32)>> =
        RefCell::new(HashMap::new());
}

fn gpu_active() -> bool {
    GPU_ACTIVE.with(|c| c.get())
}

/// Report a GPU present/device failure. Only the first report of
/// a burst posts WM_GPU_FALLBACK (with its generation); the rest
/// coalesce into the in-flight fallback (audit C1).
fn report_gpu_failure(window: isize, error: &RenderError) {
    let generation = GPU_FALLBACK_GATE.with(|cell| {
        let mut gate = cell.get();
        let generation = gate.on_failure();
        cell.set(gate);
        generation
    });
    if let Some(generation) = generation {
        let kind_index: isize = match error {
            RenderError::DeviceLost(_) => 0,
            RenderError::Transient(_) => 1,
            RenderError::Invalid(_) => 2,
        };
        eprintln!("Zylunara: present GPU gagal ({error}); fallback.");
        // SAFETY: posting scalars to our own window. Callers may
        // hold a STATE borrow, so handling is deferred to wnd_proc.
        unsafe {
            PostMessageW(
                hwnd(window),
                WM_GPU_FALLBACK,
                generation as WPARAM,
                kind_index as LPARAM,
            );
        }
    }
}

/// Probe + policy. Env `ZYLUNARA_RENDERER=auto|gpu|cpu` is a
/// debug override of settings, but it does NOT bypass the
/// reduce-transparency / remote-session vetoes (audit L5): an
/// env-forced GPU in a vetoed session degrades to auto. In auto
/// mode the vetoes are checked before probing (no device creation
/// in RDP), and WARP (software rasterizer) counts as a failed
/// probe — explicit `renderer = gpu` may still use WARP (M4).
fn init_renderer(settings: &Settings) {
    // SAFETY: documented metric query.
    let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
    let vetoed = remote || settings.reduce_transparency;
    let pref = match std::env::var("ZYLUNARA_RENDERER") {
        Ok(value) => match RendererPreference::parse(&value) {
            Some(RendererPreference::Gpu) if vetoed => {
                eprintln!(
                    "Zylunara: ZYLUNARA_RENDERER=gpu diabaikan (remote/reduce-transparency); pakai auto."
                );
                RendererPreference::Auto
            }
            Some(pref) => pref,
            None => {
                eprintln!("Zylunara: ZYLUNARA_RENDERER tidak dikenal; pakai settings.");
                settings.renderer
            }
        },
        Err(_) => settings.renderer,
    };
    if pref == RendererPreference::Cpu {
        eprintln!("Zylunara: renderer CPU (DIB) dipilih pengguna.");
        return;
    }
    if pref == RendererPreference::Auto && vetoed {
        let decision = decide_renderer(pref, true, settings.reduce_transparency, remote);
        eprintln!(
            "Zylunara: renderer CPU (DIB), alasan {} (tanpa probe GPU).",
            decision.reason.as_str()
        );
        return;
    }
    match GpuRenderer::new() {
        Ok((renderer, kind)) => {
            if pref == RendererPreference::Auto && kind == DeviceKind::Warp {
                eprintln!(
                    "Zylunara: hanya WARP (software) tersedia; auto pakai CPU DIB. \
                     renderer=gpu eksplisit boleh memakai WARP."
                );
                return;
            }
            let decision = decide_renderer(pref, true, settings.reduce_transparency, remote);
            if decision.active == ActiveRenderer::Gpu {
                eprintln!(
                    "Zylunara: renderer GPU aktif ({kind:?}, {}), blur+vsync.",
                    decision.reason.as_str()
                );
                GPU.with(|cell| *cell.borrow_mut() = Some(renderer));
                GPU_ACTIVE.with(|c| c.set(true));
            } else {
                eprintln!(
                    "Zylunara: renderer CPU (DIB), alasan {}.",
                    decision.reason.as_str()
                );
            }
        }
        Err(error) => {
            let decision = decide_renderer(pref, false, settings.reduce_transparency, remote);
            eprintln!(
                "Zylunara: GPU tidak tersedia ({error}); fallback CPU DIB ({}).",
                decision.reason.as_str()
            );
        }
    }
}

/// Apply/remove acrylic per core blur policy for one surface.
/// Membership in ACRYLIC_WINDOWS always reflects the last verified
/// state: a failed enable or disable clears it (audit L6). Since
/// 0.20.0 glass thinning no longer keys off this set — it follows
/// the blur preference on both renderers (see present) — but the
/// verified-state record stays for diagnostics.
fn apply_acrylic(window: isize, kind: SurfaceKind) {
    let (blur, reduce, dark) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                (
                    s.settings.blur,
                    s.settings.reduce_transparency,
                    s.tokens.appearance == Appearance::Dark,
                )
            })
            .unwrap_or((BlurPreference::Auto, false, true))
    });
    // Windows transparency setting: Personalize\EnableTransparency
    // (1 = on). Missing value = on (Windows default).
    let win_transparency = registry_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "EnableTransparency",
    )
    .map(|v| v != 0)
    .unwrap_or(true);
    let decision = decide_blur_detailed(blur, kind, gpu_active(), reduce, win_transparency);
    let enable = decision.acrylic;
    // One-time diagnostic per surface kind (bar/Dock): which
    // renderer is live and whether acrylic actually turned on,
    // with the core reason — so a flat-looking bar/Dock on a
    // user's machine is explainable from the log alone.
    if matches!(kind, SurfaceKind::Bar | SurfaceKind::Dock) {
        thread_local! {
            static ACRYLIC_LOGGED: RefCell<HashSet<&'static str>> =
                RefCell::new(HashSet::new());
        }
        let first = ACRYLIC_LOGGED.with(|cell| cell.borrow_mut().insert(kind.as_str()));
        if first {
            eprintln!(
                "Zylunara: renderer {}, acrylic {}: {} ({})",
                if gpu_active() { "GPU" } else { "CPU" },
                kind.as_str(),
                if enable { "nyala" } else { "mati" },
                decision.reason.as_str()
            );
        }
    }
    // SAFETY: window is one of our live surfaces.
    let ok = unsafe { zylunara_render::set_acrylic(window, enable, dark) };
    ACRYLIC_WINDOWS.with(|cell| {
        let mut set = cell.borrow_mut();
        if enable && ok {
            set.insert(window);
        } else {
            set.remove(&window);
        }
    });
}

fn apply_acrylic_all() {
    let windows = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            [
                (s.bar_hwnd, SurfaceKind::Bar),
                (s.dock_hwnd, SurfaceKind::Dock),
                (s.panel_hwnd, SurfaceKind::Panel),
                (s.search_hwnd, SurfaceKind::Panel),
                (s.control_hwnd, SurfaceKind::Panel),
            ]
        })
    });
    if let Some(windows) = windows {
        for (window, kind) in windows {
            if window != 0 {
                apply_acrylic(window, kind);
            }
        }
    }
}

/// Redraw every surface; true when bar+Dock presented OK (the
/// recovery/fallback verification signal).
fn redraw_all_surfaces() -> bool {
    let bar_ok = draw_bar();
    let dock_ok = draw_dock();
    let _ = draw_panel();
    let _ = draw_search();
    let _ = draw_control();
    bar_ok && dock_ok
}

/// Permanent CPU fallback with verified restyle (audit H1):
/// acrylic fully reverted (backdrop+margins+corners), ex-style
/// flip checked via SetLastError/GetWindowLongPtrW readback,
/// SWP_FRAMECHANGED, hide/show cycle preserving visibility, then
/// a test present whose UpdateLayeredWindow result is checked.
/// Any failure is logged loudly; the CPU path stays active either
/// way (there is nothing better to fall back to), and the manual
/// Windows test list covers forcing this path.
fn gpu_permanent_cpu_fallback() {
    eprintln!("Zylunara: GPU gagal, fallback permanen ke renderer CPU (DIB).");
    GPU_ACTIVE.with(|c| c.set(false));
    // Detach DComp targets before dropping the renderer.
    let windows = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            [
                s.bar_hwnd,
                s.dock_hwnd,
                s.panel_hwnd,
                s.search_hwnd,
                s.control_hwnd,
                s.overlay_hwnd,
            ]
        })
    });
    if let Some(windows) = windows {
        GPU.with(|cell| {
            if let Some(renderer) = cell.borrow_mut().as_mut() {
                for window in windows {
                    if window != 0 {
                        // SAFETY: our surfaces, previously attached.
                        unsafe { renderer.detach(window) };
                    }
                }
            }
        });
    }
    GPU.with(|cell| *cell.borrow_mut() = None);
    ACRYLIC_WINDOWS.with(|cell| cell.borrow_mut().clear());
    LAST_WINDOW_RECT.with(|cell| cell.borrow_mut().clear());
    if let Some(windows) = windows {
        for window in windows {
            if window == 0 {
                continue;
            }
            // SAFETY: our window; revert acrylic fully first.
            unsafe {
                let _ = zylunara_render::set_acrylic(window, false, true);
                let was_visible = IsWindowVisible(hwnd(window)) != 0;
                if was_visible {
                    ShowWindow(hwnd(window), SW_HIDE);
                }
                let style = GetWindowLongPtrW(hwnd(window), GWL_EXSTYLE);
                let wanted =
                    (style & !(WS_EX_NOREDIRECTIONBITMAP as isize)) | WS_EX_LAYERED as isize;
                SetLastError(0);
                let previous = SetWindowLongPtrW(hwnd(window), GWL_EXSTYLE, wanted);
                let error = GetLastError();
                let readback = GetWindowLongPtrW(hwnd(window), GWL_EXSTYLE);
                if previous == 0 && error != 0 {
                    eprintln!(
                        "Zylunara: restyle layered gagal (hwnd {window}, error {error}); \
                         permukaan mungkin tidak terlihat — restart Zylunara."
                    );
                } else if readback & WS_EX_LAYERED as isize == 0
                    || readback & WS_EX_NOREDIRECTIONBITMAP as isize != 0
                {
                    eprintln!(
                        "Zylunara: restyle layered tidak terverifikasi (hwnd {window}, \
                         exstyle {readback:#x}); permukaan mungkin tidak terlihat."
                    );
                }
                SetWindowPos(
                    hwnd(window),
                    ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                if was_visible {
                    ShowWindow(hwnd(window), SW_SHOWNOACTIVATE);
                }
            }
        }
    }
    if !redraw_all_surfaces() {
        eprintln!(
            "Zylunara: present CPU setelah fallback gagal; bar/Dock mungkin kosong — \
             restart Zylunara (Esc/menu keluar tetap dicoba)."
        );
    }
    // Pacing thread is GPU-only; timer pacing takes over if an
    // animation is still running.
    stop_pacing_thread();
    let animating = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.anim_timer_running)
            .unwrap_or(false)
    });
    if animating {
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.anim_timer_running = false;
            }
        });
        ensure_anim_timer();
    }
}

/// WM_GPU_FALLBACK handler: generation-checked, at most one
/// recreation, recovery verified by a successful present.
fn gpu_fallback(generation: u64, kind_index: isize) {
    if !gpu_active() {
        return;
    }
    let kind = match kind_index {
        0 => PresentErrorKind::DeviceLost,
        2 => PresentErrorKind::Invalid,
        _ => PresentErrorKind::Transient,
    };
    let action = GPU_FALLBACK_GATE.with(|cell| {
        let mut gate = cell.get();
        let action = gate.decide(generation, kind);
        cell.set(gate);
        action
    });
    match action {
        FallbackAction::Coalesce => {}
        FallbackAction::PermanentCpu => gpu_permanent_cpu_fallback(),
        FallbackAction::Recreate => match GpuRenderer::new() {
            Ok((renderer, kind)) => {
                // WARP after hardware loss in auto mode is still
                // software rasterization; accept it here only as
                // the single recovery attempt — if its present
                // fails we latch to CPU anyway. Log honestly.
                eprintln!("Zylunara: perangkat GPU dibuat ulang ({kind:?}); verifikasi present…");
                GPU.with(|cell| *cell.borrow_mut() = Some(renderer));
                LAST_WINDOW_RECT.with(|cell| cell.borrow_mut().clear());
                let present_ok = redraw_all_surfaces();
                let recovered = GPU_FALLBACK_GATE.with(|cell| {
                    let mut gate = cell.get();
                    let recovered = gate.on_recovery_present(present_ok);
                    cell.set(gate);
                    recovered
                });
                if recovered {
                    eprintln!("Zylunara: GPU pulih setelah satu pembuatan ulang.");
                    apply_acrylic_all();
                    let _ = redraw_all_surfaces();
                } else {
                    gpu_permanent_cpu_fallback();
                }
            }
            Err(error) => {
                eprintln!("Zylunara: pembuatan ulang GPU gagal ({error}).");
                GPU_FALLBACK_GATE.with(|cell| {
                    let mut gate = cell.get();
                    gate.on_recreate_failed();
                    cell.set(gate);
                });
                gpu_permanent_cpu_fallback();
            }
        },
    }
}

/// Idle device-loss / resume / display-change check (audit H5):
/// verify the device, re-apply acrylic, force redraw — even when
/// geometry did not change.
fn on_display_or_resume() {
    refresh_geometry();
    if gpu_active() {
        let healthy = GPU.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|renderer| renderer.check_device())
                .unwrap_or(false)
        });
        if !healthy {
            let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
            if bar != 0 {
                report_gpu_failure(
                    bar,
                    &RenderError::DeviceLost("check_device gagal setelah resume/display".into()),
                );
            }
            return;
        }
        apply_acrylic_all();
    }
    let _ = redraw_all_surfaces();
}

// ---------------------------------------------------------------------------
// Canvas: scene recorder. GPU path records Layers (transform-only
// animation); CPU path rasterizes into a pooled 32bpp DIB. Same
// draw API, same geometry: `begin_layer` records local coords on
// GPU and applies the transform at record time on CPU.
// ---------------------------------------------------------------------------

thread_local! {
    /// Pooled scene layers (capacities retained across frames).
    static SCENE_POOL: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
    /// Pooled CPU DIBs keyed by physical size (max 2 per size).
    static DIB_POOL: RefCell<HashMap<(i32, i32), Vec<PooledDib>>> =
        RefCell::new(HashMap::new());
    /// Cached GDI fonts keyed by (size bits, bold, scale bits).
    /// Bounded; fonts live for the process (a few dozen HFONTs).
    static FONT_CACHE: RefCell<HashMap<(u32, bool, u32), isize>> =
        RefCell::new(HashMap::new());
    /// Scratch Dock slots for draw_dock (zero-alloc after warm-up).
    static DOCK_SLOTS: RefCell<Vec<zylunara_core::dock::DockSlot>> =
        const { RefCell::new(Vec::new()) };
}

struct PooledDib {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: *mut c_void,
    pixels: *mut u32,
}

struct Canvas {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: *mut c_void,
    pixels: *mut u32,
    width: i32,
    height: i32,
    scale: f32,
    logical_width: f32,
    logical_height: f32,
    /// GPU path: recorded layers; only `scene[..active_layers]`
    /// are presented, the rest is pooled capacity.
    /// `None` = CPU DIB path.
    scene: Option<Vec<Layer>>,
    active_layers: usize,
    /// CPU transform-at-record for the current layer.
    cur_offset: (f32, f32),
    cur_scale: f32,
    /// Alpha-fixup snapshot scratch (capacity retained).
    scratch: Vec<u32>,
    wide_scratch: Vec<u16>,
    /// Glass alpha thinning coefficient for the CPU path:
    /// `BAR_GLASS_THIN_COEFF` (0.88) for the bar, 0.35 for panels so their
    /// text stays readable, 0 for the Dock pill (its fill alpha
    /// is pre-thinned in `draw_dock`, identically on GPU/CPU).
    /// Applied as `alpha * (1 - coeff * blur_intensity)` only
    /// when the backdrop preference is not `None` and
    /// reduce-transparency is off (otherwise alpha is untouched).
    glass_thin_coeff: f32,
    glass_blur_intensity: f32,
    glass_reduce_transparency: bool,
    /// Backdrop preference snapshot: `false` only for
    /// `BlurPreference::None` (user turned backdrop off — CPU
    /// glass then keeps its full alpha, matching GPU acrylic
    /// being off).
    glass_backdrop_enabled: bool,
}

impl Canvas {
    fn new(logical_width: f32, logical_height: f32, scale: f32) -> Option<Canvas> {
        Self::new_inner(logical_width, logical_height, scale, gpu_active())
    }

    /// CPU DIB always (title-bar overlay over foreign captions).
    fn new_cpu(logical_width: f32, logical_height: f32, scale: f32) -> Option<Canvas> {
        Self::new_inner(logical_width, logical_height, scale, false)
    }

    fn new_inner(logical_width: f32, logical_height: f32, scale: f32, gpu: bool) -> Option<Canvas> {
        // Glass thinning inputs, snapshot once per canvas.
        // try_borrow: draw calls hold a shared STATE borrow, and
        // a hypothetical mutable borrow must degrade to defaults
        // rather than panic.
        let (glass_blur_intensity, glass_reduce_transparency, glass_backdrop_enabled) =
            STATE.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|borrowed| {
                        borrowed.as_ref().map(|state| {
                            (
                                state.settings.blur_intensity.clamp(0.0, 1.0),
                                state.settings.reduce_transparency,
                                state.settings.blur != BlurPreference::None,
                            )
                        })
                    })
                    .unwrap_or((0.7, false, true))
            });
        if gpu {
            let mut scene = SCENE_POOL.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
            if scene.is_empty() {
                scene.push(Layer::new(Vec::new()));
            }
            scene[0].reset();
            scene[0].width = logical_width;
            scene[0].height = logical_height;
            return Some(Canvas {
                hdc: ptr::null_mut(),
                bitmap: ptr::null_mut(),
                old_bitmap: ptr::null_mut(),
                pixels: ptr::null_mut(),
                width: 0,
                height: 0,
                scale,
                logical_width,
                logical_height,
                scene: Some(scene),
                active_layers: 1,
                cur_offset: (0.0, 0.0),
                cur_scale: 1.0,
                scratch: Vec::new(),
                wide_scratch: Vec::new(),
                glass_thin_coeff: 0.35,
                glass_blur_intensity,
                glass_reduce_transparency,
                glass_backdrop_enabled,
            });
        }
        let width = (logical_width * scale).round().max(1.0) as i32;
        let height = (logical_height * scale).round().max(1.0) as i32;
        // Reuse a pooled DIB of the same size, zeroed (fresh
        // CreateDIBSection memory is zeroed; corners must stay
        // transparent).
        let pooled = DIB_POOL.with(|cell| {
            cell.borrow_mut()
                .get_mut(&(width, height))
                .and_then(|v| v.pop())
        });
        if let Some(dib) = pooled {
            // SAFETY: pooled DIB covers width*height u32s.
            unsafe {
                ptr::write_bytes(dib.pixels, 0, (width * height) as usize);
            }
            return Some(Canvas {
                hdc: dib.hdc,
                bitmap: dib.bitmap,
                old_bitmap: dib.old_bitmap,
                pixels: dib.pixels,
                width,
                height,
                scale,
                logical_width,
                logical_height,
                scene: None,
                active_layers: 0,
                cur_offset: (0.0, 0.0),
                cur_scale: 1.0,
                scratch: Vec::new(),
                wide_scratch: Vec::new(),
                glass_thin_coeff: 0.35,
                glass_blur_intensity,
                glass_reduce_transparency,
                glass_backdrop_enabled,
            });
        }
        // SAFETY: standard DIB-section creation; every handle checked,
        // and Drop pools/releases whatever was acquired.
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                return None;
            }
            let hdc = CreateCompatibleDC(screen_dc);
            ReleaseDC(ptr::null_mut(), screen_dc);
            if hdc.is_null() {
                return None;
            }
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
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
            info.bmiColors = [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }];
            let mut bits: *mut c_void = ptr::null_mut();
            let bitmap =
                CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(hdc);
                return None;
            }
            let old_bitmap = SelectObject(hdc, bitmap);
            SetBkMode(hdc, TRANSPARENT as i32);
            Some(Canvas {
                hdc,
                bitmap,
                old_bitmap,
                pixels: bits as *mut u32,
                width,
                height,
                scale,
                logical_width,
                logical_height,
                scene: None,
                active_layers: 0,
                cur_offset: (0.0, 0.0),
                cur_scale: 1.0,
                scratch: Vec::new(),
                wide_scratch: Vec::new(),
                glass_thin_coeff: 0.35,
                glass_blur_intensity,
                glass_reduce_transparency,
                glass_backdrop_enabled,
            })
        }
    }

    /// Start a new compositor layer with local content size
    /// `width`x`height`, placed at (offset_x, offset_y) scaled by
    /// `scale`. GPU: a real layer (per-frame transform only).
    /// CPU: the transform is applied to subsequent draw calls at
    /// record time, reproducing identical geometry.
    fn begin_layer(&mut self, width: f32, height: f32, offset_x: f32, offset_y: f32, scale: f32) {
        self.cur_offset = (offset_x, offset_y);
        self.cur_scale = scale;
        if let Some(scene) = self.scene.as_mut() {
            if self.active_layers >= scene.len() {
                scene.push(Layer::new(Vec::new()));
            }
            let layer = &mut scene[self.active_layers];
            layer.reset();
            layer.width = width;
            layer.height = height;
            layer.offset_x = offset_x;
            layer.offset_y = offset_y;
            layer.scale = scale;
            self.active_layers += 1;
        }
    }

    fn transform_rect(&self, rect: Rect) -> Rect {
        if self.scene.is_some() {
            rect
        } else {
            Rect::new(
                self.cur_offset.0 + rect.x * self.cur_scale,
                self.cur_offset.1 + rect.y * self.cur_scale,
                rect.width * self.cur_scale,
                rect.height * self.cur_scale,
            )
        }
    }

    fn fill_rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        self.fill_rounded_inner(rect, radius, color, false);
    }

    /// Glass-body fill: thinned on GPU when acrylic is behind
    /// (glass_scale at present), thinned in `fill_rounded_inner`
    /// on the CPU path so the fallback is translucent too.
    fn fill_rounded_glass(&mut self, rect: Rect, radius: f32, color: Color) {
        self.fill_rounded_inner(rect, radius, color, true);
    }

    /// The bar thins glass harder (`BAR_GLASS_THIN_COEFF`) than panels (the 0.35
    /// default); the Dock passes 0 because `draw_dock` pre-thins
    /// its pill alpha for both renderers. Call before drawing
    /// glass.
    fn set_glass_thin_coeff(&mut self, coeff: f32) {
        self.glass_thin_coeff = coeff;
    }

    fn fill_rounded_inner(&mut self, rect: Rect, radius: f32, color: Color, glass: bool) {
        if let Some(scene) = self.scene.as_mut() {
            if let Some(layer) = scene.get_mut(self.active_layers - 1) {
                if glass {
                    layer.glass = true;
                }
                layer.cmds.push(DrawCmd::RoundedRect {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    radius,
                    color: [color.r, color.g, color.b, color.a],
                    glass,
                });
            }
            return;
        }
        let rect = self.transform_rect(rect);
        let radius = radius * self.cur_scale;
        // CPU glass thinning (0.19.0): no acrylic backdrop here,
        // so lighten the tint itself — effective alpha is the
        // fill alpha (already capped by the user's glass_opacity
        // via theme tokens) times (1 - coeff * blur_intensity).
        // Only when the user left the backdrop on: backdrop
        // `None` or reduce-transparency keeps the full alpha,
        // matching the GPU path where acrylic is then off.
        let color = if glass && !self.glass_reduce_transparency && self.glass_backdrop_enabled {
            let scale = 1.0 - self.glass_thin_coeff * self.glass_blur_intensity;
            Color::rgba(
                color.r,
                color.g,
                color.b,
                (color.a as f32 * scale).round().clamp(0.0, 255.0) as u8,
            )
        } else {
            color
        };
        let a = color.a as u32;
        let premul = (a << 24)
            | (((color.r as u32 * a) / 255) << 16)
            | (((color.g as u32 * a) / 255) << 8)
            | ((color.b as u32 * a) / 255);
        let x0 = (rect.x * self.scale).floor() as i32;
        let y0 = (rect.y * self.scale).floor() as i32;
        let x1 = (rect.right() * self.scale).ceil() as i32;
        let y1 = (rect.bottom() * self.scale).ceil() as i32;
        let r = (radius * self.scale)
            .min((x1 - x0) as f32 / 2.0)
            .min((y1 - y0) as f32 / 2.0);
        for y in y0..y1 {
            for x in x0..x1 {
                if r > 0.5 {
                    let cx = if (x as f32) < x0 as f32 + r {
                        x0 as f32 + r
                    } else if (x as f32) > x1 as f32 - r {
                        x1 as f32 - r
                    } else {
                        x as f32
                    };
                    let cy = if (y as f32) < y0 as f32 + r {
                        y0 as f32 + r
                    } else if (y as f32) > y1 as f32 - r {
                        y1 as f32 - r
                    } else {
                        y as f32
                    };
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                }
                self.blend_pixel(x, y, premul);
            }
        }
    }

    /// Hairline rounded-rect stroke (0.20.0): GPU records a
    /// `RoundedRectStroke` command (D2D DrawRoundedRectangle, no
    /// glass thinning); CPU blends the outer rounded rect minus
    /// the inner inset rect (half-stroke each way, matching the
    /// centered D2D stroke), so each border
    /// pixel is blended exactly once. Callers inset `rect` by
    /// half the stroke width to keep the stroke inside the fill.
    fn stroke_rounded(&mut self, rect: Rect, radius: f32, color: Color, stroke_width: f32) {
        if let Some(scene) = self.scene.as_mut() {
            if let Some(layer) = scene.get_mut(self.active_layers - 1) {
                layer.cmds.push(DrawCmd::RoundedRectStroke {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    radius,
                    color: [color.r, color.g, color.b, color.a],
                    stroke_width,
                });
            }
            return;
        }
        let rect = self.transform_rect(rect);
        let radius = radius * self.cur_scale;
        let stroke = (stroke_width * self.cur_scale).max(0.0);
        let a = color.a as u32;
        let premul = (a << 24)
            | (((color.r as u32 * a) / 255) << 16)
            | (((color.g as u32 * a) / 255) << 8)
            | ((color.b as u32 * a) / 255);
        let bounds = |r: Rect| {
            (
                (r.x * self.scale).floor() as i32,
                (r.y * self.scale).floor() as i32,
                (r.right() * self.scale).ceil() as i32,
                (r.bottom() * self.scale).ceil() as i32,
            )
        };
        // D2D strokes are centered on the rect path, so the CPU
        // band is the outer rounded rect (expanded by half the
        // stroke) minus the inner rounded rect (inset by half):
        // identical coverage on both renderers. With the caller
        // insetting by 0.5px, a 1px stroke covers exactly the
        // outermost 1px of the fill.
        let half = stroke / 2.0;
        let outer = Rect::new(
            rect.x - half,
            rect.y - half,
            rect.width + stroke,
            rect.height + stroke,
        );
        let (x0, y0, x1, y1) = bounds(outer);
        let r = ((radius + half) * self.scale)
            .min((x1 - x0) as f32 / 2.0)
            .min((y1 - y0) as f32 / 2.0);
        let inner = Rect::new(
            rect.x + half,
            rect.y + half,
            (rect.width - stroke).max(0.0),
            (rect.height - stroke).max(0.0),
        );
        let (ix0, iy0, ix1, iy1) = bounds(inner);
        let ir = ((radius - half).max(0.0) * self.scale)
            .min((ix1 - ix0) as f32 / 2.0)
            .min((iy1 - iy0) as f32 / 2.0);
        for y in y0..y1 {
            for x in x0..x1 {
                if !Self::rounded_pixel_inside(x, y, x0, y0, x1, y1, r) {
                    continue;
                }
                if inner.width > 0.0
                    && inner.height > 0.0
                    && Self::rounded_pixel_inside(x, y, ix0, iy0, ix1, iy1, ir)
                {
                    continue;
                }
                self.blend_pixel(x, y, premul);
            }
        }
    }

    /// Rounded-rect pixel containment, matching the corner test
    /// in `fill_rounded_inner` exactly.
    fn rounded_pixel_inside(x: i32, y: i32, x0: i32, y0: i32, x1: i32, y1: i32, r: f32) -> bool {
        if r <= 0.5 {
            return x >= x0 && x < x1 && y >= y0 && y < y1;
        }
        let cx = if (x as f32) < x0 as f32 + r {
            x0 as f32 + r
        } else if (x as f32) > x1 as f32 - r {
            x1 as f32 - r
        } else {
            x as f32
        };
        let cy = if (y as f32) < y0 as f32 + r {
            y0 as f32 + r
        } else if (y as f32) > y1 as f32 - r {
            y1 as f32 - r
        } else {
            y as f32
        };
        let dx = x as f32 - cx;
        let dy = y as f32 - cy;
        dx * dx + dy * dy <= r * r
    }

    /// Premultiplied source-over blend of one pixel.
    fn blend_pixel(&mut self, x: i32, y: i32, src: u32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        // SAFETY: bounds checked above; pixels covers width*height u32s.
        unsafe {
            let slot = self.pixels.add((y * self.width + x) as usize);
            let dst = *slot;
            let src_a = src >> 24;
            if src_a == 255 {
                *slot = src;
                return;
            }
            if src_a == 0 {
                return;
            }
            let inv = 255 - src_a;
            let blend = |s: u32, d: u32| s + (d * inv) / 255;
            let out_a = blend(src_a, dst >> 24);
            let out_r = blend((src >> 16) & 0xFF, (dst >> 16) & 0xFF);
            let out_g = blend((src >> 8) & 0xFF, (dst >> 8) & 0xFF);
            let out_b = blend(src & 0xFF, dst & 0xFF);
            *slot = (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b;
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill_rounded(rect, 0.0, color);
    }

    /// Glass panel (0.20.0): glass fill (explicitly tagged) over
    /// the full rect, then the border as a 1px stroke inset by
    /// 0.5px on top. The old border-under-fill stack showed the
    /// border color through the translucent fill as a gray band.
    fn glass_panel(&mut self, rect: Rect, radius: f32, tokens: ThemeTokens) {
        self.fill_rounded_glass(rect, radius, tokens.glass_fill);
        self.stroke_rounded(
            Rect::new(
                rect.x + 0.5,
                rect.y + 0.5,
                rect.width - 1.0,
                rect.height - 1.0,
            ),
            (radius - 0.5).max(0.0),
            tokens.border,
            1.0,
        );
    }

    fn draw_text(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: Color,
        align_center: bool,
    ) {
        self.draw_text_cow(
            std::borrow::Cow::Owned(text.to_string()),
            rect,
            size,
            bold,
            color,
            align_center,
        );
    }

    /// One line of text in a logical-pixel rectangle. GPU records
    /// a DirectWrite command; CPU uses GDI with the alpha fixup
    /// (snapshot in a retained scratch buffer).
    fn draw_text_cow(
        &mut self,
        text: std::borrow::Cow<'static, str>,
        rect: Rect,
        size: f32,
        bold: bool,
        color: Color,
        align_center: bool,
    ) {
        if let Some(scene) = self.scene.as_mut() {
            if let Some(layer) = scene.get_mut(self.active_layers - 1) {
                layer.cmds.push(DrawCmd::Text {
                    text,
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    size,
                    bold,
                    color: [color.r, color.g, color.b, color.a],
                    center: align_center,
                });
            }
            return;
        }
        let rect = self.transform_rect(rect);
        let size = size * self.cur_scale;
        // SAFETY: cached font handle; text buffer outlives DrawTextW.
        unsafe {
            let font = cached_font(size, bold, self.scale);
            if font.is_null() {
                return;
            }
            let old_font = SelectObject(self.hdc, font);
            SetTextColor(
                self.hdc,
                (color.r as COLORREF)
                    | ((color.g as COLORREF) << 8)
                    | ((color.b as COLORREF) << 16),
            );
            self.wide_scratch.clear();
            self.wide_scratch.extend(text.encode_utf16());
            self.wide_scratch.push(0);
            let mut rc = RECT {
                left: (rect.x * self.scale) as i32,
                top: (rect.y * self.scale) as i32,
                right: (rect.right() * self.scale) as i32,
                bottom: (rect.bottom() * self.scale) as i32,
            };
            let format =
                DT_SINGLELINE | DT_VCENTER | if align_center { DT_CENTER } else { DT_LEFT };
            let x0 = rc.left.clamp(0, self.width);
            let y0 = rc.top.clamp(0, self.height);
            let x1 = rc.right.clamp(0, self.width);
            let y1 = rc.bottom.clamp(0, self.height);
            self.scratch.clear();
            if x1 > x0 && y1 > y0 {
                self.scratch.reserve(((x1 - x0) * (y1 - y0)) as usize);
                for y in y0..y1 {
                    for x in x0..x1 {
                        self.scratch
                            .push(*self.pixels.add((y * self.width + x) as usize));
                    }
                }
            }
            DrawTextW(self.hdc, self.wide_scratch.as_ptr(), -1, &mut rc, format);
            if !self.scratch.is_empty() {
                let mut i = 0usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let slot = self.pixels.add((y * self.width + x) as usize);
                        let old = self.scratch[i];
                        i += 1;
                        let now = *slot;
                        if (now & 0x00FF_FFFF) != (old & 0x00FF_FFFF) {
                            *slot = (255 << 24) | (now & 0x00FF_FFFF);
                        } else {
                            *slot = old;
                        }
                    }
                }
            }
            SelectObject(self.hdc, old_font);
        }
    }

    /// Draw an icon/image into a logical rect. GPU records an
    /// Image command; CPU bilinear-blits premultiplied BGRA.
    fn draw_image(&mut self, image: &std::sync::Arc<zylunara_render::ImageData>, rect: Rect) {
        if let Some(scene) = self.scene.as_mut() {
            if let Some(layer) = scene.get_mut(self.active_layers - 1) {
                layer.cmds.push(DrawCmd::Image {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    image: std::sync::Arc::clone(image),
                });
            }
            return;
        }
        let rect = self.transform_rect(rect);
        let x0 = (rect.x * self.scale).round() as i32;
        let y0 = (rect.y * self.scale).round() as i32;
        let x1 = (rect.right() * self.scale).round() as i32;
        let y1 = (rect.bottom() * self.scale).round() as i32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (iw, ih) = (image.width as f32, image.height as f32);
        for y in y0..y1 {
            let v = ((y - y0) as f32 + 0.5) / (y1 - y0) as f32;
            let sy = (v * ih - 0.5).clamp(0.0, ih - 1.0);
            let sy0 = sy.floor() as usize;
            let sy1 = (sy0 + 1).min(image.height as usize - 1);
            let fy = sy - sy0 as f32;
            for x in x0..x1 {
                let u = ((x - x0) as f32 + 0.5) / (x1 - x0) as f32;
                let sx = (u * iw - 0.5).clamp(0.0, iw - 1.0);
                let sx0 = sx.floor() as usize;
                let sx1 = (sx0 + 1).min(image.width as usize - 1);
                let fx = sx - sx0 as f32;
                let sample = |px: usize, py: usize, ch: usize| -> f32 {
                    f32::from(image.bgra_premultiplied[(py * image.width as usize + px) * 4 + ch])
                };
                let mut out = [0u32; 4];
                for (ch, slot) in out.iter_mut().enumerate() {
                    let top = sample(sx0, sy0, ch) * (1.0 - fx) + sample(sx1, sy0, ch) * fx;
                    let bottom = sample(sx0, sy1, ch) * (1.0 - fx) + sample(sx1, sy1, ch) * fx;
                    *slot = (top * (1.0 - fy) + bottom * fy).round() as u32;
                }
                let premul = (out[3] << 24) | (out[2] << 16) | (out[1] << 8) | out[0];
                self.blend_pixel(x, y, premul);
            }
        }
    }

    fn present(&mut self, window: HWND, logical_x: f32, logical_y: f32) -> bool {
        self.present_alpha_slide(window, logical_x, logical_y, 255, 0.0)
    }

    /// Present at an anchor position with a slide offset. GPU:
    /// window stays at the anchor, slide is the root visual
    /// offset (no per-frame SetWindowPos, acrylic moves with the
    /// content). CPU: slide folds into the layered position —
    /// identical final geometry.
    fn present_alpha_slide(
        &mut self,
        window: HWND,
        logical_x: f32,
        logical_y: f32,
        alpha: u8,
        slide_y: f32,
    ) -> bool {
        if self.scene.is_some() {
            let rect = (
                (logical_x * self.scale).round() as i32,
                (logical_y * self.scale).round() as i32,
                (self.logical_width * self.scale).round() as i32,
                (self.logical_height * self.scale).round() as i32,
            );
            let unchanged = LAST_WINDOW_RECT
                .with(|cell| cell.borrow().get(&(window as isize)).copied() == Some(rect));
            if !unchanged {
                // SAFETY: our window; keep z-order/activation.
                unsafe {
                    SetWindowPos(
                        window,
                        ptr::null_mut(),
                        rect.0,
                        rect.1,
                        rect.2,
                        rect.3,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                LAST_WINDOW_RECT.with(|cell| {
                    cell.borrow_mut().insert(window as isize, rect);
                });
            }
            let (glass_scale, locale) = STATE.with(|cell| {
                let borrowed = cell.borrow();
                match borrowed.as_ref() {
                    Some(state) => {
                        // Bar glass thins hard
                        // (`BAR_GLASS_THIN_COEFF`, shared with the
                        // CPU canvas) so the backdrop shows;
                        // panels thin gently (0.35) for text
                        // legibility. The Dock never gets acrylic
                        // and its pill alpha is pre-thinned in
                        // draw_dock, so its coeff is 0 — thinning
                        // here too would double-apply. 0.20.0:
                        // thinning follows the blur preference,
                        // not verified acrylic state — when
                        // acrylic failed/inactive the tint still
                        // lightens, exactly like the CPU path.
                        // Reduce-transparency never thins.
                        let coeff = if window as isize == state.bar_hwnd {
                            BAR_GLASS_THIN_COEFF
                        } else if window as isize == state.dock_hwnd {
                            0.0
                        } else {
                            0.35
                        };
                        let glass = if state.settings.blur != BlurPreference::None
                            && !state.settings.reduce_transparency
                        {
                            1.0 - coeff * state.settings.blur_intensity.clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let locale = match state.settings.locale {
                            Locale::En => "en-US",
                            Locale::Id => "id-ID",
                        };
                        (glass, locale)
                    }
                    None => (1.0, "id-ID"),
                }
            });
            let scene = self.scene.take().unwrap_or_default();
            let active = self.active_layers.min(scene.len());
            let result = GPU.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                match borrowed.as_mut() {
                    // SAFETY: window is our live surface.
                    Some(renderer) => unsafe {
                        renderer.present_layers(
                            window as isize,
                            self.logical_width,
                            self.logical_height,
                            self.scale,
                            &scene[..active],
                            alpha as f32 / 255.0,
                            slide_y,
                            glass_scale,
                            locale,
                        )
                    },
                    None => Err(RenderError::Transient("renderer GPU hilang".to_string())),
                }
            });
            // Return the scene to the pool for the next frame.
            SCENE_POOL.with(|cell| *cell.borrow_mut() = scene);
            match result {
                Ok(()) => true,
                Err(error) => {
                    report_gpu_failure(window as isize, &error);
                    false
                }
            }
        } else {
            let pos = POINT {
                x: (logical_x * self.scale).round() as i32,
                y: ((logical_y + slide_y) * self.scale).round() as i32,
            };
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            // SAFETY: all pointers reference live locals / canvas.
            // Return is checked (audit H1): a failed layered
            // present means an invisible surface.
            let ok = unsafe {
                UpdateLayeredWindow(
                    window,
                    ptr::null_mut(),
                    &pos,
                    &size,
                    self.hdc,
                    &src,
                    0,
                    &blend,
                    ULW_ALPHA,
                )
            };
            if ok == 0 {
                eprintln!(
                    "Zylunara: UpdateLayeredWindow gagal (hwnd {}).",
                    window as isize
                );
            }
            ok != 0
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if let Some(scene) = self.scene.take() {
            // Present already returns the scene; this covers
            // early-return canvases that never presented.
            SCENE_POOL.with(|cell| {
                let mut pool = cell.borrow_mut();
                if pool.is_empty() {
                    *pool = scene;
                }
            });
            return;
        }
        if self.hdc.is_null() {
            return;
        }
        // Pool the DIB for reuse (bounded); overflow is released.
        let dib = PooledDib {
            hdc: self.hdc,
            bitmap: self.bitmap,
            old_bitmap: self.old_bitmap,
            pixels: self.pixels,
        };
        let pooled = DIB_POOL.with(|cell| {
            let mut pool = cell.borrow_mut();
            let sizes = pool.len();
            let entry = pool.entry((self.width, self.height)).or_default();
            if entry.len() < 2 && sizes < 16 {
                entry.push(dib);
                true
            } else {
                false
            }
        });
        if !pooled {
            // SAFETY: handles acquired in Canvas::new, released once.
            unsafe {
                SelectObject(self.hdc, self.old_bitmap);
                DeleteObject(self.bitmap);
                DeleteDC(self.hdc);
            }
        }
    }
}

fn make_font(size: f32, bold: bool, scale: f32) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: face buffer outlives the call; null checked by callers.
    unsafe {
        CreateFontW(
            -((size * scale).round() as i32),
            0,
            0,
            0,
            if bold {
                FW_BOLD as i32
            } else {
                FW_NORMAL as i32
            },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

/// Cached font keyed by rounded physical pixel size (what
/// CreateFontW actually uses), so animated glyph sizes cannot
/// grow the cache unboundedly. Fonts live for the process;
/// distinct pixel sizes in practice are a few dozen.
fn cached_font(size: f32, bold: bool, scale: f32) -> HFONT {
    let px = (size * scale).round().max(1.0) as u32;
    let key = (px, bold, 0u32);
    if let Some(font) = FONT_CACHE.with(|cell| cell.borrow().get(&key).copied()) {
        return font as HFONT;
    }
    let font = make_font(px as f32, bold, 1.0);
    if !font.is_null() {
        FONT_CACHE.with(|cell| {
            cell.borrow_mut().insert(key, font as isize);
        });
    }
    font
}

/// Measured logical width of `text` at the given font size. On
/// the GPU path this measures with DirectWrite (same metrics as
/// rendering, locale from settings — audit M6); CPU path uses
/// GDI with a cached font, matching GDI rendering.
fn measure_text(text: &str, size: f32, bold: bool, scale: f32) -> f32 {
    if gpu_active() {
        let locale = STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| match s.settings.locale {
                    Locale::En => "en-US",
                    Locale::Id => "id-ID",
                })
                .unwrap_or("id-ID")
        });
        let measured = GPU.with(|cell| {
            cell.borrow_mut()
                .as_mut()
                .and_then(|renderer| renderer.measure_text(text, size, bold, locale))
        });
        if let Some(width) = measured {
            return width;
        }
    }
    // SAFETY: DC/font handles checked; buffers outlive calls.
    unsafe {
        let dc = GetDC(ptr::null_mut());
        if dc.is_null() {
            return text.chars().count() as f32 * size * 0.55;
        }
        let font = cached_font(size, bold, scale);
        if font.is_null() {
            ReleaseDC(ptr::null_mut(), dc);
            return text.chars().count() as f32 * size * 0.55;
        }
        let old_font = SelectObject(dc, font);
        let wide_text = wide(text);
        let mut extent: SIZE = std::mem::zeroed();
        let ok = GetTextExtentPoint32W(
            dc,
            wide_text.as_ptr(),
            text.encode_utf16().count() as i32,
            &mut extent,
        );
        SelectObject(dc, old_font);
        ReleaseDC(ptr::null_mut(), dc);
        if ok != 0 {
            extent.cx as f32 / scale
        } else {
            text.chars().count() as f32 * size * 0.55
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing the surfaces from core decisions.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Real icons (Phase 10, upgraded 0.20.0): primary extraction is
// IShellItemImageFactory::GetImage at 256x256 (SIIGBF_ICONONLY |
// SIIGBF_BIGGERSIZEOK) on the .lnk/icon path itself — the same
// image Explorer shows, at jumbo size instead of a blurry 32px
// upscale. Fallback chain: SHDefExtractIconW at a DPI size
// bucket, then SHGetFileInfoW. HICON/HBITMAP -> premultiplied
// BGRA, bounded cache. Any failure falls back to the
// placeholder glyph tile — never a blank. Built-in tiles never
// reach extraction: they draw original vector tiles (draw_dock).
// ---------------------------------------------------------------------------

thread_local! {
    static ICON_CACHE: RefCell<HashMap<String, Option<std::sync::Arc<zylunara_render::ImageData>>>> =
        RefCell::new(HashMap::new());
    static ICON_CACHE_ORDER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

const ICON_CACHE_CAPACITY: usize = 256;

/// Icon for a file/exe/lnk path at a logical size + DPI scale.
fn icon_for_path(
    path: &str,
    logical_size: f32,
    scale: f32,
) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    if path.is_empty() || (path.contains(':') && !path.contains(":\\")) {
        return None; // URI: caller maps to a real exe path
    }
    let bucket = zylunara_core::icons::icon_bucket(logical_size, scale);
    let key = zylunara_core::icons::icon_cache_key(path, bucket);
    if let Some(cached) = ICON_CACHE.with(|cell| cell.borrow().get(&key).cloned()) {
        return cached;
    }
    let extracted = extract_icon(path, bucket);
    ICON_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        ICON_CACHE_ORDER.with(|order_cell| {
            let mut order = order_cell.borrow_mut();
            let keys: Vec<&str> = order.iter().map(|k| k.as_str()).collect();
            for evict in zylunara_core::icons::eviction_plan(&keys, ICON_CACHE_CAPACITY, &key) {
                cache.remove(evict);
            }
            order.retain(|k| cache.contains_key(k));
            order.push(key.clone());
        });
        cache.insert(key, extracted.clone());
    });
    extracted
}

fn extract_icon(path: &str, bucket: u32) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    // Primary (0.20.0): shell item image at 256x256. The bucket
    // only keys the cache/fallback size; the 256px source
    // downscales crisply at every Dock size and magnification.
    if let Some(image) = shell_item_image(path, bucket) {
        return Some(image);
    }
    let wide_path = wide(path);
    let is_lnk = path.to_ascii_lowercase().ends_with(".lnk");
    // .lnk: SHGetFileInfo resolves the target icon; direct files:
    // SHDefExtractIcon at the requested bucket size first.
    let attempts: [bool; 2] = if is_lnk { [false, true] } else { [true, false] };
    for use_def_extract in attempts {
        // SAFETY: buffers outlive calls; icon handles destroyed.
        let icon: HICON = unsafe {
            if use_def_extract {
                let mut large: HICON = ptr::null_mut();
                let hr = SHDefExtractIconW(
                    wide_path.as_ptr(),
                    0,
                    0,
                    &mut large,
                    ptr::null_mut(),
                    bucket,
                );
                if hr < 0 {
                    ptr::null_mut()
                } else {
                    large
                }
            } else {
                let mut info: SHFILEINFOW = std::mem::zeroed();
                let flags = SHGFI_ICON | SHGFI_LARGEICON;
                let result = SHGetFileInfoW(
                    wide_path.as_ptr(),
                    0,
                    &mut info,
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    flags,
                );
                if result == 0 || info.hIcon.is_null() {
                    // Extension-based fallback for missing files.
                    let mut info2: SHFILEINFOW = std::mem::zeroed();
                    let result2 = SHGetFileInfoW(
                        wide_path.as_ptr(),
                        0x80, // FILE_ATTRIBUTE_NORMAL
                        &mut info2,
                        std::mem::size_of::<SHFILEINFOW>() as u32,
                        flags | SHGFI_USEFILEATTRIBUTES,
                    );
                    if result2 == 0 {
                        ptr::null_mut()
                    } else {
                        info2.hIcon
                    }
                } else {
                    info.hIcon
                }
            }
        };
        if icon.is_null() {
            continue;
        }
        let image = hicon_to_image(icon);
        // SAFETY: icon from shell extraction, destroyed once.
        unsafe { DestroyIcon(icon) };
        if image.is_some() {
            return image;
        }
    }
    None
}

/// IID_IShellItemImageFactory (ShObjIdl_core.h).
const IID_ISHELL_ITEM_IMAGE_FACTORY: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0xbcc1_8b79,
    data2: 0xba16,
    data3: 0x442f,
    data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
};

/// IShellItemImageFactory vtable (IUnknown + GetImage), manual
/// pattern mirroring zylunara-files' thumbnail extraction: the
/// host stays on windows-sys, no COM types cross into core.
#[repr(C)]
struct ShellImageFactoryVtbl {
    _query_interface: unsafe extern "system" fn(
        *mut c_void,
        *const windows_sys::core::GUID,
        *mut *mut c_void,
    ) -> i32,
    _add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> i32,
}

/// Initialize COM (apartment-threaded) on the UI thread exactly
/// once, for shell item creation. Never uninitialized: the
/// apartment must outlive every COM object the shell holds
/// (DirectComposition included), and the UI thread lives as long
/// as the process. A changed-mode result means an apartment
/// already exists; shell calls proceed on it either way.
fn ensure_ui_com() {
    thread_local! {
        static COM_READY: RefCell<bool> = const { RefCell::new(false) };
    }
    COM_READY.with(|cell| {
        if !*cell.borrow() {
            // SAFETY: plain apartment init on this thread;
            // result intentionally ignored (see doc comment).
            unsafe {
                CoInitializeEx(ptr::null(), 0x2); // COINIT_APARTMENTTHREADED
            }
            *cell.borrow_mut() = true;
        }
    });
}

/// Shell item image for a path (.lnk, .exe, ...): the icon
/// Explorer itself would show, requested at 256x256 with
/// SIIGBF_ICONONLY (never a thumbnail) | SIIGBF_BIGGERSIZEOK
/// (upscale a smaller source rather than fail).
fn shell_item_image(path: &str, bucket: u32) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    ensure_ui_com();
    let wide_path = wide(path);
    let iid = IID_ISHELL_ITEM_IMAGE_FACTORY;
    let mut factory: *mut c_void = ptr::null_mut();
    // SAFETY: wide_path and the IID outlive the call; factory is
    // only used after a success HRESULT and a non-null check.
    let hr = unsafe {
        SHCreateItemFromParsingName(wide_path.as_ptr(), ptr::null_mut(), &iid, &mut factory)
    };
    if hr < 0 || factory.is_null() {
        return None;
    }
    // SAFETY: factory is an IShellItemImageFactory COM object;
    // its first word is the vtable documented for that
    // interface. Released exactly once on every path below.
    let (image_hr, bitmap) = unsafe {
        let vtbl = *(factory as *const *const ShellImageFactoryVtbl);
        let mut bitmap: HBITMAP = ptr::null_mut();
        let image_hr = ((*vtbl).get_image)(
            factory,
            // Bucket-sized (<=128), not always 256: the cache
            // holds one bitmap per path+bucket and 256px copies
            // cost 256KB each (audit M3).
            SIZE {
                cx: bucket.clamp(16, 128) as i32,
                cy: bucket.clamp(16, 128) as i32,
            },
            SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            &mut bitmap,
        );
        ((*vtbl).release)(factory);
        (image_hr, bitmap)
    };
    if image_hr < 0 || bitmap.is_null() {
        if !bitmap.is_null() {
            // SAFETY: ownership transferred even on failure.
            unsafe {
                DeleteObject(bitmap);
            }
        }
        return None;
    }
    let image = convert_hbitmap(bitmap);
    // SAFETY: GetImage transferred ownership of the bitmap to us.
    unsafe {
        DeleteObject(bitmap);
    }
    image
}

/// HBITMAP (from GetImage) -> premultiplied BGRA ImageData.
/// Adapted from zylunara-files' convert_hbitmap: GetDIBits into
/// a 32bpp top-down buffer, then alpha normalization (no alpha
/// channel = opaque; straight alpha = premultiply; already
/// premultiplied = untouched).
fn convert_hbitmap(bitmap: HBITMAP) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    // SAFETY: bitmap is a shell-transferred HBITMAP checked by
    // the caller; every GDI handle acquired here is released
    // before return.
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
        // Alpha normalization: shell bitmaps may arrive
        // premultiplied, straight, or with a zero alpha channel.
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
                let alpha = u32::from(px[3]);
                px[0] = ((u32::from(px[0]) * alpha) / 255) as u8;
                px[1] = ((u32::from(px[1]) * alpha) / 255) as u8;
                px[2] = ((u32::from(px[2]) * alpha) / 255) as u8;
            }
        }
        zylunara_render::ImageData::new(width as u32, height as u32, pixels)
    }
}

fn hicon_to_image(icon: HICON) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    // SAFETY: ICONINFO bitmaps are ours to delete after copying.
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        let result = (|| {
            if info.hbmColor.is_null() {
                return None;
            }
            let mut bitmap: BITMAP = std::mem::zeroed();
            if GetObjectW(
                info.hbmColor,
                std::mem::size_of::<BITMAP>() as i32,
                &mut bitmap as *mut BITMAP as *mut c_void,
            ) == 0
            {
                return None;
            }
            let width = bitmap.bmWidth;
            let height = bitmap.bmHeight;
            if width <= 0 || height <= 0 || width > 512 || height > 512 {
                return None;
            }
            let read_dib = |hbm: HBITMAP| -> Option<Vec<u8>> {
                let dc = GetDC(ptr::null_mut());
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
                let mut pixels = vec![0u8; (width * height * 4) as usize];
                let lines = GetDIBits(
                    dc,
                    hbm,
                    0,
                    height as u32,
                    pixels.as_mut_ptr() as *mut c_void,
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                ReleaseDC(ptr::null_mut(), dc);
                if lines == 0 {
                    None
                } else {
                    Some(pixels)
                }
            };
            let mut pixels = read_dib(info.hbmColor)?;
            // Icons without an alpha channel: derive alpha from
            // the mask (white = transparent), then premultiply.
            let has_alpha = pixels.iter().skip(3).step_by(4).any(|a| *a != 0);
            if !has_alpha {
                let mask = if info.hbmMask.is_null() {
                    None
                } else {
                    read_dib(info.hbmMask)
                };
                for (i, px) in pixels.chunks_exact_mut(4).enumerate() {
                    let transparent = mask.as_ref().map(|m| m[i * 4] > 127).unwrap_or(false);
                    px[3] = if transparent { 0 } else { 255 };
                }
            }
            // Premultiply BGRA for DComp/DIB compositing.
            for px in pixels.chunks_exact_mut(4) {
                let a = u32::from(px[3]);
                px[0] = ((u32::from(px[0]) * a) / 255) as u8;
                px[1] = ((u32::from(px[1]) * a) / 255) as u8;
                px[2] = ((u32::from(px[2]) * a) / 255) as u8;
            }
            zylunara_render::ImageData::new(width as u32, height as u32, pixels)
        })();
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_null() {
            DeleteObject(info.hbmMask);
        }
        result
    }
}

/// Process basenames shared by unrelated apps (mirrors core
/// `launch::GENERIC_PROCESS_NAMES`): a shortcut targeting one of
/// these (Discord/Slack `Update.exe`, a launcher, a shell host)
/// must take its icon from the .lnk itself, never from the
/// generic host exe.
const GENERIC_ICON_TARGETS: &[&str] = &[
    "update.exe",
    "setup.exe",
    "install.exe",
    "installer.exe",
    "launcher.exe",
    "rundll32.exe",
    "explorer.exe",
    "applicationframehost.exe",
    "dllhost.exe",
    "svchost.exe",
];

/// Dock tile icon for a real (non-built-in) app: extracted icon
/// when available. Normally the resolved target exe wins over
/// the .lnk (sharper, correct icon); when the target basename
/// is generic, the .lnk/icon path wins instead (0.20.0).
/// Built-ins never reach here — they draw vector tiles.
fn dock_icon(
    entry: &DockEntry,
    logical_size: f32,
    scale: f32,
) -> Option<std::sync::Arc<zylunara_render::ImageData>> {
    let generic_target = entry.target_path.as_deref().is_some_and(|target| {
        let base = target
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(target)
            .to_ascii_lowercase();
        GENERIC_ICON_TARGETS.contains(&base.as_str())
    });
    let mut candidates: Vec<&str> = Vec::new();
    if generic_target {
        if let Some(icon) = &entry.icon_path {
            candidates.push(icon);
        }
        if let Some(target) = &entry.target_path {
            candidates.push(target);
        }
    } else {
        if let Some(target) = &entry.target_path {
            candidates.push(target);
        }
        if let Some(icon) = &entry.icon_path {
            candidates.push(icon);
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for path in candidates {
        if path.is_empty() || seen.contains(&path) {
            continue;
        }
        seen.push(path);
        if let Some(icon) = icon_for_path(path, logical_size, scale) {
            return Some(icon);
        }
    }
    None
}

/// The four built-in tiles draw original vector artwork
/// (0.20.0) instead of extracted system icons, so Berkas /
/// Catatan / Kalkulator / Pengaturan look like one family and
/// never borrow Explorer/Notepad/Settings branding.
fn is_builtin_tile(id: &str) -> bool {
    matches!(
        id,
        "app.explorer" | "app.notepad" | "app.calculator" | "app.settings"
    )
}

/// Draw a built-in tile in tile-layer local coordinates: the
/// tile rect is `(pad, pad, raster, raster)`. Squircle
/// `tile_color` background + simple white shapes, all sized as
/// fractions of `raster` so magnification stays crisp.
fn draw_builtin_tile(canvas: &mut Canvas, entry: &DockEntry, pad: f32, raster: f32) {
    let white = Color::rgba(255, 255, 255, 255);
    canvas.fill_rounded(
        Rect::new(pad, pad, raster, raster),
        raster * 0.24,
        entry.tile_color,
    );
    // Shape helper: fractions of the tile, origin at tile corner.
    let shape = |canvas: &mut Canvas, fx: f32, fy: f32, fw: f32, fh: f32, fr: f32, color: Color| {
        canvas.fill_rounded(
            Rect::new(
                pad + fx * raster,
                pad + fy * raster,
                fw * raster,
                fh * raster,
            ),
            fr * raster,
            color,
        );
    };
    match entry.id.as_str() {
        // Berkas: folder tab + body.
        "app.explorer" => {
            shape(canvas, 0.18, 0.27, 0.32, 0.12, 0.04, white);
            shape(canvas, 0.16, 0.36, 0.68, 0.38, 0.07, white);
        }
        // Catatan: notebook page + ruled lines in tile color.
        "app.notepad" => {
            shape(canvas, 0.28, 0.17, 0.44, 0.66, 0.06, white);
            for line_y in [0.34, 0.48, 0.62] {
                shape(canvas, 0.37, line_y, 0.26, 0.045, 0.02, entry.tile_color);
            }
        }
        // Kalkulator: display + 3x3 button dots.
        "app.calculator" => {
            shape(canvas, 0.24, 0.19, 0.52, 0.17, 0.05, white);
            for row in 0..3 {
                for col in 0..3 {
                    shape(
                        canvas,
                        0.24 + col as f32 * 0.205,
                        0.47 + row as f32 * 0.145,
                        0.11,
                        0.09,
                        0.035,
                        white,
                    );
                }
            }
        }
        // Pengaturan: gear ring + N/S/E/W teeth + center hole.
        "app.settings" => {
            shape(canvas, 0.44, 0.13, 0.12, 0.17, 0.04, white);
            shape(canvas, 0.44, 0.70, 0.12, 0.17, 0.04, white);
            shape(canvas, 0.13, 0.44, 0.17, 0.12, 0.04, white);
            shape(canvas, 0.70, 0.44, 0.17, 0.12, 0.04, white);
            shape(canvas, 0.26, 0.26, 0.48, 0.48, 0.24, white);
            shape(canvas, 0.41, 0.41, 0.18, 0.18, 0.09, entry.tile_color);
        }
        _ => {}
    }
}

const MENU_KEYS: [&str; 5] = [
    "menu.file",
    "menu.edit",
    "menu.view",
    "menu.window",
    "menu.help",
];

struct BarLayoutCache {
    locale: Locale,
    scale_bits: u32,
    width_bits: u32,
    clock_text: String,
    layout: TopBarLayout,
    menus: Vec<String>,
}

thread_local! {
    static BAR_LAYOUT_CACHE: RefCell<Option<BarLayoutCache>> = const { RefCell::new(None) };
}

/// Bar layout + menu labels, cached: measuring text creates a font
/// and a DC per label, which must not happen on every mouse-move.
/// The cache key covers everything the layout depends on.
fn bar_layout(state: &AppState) -> (TopBarLayout, Vec<String>) {
    let locale = state.settings.locale;
    let cached = BAR_LAYOUT_CACHE.with(|cell| {
        let borrowed = cell.borrow();
        match borrowed.as_ref() {
            Some(cache)
                if cache.locale == locale
                    && cache.scale_bits == state.scale.to_bits()
                    && cache.width_bits == state.bar_rect.width.to_bits()
                    && cache.clock_text == state.clock_text =>
            {
                Some((cache.layout.clone(), cache.menus.clone()))
            }
            _ => None,
        }
    });
    if let Some(hit) = cached {
        return hit;
    }
    let app_name = i18n::t(locale, "shell.name").into_owned();
    let menus: Vec<String> = MENU_KEYS
        .iter()
        .map(|key| i18n::t(locale, key).into_owned())
        .collect();
    let app_width = measure_text(&app_name, 13.0, true, state.scale);
    let menu_widths: Vec<f32> = menus
        .iter()
        .map(|m| measure_text(m, 13.0, false, state.scale))
        .collect();
    // Cari/Kontrol labels are measured too (0.20.0): their zones
    // size to the actual text instead of a fixed width that
    // clipped or over-padded depending on locale.
    let search_width = measure_text(
        &i18n::t(locale, "shell.search.button"),
        13.0,
        false,
        state.scale,
    );
    let control_width = measure_text(
        &i18n::t(locale, "shell.control.button"),
        13.0,
        false,
        state.scale,
    );
    let clock_width = measure_text(&state.clock_text, 13.0, false, state.scale);
    let layout = TopBarLayout::layout(
        state.bar_rect.width,
        app_width,
        &menu_widths,
        search_width,
        control_width,
        clock_width,
    );
    BAR_LAYOUT_CACHE.with(|cell| {
        *cell.borrow_mut() = Some(BarLayoutCache {
            locale,
            scale_bits: state.scale.to_bits(),
            width_bits: state.bar_rect.width.to_bits(),
            clock_text: state.clock_text.clone(),
            layout: layout.clone(),
            menus: menus.clone(),
        });
    });
    (layout, menus)
}

fn draw_bar() -> bool {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        let Some(state) = borrowed.as_ref() else {
            return true;
        };
        if !state.settings.menu_bar_visible {
            return true;
        }
        let tokens = state.tokens;
        let width = state.bar_rect.width;
        let Some(mut canvas) = Canvas::new(width, BAR_HEIGHT, state.scale) else {
            return false;
        };
        canvas.set_glass_thin_coeff(BAR_GLASS_THIN_COEFF);
        canvas.fill_rounded_glass(
            Rect::new(0.0, 0.0, width, BAR_HEIGHT),
            0.0,
            tokens.glass_fill,
        );
        canvas.fill_rect(Rect::new(0.0, BAR_HEIGHT - 1.0, width, 1.0), tokens.border);

        let (layout, menus) = bar_layout(state);
        let locale = state.settings.locale;
        // The menu whose dropdown is open stays highlighted.
        let open_zone = match state.panel.as_ref().map(|p| p.kind) {
            Some(PanelKind::BarMenu(0)) => Some(BarZoneKind::AppName),
            Some(PanelKind::BarMenu(i)) => Some(BarZoneKind::Menu(i - 1)),
            _ => None,
        };
        for zone in &layout.zones {
            let highlighted = state.bar_hover == Some(zone.kind) || open_zone == Some(zone.kind);
            if highlighted
                && matches!(
                    zone.kind,
                    BarZoneKind::AppName
                        | BarZoneKind::Menu(_)
                        | BarZoneKind::Search
                        | BarZoneKind::Control
                        | BarZoneKind::Clock
                )
            {
                canvas.fill_rounded(
                    Rect::new(zone.rect.x - 4.0, 4.0, zone.rect.width + 8.0, 22.0),
                    6.0,
                    tokens.foreground.with_alpha(0.10),
                );
            }
            match zone.kind {
                BarZoneKind::AppName => canvas.draw_text(
                    &i18n::t(locale, "shell.name"),
                    zone.rect,
                    13.0,
                    true,
                    tokens.foreground,
                    false,
                ),
                BarZoneKind::Menu(i) => {
                    if let Some(label) = menus.get(i) {
                        canvas.draw_text(label, zone.rect, 13.0, false, tokens.foreground, false);
                    }
                }
                BarZoneKind::Search => canvas.draw_text(
                    &i18n::t(locale, "shell.search.button"),
                    zone.rect,
                    13.0,
                    false,
                    tokens.foreground,
                    true,
                ),
                BarZoneKind::Control => {
                    canvas.draw_text(
                        &i18n::t(locale, "shell.control.button"),
                        zone.rect,
                        13.0,
                        false,
                        tokens.foreground,
                        true,
                    );
                    // Unread badge (suppressed in quiet mode by core).
                    let badge = state.notifications.badge_count();
                    if badge > 0 {
                        let label = if badge > 99 {
                            "99+".to_string()
                        } else {
                            badge.to_string()
                        };
                        let badge_rect = Rect::new(zone.rect.right() - 18.0, 2.0, 16.0, 13.0);
                        canvas.fill_rounded(badge_rect, 6.0, Color::rgba(220, 60, 60, 255));
                        canvas.draw_text(
                            &label,
                            badge_rect,
                            9.0,
                            true,
                            Color::rgba(255, 255, 255, 255),
                            true,
                        );
                    }
                }
                BarZoneKind::Clock => canvas.draw_text(
                    &state.clock_text.clone(),
                    zone.rect,
                    13.0,
                    false,
                    tokens.foreground,
                    false,
                ),
            }
        }
        canvas.present(hwnd(state.bar_hwnd), state.bar_rect.x, state.bar_rect.y)
    })
}

/// Dock slots as currently displayed (animated magnification), used
/// for both drawing and hit-testing so clicks match what is seen.
fn current_dock_slots(state: &AppState) -> Vec<zylunara_core::dock::DockSlot> {
    let count = state.dock_items.len();
    if state.settings.dock_magnification {
        state.dock_metrics.slots_animated(
            count,
            Some(state.dock_cursor_spring.value),
            state.dock_strength_spring.value,
        )
    } else {
        state.dock_metrics.slots_animated(count, None, 0.0)
    }
}

fn draw_dock() -> bool {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        let Some(state) = borrowed.as_ref() else {
            return true;
        };
        let metrics = state.dock_metrics;
        let tokens = state.tokens;
        let position = state.settings.dock_position;
        let (window_w, window_h) = metrics.window_size(position);
        let Some(mut canvas) = Canvas::new(window_w, window_h, state.scale) else {
            return false;
        };
        // The Dock never gets acrylic (either renderer), so the
        // pill alpha is thinned here, once, identically for GPU
        // and CPU: dock_fill alpha * (1 - 0.45 * blur_intensity)
        // — ~151 -> ~103 at the defaults. CPU glass thinning is
        // disabled for this canvas (coeff 0) so it cannot
        // double-apply. Backdrop `None` or reduce-transparency
        // keeps the full alpha on both paths.
        canvas.set_glass_thin_coeff(0.0);
        let dock_fill =
            if !state.settings.reduce_transparency && state.settings.blur != BlurPreference::None {
                let scale = 1.0 - 0.45 * state.settings.blur_intensity.clamp(0.0, 1.0);
                Color::rgba(
                    tokens.dock_fill.r,
                    tokens.dock_fill.g,
                    tokens.dock_fill.b,
                    (tokens.dock_fill.a as f32 * scale)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                )
            } else {
                tokens.dock_fill
            };
        // Slots first (0.20.0): the pill hugs the laid-out row
        // (`pill_rect_for_slots`), so its geometry depends on the
        // current magnification, not the worst-case window.
        // Transform-only magnification: tile content is recorded
        // once at max size (downscale-only, crisp at full
        // magnification); per frame only layer offset/scale
        // change. Indicator/badge/tooltip are unscaled layers.
        // The CPU path applies the same transforms at record
        // time, so geometry is identical on both paths.
        let mut slots = DOCK_SLOTS.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
        if state.settings.dock_magnification {
            metrics.slots_animated_into(
                state.dock_items.len(),
                Some(state.dock_cursor_spring.value),
                state.dock_strength_spring.value,
                &mut slots,
            );
        } else {
            metrics.slots_animated_into(state.dock_items.len(), None, 0.0, &mut slots);
        }
        // Icon-only pill: the window also carries a transparent
        // tooltip strip; only the pill is glass. Fill first, then
        // the border as a 1px stroke inset by 0.5px on top
        // (0.20.0 — border-under-fill read as a gray band), plus
        // a 1px top inner highlight. Fill alpha > 0 across the
        // pill, so on the CPU layered path the 4px auto-hide
        // reveal strip still receives the mouse (per-pixel alpha
        // hit-testing).
        let pill = metrics.pill_rect_for_slots(&slots, position);
        canvas.fill_rounded_glass(pill, 18.0, dock_fill);
        canvas.stroke_rounded(
            Rect::new(
                pill.x + 0.5,
                pill.y + 0.5,
                pill.width - 1.0,
                pill.height - 1.0,
            ),
            17.5,
            tokens.dock_border,
            1.0,
        );
        let highlight_alpha = if tokens.appearance == Appearance::Dark {
            36
        } else {
            80
        };
        if pill.width > 36.0 {
            canvas.fill_rect(
                Rect::new(pill.x + 18.0, pill.y + 1.0, pill.width - 36.0, 1.0),
                Color::rgba(255, 255, 255, highlight_alpha),
            );
        }
        // Separator after the first tile.
        if let Some(separator) = metrics.separator_rect(&slots, position) {
            canvas.fill_rounded(
                separator,
                separator.width.min(separator.height) / 2.0,
                Color::rgba(
                    tokens.foreground.r,
                    tokens.foreground.g,
                    tokens.foreground.b,
                    88,
                ),
            );
        }
        let raster = metrics.max_size;
        let pad = 2.0;
        for (slot, entry) in slots.iter().zip(state.dock_items.iter()) {
            let tile = metrics.tile_rect_position(slot, position);
            let scale = slot.size / raster;
            canvas.begin_layer(
                raster + pad * 2.0,
                raster + pad * 2.0,
                tile.x - pad * scale,
                tile.y - pad * scale,
                scale,
            );
            if is_builtin_tile(&entry.id) {
                // Built-ins: original vector tile, never an
                // extracted system icon.
                draw_builtin_tile(&mut canvas, entry, pad, raster);
                continue;
            }
            match dock_icon(entry, raster, state.scale) {
                // Real icon with an 8%-per-side optical inset
                // (0.20.0: extracted icons carry their own
                // padding inconsistently; 2% read oversized
                // next to the built-in tiles), no tile color
                // behind it.
                Some(icon) => {
                    let inset = raster * 0.08;
                    canvas.draw_image(
                        &icon,
                        Rect::new(
                            pad + inset,
                            pad + inset,
                            raster - inset * 2.0,
                            raster - inset * 2.0,
                        ),
                    );
                }
                // Fallback only: colored tile + glyph.
                None => {
                    canvas.fill_rounded(
                        Rect::new(pad, pad, raster, raster),
                        raster * 0.24,
                        entry.tile_color,
                    );
                    let glyph_color = if entry.tile_color.luminance() > 0.45 {
                        Color::rgba(24, 24, 28, 255)
                    } else {
                        Color::rgba(255, 255, 255, 255)
                    };
                    canvas.draw_text(
                        &entry.glyph,
                        Rect::new(pad, pad, raster, raster),
                        raster * 0.36,
                        true,
                        glyph_color,
                        true,
                    );
                }
            }
        }
        // Running dots under/beside each tile (unscaled layer so
        // the 5px dot never magnifies).
        for (index, slot) in slots.iter().enumerate() {
            if !state.running.get(index).copied().unwrap_or(false) {
                continue;
            }
            // indicator_offset is the dot's top-left corner.
            let (dot_x, dot_y) = metrics.indicator_offset(slot, position);
            canvas.begin_layer(5.0, 5.0, dot_x, dot_y, 1.0);
            canvas.fill_rounded(
                Rect::new(0.0, 0.0, 5.0, 5.0),
                2.5,
                Color::rgba(
                    tokens.foreground.r,
                    tokens.foreground.g,
                    tokens.foreground.b,
                    220,
                ),
            );
        }
        // Files badge: unscaled layer over the Berkas tile's
        // corner, wherever it sits in the Dock.
        if state.files_badge > 0 {
            if let Some(index) = state
                .dock_items
                .iter()
                .position(|entry| entry.id == "app.explorer")
            {
                if let Some(slot) = slots.get(index) {
                    let tile = metrics.tile_rect_position(slot, position);
                    canvas.begin_layer(
                        18.0 + pad * 2.0,
                        18.0 + pad * 2.0,
                        tile.right() - 9.0 - pad,
                        tile.y - 5.0 - pad,
                        1.0,
                    );
                    canvas.fill_rounded(
                        Rect::new(pad, pad, 18.0, 18.0),
                        9.0,
                        Color::rgba(220, 60, 60, 255),
                    );
                    let text = if state.files_badge > 9 {
                        "9+".to_string()
                    } else {
                        state.files_badge.to_string()
                    };
                    canvas.draw_text(
                        &text,
                        Rect::new(pad, pad, 18.0, 18.0),
                        10.0,
                        true,
                        Color::rgba(255, 255, 255, 255),
                        true,
                    );
                }
            }
        }
        // Hover tooltip last (above everything), always the dark
        // pill from the mockup in both themes. Suppressed while
        // any panel/menu/search/control is open.
        let panel_open =
            state.panel.is_some() || state.search.is_some() || state.control_ui.is_some();
        if !panel_open {
            if let Some(index) = state.dock_hover_index {
                if let (Some(slot), Some(entry)) = (slots.get(index), state.dock_items.get(index)) {
                    let text_width = measure_text(&entry.title, 12.0, false, state.scale);
                    let rect = metrics.tooltip_rect(slot, position, text_width);
                    canvas.begin_layer(rect.width, rect.height, rect.x, rect.y, 1.0);
                    canvas.fill_rounded(
                        Rect::new(0.0, 0.0, rect.width, rect.height),
                        6.0,
                        Color::rgba(255, 255, 255, 40),
                    );
                    canvas.fill_rounded(
                        Rect::new(1.0, 1.0, rect.width - 2.0, rect.height - 2.0),
                        5.0,
                        Color::rgba(24, 24, 28, 235),
                    );
                    canvas.draw_text(
                        &entry.title,
                        Rect::new(0.0, 0.0, rect.width, rect.height),
                        12.0,
                        false,
                        Color::rgba(255, 255, 255, 255),
                        true,
                    );
                }
            }
        }
        DOCK_SLOTS.with(|cell| *cell.borrow_mut() = slots);

        let placed = dock_placement_position(state.work_area, &metrics, position, 8.0);
        // Slide by pill thickness (+ margin), not the whole
        // window: the tooltip strip must not count, or the pill
        // would vanish entirely instead of leaving its 4px
        // reveal strip inside the work-area edge.
        let (hide_x, hide_y) = if state.settings.dock_auto_hide {
            auto_hide_offset(
                position,
                metrics.pill_thickness,
                8.0,
                state.dock_hide_progress,
            )
        } else {
            (0.0, 0.0)
        };
        canvas.present(hwnd(state.dock_hwnd), placed.x + hide_x, placed.y + hide_y)
    })
}

/// Redraw the Dock only when a tooltip is (or was) showing, so
/// opening/closing a panel/search/control hides/restores it
/// without extra presents at idle.
fn redraw_dock_for_tooltip() {
    let hovered = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| state.dock_hover_index.is_some())
            .unwrap_or(false)
    });
    if hovered {
        let _ = draw_dock();
    }
}

fn draw_panel() -> bool {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        let Some(state) = borrowed.as_ref() else {
            return true;
        };
        let Some(panel) = state.panel.as_ref() else {
            return true;
        };
        let tokens = state.tokens;
        let rect = panel.layout.rect;
        let Some(mut canvas) = Canvas::new(rect.width, rect.height, state.scale) else {
            return false;
        };
        canvas.glass_panel(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            tokens.corner_radius,
            tokens,
        );
        for (index, (item, item_rect)) in panel
            .menu
            .items
            .iter()
            .zip(panel.layout.item_rects.iter())
            .enumerate()
        {
            if item.is_separator() {
                canvas.fill_rect(
                    Rect::new(
                        item_rect.x + 8.0,
                        item_rect.y + item_rect.height / 2.0,
                        item_rect.width - 16.0,
                        1.0,
                    ),
                    tokens.border,
                );
                continue;
            }
            if panel.hover == Some(index) && item.enabled {
                canvas.fill_rounded(*item_rect, 6.0, tokens.accent.with_alpha(0.35));
            }
            let is_about_title = panel.kind == PanelKind::About && index == 0;
            let color = if is_about_title || item.enabled {
                tokens.foreground
            } else {
                tokens.foreground_secondary
            };
            canvas.draw_text(
                &item.label,
                Rect::new(
                    item_rect.x + 12.0,
                    item_rect.y,
                    item_rect.width - 24.0,
                    item_rect.height,
                ),
                if is_about_title { 15.0 } else { 13.0 },
                is_about_title,
                color,
                false,
            );
            if let Some(shortcut) = item.shortcut.as_ref() {
                let shortcut_width = measure_text(shortcut, 12.0, false, state.scale);
                canvas.draw_text(
                    shortcut,
                    Rect::new(
                        item_rect.right() - shortcut_width - 12.0,
                        item_rect.y,
                        shortcut_width,
                        item_rect.height,
                    ),
                    12.0,
                    false,
                    tokens.foreground_secondary,
                    false,
                );
            }
        }
        // Fade + slight slide toward the anchor, ease-out.
        let eased = ease_out_cubic(panel.progress);
        let slide = (1.0 - eased) * 6.0;
        let offset_y = if panel.open_up { slide } else { -slide };
        let alpha = (eased * 255.0).round().clamp(0.0, 255.0) as u8;
        canvas.present_alpha_slide(hwnd(state.panel_hwnd), rect.x, rect.y, alpha, offset_y)
    })
}

// ---------------------------------------------------------------------------
// AppBar registration: reserve the top edge so maximized windows stop
// below the bar. Failure is non-fatal: the bar still floats on top,
// it just does not reserve space (Phase 2a behavior).
// ---------------------------------------------------------------------------

fn appbar_data(bar: HWND) -> APPBARDATA {
    // SAFETY: APPBARDATA is plain data; zeroed is a valid start.
    let mut data: APPBARDATA = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    data.hWnd = bar;
    data.uCallbackMessage = APPBAR_CALLBACK;
    data.uEdge = ABE_TOP;
    data
}

fn appbar_register(bar: HWND) -> bool {
    let mut data = appbar_data(bar);
    // SAFETY: data is fully initialized for ABM_NEW.
    let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut data) } != 0;
    if !ok {
        eprintln!("Zylunara: registrasi AppBar gagal, bar melayang tanpa reservasi ruang");
    }
    ok
}

fn appbar_unregister(bar: HWND) {
    let mut data = appbar_data(bar);
    // SAFETY: data identifies our registered AppBar window.
    unsafe {
        SHAppBarMessage(ABM_REMOVE, &mut data);
    }
}

/// Negotiate the bar rectangle with the shell (ABM_QUERYPOS then
/// ABM_SETPOS) and return the approved logical rectangle.
fn appbar_set_pos(bar: HWND, screen: Rect, scale: f32) -> Rect {
    let proposed = proposed_appbar_rect(screen, ScreenEdge::Top, BAR_HEIGHT);
    let mut data = appbar_data(bar);
    data.rc = RECT {
        left: (proposed.x * scale).round() as i32,
        top: (proposed.y * scale).round() as i32,
        right: (proposed.right() * scale).round() as i32,
        bottom: (proposed.bottom() * scale).round() as i32,
    };
    // SAFETY: data.rc holds the proposed physical rectangle; the shell
    // adjusts it in place for both calls.
    unsafe {
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        // Keep our thickness, anchor to the approved top.
        data.rc.bottom = data.rc.top + (BAR_HEIGHT * scale).round() as i32;
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
    let approved = Rect::new(
        data.rc.left as f32 / scale,
        data.rc.top as f32 / scale,
        (data.rc.right - data.rc.left) as f32 / scale,
        (data.rc.bottom - data.rc.top) as f32 / scale,
    );
    approved_bar_rect(screen, ScreenEdge::Top, BAR_HEIGHT, approved)
}

// ---------------------------------------------------------------------------
// Panels (dropdown menus / context menu / About)
// ---------------------------------------------------------------------------

fn panel_menu(state: &AppState, kind: PanelKind) -> Menu {
    let locale = state.settings.locale;
    match kind {
        PanelKind::BarMenu(index) => {
            // Phase 4: while Files owns the foreground window, the
            // File/Edit/View/Window menus are Files' registered
            // groups (split by separators). Zylunara (0) and Help
            // (5) stay the shell's. Any IPC failure simply leaves
            // the Phase 3 fallback menus in place.
            if (1..=4).contains(&index) && state.foreground_app_pid != 0 {
                if let Some(app) = state
                    .registered_apps
                    .iter()
                    .find(|app| app.pid == state.foreground_app_pid)
                {
                    let groups: Vec<&[MenuItemWire]> =
                        app.menu.split(|item| item.separator).collect();
                    if let Some(group) = groups.get(index - 1) {
                        let items = group
                            .iter()
                            .map(|wire| {
                                let label = if locale == Locale::Id {
                                    wire.label_id.clone()
                                } else {
                                    wire.label_en.clone()
                                };
                                let mut item = MenuItem::action(wire.id.clone(), label);
                                if !wire.shortcut.is_empty() {
                                    item = item.with_shortcut(wire.shortcut.clone());
                                }
                                if !wire.enabled {
                                    item = item.disabled();
                                }
                                item
                            })
                            .collect();
                        let title = i18n::t(locale, MENU_KEYS[index - 1]).into_owned();
                        return Menu::new(title, items);
                    }
                }
            }
            if (1..=4).contains(&index) {
                if let Some((_, _, active)) = &state.active_window {
                    return active_app_menu(locale, index, state.tokens.appearance, active);
                }
            }
            if index == 0 {
                let mut menu = bar_menu_with_titlebar(
                    locale,
                    0,
                    state.tokens.appearance,
                    &titlebar_menu_state(state),
                );
                if state.ringing_alarm.is_some() {
                    menu.items.insert(
                        0,
                        MenuItem::action(
                            zylunara_core::shell_menus::ACTION_ALARM_SNOOZE,
                            i18n::t(locale, "menu.alarm_snooze"),
                        ),
                    );
                    menu.items.insert(
                        1,
                        MenuItem::action(
                            zylunara_core::shell_menus::ACTION_ALARM_DISMISS,
                            i18n::t(locale, "menu.alarm_dismiss"),
                        ),
                    );
                    menu.items.insert(2, MenuItem::separator());
                }
                menu
            } else {
                bar_menu(locale, index, state.tokens.appearance)
            }
        }
        PanelKind::ShellAboveDock => bar_menu_with_titlebar(
            locale,
            0,
            state.tokens.appearance,
            &titlebar_menu_state(state),
        ),
        PanelKind::DockContext(index) => {
            let (label, pinned) = state
                .dock_items
                .get(index)
                .map(|entry| (entry.title.as_str(), entry.pinned))
                .unwrap_or(("Zylunara", true));
            dock_context_menu(locale, label, pinned)
        }
        PanelKind::About => Menu::new(
            i18n::t(locale, "menu.about"),
            about_lines(locale)
                .into_iter()
                .map(|line| zylunara_core::menu::MenuItem::action("", line).disabled())
                .collect(),
        ),
    }
}

fn open_panel(kind: PanelKind) {
    // Capture the foreground app for the title-bar menu item before
    // the panel takes foreground (Phase 6).
    // SAFETY: plain foreground query.
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.is_null() {
        titlebar_capture_foreground(foreground);
        capture_active_window(foreground);
    }
    close_search(false);
    close_control();
    let prepared = STATE.with(|cell| {
        let borrowed = cell.borrow();
        let state = borrowed.as_ref()?;
        let menu = panel_menu(state, kind);
        let width = menu
            .items
            .iter()
            .map(|item| {
                measure_text(&item.label, 13.0, false, state.scale)
                    + item
                        .shortcut
                        .as_ref()
                        .map(|sc| measure_text(sc, 12.0, false, state.scale) + 36.0)
                        .unwrap_or(0.0)
            })
            .fold(0.0f32, f32::max)
            + 48.0;
        let (anchor_x, anchor_y, open_up) = match kind {
            PanelKind::BarMenu(_) | PanelKind::About => {
                let menu_index = match kind {
                    PanelKind::BarMenu(i) => i,
                    _ => 0,
                };
                let (layout, _) = bar_layout(state);
                let zone_kind = if menu_index == 0 {
                    BarZoneKind::AppName
                } else {
                    BarZoneKind::Menu(menu_index - 1)
                };
                let zone_x = layout.zone(zone_kind).map(|z| z.rect.x).unwrap_or(12.0);
                (
                    state.bar_rect.x + zone_x - 6.0,
                    state.bar_rect.bottom() + 4.0,
                    false,
                )
            }
            PanelKind::DockContext(index) => {
                let placed = dock_placement_position(
                    state.work_area,
                    &state.dock_metrics,
                    state.settings.dock_position,
                    8.0,
                );
                let slots = current_dock_slots(state);
                let pill = state.dock_metrics.pill_rect(state.settings.dock_position);
                match state.settings.dock_position {
                    DockPosition::Bottom => {
                        let center = slots
                            .get(index)
                            .map(|s| placed.x + s.center)
                            .unwrap_or(placed.center_x());
                        (center, placed.y + pill.y - 8.0, true)
                    }
                    DockPosition::Left => {
                        let center_y = slots
                            .get(index)
                            .map(|s| placed.y + s.center)
                            .unwrap_or(placed.y + placed.height / 2.0);
                        (placed.x + pill.right() + 8.0, center_y, false)
                    }
                    DockPosition::Right => {
                        let center_y = slots
                            .get(index)
                            .map(|s| placed.y + s.center)
                            .unwrap_or(placed.y + placed.height / 2.0);
                        (placed.x + pill.x - 8.0, center_y, false)
                    }
                }
            }
            PanelKind::ShellAboveDock => {
                let placed = dock_placement_position(
                    state.work_area,
                    &state.dock_metrics,
                    state.settings.dock_position,
                    8.0,
                );
                let pill = state.dock_metrics.pill_rect(state.settings.dock_position);
                match state.settings.dock_position {
                    DockPosition::Bottom => (placed.center_x(), placed.y + pill.y - 8.0, true),
                    DockPosition::Left => (
                        placed.x + pill.right() + 8.0,
                        placed.y + placed.height / 2.0,
                        false,
                    ),
                    DockPosition::Right => (
                        placed.x + pill.x - 8.0,
                        placed.y + placed.height / 2.0,
                        false,
                    ),
                }
            }
        };
        let layout = PanelLayout::layout(&menu, width, anchor_x, anchor_y, open_up, state.screen);
        Some((state.panel_hwnd, menu, layout, open_up))
    });
    let Some((panel_hwnd, menu, layout, open_up)) = prepared else {
        return;
    };
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.panel = Some(PanelState {
                kind,
                menu,
                layout,
                hover: None,
                progress: 0.0,
                open_up,
            });
        }
    });
    // Position, draw, show, then take capture+focus so Esc and
    // click-away reach the panel (standard menu behavior; focus
    // returns when the panel closes).
    let rect = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.panel.as_ref().map(|p| (p.layout.rect, s.scale)))
    });
    if let Some((rect, scale)) = rect {
        // SAFETY: panel window is ours.
        unsafe {
            SetWindowPos(
                hwnd(panel_hwnd),
                ptr::null_mut(),
                (rect.x * scale).round() as i32,
                (rect.y * scale).round() as i32,
                (rect.width * scale).round() as i32,
                (rect.height * scale).round() as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    draw_panel();
    draw_bar();
    redraw_dock_for_tooltip();
    // SAFETY: panel window is ours; capture is released in close_panel.
    unsafe {
        ShowWindow(hwnd(panel_hwnd), SW_SHOWNORMAL);
        SetForegroundWindow(hwnd(panel_hwnd));
        SetFocus(hwnd(panel_hwnd));
        SetCapture(hwnd(panel_hwnd));
    }
    ensure_anim_timer();
}

fn close_panel() {
    let panel_hwnd = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) if state.panel.is_some() => {
                state.panel = None;
                Some(state.panel_hwnd)
            }
            _ => None,
        }
    });
    if let Some(panel_hwnd) = panel_hwnd {
        // SAFETY: releasing our own capture and hiding our window.
        unsafe {
            ReleaseCapture();
            ShowWindow(hwnd(panel_hwnd), SW_HIDE);
        }
        draw_bar();
        redraw_dock_for_tooltip();
    }
}

fn panel_is_open(kind: PanelKind) -> bool {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.panel.as_ref().map(|p| p.kind == kind))
            .unwrap_or(false)
    })
}

fn toggle_panel(kind: PanelKind) {
    if panel_is_open(kind) {
        close_panel();
    } else {
        open_panel(kind);
    }
}

fn toggle_theme() {
    let saved = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        state.settings.appearance = state.settings.appearance.toggled(state.os_prefers_dark);
        state.tokens = ThemeTokens::from_settings(&state.settings, state.os_prefers_dark);
        Some((
            state.settings.clone(),
            state.settings_path.clone(),
            state.settings_writable,
        ))
    });
    if let Some((settings, path, writable)) = saved {
        if writable {
            if let Some(path) = path {
                save_settings_fields(&settings, &path, &["appearance", "settings_version"]);
            }
        } else {
            // The existing settings file could not be read at
            // startup: never overwrite it with defaults. The theme
            // change applies for this session only.
            eprintln!("Zylunara: settings.toml tidak bisa dibaca, tema hanya berlaku sesi ini");
        }
        ipc_send(&Message::SettingsChanged {
            appearance: settings.appearance.as_str().to_string(),
            locale: settings.locale.tag().to_string(),
        });
        push_internal_notification("notifications.internal.theme", "");
    }
    titlebar_reapply_theme();
    apply_acrylic_all();
    draw_bar();
    draw_dock();
    draw_panel();
    draw_search();
    draw_control();
    draw_bar();
    draw_dock();
    draw_control();
}

/// Broadcast one IPC message to every connected app. Failure is
/// silent by design: IPC must never break the shell.
fn ipc_send(message: &Message) {
    ipc_send_filtered(message, None, None);
}

/// Send to one app by pid (MenuAction/OpenPath routing).
fn ipc_send_to(pid: u32, message: &Message) {
    ipc_send_filtered(message, Some(pid), None);
}

/// Broadcast to every app except `except_pid` (SettingsChanged
/// reload hint: the sender already knows).
fn ipc_send_except(except_pid: u32, message: &Message) {
    ipc_send_filtered(message, None, Some(except_pid));
}

fn ipc_send_filtered(message: &Message, only_pid: Option<u32>, except_pid: Option<u32>) {
    let Some(frame) = encode(message) else {
        return;
    };
    let writers = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| Arc::clone(&state.ipc_writers))
    });
    if let Some(writers) = writers {
        if let Ok(mut map) = writers.lock() {
            for (pid, (_generation, file)) in map.iter_mut() {
                if only_pid.is_some_and(|only| only != *pid) {
                    continue;
                }
                if except_pid.is_some_and(|except| except == *pid) {
                    continue;
                }
                let _ = file.write_all(&frame);
                let _ = file.flush();
            }
        }
    }
}

fn session_id() -> u32 {
    let mut session: u32 = 0;
    // SAFETY: session is writable; failure leaves 0, still consistent
    // between shell and Files in the same session.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
    }
    session
}

fn shell_pipe_name(role: IpcRole) -> String {
    // Two pipes, one per role (Phase 5 audit H2): built-in apps
    // connect to the app pipe, the future signed notification
    // helper to the helper pipe. Role comes from the pipe a
    // connection arrived on, never from frame contents, and the
    // two can be connected at the same time.
    match role {
        IpcRole::App => format!(r"\\.\pipe\Zylunara-{}", session_id()),
        IpcRole::Helper => format!(r"\\.\pipe\Zylunara-helper-{}", session_id()),
    }
}

/// Owner-only security descriptor for the shell pipes (current user +
/// LocalSystem), so other local users cannot squat or talk to the
/// shell/app channel. Caller LocalFrees after pipe creation.
fn owner_only_sd() -> *mut c_void {
    let sddl = wide("D:P(A;;GA;;;OW)(A;;GA;;;SY)");
    let mut sd: *mut c_void = ptr::null_mut();
    // SAFETY: sddl outlives the call; sd receives a LocalAlloc'd
    // descriptor freed by the caller after pipe creation.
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

/// Peer validation for a freshly connected pipe client: the peer
/// must be a Zylunara sibling binary (same directory as the shell)
/// with a role-appropriate name. A same-user process that is not
/// part of the installation gets disconnected before it can send a
/// single frame — it cannot squat the pipe, inject notifications,
/// or ask the shell to open paths (audit H2). Note the honest
/// limit: a same-user attacker could copy a binary beside the
/// shell only if they can already write to the install directory.
fn peer_exe_allowed(role: IpcRole, pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Some(peer_path) = process_image_name(pid) else {
        return false;
    };
    let peer = Path::new(&peer_path);
    let Some(peer_dir) = peer.parent() else {
        return false;
    };
    let Ok(own_exe) = std::env::current_exe() else {
        return false;
    };
    let Some(own_dir) = own_exe.parent() else {
        return false;
    };
    if !peer_dir
        .to_string_lossy()
        .eq_ignore_ascii_case(&own_dir.to_string_lossy())
    {
        return false;
    }
    let name = peer
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match role {
        // Exact names only (Phase 6 audit M1): a renamed copy of
        // something else beside the shell does not qualify.
        IpcRole::App => name == "zylunara-files.exe" || name == "zylunara-apps.exe",
        IpcRole::Helper => name == "zylunara-notify.exe",
    }
}

/// IPC server for one role (Phase 7 multi-app): accept loop on the
/// per-session named pipe, one handler thread per connection so
/// Files and every built-in app can be connected simultaneously.
/// The first pipe instance is created with
/// FILE_FLAG_FIRST_PIPE_INSTANCE so a squatted name is never shared
/// (Phase 4 audit M1); later instances of our own pipe omit it —
/// a same-user squatter adding an instance after that is contained
/// by peer validation here and server authentication in clients
/// (Phase 6 audit M1). Every failure just means "no integration
/// for that role" — the shell keeps working.
fn spawn_ipc_server(
    bar: isize,
    queue: Arc<Mutex<Vec<(IpcRole, u32, Message)>>>,
    writer_slot: Option<IpcWriters>,
    role: IpcRole,
) {
    std::thread::spawn(move || {
        let mut first = true;
        loop {
            let name = wide(&shell_pipe_name(role));
            let sd = owner_only_sd();
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let flags = if first {
                0x0000_0003 | 0x0008_0000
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
                    16,
                    8192,
                    8192,
                    0,
                    &attrs,
                )
            };
            if !sd.is_null() {
                // SAFETY: sd came from ConvertStringSecurityDescriptor...
                unsafe {
                    windows_sys::Win32::Foundation::LocalFree(
                        sd as windows_sys::Win32::Foundation::HLOCAL,
                    );
                }
            }
            if handle.is_null() || handle as isize == -1 {
                std::thread::sleep(Duration::from_secs(5));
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
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
            }
            let queue = Arc::clone(&queue);
            let writer_slot = writer_slot.clone();
            let handle_raw = handle as isize;
            std::thread::spawn(move || {
                ipc_connection(bar, queue, writer_slot, role, handle_raw);
            });
        }
    });
}

fn ipc_connection(
    bar: isize,
    queue: Arc<Mutex<Vec<(IpcRole, u32, Message)>>>,
    writer_slot: Option<IpcWriters>,
    role: IpcRole,
    handle_raw: isize,
) {
    let handle = handle_raw as HANDLE;
    // Validate the peer before reading anything from it. Exact
    // sibling names per role (audit M1/M2 follow-up): apps are
    // zylunara-files.exe / zylunara-apps.exe only.
    let mut peer_pid: u32 = 0;
    // SAFETY: handle is a connected pipe; pid is a stack out-param.
    let pid_ok = unsafe { GetNamedPipeClientProcessId(handle, &mut peer_pid) };
    if pid_ok == 0 || !peer_exe_allowed(role, peer_pid) {
        // SAFETY: closing our pipe handle disconnects the peer.
        unsafe {
            CloseHandle(handle);
        }
        return;
    }
    // SAFETY: handle is a valid pipe handle owned by us now.
    let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
    // Writer map is per-connection with a generation token
    // (Phase 7 audit M6): a second connection from the same pid
    // replaces the writer, and the old connection disconnecting
    // must not remove the new connection's writer.
    static WRITER_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let writer_generation = WRITER_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(writer_slot) = &writer_slot {
        if let Ok(clone) = file.try_clone() {
            if let Ok(mut map) = writer_slot.lock() {
                map.insert(peer_pid, (writer_generation, clone));
            }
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
                        if !message.allowed_from(role) {
                            continue;
                        }
                        let was_empty = if let Ok(mut q) = queue.lock() {
                            while q.len() >= 512 {
                                q.remove(0);
                            }
                            let was_empty = q.is_empty();
                            q.push((role, peer_pid, message));
                            was_empty
                        } else {
                            false
                        };
                        if was_empty {
                            // SAFETY: posting to our bar window.
                            unsafe {
                                PostMessageW(hwnd(bar), WM_IPC_READY, 0, 0);
                            }
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
    if let Some(writer_slot) = &writer_slot {
        if let Ok(mut map) = writer_slot.lock() {
            if map
                .get(&peer_pid)
                .is_some_and(|(generation, _)| *generation == writer_generation)
            {
                map.remove(&peer_pid);
            }
        }
    }
    if let Ok(mut q) = queue.lock() {
        q.push((
            role,
            peer_pid,
            Message::AppExiting {
                app_id: String::new(),
            },
        ));
    }
    // SAFETY: posting to our bar window.
    unsafe {
        PostMessageW(hwnd(bar), WM_IPC_READY, 0, 0);
    }
}

/// Reload settings.toml after an app's SettingsChanged hint (M5).
/// Values come from the file through parse+sanitize, never from
/// the frame. Appearance/locale/menu-bar visibility apply live,
/// as do Dock pins and auto-hide; the search hotkey applies on
/// next shell start (documented in README). Other apps get the
/// hint rebroadcast.
fn reload_settings_from_disk(sender_pid: u32) {
    let should = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return false;
        };
        if let Some(last) = state.last_settings_reload {
            if last.elapsed() < Duration::from_millis(250) {
                return false;
            }
        }
        state.last_settings_reload = Some(Instant::now());
        true
    });
    if !should {
        return;
    }
    let (settings, path, writable) = load_settings();
    let (dock_changed, auto_hide_toggled) = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return (false, false);
        };
        let auto_hide_toggled = state.settings.dock_auto_hide != settings.dock_auto_hide;
        // Dock pins apply live: when the reloaded pins resolve to
        // different items than the Dock currently shows, rebuild
        // from the pins (enriched from the current catalog).
        // `None` means never customized / reset: back to the four
        // built-ins and clear the auto-selected flag so the next
        // catalog can auto-select again. Identical ids keep the
        // current items (and their enriched titles/icons) and
        // hover untouched.
        let candidates = dock_candidates(state);
        let target = dock_items_from_settings(&settings, &candidates);
        // Compare ids and titles: a locale change alone should
        // refresh built-in tooltip titles.
        let target_ids: Vec<(&str, &str)> = target
            .iter()
            .map(|entry| (entry.id.as_str(), entry.title.as_str()))
            .collect();
        let current_ids: Vec<(&str, &str)> = state
            .dock_items
            .iter()
            .map(|entry| (entry.id.as_str(), entry.title.as_str()))
            .collect();
        let dock_changed =
            target_ids != current_ids || (settings.dock_pins.is_none() && state.dock_auto_selected);
        state.settings = settings;
        state.settings_path = path;
        state.settings_writable = writable;
        state.tokens = ThemeTokens::from_settings(&state.settings, state.os_prefers_dark);
        state.clock_text = format_clock(state.settings.locale, &now_broken_down());
        if dock_changed {
            if state.settings.dock_pins.is_none() {
                state.dock_auto_selected = false;
            }
            state.dock_items = target;
            state.dock_hover_index = None;
            state.dock_hover_x = None;
        }
        recompute_dock_metrics(state);
        (dock_changed, auto_hide_toggled)
    });
    titlebar_reapply_theme();
    apply_acrylic_all();
    draw_bar();
    if dock_changed {
        // Recompute + reposition + redraw + running refresh
        // (also clears hover again, harmlessly).
        dock_items_changed();
    } else {
        place_windows();
        draw_dock();
    }
    if auto_hide_toggled {
        // Newly enabled: slide out now instead of waiting for a
        // hover/leave cycle. Newly disabled: let the hide
        // progress settle back to shown. Same arming pattern as
        // startup / mouse-leave.
        ensure_anim_timer();
    }
    draw_panel();
    draw_search();
    draw_control();
    let (appearance, locale) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                (
                    s.settings.appearance.as_str().to_string(),
                    s.settings.locale.tag().to_string(),
                )
            })
            .unwrap_or_default()
    });
    ipc_send_except(sender_pid, &Message::SettingsChanged { appearance, locale });
}

/// Apply queued IPC messages on the UI thread.
fn drain_ipc() {
    let queue = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| Arc::clone(&state.ipc_queue))
    });
    let Some(queue) = queue else {
        return;
    };
    let messages: Vec<(IpcRole, u32, Message)> = queue
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    let mut redraw_bar = false;
    let mut redraw_dock = false;
    let mut redraw_control = false;
    for (role, peer_pid, message) in messages {
        // Defense in depth: the server already filtered by role.
        if !message.allowed_from(role) {
            continue;
        }
        match message {
            Message::RegisterApp { app_id, pid, menu } => {
                // The claimed pid must be the validated peer's pid.
                if pid != peer_pid {
                    continue;
                }
                // Bind app_id to process identity (Phase 7 audit
                // M6): only known ids, and only from the binary
                // that owns them — a zylunara-apps.exe process
                // cannot register as app.files and steal its menu
                // routing, and vice versa.
                let peer_name = process_image_name(peer_pid)
                    .and_then(|path| {
                        Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    })
                    .unwrap_or_default();
                let identity_ok = match app_id.as_str() {
                    "app.files" => peer_name == "zylunara-files.exe",
                    "app.settings" | "app.notes" | "app.calculator" | "app.clock"
                    | "app.terminal" | "app.monitor" => peer_name == "zylunara-apps.exe",
                    _ => false,
                };
                if !identity_ok {
                    continue;
                }
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state
                            .registered_apps
                            .retain(|app| app.pid != pid && app.app_id != app_id);
                        // Hard cap: 1 Files + 6 built-in apps exist;
                        // anything beyond is a misbehaving peer.
                        if state.registered_apps.len() < 16 {
                            state
                                .registered_apps
                                .push(RegisteredApp { app_id, pid, menu });
                        }
                    }
                });
                redraw_bar = true;
            }
            Message::SetBadge { app_id, count } => {
                if app_id == "app.files" {
                    STATE.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            if state.files_badge != count {
                                state.files_badge = count;
                                redraw_dock = true;
                            }
                        }
                    });
                }
            }
            Message::AppExiting { app_id } => {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        match role {
                            IpcRole::App => {
                                let before = state.registered_apps.len();
                                state.registered_apps.retain(|app| {
                                    !(app.pid == peer_pid
                                        && (app_id.is_empty() || app.app_id == app_id))
                                });
                                if state.registered_apps.len() != before {
                                    if state.foreground_app_pid == peer_pid {
                                        state.foreground_app_pid = 0;
                                    }
                                    if app_id == "app.files" || app_id.is_empty() {
                                        state.files_badge = 0;
                                    }
                                    redraw_bar = true;
                                    redraw_dock = true;
                                }
                            }
                            IpcRole::Helper => {
                                // Helper went away: capture is gone,
                                // say so honestly in the panel.
                                state.notifications.capture = CaptureState::HelperNotInstalled;
                                redraw_control = true;
                            }
                        }
                    }
                });
            }
            Message::OpenPath { path } => {
                // Validated twice: syntactic safety (no executables,
                // no UNC/shell tricks) + existence. An app may ask
                // the shell to show a folder/document, never to run
                // a program (audit H2).
                if open_path_is_safe(&path) && Path::new(&path).exists() && !open_in_files(&path) {
                    shell_open(&path);
                }
            }
            // Notification helper (signed package): feed the
            // in-memory center. Contents are never logged/persisted.
            Message::NotificationPosted {
                id,
                app,
                title,
                body,
                created_ms,
            } => {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.notifications.push(
                            NotificationItem {
                                id,
                                source: NotificationSource::Helper,
                                app,
                                title,
                                body,
                                // Core clamps future timestamps to
                                // now; overflow becomes far-future
                                // and clamps the same way (M8).
                                created_ms: i64::try_from(created_ms).unwrap_or(i64::MAX),
                                read: false,
                            },
                            unix_now_ms(),
                        );
                    }
                });
                redraw_bar = true;
                redraw_control = true;
            }
            Message::NotificationRemoved { id } => {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.notifications.dismiss(NotificationSource::Helper, id);
                    }
                });
                redraw_bar = true;
                redraw_control = true;
            }
            Message::CaptureStatus { state: capture } => {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.notifications.capture = match capture {
                            1 => CaptureState::PermissionDenied,
                            2 => CaptureState::Active,
                            _ => CaptureState::HelperNotInstalled,
                        };
                    }
                });
                redraw_control = true;
            }
            // MenuAction flows shell -> app only.
            Message::MenuAction { .. } => {}
            // Audit M5: SettingsChanged from an app is a reload
            // HINT only. Claimed appearance/locale are ignored; the
            // shell re-reads settings.toml itself through the same
            // parse+sanitize path as startup, debounced so a chatty
            // peer cannot force a reload loop.
            Message::SettingsChanged { .. } => {
                reload_settings_from_disk(peer_pid);
                redraw_bar = true;
                redraw_dock = true;
                redraw_control = true;
            }
        }
    }
    if redraw_bar {
        draw_bar();
    }
    if redraw_dock {
        draw_dock();
    }
    if redraw_control {
        // Once per drain, not per notification (audit M8).
        draw_control();
    }
}

const SC_CLOSE_CMD: usize = 0xF060;
const SC_MINIMIZE_CMD: usize = 0xF020;
const SC_MAXIMIZE_CMD: usize = 0xF030;
const SC_RESTORE_CMD: usize = 0xF120;
const WS_MINIMIZEBOX_STYLE: u32 = 0x0002_0000;
const WS_MAXIMIZEBOX_STYLE: u32 = 0x0001_0000;
const WS_SYSMENU_STYLE: u32 = 0x0008_0000;

/// Capture the foreign foreground window for the active-app menu.
/// Own windows and registered Zylunara apps clear the capture
/// (registered apps supply their own menus). Identity is
/// revalidated again before any action is posted.
fn capture_active_window(window: HWND) {
    // SAFETY: plain queries on the foreground window.
    let (pid, style, maximized) = unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(window, &mut pid);
        (
            pid,
            GetWindowLongPtrW(window, GWL_STYLE) as u32,
            IsZoomed(window) != 0,
        )
    };
    // SAFETY: plain query.
    let own_pid = unsafe { GetCurrentProcessId() };
    if pid == 0 || pid == own_pid {
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.active_window = None;
            }
        });
        return;
    }
    let is_registered = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.registered_apps.iter().any(|app| app.pid == pid))
            .unwrap_or(false)
    });
    if is_registered {
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.active_window = None;
            }
        });
        return;
    }
    let exe_path = process_image_name(pid).unwrap_or_default();
    let exe_name = exe_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&exe_path)
        .to_string();
    let app_label = exe_name
        .strip_suffix(".exe")
        .or_else(|| exe_name.strip_suffix(".EXE"))
        .unwrap_or(&exe_name)
        .to_string();
    let title: String = window_title(window)
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect();
    let active = ActiveAppState {
        app_label,
        window_title: title,
        can_minimize: style & WS_MINIMIZEBOX_STYLE != 0,
        can_maximize: style & WS_MAXIMIZEBOX_STYLE != 0,
        is_maximized: maximized,
        can_close: style & WS_SYSMENU_STYLE != 0,
    };
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.active_window = Some((window as isize, pid, active));
        }
    });
}

/// Post a standard system command to the captured active window,
/// after revalidating HWND + PID so a stale capture can never act
/// on a different window that reused the handle.
fn active_window_command(command: usize) {
    close_panel();
    let captured = STATE.with(|cell| cell.borrow().as_ref().and_then(|s| s.active_window.clone()));
    let Some((raw, pid, _)) = captured else {
        return;
    };
    let window = hwnd(raw);
    // SAFETY: identity revalidation, then a posted system command
    // (the target app decides how to handle it; no injection).
    unsafe {
        let mut current_pid: u32 = 0;
        GetWindowThreadProcessId(window, &mut current_pid);
        if IsWindow(window) == 0 || current_pid != pid {
            return;
        }
        let command = if command == SC_MAXIMIZE_CMD && IsZoomed(window) != 0 {
            SC_RESTORE_CMD
        } else {
            command
        };
        PostMessageW(window, WM_SYSCOMMAND, command, 0);
    }
}

fn handle_panel_action(action: ShellAction, kind: PanelKind) {
    match action {
        ShellAction::About => open_panel(PanelKind::About),
        ShellAction::Search => {
            close_panel();
            open_search();
        }
        ShellAction::ToggleTheme => {
            close_panel();
            toggle_theme();
        }
        ShellAction::ToggleTitlebarApp => toggle_titlebar_app(),
        ShellAction::AlarmSnooze => {
            close_panel();
            snooze_ringing_alarm();
        }
        ShellAction::AlarmDismiss => {
            close_panel();
            stop_ringing();
        }
        ShellAction::ActiveMinimize => active_window_command(SC_MINIMIZE_CMD),
        ShellAction::ActiveZoom => active_window_command(SC_MAXIMIZE_CMD),
        ShellAction::ActiveClose => active_window_command(SC_CLOSE_CMD),
        ShellAction::Exit => quit(),
        ShellAction::DockOpen => {
            close_panel();
            if let PanelKind::DockContext(index) = kind {
                launch(index);
            }
        }
        ShellAction::DockTogglePin => {
            close_panel();
            if let PanelKind::DockContext(index) = kind {
                toggle_dock_pin(index);
            }
        }
        ShellAction::DockReset => {
            close_panel();
            reset_dock();
        }
    }
}

/// Reset the Dock to the auto-selected default: clear the
/// persisted pins (`dock_pins = None`, merge-on-write) and the
/// auto-selected flag, then immediately re-run auto-selection
/// from the current catalog's `app.lnk:` candidates. Only a
/// selection containing at least one real app (Shell entry) is
/// persisted as the new pins; a built-in-only fallback stays
/// unpersisted with the flag clear, so the next catalog refresh
/// tries again instead of freezing on the fallback.
fn reset_dock() {
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.settings.dock_pins = None;
            // Reset returns the Dock to auto-selection (0.20.0).
            state.settings.dock_pins_auto = true;
            state.dock_auto_selected = false;
        }
    });
    persist_dock_pins();
    let selected = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return false;
        };
        let candidates = dock_candidates(state);
        let items = if candidates.is_empty() {
            Vec::new()
        } else {
            select_default_dock(&candidates, state.settings.locale, MAX_DOCK_ITEMS)
        };
        if items
            .iter()
            .any(|entry| matches!(entry.launch, DockLaunch::Shell(_)))
        {
            state.settings.dock_pins = Some(items.iter().map(|entry| entry.id.clone()).collect());
            state.settings.dock_pins_auto = true;
            state.dock_auto_selected = true;
            state.dock_items = items;
            true
        } else {
            state.dock_items = default_dock_items(state.settings.locale);
            false
        }
    });
    if selected {
        persist_dock_pins();
    }
    dock_items_changed();
}

/// Pin/unpin a Dock tile from its context menu. Everything in
/// the Dock is pinned by construction, so toggling removes the
/// entry — except the last remaining item, which stays (an
/// empty Dock would strand the user). The separator stays after
/// the first item, whatever it becomes.
fn toggle_dock_pin(index: usize) {
    let changed = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return false;
        };
        let Some(entry) = state.dock_items.get_mut(index) else {
            return false;
        };
        entry.pinned = !entry.pinned;
        if !entry.pinned {
            if state.dock_items.len() <= 1 {
                // Last item: ignore the unpin, restore the flag.
                state.dock_items[index].pinned = true;
                return false;
            }
            state.dock_items.remove(index);
        }
        state.settings.dock_pins = Some(
            state
                .dock_items
                .iter()
                .map(|entry| entry.id.clone())
                .collect(),
        );
        // Hand-picked from now on (0.20.0): migration/auto-select
        // must never reshuffle a manually edited Dock.
        state.settings.dock_pins_auto = false;
        true
    });
    if changed {
        persist_dock_pins();
        dock_items_changed();
    }
}

// ---------------------------------------------------------------------------
// Shell alarm service (Phase 12): alarms ring even when the Clock
// app is closed. The shell reads clock.toml (same file the Clock
// app writes) on the minute-aligned clock timer, polls with a
// 2-minute late-wake grace, beeps + notifies, and merges the
// last-fired stamp back (re-read + atomic write, only when the
// file parses cleanly — a corrupt file is never overwritten).
// Snooze (9 min) persists in alarm-shell.toml; snooze/dismiss
// live in the Zylunara menu while ringing.
// ---------------------------------------------------------------------------

fn clock_toml_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| {
        PathBuf::from(appdata)
            .join("Zylunara")
            .join("jam")
            .join("clock.toml")
    })
}

fn alarm_shell_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| {
        PathBuf::from(appdata)
            .join("Zylunara")
            .join("alarm-shell.toml")
    })
}

fn read_capped_text(path: &PathBuf, cap: u64) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > cap {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn atomic_write_text(path: &PathBuf, text: &str) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let tmp = path.with_extension("toml.tmp");
    if std::fs::write(&tmp, text).is_err() {
        return false;
    }
    std::fs::rename(&tmp, path).is_ok()
}

fn persist_snooze(snooze: &Option<(u64, String, i64)>) {
    let Some(path) = alarm_shell_path() else {
        return;
    };
    match snooze {
        Some((id, label, until_ms)) => {
            let clean: String = label
                .chars()
                .filter(|c| !c.is_control() && *c != '"')
                .take(64)
                .collect();
            let _ = atomic_write_text(
                &path,
                &format!(
                    "snooze_id = {id}\nsnooze_until_ms = {until_ms}\nsnooze_label = \"{clean}\"\n"
                ),
            );
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn load_persisted_snooze() -> Option<(u64, String, i64)> {
    let path = alarm_shell_path()?;
    let text = read_capped_text(&path, 64 * 1024)?;
    let mut id = None;
    let mut until = None;
    let mut label = String::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "snooze_id" => id = value.trim().parse::<u64>().ok(),
                "snooze_until_ms" => until = value.trim().parse::<i64>().ok(),
                "snooze_label" => {
                    label = value.trim().trim_matches('"').to_string();
                }
                _ => {}
            }
        }
    }
    match (id, until) {
        (Some(id), Some(until)) => Some((id, label, until)),
        _ => None,
    }
}

fn alarm_beep() {
    // SAFETY: plain notification sound (MB_ICONASTERISK).
    unsafe {
        MessageBeep(0x40);
    }
}

/// Start ringing: beep, notify, repeat-beep timer.
fn ring_alarm(id: u64, label: String) {
    let bar = STATE.with(|cell| {
        cell.borrow_mut().as_mut().map(|state| {
            state.ringing_alarm = Some((id, label.clone()));
            state.bar_hwnd
        })
    });
    alarm_beep();
    push_internal_notification("notifications.alarm", &label);
    if let Some(bar) = bar {
        // SAFETY: our window/timer; repeat beep every 5 s until
        // snoozed/dismissed (auto-stop after ~2 min in handler).
        unsafe {
            SetTimer(hwnd(bar), TIMER_ALARM, 5000, None);
        }
    }
    let _ = draw_bar();
}

fn stop_ringing() {
    let bar = STATE.with(|cell| {
        cell.borrow_mut().as_mut().map(|state| {
            state.ringing_alarm = None;
            state.alarm_beeps = 0;
            state.bar_hwnd
        })
    });
    if let Some(bar) = bar {
        // SAFETY: killing our timer.
        unsafe { KillTimer(hwnd(bar), TIMER_ALARM) };
    }
}

fn snooze_ringing_alarm() {
    let ringing = STATE.with(|cell| cell.borrow().as_ref().and_then(|s| s.ringing_alarm.clone()));
    stop_ringing();
    if let Some((id, label)) = ringing {
        let until = zylunara_core::clock_app::snooze_until_ms(unix_now_ms());
        let snooze = Some((id, label, until));
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.snoozed_alarm = snooze.clone();
            }
        });
        persist_snooze(&snooze);
        arm_snooze_timer();
    }
}

fn arm_snooze_timer() {
    let (bar, until) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                (
                    s.bar_hwnd,
                    s.snoozed_alarm.as_ref().map(|(_, _, until)| *until),
                )
            })
            .unwrap_or((0, None))
    });
    if let Some(until) = until {
        let delay = (until - unix_now_ms()).clamp(250, 60 * 60 * 1000) as u32;
        // SAFETY: our window/timer id.
        unsafe {
            SetTimer(hwnd(bar), TIMER_ALARM, delay, None);
        }
    }
}

/// TIMER_ALARM: repeat beep while ringing, or snooze expiry.
fn on_alarm_timer() {
    let (ringing, snoozed) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| (s.ringing_alarm.clone(), s.snoozed_alarm.clone()))
            .unwrap_or((None, None))
    });
    if ringing.is_some() {
        let beeps = STATE.with(|cell| {
            cell.borrow_mut()
                .as_mut()
                .map(|state| {
                    state.alarm_beeps += 1;
                    state.alarm_beeps
                })
                .unwrap_or(0)
        });
        if beeps >= 24 {
            // ~2 minutes of beeping is enough; notification and
            // menu items remain until dismissed/snoozed.
            let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
            // SAFETY: killing our timer.
            unsafe { KillTimer(hwnd(bar), TIMER_ALARM) };
        } else {
            alarm_beep();
        }
        return;
    }
    if let Some((id, label, until)) = snoozed {
        if zylunara_core::clock_app::snooze_due(until, unix_now_ms(), 30 * 60 * 1000) {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.snoozed_alarm = None;
                }
            });
            persist_snooze(&None);
            ring_alarm(id, label);
        } else if unix_now_ms() > until {
            // Stale snooze (slept through grace): drop silently.
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.snoozed_alarm = None;
                }
            });
            persist_snooze(&None);
        } else {
            arm_snooze_timer();
        }
    }
}

/// Minute check: poll clock.toml alarms + snooze state.
fn check_alarms() {
    // Snooze first (its own timer also fires, this is the
    // wake-from-sleep path).
    on_alarm_timer_snooze_only();
    let Some(path) = clock_toml_path() else {
        return;
    };
    let Some(text) = read_capped_text(&path, 256 * 1024) else {
        return;
    };
    let parsed = zylunara_core::clock_app::parse_clock_toml(&text);
    if !parsed.warnings.is_empty() {
        return; // corrupt: Clock app owns recovery, never ring/write
    }
    let mut alarms = parsed.data.alarms.clone();
    let mut scheduler = zylunara_core::clock_app::AlarmScheduler::from_alarms(&alarms);
    let now = now_broken_down();
    let fired = scheduler.poll_with_grace(
        &mut alarms,
        zylunara_core::clock_app::weekday_mon0_from_win32(now.weekday),
        zylunara_core::clock_app::minutes_of_day(&now),
        zylunara_core::clock_app::day_stamp(&now),
        2,
    );
    if fired.is_empty() {
        return;
    }
    // Merge last-fired stamps back: re-read fresh, apply only
    // fired ids, atomic write. Concurrent Clock edits to other
    // fields survive; a corrupt re-read skips the write (the
    // in-memory ring still happened, stamp may re-fire after
    // restart inside grace — acceptable, documented).
    if let Some(fresh_text) = read_capped_text(&path, 256 * 1024) {
        let fresh = zylunara_core::clock_app::parse_clock_toml(&fresh_text);
        if fresh.warnings.is_empty() {
            let mut data = fresh.data;
            for alarm in data.alarms.iter_mut() {
                if fired.contains(&alarm.id) {
                    if let Some(updated) = alarms.iter().find(|a| a.id == alarm.id) {
                        alarm.last_fired_stamp = updated.last_fired_stamp;
                        alarm.enabled = updated.enabled;
                    }
                }
            }
            let _ = atomic_write_text(&path, &zylunara_core::clock_app::clock_to_toml(&data));
        }
    }
    for id in fired {
        let label = alarms
            .iter()
            .find(|a| a.id == id)
            .map(|a| {
                if a.label.is_empty() {
                    format!("{:02}:{:02}", a.hour, a.minute)
                } else {
                    a.label.clone()
                }
            })
            .unwrap_or_default();
        ring_alarm(id, label);
    }
}

fn on_alarm_timer_snooze_only() {
    let ringing = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.ringing_alarm.is_some())
            .unwrap_or(false)
    });
    if !ringing {
        on_alarm_timer();
    }
}

// ---------------------------------------------------------------------------
// Control center + notifications (Phase 5)
// ---------------------------------------------------------------------------

fn control_now_ms() -> u64 {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.control_epoch.elapsed().as_millis() as u64)
            .unwrap_or(0)
    })
}

fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Record a Zylunara-internal notification (theme changed, control
/// failed, …). Quiet mode records but suppresses the bar badge.
fn push_internal_notification(title_key: &str, body: &str) {
    let changed = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) => {
                let locale = state.settings.locale;
                let title = i18n::t(locale, title_key).into_owned();
                let app = i18n::t(locale, "shell.name").into_owned();
                state
                    .notifications
                    .push_internal(&app, &title, body, unix_now_ms())
            }
            None => false,
        }
    });
    if changed {
        draw_bar();
        draw_control();
    }
}

fn control_is_open() -> bool {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.control_ui.is_some())
            .unwrap_or(false)
    })
}

fn open_control(tab: ControlTab) {
    close_panel();
    close_search(false);
    let prepared = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        if state.fullscreen_hidden {
            return None;
        }
        // Cheap truth on open: Windows dark preference from registry.
        let os_dark = os_prefers_dark();
        state.os_prefers_dark = os_dark;
        if !state.control_snapshot.dark_mode.is_changing() {
            state.control_snapshot.dark_mode.on_os_value(os_dark);
        }
        if tab == ControlTab::Notifications {
            state.notifications.mark_all_read();
        }
        let layout = ControlPanelLayout::layout(
            state.screen.width,
            state.bar_rect.bottom(),
            state.notifications.items().len(),
        );
        let rect = layout.rect;
        state.control_ui = Some(ControlUiState {
            tab,
            layout,
            hover: None,
            progress: 0.0,
            dragging: None,
            last_drag_sent: None,
        });
        Some((state.control_hwnd, state.scale, rect))
    });
    let Some((control_hwnd, scale, rect)) = prepared else {
        return;
    };
    // Fresh worker reads on every open; panel draws the last known
    // snapshot meanwhile so opening never waits on DDC/WMI.
    STATE.with(|cell| {
        if let Some(workers) = cell
            .borrow()
            .as_ref()
            .and_then(|s| s.control_workers.as_ref())
        {
            workers.send(ControlCommand::RefreshAll);
        }
    });
    // SAFETY: control window is ours; capture/focus like the menu
    // panel so Esc and click-away work.
    unsafe {
        SetWindowPos(
            hwnd(control_hwnd),
            ptr::null_mut(),
            (rect.x * scale).round() as i32,
            (rect.y * scale).round() as i32,
            (rect.width * scale).round() as i32,
            (rect.height * scale).round() as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    draw_control();
    draw_bar();
    redraw_dock_for_tooltip();
    // SAFETY: as above.
    unsafe {
        ShowWindow(hwnd(control_hwnd), SW_SHOWNORMAL);
        SetForegroundWindow(hwnd(control_hwnd));
        SetFocus(hwnd(control_hwnd));
        SetCapture(hwnd(control_hwnd));
    }
    ensure_anim_timer();
}

fn close_control() {
    let control_hwnd = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) if state.control_ui.is_some() => {
                state.control_ui = None;
                state.control_snapshot.last_error = None;
                Some(state.control_hwnd)
            }
            _ => None,
        }
    });
    if let Some(control_hwnd) = control_hwnd {
        // SAFETY: releasing our capture and hiding our window.
        unsafe {
            ReleaseCapture();
            ShowWindow(hwnd(control_hwnd), SW_HIDE);
        }
        draw_bar();
        redraw_dock_for_tooltip();
    }
}

fn toggle_control(tab: ControlTab) {
    let current = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.control_ui.as_ref().map(|ui| ui.tab))
    });
    match current {
        Some(open_tab) if open_tab == tab => close_control(),
        Some(_) => {
            // Switch tab in place instead of close+reopen.
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if tab == ControlTab::Notifications {
                        state.notifications.mark_all_read();
                    }
                    if let Some(ui) = state.control_ui.as_mut() {
                        ui.tab = tab;
                        ui.layout = ControlPanelLayout::layout(
                            state.screen.width,
                            state.bar_rect.bottom(),
                            state.notifications.items().len(),
                        );
                    }
                }
            });
            draw_control();
            draw_bar();
        }
        None => open_control(tab),
    }
}

fn wrap_lines(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > max_chars {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn tile_subtitle(locale: Locale, id: ControlId, snapshot: &ControlSnapshot) -> (String, bool) {
    // (subtitle, is_on)
    let unavailable = |reason: UnavailableReason| i18n::t(locale, reason.i18n_key()).into_owned();
    match id {
        ControlId::Wifi => match &snapshot.wifi {
            ControlState::Ready(true) => (
                snapshot
                    .wifi_ssid
                    .clone()
                    .unwrap_or_else(|| i18n::t(locale, "control.wifi.on").into_owned()),
                true,
            ),
            ControlState::Ready(false) => (i18n::t(locale, "control.wifi.off").into_owned(), false),
            ControlState::Changing { target, .. } => {
                (i18n::t(locale, "control.changing").into_owned(), *target)
            }
            ControlState::Unavailable(reason) => (unavailable(*reason), false),
            ControlState::Unknown => (i18n::t(locale, "control.changing").into_owned(), false),
        },
        ControlId::Bluetooth => match &snapshot.bluetooth {
            ControlState::Unavailable(reason) => (unavailable(*reason), false),
            _ => (unavailable(UnavailableReason::OsManaged), false),
        },
        ControlId::DarkMode => match &snapshot.dark_mode {
            ControlState::Ready(true) => {
                (i18n::t(locale, "control.dark_mode.on").into_owned(), true)
            }
            ControlState::Ready(false) => {
                (i18n::t(locale, "control.dark_mode.off").into_owned(), false)
            }
            ControlState::Changing { target, .. } => {
                (i18n::t(locale, "control.changing").into_owned(), *target)
            }
            ControlState::Unavailable(reason) => (unavailable(*reason), false),
            ControlState::Unknown => (i18n::t(locale, "control.changing").into_owned(), false),
        },
        ControlId::Quiet => match &snapshot.quiet {
            ControlState::Ready(true) => (i18n::t(locale, "control.quiet.on").into_owned(), true),
            _ => (i18n::t(locale, "control.quiet.off").into_owned(), false),
        },
        _ => (String::new(), false),
    }
}

fn draw_control() -> bool {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        let Some(state) = borrowed.as_ref() else {
            return true;
        };
        let Some(ui) = state.control_ui.as_ref() else {
            return true;
        };
        let tokens = state.tokens;
        let locale = state.settings.locale;
        let layout = &ui.layout;
        let rect = layout.rect;
        let Some(mut canvas) = Canvas::new(rect.width, rect.height, state.scale) else {
            return false;
        };
        // Layout rects are screen-space; canvas is panel-local.
        let rel = |r: Rect| Rect::new(r.x - rect.x, r.y - rect.y, r.width, r.height);
        canvas.glass_panel(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            tokens.corner_radius + 6.0,
            tokens,
        );
        // Header.
        let title = match ui.tab {
            ControlTab::Controls => i18n::t(locale, "shell.control_center").into_owned(),
            ControlTab::Notifications => i18n::t(locale, "shell.notifications").into_owned(),
        };
        canvas.draw_text(
            &title,
            rel(layout.header),
            17.0,
            true,
            tokens.foreground,
            false,
        );
        // Tabs.
        for (tab, tab_rect, key) in [
            (
                ControlTab::Controls,
                layout.tab_controls,
                "shell.control_center",
            ),
            (
                ControlTab::Notifications,
                layout.tab_notifications,
                "shell.notifications",
            ),
        ] {
            let selected = ui.tab == tab;
            canvas.fill_rounded(
                rel(tab_rect),
                9.0,
                if selected {
                    tokens.accent.with_alpha(0.45)
                } else {
                    tokens.foreground.with_alpha(0.08)
                },
            );
            canvas.draw_text(
                &i18n::t(locale, key),
                rel(tab_rect),
                13.0,
                selected,
                tokens.foreground,
                true,
            );
        }
        let snapshot = &state.control_snapshot;
        match ui.tab {
            ControlTab::Controls => {
                for (id, tile) in layout.tiles {
                    let (subtitle, on) = tile_subtitle(locale, id, snapshot);
                    let label_key = match id {
                        ControlId::Wifi => "control.wifi",
                        ControlId::Bluetooth => "control.bluetooth",
                        ControlId::DarkMode => "control.dark_mode",
                        ControlId::Quiet => "control.quiet",
                        _ => "shell.control_center",
                    };
                    canvas.fill_rounded(
                        rel(tile),
                        12.0,
                        if on {
                            tokens.accent.with_alpha(0.55)
                        } else {
                            tokens.foreground.with_alpha(0.08)
                        },
                    );
                    let tile = rel(tile);
                    canvas.draw_text(
                        &i18n::t(locale, label_key),
                        Rect::new(tile.x + 12.0, tile.y + 8.0, tile.width - 24.0, 22.0),
                        14.0,
                        true,
                        tokens.foreground,
                        false,
                    );
                    canvas.draw_text(
                        &truncate_chars(&subtitle, 34),
                        Rect::new(tile.x + 12.0, tile.y + 32.0, tile.width - 24.0, 20.0),
                        11.0,
                        false,
                        tokens.foreground_secondary,
                        false,
                    );
                }
                // Volume slider.
                draw_slider(
                    &mut canvas,
                    rel(layout.volume_row),
                    rel(layout.volume_track),
                    &i18n::t(locale, "control.volume"),
                    snapshot.volume.display_value().map(|v| v.percent),
                    match &snapshot.volume {
                        ControlState::Unavailable(reason) => {
                            Some(i18n::t(locale, reason.i18n_key()).into_owned())
                        }
                        ControlState::Unknown => {
                            Some(i18n::t(locale, "control.changing").into_owned())
                        }
                        _ => None,
                    },
                    tokens,
                );
                let mute_rect = rel(layout.volume_mute);
                let muted = snapshot
                    .volume
                    .display_value()
                    .map(|v| v.muted)
                    .unwrap_or(false);
                canvas.fill_rounded(
                    mute_rect,
                    8.0,
                    if muted {
                        Color::rgba(220, 60, 60, 160)
                    } else {
                        tokens.foreground.with_alpha(0.10)
                    },
                );
                canvas.draw_text("♪", mute_rect, 15.0, true, tokens.foreground, true);
                if muted {
                    canvas.fill_rect(
                        Rect::new(
                            mute_rect.x + 6.0,
                            mute_rect.y + 13.0,
                            mute_rect.width - 12.0,
                            2.0,
                        ),
                        Color::rgba(255, 255, 255, 255),
                    );
                }
                // Brightness slider.
                let brightness_label = match &snapshot.brightness_label {
                    Some(label) => format!(
                        "{} · {}",
                        i18n::t(locale, "control.brightness"),
                        truncate_chars(label, 24)
                    ),
                    None => i18n::t(locale, "control.brightness").into_owned(),
                };
                draw_slider(
                    &mut canvas,
                    rel(layout.brightness_row),
                    rel(layout.brightness_track),
                    &brightness_label,
                    snapshot.brightness.display_value(),
                    match &snapshot.brightness {
                        ControlState::Unavailable(reason) => {
                            Some(i18n::t(locale, reason.i18n_key()).into_owned())
                        }
                        ControlState::Unknown => {
                            Some(i18n::t(locale, "control.changing").into_owned())
                        }
                        _ => None,
                    },
                    tokens,
                );
                canvas.draw_text(
                    "☀",
                    Rect::new(
                        rel(layout.brightness_row).x,
                        rel(layout.brightness_track).y - 8.0,
                        36.0,
                        24.0,
                    ),
                    15.0,
                    false,
                    tokens.foreground,
                    true,
                );
                // Honest deep-links (no fake toggles).
                for (link_rect, key) in [
                    (layout.link_bluetooth, "control.bluetooth.settings"),
                    (layout.link_focus, "control.focus.settings"),
                ] {
                    canvas.fill_rounded(rel(link_rect), 9.0, tokens.foreground.with_alpha(0.08));
                    canvas.draw_text(
                        &format!("{} ↗", i18n::t(locale, key)),
                        rel(link_rect),
                        12.0,
                        false,
                        tokens.foreground,
                        true,
                    );
                }
            }
            ControlTab::Notifications => {
                // Capture-state banner: honest about the helper gate.
                let banner = rel(layout.banner);
                canvas.fill_rounded(banner, 10.0, tokens.foreground.with_alpha(0.08));
                let banner_text = i18n::t(locale, state.notifications.capture.i18n_key());
                for (i, line) in wrap_lines(&banner_text, 54).iter().take(3).enumerate() {
                    canvas.draw_text(
                        line,
                        Rect::new(
                            banner.x + 12.0,
                            banner.y + 5.0 + i as f32 * 14.0,
                            banner.width - 24.0,
                            14.0,
                        ),
                        11.0,
                        false,
                        tokens.foreground_secondary,
                        false,
                    );
                }
                let items = state.notifications.items();
                if items.is_empty() {
                    canvas.draw_text(
                        &i18n::t(locale, "notifications.empty"),
                        Rect::new(
                            banner.x + 12.0,
                            banner.bottom() + 18.0,
                            banner.width - 24.0,
                            22.0,
                        ),
                        14.0,
                        false,
                        tokens.foreground_secondary,
                        true,
                    );
                }
                for (item, row) in items.iter().zip(layout.notification_rows.iter()) {
                    let row = rel(*row);
                    canvas.fill_rounded(row, 10.0, tokens.foreground.with_alpha(0.06));
                    canvas.draw_text(
                        &truncate_chars(&item.app, 40),
                        Rect::new(row.x + 12.0, row.y + 5.0, row.width - 24.0, 16.0),
                        11.0,
                        true,
                        tokens.foreground_secondary,
                        false,
                    );
                    canvas.draw_text(
                        &truncate_chars(&item.title, 52),
                        Rect::new(row.x + 12.0, row.y + 21.0, row.width - 24.0, 18.0),
                        13.0,
                        false,
                        tokens.foreground,
                        false,
                    );
                    if !item.body.is_empty() {
                        canvas.draw_text(
                            &truncate_chars(&item.body, 58),
                            Rect::new(row.x + 12.0, row.y + 38.0, row.width - 24.0, 15.0),
                            11.0,
                            false,
                            tokens.foreground_secondary,
                            false,
                        );
                    }
                }
                let clear = rel(layout.clear_button);
                canvas.fill_rounded(clear, 9.0, tokens.foreground.with_alpha(0.08));
                canvas.draw_text(
                    &i18n::t(locale, "notifications.clear"),
                    clear,
                    13.0,
                    false,
                    tokens.foreground,
                    true,
                );
            }
        }
        // Footer: last failure, else tab-appropriate hint/count.
        let footer_text = match snapshot.last_error {
            Some((_, reason)) => format!(
                "{}: {}",
                i18n::t(locale, "control.failed"),
                i18n::t(locale, reason.i18n_key())
            ),
            None => match ui.tab {
                ControlTab::Controls => String::new(),
                ControlTab::Notifications => {
                    let total = state.notifications.items().len();
                    let shown = layout.notification_rows.len();
                    if total > shown {
                        i18n::t(locale, "notifications.more")
                            .replace("{n}", &(total - shown).to_string())
                    } else {
                        i18n::t(locale, "notifications.dismiss_hint").into_owned()
                    }
                }
            },
        };
        if !footer_text.is_empty() {
            canvas.draw_text(
                &truncate_chars(&footer_text, 64),
                rel(layout.footer),
                11.0,
                false,
                tokens.foreground_secondary,
                false,
            );
        }
        let eased = ease_out_cubic(ui.progress);
        let slide = (1.0 - eased) * -6.0;
        let alpha = (eased * 255.0).round().clamp(0.0, 255.0) as u8;
        canvas.present_alpha_slide(hwnd(state.control_hwnd), rect.x, rect.y, alpha, slide)
    })
}

fn draw_slider(
    canvas: &mut Canvas,
    row: Rect,
    track: Rect,
    label: &str,
    percent: Option<u8>,
    unavailable: Option<String>,
    tokens: ThemeTokens,
) {
    canvas.draw_text(
        label,
        Rect::new(row.x, row.y, row.width - 60.0, 20.0),
        13.0,
        true,
        tokens.foreground,
        false,
    );
    let value_text = match (percent, &unavailable) {
        (Some(percent), _) => format!("{percent}%"),
        (None, Some(reason)) => truncate_chars(reason, 26),
        (None, None) => "…".to_string(),
    };
    canvas.draw_text(
        &value_text,
        Rect::new(row.right() - 120.0, row.y, 120.0, 20.0),
        12.0,
        false,
        tokens.foreground_secondary,
        true,
    );
    canvas.fill_rounded(track, 4.0, tokens.foreground.with_alpha(0.16));
    if let Some(percent) = percent {
        let filled = track.width * f32::from(percent.min(100)) / 100.0;
        if filled > 0.0 {
            canvas.fill_rounded(
                Rect::new(track.x, track.y, filled, track.height),
                4.0,
                tokens.accent,
            );
        }
        let knob_x = track.x + filled - 8.0;
        canvas.fill_rounded(
            Rect::new(knob_x, track.y - 4.0, 16.0, 16.0),
            8.0,
            tokens.foreground,
        );
    }
}

fn ensure_control_timer() {
    let bar = STATE.with(|cell| {
        cell.borrow().as_ref().and_then(|state| {
            if state.control_snapshot.any_changing() {
                Some(state.bar_hwnd)
            } else {
                None
            }
        })
    });
    if let Some(bar) = bar {
        // SAFETY: our timer id on our bar window; re-setting an
        // existing timer just resets its interval.
        unsafe {
            SetTimer(hwnd(bar), TIMER_CONTROL, 250, None);
        }
    }
}

fn tick_control_timeouts() {
    let rolled_back = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|state| state.control_snapshot.tick(control_now_ms()))
            .unwrap_or_default()
    });
    if !rolled_back.is_empty() {
        push_internal_notification("notifications.internal.control_failed", "");
        draw_control();
    }
    let still_changing = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.control_snapshot.any_changing())
            .unwrap_or(false)
    });
    if !still_changing {
        let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
        if bar != 0 {
            // SAFETY: killing our own timer.
            unsafe {
                KillTimer(hwnd(bar), TIMER_CONTROL);
            }
        }
    }
}

/// Windows dark preference changed (our toggle or Settings): sync
/// snapshot, and when the toggle drove it, pin Zylunara appearance
/// to System so shell and Windows never half-disagree.
fn sync_dark_mode(dark: bool, from_toggle: bool) {
    let saved = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        state.os_prefers_dark = dark;
        state.control_snapshot.dark_mode.on_os_value(dark);
        if from_toggle {
            state.settings.appearance = Appearance::System;
        }
        state.tokens = ThemeTokens::from_settings(&state.settings, dark);
        Some((
            state.settings.clone(),
            state.settings_path.clone(),
            state.settings_writable,
        ))
    });
    if from_toggle {
        if let Some((settings, path, writable)) = saved {
            if writable {
                if let Some(path) = path {
                    save_settings_fields(&settings, &path, &["appearance", "settings_version"]);
                }
            }
            ipc_send(&Message::SettingsChanged {
                appearance: settings.appearance.as_str().to_string(),
                locale: settings.locale.tag().to_string(),
            });
        }
    }
    titlebar_reapply_theme();
    apply_acrylic_all();
    draw_bar();
    draw_dock();
    draw_panel();
    draw_search();
    draw_control();
    draw_bar();
    draw_dock();
    draw_control();
}

fn drain_control_events() {
    let events: Vec<ControlEvent> = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|state| state.control_workers.as_ref())
            .map(|workers| workers.take_events())
            .unwrap_or_default()
    });
    let mut dark_changed: Option<bool> = None;
    let mut failed = false;
    for event in events {
        match event {
            ControlEvent::Volume(result) => STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    match result {
                        Ok(value) => state.control_snapshot.volume.on_os_value(value),
                        Err(reason) => state.control_snapshot.volume.on_unavailable(reason),
                    }
                }
            }),
            ControlEvent::Wifi(result) => STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    match result {
                        Ok((on, ssid)) => {
                            state.control_snapshot.wifi.on_os_value(on);
                            state.control_snapshot.wifi_ssid = ssid;
                        }
                        Err(reason) => {
                            state.control_snapshot.wifi.on_unavailable(reason);
                            state.control_snapshot.wifi_ssid = None;
                        }
                    }
                }
            }),
            ControlEvent::DarkMode(result) => match result {
                Ok(dark) => dark_changed = Some(dark),
                Err(reason) => STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.control_snapshot.dark_mode.on_unavailable(reason);
                    }
                }),
            },
            ControlEvent::Brightness(result) => STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    match result {
                        Ok((percent, label)) => {
                            state.control_snapshot.brightness.on_os_value(percent);
                            state.control_snapshot.brightness_label = label;
                        }
                        Err(reason) => {
                            state.control_snapshot.brightness.on_unavailable(reason);
                        }
                    }
                }
            }),
            ControlEvent::Failed(id, reason) => {
                failed = true;
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        let snapshot = &mut state.control_snapshot;
                        match id {
                            ControlId::Wifi => {
                                snapshot.wifi.on_change_failed();
                            }
                            ControlId::DarkMode => {
                                snapshot.dark_mode.on_change_failed();
                            }
                            ControlId::Volume => {
                                snapshot.volume.on_change_failed();
                            }
                            ControlId::Brightness => {
                                snapshot.brightness.on_change_failed();
                            }
                            _ => {}
                        }
                        snapshot.last_error = Some((id, reason));
                    }
                });
            }
        }
    }
    if let Some(dark) = dark_changed {
        sync_dark_mode(dark, true);
    }
    if failed {
        push_internal_notification("notifications.internal.control_failed", "");
    }
    ensure_control_timer();
    draw_control();
}

fn send_control(command: ControlCommand) {
    STATE.with(|cell| {
        if let Some(workers) = cell
            .borrow()
            .as_ref()
            .and_then(|s| s.control_workers.as_ref())
        {
            workers.send(command);
        }
    });
    ensure_control_timer();
}

fn optimistic_volume(percent: u8) {
    let now = control_now_ms();
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            match &mut state.control_snapshot.volume {
                ControlState::Ready(current) => {
                    let target = VolumeState {
                        percent,
                        muted: current.muted,
                    };
                    state.control_snapshot.volume.begin_change(
                        target,
                        now,
                        change_timeout_ms(ControlId::Volume),
                    );
                }
                ControlState::Changing {
                    target,
                    deadline_ms,
                    ..
                } => {
                    target.percent = percent;
                    *deadline_ms = now + change_timeout_ms(ControlId::Volume);
                }
                _ => {}
            }
        }
    });
}

fn optimistic_brightness(percent: u8) {
    let now = control_now_ms();
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            match &mut state.control_snapshot.brightness {
                ControlState::Ready(_) => {
                    state.control_snapshot.brightness.begin_change(
                        percent,
                        now,
                        change_timeout_ms(ControlId::Brightness),
                    );
                }
                ControlState::Changing {
                    target,
                    deadline_ms,
                    ..
                } => {
                    *target = percent;
                    *deadline_ms = now + change_timeout_ms(ControlId::Brightness);
                }
                _ => {}
            }
        }
    });
}

fn control_action(hit: ControlHit) {
    let now = control_now_ms();
    match hit {
        ControlHit::Tab(tab) => toggle_control(tab),
        ControlHit::Tile(ControlId::Wifi) => {
            let command = STATE.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                let state = borrowed.as_mut()?;
                state.control_snapshot.last_error = None;
                match state.control_snapshot.wifi.display_value() {
                    Some(on)
                        if state.control_snapshot.wifi.begin_change(
                            !on,
                            now,
                            change_timeout_ms(ControlId::Wifi),
                        ) =>
                    {
                        Some(ControlCommand::SetWifi(!on))
                    }
                    _ => Some(ControlCommand::RefreshAll),
                }
            });
            if let Some(command) = command {
                send_control(command);
            }
            draw_control();
        }
        ControlHit::Tile(ControlId::Bluetooth) => {
            // No documented Win32 Bluetooth power API: deep-link,
            // never a fake toggle.
            shell_open("ms-settings:bluetooth");
        }
        ControlHit::Tile(ControlId::DarkMode) => {
            let command = STATE.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                let state = borrowed.as_mut()?;
                state.control_snapshot.last_error = None;
                match state.control_snapshot.dark_mode.display_value() {
                    Some(dark)
                        if state.control_snapshot.dark_mode.begin_change(
                            !dark,
                            now,
                            change_timeout_ms(ControlId::DarkMode),
                        ) =>
                    {
                        Some(ControlCommand::SetDarkMode(!dark))
                    }
                    _ => None,
                }
            });
            if let Some(command) = command {
                send_control(command);
            }
            draw_control();
        }
        ControlHit::Tile(ControlId::Quiet) => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    let on = !state
                        .control_snapshot
                        .quiet
                        .display_value()
                        .unwrap_or(false);
                    state.control_snapshot.quiet.on_os_value(on);
                    state.notifications.quiet = on;
                }
            });
            draw_control();
            draw_bar();
        }
        ControlHit::Tile(_) => {}
        ControlHit::VolumeMute => {
            let command = STATE.with(|cell| {
                let mut borrowed = cell.borrow_mut();
                let state = borrowed.as_mut()?;
                state.control_snapshot.last_error = None;
                let current = state.control_snapshot.volume.display_value()?;
                let target = VolumeState {
                    percent: current.percent,
                    muted: !current.muted,
                };
                if state.control_snapshot.volume.begin_change(
                    target,
                    now,
                    change_timeout_ms(ControlId::Volume),
                ) {
                    Some(ControlCommand::SetMute(target.muted))
                } else {
                    None
                }
            });
            if let Some(command) = command {
                send_control(command);
            }
            draw_control();
        }
        ControlHit::VolumeSlider(percent) => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.control_snapshot.last_error = None;
                    if let Some(ui) = state.control_ui.as_mut() {
                        ui.dragging = Some(true);
                        ui.last_drag_sent = Some(percent);
                    }
                }
            });
            optimistic_volume(percent);
            send_control(ControlCommand::SetVolume(percent));
            draw_control();
        }
        ControlHit::BrightnessSlider(percent) => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.control_snapshot.last_error = None;
                    if let Some(ui) = state.control_ui.as_mut() {
                        ui.dragging = Some(false);
                        ui.last_drag_sent = Some(percent);
                    }
                }
            });
            optimistic_brightness(percent);
            send_control(ControlCommand::SetBrightness(percent));
            draw_control();
        }
        ControlHit::LinkBluetoothSettings => {
            shell_open("ms-settings:bluetooth");
        }
        ControlHit::LinkFocusSettings => {
            // Windows Focus has no public API: deep-link to Settings.
            // Zylunara quiet mode above is separate and labeled ours.
            shell_open("ms-settings:quietmoments");
        }
        ControlHit::NotificationRow(index) => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if let Some(item) = state.notifications.items().get(index).cloned() {
                        // Removes only Zylunara's copy, never the
                        // Action Center entry.
                        state.notifications.dismiss(item.source, item.id);
                    }
                    if let Some(ui) = state.control_ui.as_mut() {
                        ui.layout = ControlPanelLayout::layout(
                            state.screen.width,
                            state.bar_rect.bottom(),
                            state.notifications.items().len(),
                        );
                    }
                }
            });
            draw_control();
            draw_bar();
        }
        ControlHit::ClearNotifications => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.notifications.clear();
                    if let Some(ui) = state.control_ui.as_mut() {
                        ui.layout = ControlPanelLayout::layout(
                            state.screen.width,
                            state.bar_rect.bottom(),
                            0,
                        );
                    }
                }
            });
            draw_control();
            draw_bar();
        }
        ControlHit::None => {}
    }
}

fn control_drag_to(screen_x: f32, final_value: bool) {
    let update = STATE.with(|cell| {
        let borrowed = cell.borrow();
        let state = borrowed.as_ref()?;
        let ui = state.control_ui.as_ref()?;
        let is_volume = ui.dragging?;
        let track = if is_volume {
            ui.layout.volume_track
        } else {
            ui.layout.brightness_track
        };
        let percent = zylunara_core::control::slider_percent(track.x, track.width, screen_x);
        let last = ui.last_drag_sent;
        Some((is_volume, percent, last))
    });
    let Some((is_volume, percent, last)) = update else {
        return;
    };
    if is_volume {
        optimistic_volume(percent);
    } else {
        optimistic_brightness(percent);
    }
    // Throttle worker commands during drag; always send the final.
    let should_send = final_value
        || last
            .map(|sent| (i32::from(percent) - i32::from(sent)).abs() >= 2)
            .unwrap_or(true);
    if should_send {
        STATE.with(|cell| {
            if let Some(ui) = cell
                .borrow_mut()
                .as_mut()
                .and_then(|s| s.control_ui.as_mut())
            {
                ui.last_drag_sent = Some(percent);
            }
        });
        send_control(if is_volume {
            ControlCommand::SetVolume(percent)
        } else {
            ControlCommand::SetBrightness(percent)
        });
    }
    draw_control();
}

// ---------------------------------------------------------------------------
// Animation driver: compositor-clock pacing thread on GPU, capped
// timer otherwise; alive only while animating (idle = no thread).
// ---------------------------------------------------------------------------

/// A frame message is queued but not yet consumed. The pacing
/// thread posts only on a false->true transition (core
/// `decide_frame_request` Coalesce policy, audit H4), so the
/// message queue can never grow with stale frames.
static FRAME_PENDING: AtomicBool = AtomicBool::new(false);

struct PacingHandle {
    join: std::thread::JoinHandle<()>,
    /// Stop event, owned by the UI thread: signaled + closed here
    /// after join. The pacing thread never closes it (audit H3 —
    /// no stale-handle SetEvent after thread self-exit).
    stop: isize,
}

thread_local! {
    static PACING: RefCell<Option<PacingHandle>> = const { RefCell::new(None) };
}

/// Vsync pacing thread: blocks in DCompositionWaitForCompositorClock
/// and posts coalesced frame messages. Timeout is not stop
/// (audit H2): it keeps waiting through compositor stalls, and
/// only after a sustained stall (or a wait/post failure) notifies
/// the UI thread (WM_ANIM_FRAME wparam=1) to fall back to the
/// animation timer, so animation can never freeze with the flag
/// stuck.
fn start_pacing_thread(bar: isize) -> bool {
    // A pacing thread that exited on its own (stall/error/post
    // failure) leaves a finished join handle behind: treat it
    // as not running — reap it and respawn — instead of
    // reporting a dead clock as available forever (0.20.0).
    let finished = PACING.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|handle| handle.join.is_finished())
            .unwrap_or(false)
    });
    if finished {
        stop_pacing_thread();
    }
    let already = PACING.with(|cell| cell.borrow().is_some());
    if already {
        return true;
    }
    // SAFETY: manual-reset event, initially unsignaled.
    let stop = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if stop.is_null() {
        return false;
    }
    let stop_raw = stop as isize;
    let spawned = std::thread::Builder::new()
        .name("zylunara-pacing".to_string())
        .spawn(move || {
            let mut consecutive_timeouts = 0u32;
            loop {
                // SAFETY: stop event owned by UI thread, closed
                // only after this thread is joined.
                match unsafe { zylunara_render::wait_compositor_clock(stop_raw, 100) } {
                    PacingWait::Tick => {
                        consecutive_timeouts = 0;
                        let pending = FRAME_PENDING.swap(true, Ordering::SeqCst);
                        if decide_frame_request(true, pending) == FrameRequest::Schedule {
                            // SAFETY: posting scalars to our bar.
                            let posted = unsafe { PostMessageW(hwnd(bar), WM_ANIM_FRAME, 0, 0) };
                            if posted == 0 {
                                // Never die silently (0.20.0):
                                // tell the UI thread to fall
                                // back to the timer. If the post
                                // failed because the window is
                                // gone, this fails harmlessly too
                                // and the watchdog timer covers
                                // the animation.
                                notify_pacing_dead(bar);
                                break;
                            }
                        }
                    }
                    PacingWait::Timeout => {
                        consecutive_timeouts += 1;
                        // ~2 s without a tick: compositor is
                        // stalled (lock/fullscreen/driver). Hand
                        // pacing back to the timer.
                        if consecutive_timeouts >= 20 {
                            notify_pacing_dead(bar);
                            break;
                        }
                    }
                    PacingWait::Stop => break,
                    PacingWait::Error => {
                        notify_pacing_dead(bar);
                        break;
                    }
                }
            }
        });
    match spawned {
        Ok(join) => {
            PACING.with(|cell| {
                *cell.borrow_mut() = Some(PacingHandle {
                    join,
                    stop: stop_raw,
                })
            });
            true
        }
        Err(_) => {
            // SAFETY: closing the event we just created.
            unsafe { CloseHandle(stop) };
            false
        }
    }
}

fn notify_pacing_dead(bar: isize) {
    FRAME_PENDING.store(false, Ordering::SeqCst);
    // SAFETY: posting scalars to our bar window.
    unsafe {
        PostMessageW(hwnd(bar), WM_ANIM_FRAME, 1, 0);
    }
}

/// Stop + join the pacing thread (UI thread owns the stop event).
/// Safe to call when no thread is running, and after the thread
/// exited on its own (join returns immediately).
fn stop_pacing_thread() {
    let handle = PACING.with(|cell| cell.borrow_mut().take());
    if let Some(handle) = handle {
        // SAFETY: signaling our stop event; thread joined before
        // the handle is closed, so it can never be recycled under us.
        unsafe { SetEvent(hwnd(handle.stop)) };
        let _ = handle.join.join();
        // SAFETY: joined; closing exactly once.
        unsafe { CloseHandle(hwnd(handle.stop)) };
    }
    FRAME_PENDING.store(false, Ordering::SeqCst);
}

/// Pacing thread died/stalled: join it and switch to TIMER_ANIM
/// so the current animation finishes instead of freezing (H2).
fn on_pacing_dead() {
    stop_pacing_thread();
    let bar = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|s| s.anim_timer_running)
            .map(|s| s.bar_hwnd)
    });
    if let Some(bar) = bar {
        eprintln!("Zylunara: pacing compositor berhenti; lanjut pakai timer animasi.");
        // SAFETY: our window/timer id.
        if unsafe { SetTimer(hwnd(bar), TIMER_ANIM, ANIM_FRAME_MS, None) } == 0 {
            // Timer failed too: snap settled rather than freeze.
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.anim_timer_running = false;
                    state.last_anim_tick = None;
                }
            });
        }
        step_animation();
    }
}

fn ensure_anim_timer() {
    let bar = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) if !state.anim_timer_running => {
                state.anim_timer_running = true;
                state.last_anim_tick = Some(Instant::now());
                Some(state.bar_hwnd)
            }
            _ => None,
        }
    });
    if let Some(bar) = bar {
        // Compositor clock only when GPU is active AND the pacing
        // thread actually started; otherwise timer (core policy).
        let clock_available = gpu_active() && start_pacing_thread(bar);
        if decide_pacing(
            if gpu_active() {
                ActiveRenderer::Gpu
            } else {
                ActiveRenderer::Cpu
            },
            clock_available,
        ) == PacingMode::CompositorClock
        {
            // Watchdog (0.20.0): arm TIMER_ANIM even in
            // compositor mode. step_animation advances by real
            // elapsed dt, so timer + vsync ticks cannot double
            // the speed; if the pacing thread dies and its
            // death notice is lost, the timer still finishes
            // the animation. step_animation kills the timer
            // (and stops pacing) when settled.
            // SAFETY: bar window is ours; timer id is ours.
            if unsafe { SetTimer(hwnd(bar), TIMER_ANIM, ANIM_FRAME_MS, None) } == 0 {
                eprintln!("Zylunara: SetTimer watchdog animasi gagal; pacing compositor saja");
            }
            return;
        }
        // SAFETY: bar window is ours; timer id is ours.
        if unsafe { SetTimer(hwnd(bar), TIMER_ANIM, ANIM_FRAME_MS, None) } == 0 {
            eprintln!("Zylunara: SetTimer animasi gagal");
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.anim_timer_running = false;
                    state.last_anim_tick = None;
                    if let Some(panel) = state.panel.as_mut() {
                        panel.progress = 1.0;
                    }
                    if let Some(search) = state.search.as_mut() {
                        search.progress = 1.0;
                    }
                    if let Some(control) = state.control_ui.as_mut() {
                        control.progress = 1.0;
                    }
                    let strength = if state.dock_hover_x.is_some() {
                        1.0
                    } else {
                        0.0
                    };
                    state.dock_strength_spring.snap_to(strength);
                    if let Some(x) = state.dock_hover_x {
                        state.dock_cursor_spring.snap_to(x);
                    }
                }
            });
            let _ = draw_dock();
            let _ = draw_panel();
            let _ = draw_search();
            let _ = draw_control();
        }
    }
}

fn step_animation() {
    // Consume the pending frame first so the pacing thread may
    // queue the next one (coalescing, audit H4).
    FRAME_PENDING.store(false, Ordering::SeqCst);
    let (dock_active, panel_active, settled) = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return (false, false, true);
        };
        let now = Instant::now();
        let raw_dt = state
            .last_anim_tick
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(ANIM_FRAME_MS as f32 / 1000.0);
        // Core clamp: hitch/sleep cannot teleport springs; a
        // coalesced burst advances by real elapsed time, capped.
        let dt = clamp_dt(raw_dt).max(0.001);
        state.last_anim_tick = Some(now);

        let strength_target = if state.dock_hover_x.is_some() && state.settings.dock_magnification {
            1.0
        } else {
            0.0
        };
        let cursor_target = state.dock_hover_x.unwrap_or(state.dock_cursor_spring.value);
        state.dock_cursor_spring.step(cursor_target, dt);
        state.dock_strength_spring.step(strength_target, dt);
        // Auto-hide: slide out when not hovered and no panel is
        // open; reveal strip hover (dock_hover_x set) slides in.
        let hide_target = if state.settings.dock_auto_hide
            && state.dock_hover_x.is_none()
            && state.panel.is_none()
        {
            1.0
        } else {
            0.0
        };
        if (state.dock_hide_progress - hide_target).abs() > f32::EPSILON {
            let step = dt / 0.25;
            state.dock_hide_progress = if hide_target > state.dock_hide_progress {
                (state.dock_hide_progress + step).min(hide_target)
            } else {
                (state.dock_hide_progress - step).max(hide_target)
            };
        }
        let hide_settled = (state.dock_hide_progress - hide_target).abs() <= f32::EPSILON;
        let dock_settled = hide_settled
            && state.dock_strength_spring.is_settled(strength_target)
            && (strength_target == 0.0 || state.dock_cursor_spring.is_settled(cursor_target));

        let mut panel_settled = true;
        if let Some(panel) = state.panel.as_mut() {
            if panel.progress < 1.0 {
                panel.progress = (panel.progress + dt / PANEL_ANIM_SECONDS).min(1.0);
                panel_settled = panel.progress >= 1.0;
            }
        }
        if let Some(search) = state.search.as_mut() {
            if search.progress < 1.0 {
                search.progress = (search.progress + dt / PANEL_ANIM_SECONDS).min(1.0);
                panel_settled = panel_settled && search.progress >= 1.0;
            }
        }
        if let Some(control) = state.control_ui.as_mut() {
            if control.progress < 1.0 {
                control.progress = (control.progress + dt / PANEL_ANIM_SECONDS).min(1.0);
                panel_settled = panel_settled && control.progress >= 1.0;
            }
        }
        (!dock_settled, !panel_settled, dock_settled && panel_settled)
    });
    if dock_active || settled {
        let _ = draw_dock();
    }
    if panel_active || settled {
        let _ = draw_panel();
    }
    if panel_active || settled {
        // Settled frame too (0.20.0): the frame that reaches
        // progress 1.0 must present the final search/control
        // state, not freeze one frame short.
        let _ = draw_search();
        let _ = draw_control();
    }
    if settled {
        let bar = STATE.with(|cell| {
            let mut borrowed = cell.borrow_mut();
            match borrowed.as_mut() {
                Some(state) => {
                    state.anim_timer_running = false;
                    state.last_anim_tick = None;
                    Some(state.bar_hwnd)
                }
                None => None,
            }
        });
        stop_pacing_thread();
        if let Some(bar) = bar {
            // SAFETY: killing our own timer on our own window.
            unsafe {
                KillTimer(hwnd(bar), TIMER_ANIM);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Running-app indicators: enumerate top-level windows on a slow timer,
// match in core, redraw the Dock only when flags change (idle ~0 CPU).
// ---------------------------------------------------------------------------

struct EnumContext {
    windows: Vec<RunningWindow>,
    seen_pids: HashSet<u32>,
    own_pid: u32,
    cache: HashMap<u32, String>,
    /// Snapshot of the Dock contents for this enumeration, so
    /// the callback never borrows STATE (clone is tiny and only
    /// happens per refresh, not per window).
    entries: Vec<DockEntry>,
}

unsafe extern "system" fn enum_window_proc(window: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the &mut EnumContext passed to EnumWindows,
    // which calls this synchronously on this thread.
    let ctx = &mut *(lparam as *mut EnumContext);
    if IsWindowVisible(window) == 0 {
        return 1;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(window, &mut pid);
    if pid == 0 || pid == ctx.own_pid {
        return 1;
    }
    ctx.seen_pids.insert(pid);
    // Process name first (cached per PID): most windows resolve
    // without ever fetching a title.
    let process_name = match ctx.cache.get(&pid) {
        Some(name) => name.clone(),
        None => {
            let name = process_image_name(pid).unwrap_or_default();
            ctx.cache.insert(pid, name.clone());
            name
        }
    };
    let process_matches = is_entry_process(&ctx.entries, &process_name);
    // Title is only needed to exclude the desktop ("Program
    // Manager", owned by explorer.exe, must not light Berkas
    // forever) and for the exact-title fallback in core. Fetch it
    // lazily: always for explorer, otherwise only when the process
    // name did not already match a target.
    let base_lower = process_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&process_name)
        .to_ascii_lowercase();
    let title = if base_lower == "explorer.exe" || !process_matches {
        let title_len = GetWindowTextLengthW(window);
        if title_len <= 0 {
            return 1;
        }
        let mut title_buf = vec![0u16; title_len as usize + 1];
        let copied = GetWindowTextW(window, title_buf.as_mut_ptr(), title_buf.len() as i32);
        if copied <= 0 {
            return 1;
        }
        String::from_utf16_lossy(&title_buf[..copied as usize])
    } else {
        String::new()
    };
    if title == "Program Manager" {
        return 1;
    }
    ctx.windows.push(RunningWindow {
        process_name,
        title,
    });
    1
}

fn process_image_name(pid: u32) -> Option<String> {
    // SAFETY: handle checked and closed; buffer sized per the API,
    // which writes the actual length back.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

// ---------------------------------------------------------------------------
// Phase 6: safe title bars (DWM harmonisation + traffic-light overlay)
//
// Hard rules, enforced by core `allowlist::decide` before anything
// here touches a window: default OFF, per-app opt-in allowlist
// (exe name + path), and hard exclusions that no setting overrides
// — elevated/unknown-integrity, fullscreen, games/anticheat, system
// windows, custom-caption apps (overlay only), tool/owned/cloaked
// windows, and Zylunara itself. No DLL injection, no subclassing
// foreign windows, no SetWindowsHookEx: only documented DWM
// caption attributes, our own layered overlay window, out-of-context
// WinEvent notifications, and posted messages (WM_CLOSE /
// WM_SYSCOMMAND) — never SendMessage to a foreign window.
//
// Native Windows caption buttons remain on the right; the overlay
// adds three buttons at the left of the foreground window's
// caption and hides during drags/minimize/fullscreen. Restore
// contract: hide overlay -> unhook WinEvents -> reset DWM
// attributes on every touched window -> (window destroyed with the
// rest at exit). A crash can leave caption colours behind until
// those apps close; nothing else persists.
// ---------------------------------------------------------------------------

/// Bar HWND the WinEvent callback posts to (callback must not touch
/// STATE: it can fire while UI code holds the borrow).
static TITLEBAR_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
/// Current overlay target HWND, for callback-side event filtering
/// (location-change is chatty; only the target's matters).
static TITLEBAR_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn titlebar_winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if window.is_null() || id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 {
        return;
    }
    let target = TITLEBAR_TARGET_HWND.load(Ordering::SeqCst);
    let relevant = event == EVENT_SYSTEM_FOREGROUND
        || window as isize == target
        || event == EVENT_OBJECT_UNCLOAKED;
    if !relevant {
        return;
    }
    let wake = TITLEBAR_WAKE_HWND.load(Ordering::SeqCst);
    if wake != 0 {
        // SAFETY: posting scalars to our own bar window; all state
        // work happens in the handler on the UI thread.
        PostMessageW(
            hwnd(wake),
            WM_TITLEBAR_EVENT,
            event as WPARAM,
            window as LPARAM,
        );
    }
}

/// Install narrow out-of-context WinEvent hooks. Only called while
/// the feature is enabled with a non-empty allowlist; otherwise no
/// hooks exist at all (idle CPU ~0, minimal AV surface).
fn titlebar_install_hooks() {
    let already = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| !s.titlebar.hooks.is_empty())
            .unwrap_or(true)
    });
    if already {
        return;
    }
    let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
    TITLEBAR_WAKE_HWND.store(bar, Ordering::SeqCst);
    let events = [
        EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_MOVESIZESTART,
        EVENT_SYSTEM_MOVESIZEEND,
        EVENT_SYSTEM_MINIMIZESTART,
        EVENT_SYSTEM_MINIMIZEEND,
        EVENT_OBJECT_DESTROY,
        EVENT_OBJECT_HIDE,
        EVENT_OBJECT_LOCATIONCHANGE,
        EVENT_OBJECT_CLOAKED,
        EVENT_OBJECT_UNCLOAKED,
    ];
    let mut hooks = Vec::new();
    for event in events {
        // SAFETY: OUTOFCONTEXT (no DLL is injected anywhere) +
        // SKIPOWNPROCESS; callback only posts a message.
        let hook = unsafe {
            SetWinEventHook(
                event,
                event,
                ptr::null_mut(),
                Some(titlebar_winevent_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if !hook.is_null() {
            hooks.push(hook as isize);
        }
    }
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.titlebar.hooks = hooks;
        }
    });
}

fn titlebar_uninstall_hooks() {
    let hooks = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|s| std::mem::take(&mut s.titlebar.hooks))
            .unwrap_or_default()
    });
    for hook in hooks {
        // SAFETY: hook from SetWinEventHook above, unhooked once.
        unsafe {
            UnhookWinEvent(hook as HWINEVENTHOOK);
        }
    }
}

/// Integrity level of a process. Any failure is `Unknown`, which
/// policy treats exactly like elevated: excluded.
fn process_integrity(pid: u32) -> Integrity {
    // SAFETY: handles checked and closed; token buffer is a stack
    // array sized well past TOKEN_MANDATORY_LABEL + SID.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Integrity::Unknown;
        }
        let mut token: HANDLE = ptr::null_mut();
        let ok = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if ok == 0 || token.is_null() {
            return Integrity::Unknown;
        }
        let mut buffer = [0u8; 256];
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buffer.as_mut_ptr() as *mut c_void,
            buffer.len() as u32,
            &mut returned,
        );
        CloseHandle(token);
        if ok == 0 {
            return Integrity::Unknown;
        }
        let label = &*(buffer.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        if label.Label.Sid.is_null() {
            return Integrity::Unknown;
        }
        let count_ptr = GetSidSubAuthorityCount(label.Label.Sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return Integrity::Unknown;
        }
        let rid_ptr = GetSidSubAuthority(label.Label.Sid, u32::from(*count_ptr - 1));
        if rid_ptr.is_null() {
            return Integrity::Unknown;
        }
        // Mandatory-label RIDs (winnt.h): Low 4096, Medium 8192,
        // MediumPlus 8448, High 12288, System 16384.
        match *rid_ptr {
            0..=8191 => Integrity::Low,
            8192..=12287 => Integrity::Medium,
            12288..=16383 => Integrity::High,
            _ => Integrity::System,
        }
    }
}

/// Extended frame bounds (physical px) via DWM, falling back to
/// GetWindowRect. None when the window is gone.
fn frame_bounds(window: HWND) -> Option<Rect> {
    // SAFETY: rc is a stack RECT filled by the API on success.
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        let hr = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rc as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if hr < 0 && GetWindowRect(window, &mut rc) == 0 {
            return None;
        }
        Some(Rect::new(
            rc.left as f32,
            rc.top as f32,
            (rc.right - rc.left) as f32,
            (rc.bottom - rc.top) as f32,
        ))
    }
}

fn window_is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: stack out-param; failure reads as not cloaked and the
    // visibility checks still apply.
    let hr = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut c_void,
            4,
        )
    };
    hr >= 0 && cloaked != 0
}

/// Fullscreen = frame covers its whole monitor. Maximized windows
/// stop at the work area (taskbar), so they are not fullscreen;
/// with an auto-hide taskbar a maximized window may read as
/// fullscreen and simply loses the overlay until restored.
fn window_is_fullscreen(window: HWND, frame: Rect) -> bool {
    // SAFETY: monitor info struct sized per the API.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return false;
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let m = info.rcMonitor;
        frame.x <= m.left as f32
            && frame.y <= m.top as f32
            && frame.right() >= m.right as f32
            && frame.bottom() >= m.bottom as f32
    }
}

/// Gather policy facts for one window. None only when the window
/// has no owning pid (already destroyed).
fn window_facts(window: HWND) -> Option<(u32, WindowFacts)> {
    // SAFETY: plain queries; every result is checked or has a
    // documented failure value that maps to an exclusion.
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == 0 {
            return None;
        }
        let own_pid = GetCurrentProcessId();
        let exe_path = process_image_name(pid);
        let exe_name = exe_path
            .as_ref()
            .map(|path| path.rsplit(['\\', '/']).next().unwrap_or(path).to_string());
        let mut class_buf = [0u16; 256];
        let class_len = GetClassNameW(window, class_buf.as_mut_ptr(), class_buf.len() as i32);
        let class_name = if class_len > 0 {
            Some(String::from_utf16_lossy(&class_buf[..class_len as usize]))
        } else {
            None
        };
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let frame = frame_bounds(window).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        Some((
            pid,
            WindowFacts {
                exe_name,
                exe_path,
                class_name,
                is_own_process: pid == own_pid,
                is_top_level: GetAncestor(window, GA_ROOT) == window,
                has_owner: !GetWindow(window, GW_OWNER).is_null(),
                has_caption: style & WS_CAPTION == WS_CAPTION,
                is_tool_window: ex_style & WS_EX_TOOLWINDOW != 0,
                is_visible: IsWindowVisible(window) != 0,
                is_cloaked: window_is_cloaked(window),
                is_minimized: IsIconic(window) != 0,
                is_fullscreen: window_is_fullscreen(window, frame),
                integrity: process_integrity(pid),
            },
        ))
    }
}

fn dwm_set_u32(window: HWND, attribute: i32, value: u32) {
    // SAFETY: value is a stack u32; DWM copies it. Failure (old
    // Windows, window gone) is cosmetic and ignored.
    unsafe {
        DwmSetWindowAttribute(
            window,
            attribute as u32,
            &value as *const u32 as *const c_void,
            4,
        );
    }
}

/// Apply caption harmonisation from the current theme tokens.
fn apply_caption_theme(window: HWND, tokens: ThemeTokens) {
    let theme = CaptionTheme::from_tokens(&tokens);
    dwm_set_u32(
        window,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        u32::from(theme.dark_mode),
    );
    dwm_set_u32(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND as u32);
    dwm_set_u32(window, DWMWA_CAPTION_COLOR, colorref(theme.caption));
    dwm_set_u32(window, DWMWA_BORDER_COLOR, colorref(theme.border));
    dwm_set_u32(window, DWMWA_TEXT_COLOR, colorref(theme.text));
}

fn dwm_get_u32(window: HWND, attribute: i32) -> Option<u32> {
    let mut value: u32 = 0;
    // SAFETY: value is a stack u32; DWM writes at most 4 bytes.
    let hr = unsafe {
        DwmGetWindowAttribute(
            window,
            attribute as u32,
            &mut value as *mut u32 as *mut c_void,
            4,
        )
    };
    if hr >= 0 {
        Some(value)
    } else {
        None
    }
}

/// Capture original caption attributes before first harmonisation
/// (audit M4), so an app's own caption colours survive us.
fn capture_caption_theme(window: HWND) -> OriginalCaption {
    OriginalCaption {
        dark_mode: dwm_get_u32(window, DWMWA_USE_IMMERSIVE_DARK_MODE),
        corner: dwm_get_u32(window, DWMWA_WINDOW_CORNER_PREFERENCE),
        caption: dwm_get_u32(window, DWMWA_CAPTION_COLOR),
        border: dwm_get_u32(window, DWMWA_BORDER_COLOR),
        text: dwm_get_u32(window, DWMWA_TEXT_COLOR),
    }
}

/// Restore caption attributes (restore contract, audit M4):
/// original values where they were readable, documented defaults
/// (colours/corner) or the OS preference (immersive dark, which
/// has no default sentinel) where they were not.
fn reset_caption_theme(window: HWND, os_prefers_dark: bool, original: OriginalCaption) {
    dwm_set_u32(
        window,
        DWMWA_CAPTION_COLOR,
        original.caption.unwrap_or(DWMWA_COLOR_DEFAULT),
    );
    dwm_set_u32(
        window,
        DWMWA_BORDER_COLOR,
        original.border.unwrap_or(DWMWA_COLOR_DEFAULT),
    );
    dwm_set_u32(
        window,
        DWMWA_TEXT_COLOR,
        original.text.unwrap_or(DWMWA_COLOR_DEFAULT),
    );
    dwm_set_u32(
        window,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        original.corner.unwrap_or(DWMWCP_DEFAULT as u32),
    );
    dwm_set_u32(
        window,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        original.dark_mode.unwrap_or(u32::from(os_prefers_dark)),
    );
}

/// Harmonise one window if policy allows; register it as touched.
/// Returns the decision for overlay handling.
fn titlebar_evaluate(window: HWND) -> Option<(u32, WindowFacts, Decision)> {
    titlebar_evaluate_inner(window, true)
}

fn titlebar_evaluate_inner(
    window: HWND,
    force_apply: bool,
) -> Option<(u32, WindowFacts, Decision)> {
    let (pid, facts) = window_facts(window)?;
    let (enabled, entries, tokens) = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.settings.titlebar_enabled,
                s.settings.titlebar_allowlist.clone(),
                s.tokens,
            )
        })
    })?;
    let decision = decide(enabled, &entries, &facts);
    if decision.harmonize() {
        let already_touched = STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| {
                    s.titlebar
                        .touched
                        .iter()
                        .any(|(h, p, _)| *h == window as isize && *p == pid)
                })
                .unwrap_or(false)
        });
        // Audit M4: capture originals BEFORE the first set.
        let original = if already_touched {
            OriginalCaption::default()
        } else {
            capture_caption_theme(window)
        };
        // Sweep passes force_apply=false so already-harmonised
        // windows are not re-set every 2 s; foreground/theme paths
        // force it so colours track the theme.
        if force_apply || !already_touched {
            apply_caption_theme(window, tokens);
        }
        if !already_touched {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state
                        .titlebar
                        .touched
                        .push((window as isize, pid, original));
                }
            });
        }
    }
    Some((pid, facts, decision))
}

/// Remember the foreground app for the menu item when it is
/// eligible for opt-in or already allowlisted (so disable stays
/// reachable). Own surfaces never overwrite it.
fn titlebar_capture_foreground(window: HWND) {
    let Some((pid, facts)) = window_facts(window) else {
        return;
    };
    if facts.is_own_process {
        return;
    }
    let allowlisted = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| is_allowlisted(&s.settings.titlebar_allowlist, &facts))
            .unwrap_or(false)
    });
    if !allowlisted && !eligible_for_opt_in(&facts) {
        // Foreground is a real app we must not touch (game, admin,
        // system, custom-caption-only is still eligible...): clear
        // any stale capture so the menu never offers a previous
        // app while this one is in front.
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.titlebar.last_foreground = None;
            }
        });
        return;
    }
    if let (Some(exe_name), Some(exe_path)) = (facts.exe_name, facts.exe_path) {
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.titlebar.last_foreground = Some(ForegroundApp {
                    hwnd: window as isize,
                    pid,
                    exe_name,
                    exe_path,
                });
            }
        });
    }
}

fn titlebar_hide_overlay() {
    let overlay = STATE.with(|cell| {
        cell.borrow_mut().as_mut().map(|s| {
            s.titlebar.layout = None;
            s.overlay_hwnd
        })
    });
    if let Some(overlay) = overlay {
        if overlay != 0 {
            // SAFETY: our overlay window.
            unsafe {
                ShowWindow(hwnd(overlay), SW_HIDE);
            }
        }
    }
}

/// Draw + show the overlay for the current target, or hide it when
/// policy/geometry say no. Recomputed from live window geometry on
/// every call (foreground, location change, drag end, theme).
fn titlebar_refresh_overlay() {
    let snapshot = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.overlay_hwnd,
                s.titlebar.target,
                s.titlebar.overlay.visible(),
                s.titlebar.overlay.hover,
                s.fullscreen_hidden,
            )
        })
    });
    let Some((overlay_hwnd, target, state_visible, hover, shell_fullscreen)) = snapshot else {
        return;
    };
    if !state_visible || shell_fullscreen {
        titlebar_hide_overlay();
        return;
    }
    let Some((target_hwnd, target_pid)) = target else {
        titlebar_hide_overlay();
        return;
    };
    // Re-validate identity: HWNDs get reused, and the overlay must
    // never sit on (or message) a different process's window.
    let window = hwnd(target_hwnd);
    // SAFETY: plain queries on the candidate target.
    let (still_valid, minimized, cloaked) = unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(window, &mut pid);
        (
            IsWindow(window) != 0 && pid == target_pid && GetForegroundWindow() == window,
            IsIconic(window) != 0,
            window_is_cloaked(window),
        )
    };
    if !still_valid || minimized || cloaked {
        titlebar_hide_overlay();
        return;
    }
    let Some(frame) = frame_bounds(window) else {
        titlebar_hide_overlay();
        return;
    };
    if window_is_fullscreen(window, frame) {
        titlebar_hide_overlay();
        return;
    }
    // SAFETY: DPI query; 0 means unknown, treated as 96.
    let dpi = unsafe { GetDpiForWindow(window) };
    let dpi = if dpi == 0 { 96 } else { dpi };
    let scale = dpi as f32 / 96.0;
    // SAFETY: metric queries for the target's DPI.
    let caption_height = unsafe {
        (GetSystemMetricsForDpi(SM_CYCAPTION, dpi)
            + 2 * GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)) as f32
    };
    let Some(layout) = TrafficLayout::layout(frame, caption_height, scale) else {
        titlebar_hide_overlay();
        return;
    };
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.titlebar.layout = Some(layout);
        }
    });
    // Draw at the target's DPI: canvas logical units are 96-DPI px,
    // present() multiplies by the canvas scale.
    let logical_w = layout.rect.width / scale;
    let logical_h = layout.rect.height / scale;
    let Some(mut canvas) = Canvas::new_cpu(logical_w, logical_h, scale) else {
        return;
    };
    let colors = [
        Color::rgba(255, 95, 86, 255),
        Color::rgba(254, 188, 46, 255),
        Color::rgba(40, 200, 64, 255),
    ];
    let glyphs = ["×", "−", "+"];
    for (index, button) in TRAFFIC_BUTTONS.iter().enumerate() {
        let (cx, cy) = layout.centers[index];
        let diameter = layout.radius * 2.0 / scale;
        let rect = Rect::new(
            (cx - layout.rect.x) / scale - diameter / 2.0,
            (cy - layout.rect.y) / scale - diameter / 2.0,
            diameter,
            diameter,
        );
        let mut color = colors[index];
        if hover.is_some() && hover != Some(*button) {
            color.a = 200;
        }
        canvas.fill_rounded(rect, diameter / 2.0, color);
        if hover == Some(*button) {
            canvas.draw_text(
                glyphs[index],
                rect,
                10.0,
                true,
                Color::rgba(40, 30, 30, 255),
                true,
            );
        }
    }
    canvas.present(
        hwnd(overlay_hwnd),
        layout.rect.x / scale,
        layout.rect.y / scale,
    );
    // SAFETY: our overlay; topmost + no-activate, so it never
    // steals focus from the app it decorates.
    unsafe {
        SetWindowPos(
            hwnd(overlay_hwnd),
            HWND_TOPMOST,
            layout.rect.x.round() as i32,
            layout.rect.y.round() as i32,
            layout.rect.width.round() as i32,
            layout.rect.height.round() as i32,
            SWP_NOACTIVATE,
        );
        ShowWindow(hwnd(overlay_hwnd), SW_SHOWNOACTIVATE);
    }
}

/// Foreground changed: capture for the menu, harmonise if allowed,
/// retarget/hide the overlay.
fn titlebar_on_foreground(window: HWND) {
    titlebar_capture_foreground(window);
    let enabled = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.settings.titlebar_enabled && !s.settings.titlebar_allowlist.is_empty())
            .unwrap_or(false)
    });
    if !enabled {
        return;
    }
    // Hide first: the overlay must never linger over the previous
    // app while the new foreground is evaluated.
    titlebar_hide_overlay();
    match titlebar_evaluate(window) {
        Some((pid, _facts, decision)) => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.target = Some((window as isize, pid));
                    state.titlebar.overlay.apply(OverlayEvent::Foreground {
                        target: window as isize as i64,
                        policy_allows: decision.overlay(),
                    });
                }
            });
            TITLEBAR_TARGET_HWND.store(window as isize, Ordering::SeqCst);
        }
        None => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.target = None;
                    state.titlebar.overlay.apply(OverlayEvent::ForegroundLost);
                }
            });
            TITLEBAR_TARGET_HWND.store(0, Ordering::SeqCst);
        }
    }
    titlebar_refresh_overlay();
}

/// WinEvent handler (UI thread, via WM_TITLEBAR_EVENT).
fn titlebar_on_event(event: u32, window: HWND) {
    match event {
        EVENT_SYSTEM_FOREGROUND => titlebar_on_foreground(window),
        EVENT_SYSTEM_MOVESIZESTART => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.overlay.apply(OverlayEvent::DragStarted);
                }
            });
            titlebar_hide_overlay();
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.overlay.apply(OverlayEvent::DragEnded);
                }
            });
            titlebar_refresh_overlay();
        }
        EVENT_SYSTEM_MINIMIZESTART => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.overlay.apply(OverlayEvent::Minimized);
                }
            });
            titlebar_hide_overlay();
        }
        EVENT_SYSTEM_MINIMIZEEND => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.overlay.apply(OverlayEvent::Restored);
                }
            });
            titlebar_refresh_overlay();
        }
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE => {
            let is_target = STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.titlebar.target.map(|(h, _)| h) == Some(window as isize))
                    .unwrap_or(false)
            });
            if is_target {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.titlebar.target = None;
                        state.titlebar.overlay.apply(OverlayEvent::TargetDestroyed);
                        state
                            .titlebar
                            .touched
                            .retain(|(h, _, _)| *h != window as isize);
                    }
                });
                TITLEBAR_TARGET_HWND.store(0, Ordering::SeqCst);
                titlebar_hide_overlay();
            }
        }
        EVENT_OBJECT_CLOAKED => {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.titlebar.overlay.apply(OverlayEvent::Cloaked);
                }
            });
            titlebar_hide_overlay();
        }
        EVENT_OBJECT_UNCLOAKED => {
            // SAFETY: plain foreground query.
            if unsafe { GetForegroundWindow() } == window {
                titlebar_on_foreground(window);
            }
        }
        EVENT_OBJECT_LOCATIONCHANGE => titlebar_refresh_overlay(),
        _ => {}
    }
}

struct SweepContext {
    windows: Vec<(isize, u32)>,
}

unsafe extern "system" fn titlebar_enum_proc(window: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut SweepContext);
    if ctx.windows.len() >= 512 {
        return 0;
    }
    if IsWindowVisible(window) != 0 {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if pid != 0 {
            ctx.windows.push((window as isize, pid));
        }
    }
    1
}

/// Periodic harmonisation sweep (piggybacks the 2 s running timer,
/// only while enabled): newly opened windows of allowlisted apps
/// get harmonised, windows that stop being allowed get reset, dead
/// registry entries are pruned. Exe-name pre-filter keeps the cost
/// off non-allowlisted windows.
fn titlebar_sweep() {
    let (enabled, names) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                (
                    s.settings.titlebar_enabled,
                    s.settings
                        .titlebar_allowlist
                        .iter()
                        .map(|e| e.exe_name.clone())
                        .collect::<Vec<String>>(),
                )
            })
            .unwrap_or((false, Vec::new()))
    });
    if !enabled || names.is_empty() {
        return;
    }
    let mut ctx = SweepContext {
        windows: Vec::new(),
    };
    // SAFETY: EnumWindows is synchronous; ctx outlives it.
    unsafe {
        EnumWindows(
            Some(titlebar_enum_proc),
            &mut ctx as *mut SweepContext as LPARAM,
        );
    }
    let mut path_cache: HashMap<u32, Option<String>> = HashMap::new();
    for (raw, pid) in ctx.windows {
        let path = path_cache
            .entry(pid)
            .or_insert_with(|| process_image_name(pid))
            .clone();
        let Some(path) = path else { continue };
        let name = path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&path)
            .to_ascii_lowercase();
        if !names.contains(&name) {
            continue;
        }
        let window = hwnd(raw);
        if let Some((_pid, _facts, decision)) = titlebar_evaluate_inner(window, false) {
            if !decision.harmonize() {
                // Reset only on a real policy change; transient
                // states (fullscreen/cloaked/hidden) keep their
                // colours and simply lose the overlay.
                let transient = matches!(
                    decision,
                    Decision::Excluded(
                        ExcludeReason::Fullscreen | ExcludeReason::NotVisibleOrCloaked
                    )
                );
                if !transient {
                    titlebar_reset_window(raw, pid);
                }
            }
        }
    }
    // Prune touched entries whose window died or was reused.
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.titlebar.touched.retain(|(raw, pid, _)| {
                let window = hwnd(*raw);
                // SAFETY: plain queries; reused HWND = different pid.
                unsafe {
                    if IsWindow(window) == 0 {
                        return false;
                    }
                    let mut current: u32 = 0;
                    GetWindowThreadProcessId(window, &mut current);
                    current == *pid
                }
            });
        }
    });
}

/// Reset one touched window and drop it from the registry.
fn titlebar_reset_window(raw: isize, pid: u32) {
    let found = STATE.with(|cell| {
        cell.borrow_mut().as_mut().and_then(|state| {
            let original = state
                .titlebar
                .touched
                .iter()
                .find(|(h, p, _)| *h == raw && *p == pid)
                .map(|(_, _, original)| *original);
            state
                .titlebar
                .touched
                .retain(|(h, p, _)| !(*h == raw && *p == pid));
            original.map(|original| (state.os_prefers_dark, original))
        })
    });
    if let Some((os_dark, original)) = found {
        // Validate identity before messaging DWM about the window.
        let window = hwnd(raw);
        // SAFETY: plain queries.
        let valid = unsafe {
            let mut current: u32 = 0;
            GetWindowThreadProcessId(window, &mut current);
            IsWindow(window) != 0 && current == pid
        };
        if valid {
            reset_caption_theme(window, os_dark, original);
        }
    }
}

/// Re-apply caption colours after a theme change.
fn titlebar_reapply_theme() {
    let snapshot = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.settings.titlebar_enabled,
                s.titlebar.touched.clone(),
                s.tokens,
            )
        })
    });
    let Some((enabled, touched, tokens)) = snapshot else {
        return;
    };
    if !enabled {
        return;
    }
    for (raw, pid, _original) in touched {
        let window = hwnd(raw);
        // SAFETY: plain identity query before touching attributes.
        let valid = unsafe {
            let mut current: u32 = 0;
            GetWindowThreadProcessId(window, &mut current);
            IsWindow(window) != 0 && current == pid
        };
        if valid {
            apply_caption_theme(window, tokens);
        }
    }
    titlebar_refresh_overlay();
}

/// Restore-on-exit contract, in order: hide overlay, unhook
/// WinEvents, reset every touched window. Idempotent; called from
/// quit() and again after the message loop for bypass paths.
fn titlebar_shutdown() {
    titlebar_hide_overlay();
    titlebar_uninstall_hooks();
    TITLEBAR_TARGET_HWND.store(0, Ordering::SeqCst);
    let (touched, os_dark) = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|s| {
                s.titlebar.target = None;
                s.titlebar.overlay.apply(OverlayEvent::ForegroundLost);
                (std::mem::take(&mut s.titlebar.touched), s.os_prefers_dark)
            })
            .unwrap_or_default()
    });
    for (raw, pid, original) in touched {
        let window = hwnd(raw);
        // SAFETY: identity check before resetting attributes.
        let valid = unsafe {
            let mut current: u32 = 0;
            GetWindowThreadProcessId(window, &mut current);
            IsWindow(window) != 0 && current == pid
        };
        if valid {
            reset_caption_theme(window, os_dark, original);
        }
    }
}

/// Menu state for the per-app title-bar item.
fn titlebar_menu_state(state: &AppState) -> TitlebarMenuState {
    match &state.titlebar.last_foreground {
        Some(app) => {
            let facts = WindowFacts {
                exe_name: Some(app.exe_name.clone()),
                exe_path: Some(app.exe_path.clone()),
                ..WindowFacts::default()
            };
            TitlebarMenuState {
                app_label: Some(app.exe_name.clone()),
                enabled_for_app: state.settings.titlebar_enabled
                    && is_allowlisted(&state.settings.titlebar_allowlist, &facts),
            }
        }
        None => TitlebarMenuState::default(),
    }
}

/// Zylunara menu action: enable/disable title bars for the captured
/// foreground app. Persists settings (when writable), installs or
/// removes hooks, harmonises/resets immediately.
fn toggle_titlebar_app() {
    close_panel();
    let Some(app) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|s| s.titlebar.last_foreground.clone())
    }) else {
        return;
    };
    // Re-validate the captured window before changing policy for it:
    // same HWND, same pid, still eligible or already allowlisted.
    let window = hwnd(app.hwnd);
    let Some((pid, facts)) = window_facts(window) else {
        return;
    };
    if pid != app.pid {
        return;
    }
    let currently = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| {
                s.settings.titlebar_enabled
                    && is_allowlisted(&s.settings.titlebar_allowlist, &facts)
            })
            .unwrap_or(false)
    });
    if !currently && !eligible_for_opt_in(&facts) {
        return;
    }
    let saved = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        if currently {
            state.settings.titlebar_allowlist.retain(|entry| {
                !(entry.exe_name == app.exe_name.to_ascii_lowercase()
                    && entry
                        .exe_path
                        .as_deref()
                        .map(|p| p.eq_ignore_ascii_case(&app.exe_path.replace('\\', "/")))
                        .unwrap_or(true))
            });
            if state.settings.titlebar_allowlist.is_empty() {
                state.settings.titlebar_enabled = false;
            }
        } else {
            state.settings.titlebar_enabled = true;
            let entry = AllowlistEntry::new(&app.exe_name, Some(&app.exe_path), true, true);
            if !state.settings.titlebar_allowlist.contains(&entry) {
                state.settings.titlebar_allowlist.push(entry);
            }
        }
        state.settings.sanitize();
        Some((
            state.settings.clone(),
            state.settings_path.clone(),
            state.settings_writable,
        ))
    });
    if let Some((settings, path, writable)) = saved {
        if writable {
            if let Some(path) = path {
                save_settings_fields(
                    &settings,
                    &path,
                    &["titlebar_enabled", "titlebar_allowlist"],
                );
            }
        } else {
            eprintln!(
                "Zylunara: settings.toml tidak bisa dibaca, pilihan title bar hanya sesi ini"
            );
        }
    }
    let active = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.settings.titlebar_enabled && !s.settings.titlebar_allowlist.is_empty())
            .unwrap_or(false)
    });
    if active {
        titlebar_install_hooks();
        titlebar_sweep();
        // SAFETY: plain foreground query for overlay retargeting.
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_null() {
            titlebar_on_foreground(foreground);
        }
    } else {
        // Feature fully off: full restore contract.
        titlebar_shutdown();
    }
    if currently {
        // Reset this app's windows even if other apps stay enabled.
        let touched = STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| s.titlebar.touched.clone())
                .unwrap_or_default()
        });
        for (raw, pid, _original) in touched {
            if let Some((_p, facts)) = window_facts(hwnd(raw)) {
                if facts
                    .exe_path
                    .as_deref()
                    .map(|p| p.eq_ignore_ascii_case(&app.exe_path))
                    .unwrap_or(false)
                {
                    titlebar_reset_window(raw, pid);
                }
            }
        }
        titlebar_hide_overlay();
    }
    push_internal_notification("notifications.internal.titlebar", &app.exe_name);
    draw_bar();
}

/// Overlay click: validate target + policy again, then post the
/// action message only. Never SendMessage, never terminate.
fn titlebar_overlay_click(button: TrafficButton) {
    let target = STATE.with(|cell| cell.borrow().as_ref().and_then(|s| s.titlebar.target));
    let Some((raw, pid)) = target else {
        return;
    };
    let window = hwnd(raw);
    let Some((current_pid, _facts, decision)) = titlebar_evaluate(window) else {
        return;
    };
    // SAFETY: foreground query.
    if current_pid != pid || !decision.overlay() || unsafe { GetForegroundWindow() } != window {
        titlebar_hide_overlay();
        return;
    }
    // SAFETY: zoom state query, then a posted message only. The app
    // decides what WM_CLOSE / SC_* mean (save prompts etc. intact).
    unsafe {
        let zoomed = IsZoomed(window) != 0;
        match action_for(button, zoomed) {
            TitlebarAction::Close => {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
            TitlebarAction::Minimize => {
                PostMessageW(window, WM_SYSCOMMAND, SC_MINIMIZE as WPARAM, 0);
            }
            TitlebarAction::Maximize => {
                PostMessageW(window, WM_SYSCOMMAND, SC_MAXIMIZE as WPARAM, 0);
            }
            TitlebarAction::Restore => {
                PostMessageW(window, WM_SYSCOMMAND, SC_RESTORE as WPARAM, 0);
            }
        }
    }
    if matches!(button, TrafficButton::Close | TrafficButton::Minimize) {
        titlebar_hide_overlay();
    }
}

/// Show/hide bar+Dock from the combined fullscreen state (AppBar
/// callback OR slow-timer fallback). Entering fullscreen also
/// closes any open panel/search so nothing floats over a game.
fn apply_fullscreen_visibility() {
    let handles = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        let fullscreen = state.appbar_fullscreen || state.fallback_fullscreen;
        if state.fullscreen_hidden == fullscreen {
            return None;
        }
        state.fullscreen_hidden = fullscreen;
        Some((
            state.bar_hwnd,
            state.dock_hwnd,
            state.settings.menu_bar_visible,
            fullscreen,
        ))
    });
    if let Some((bar, dock, bar_visible, fullscreen)) = handles {
        if fullscreen {
            close_panel();
            close_search(false);
            close_control();
        }
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state
                    .titlebar
                    .overlay
                    .apply(OverlayEvent::ShellFullscreenHidden(fullscreen));
            }
        });
        if fullscreen {
            titlebar_hide_overlay();
        } else {
            titlebar_refresh_overlay();
        }
        // SAFETY: our windows.
        unsafe {
            if bar_visible {
                ShowWindow(
                    hwnd(bar),
                    if fullscreen {
                        SW_HIDE
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
            }
            ShowWindow(
                hwnd(dock),
                if fullscreen {
                    SW_HIDE
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
        }
        if !fullscreen {
            draw_bar();
            draw_dock();
        }
    }
}

fn refresh_running() {
    let (cache, entries) = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| (state.pid_cache.clone(), state.dock_items.clone()))
            .unwrap_or_default()
    });
    let mut ctx = EnumContext {
        windows: Vec::new(),
        seen_pids: HashSet::new(),
        // SAFETY: plain query, hoisted out of the enumeration.
        own_pid: unsafe { GetCurrentProcessId() },
        cache,
        entries,
    };
    // SAFETY: enum_window_proc receives this context via lparam and
    // EnumWindows is synchronous.
    unsafe {
        EnumWindows(
            Some(enum_window_proc),
            &mut ctx as *mut EnumContext as LPARAM,
        );
    }
    let flags = running_flags_entries(&ctx.entries, &ctx.windows);

    // Foreground process: drives the registered Files menu and the
    // fullscreen fallback (foreground window covering the whole
    // primary screen, not ours, not the desktop).
    // SAFETY: plain queries on the foreground window handle.
    let (foreground_pid, foreground_fullscreen) = unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            (0, false)
        } else {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(fg, &mut pid);
            let mut rc: RECT = std::mem::zeroed();
            let covers = GetWindowRect(fg, &mut rc) != 0
                && rc.left <= 0
                && rc.top <= 0
                && rc.right >= GetSystemMetrics(SM_CXSCREEN)
                && rc.bottom >= GetSystemMetrics(SM_CYSCREEN);
            (pid, covers && pid != ctx.own_pid)
        }
    };

    let (dock_changed, foreground_is_explorer) = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) => {
                let foreground_is_explorer = ctx
                    .cache
                    .get(&foreground_pid)
                    .map(|name| {
                        name.rsplit(['\\', '/'])
                            .next()
                            .unwrap_or(name)
                            .eq_ignore_ascii_case("explorer.exe")
                    })
                    .unwrap_or(false);
                // Prune the PID cache to processes still alive.
                ctx.cache.retain(|pid, _| ctx.seen_pids.contains(pid));
                state.pid_cache = std::mem::take(&mut ctx.cache);
                let dock_changed = state.running != flags;
                if dock_changed {
                    state.running = flags;
                }
                // Foreground/fullscreen state applied below via
                // apply_foreground_state (shared with the light
                // WinEvent foreground refresh).
                (dock_changed, foreground_is_explorer)
            }
            None => (false, false),
        }
    });
    let bar_changed = apply_foreground_state(
        foreground_pid,
        foreground_fullscreen,
        foreground_is_explorer,
    );
    apply_fullscreen_visibility();
    // Phase 6: keep the menu's foreground app fresh and harmonise
    // newly opened windows of allowlisted apps (no-op while off).
    // SAFETY: plain foreground query.
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.is_null() {
        titlebar_capture_foreground(foreground);
    }
    titlebar_sweep();
    if dock_changed {
        draw_dock();
    }
    if bar_changed {
        draw_bar();
    }
}

// ---------------------------------------------------------------------------
// Running indicators via WinEvent (Phase 9.1): out-of-context hooks
// notify window create/destroy/show/hide/name/foreground changes;
// a core debounce gate coalesces bursts into one EnumWindows
// refresh ~200 ms later. Install is all-or-nothing: any failure
// keeps the exact 2 s polling behavior. On success the poll
// becomes a 30 s safety sweep. Semantics (minimized/cloaked =
// running, Program Manager excluded, exact-title fallback) are
// unchanged — events only change when refresh_running runs.
// ---------------------------------------------------------------------------

static RUNNING_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
static RUNNING_PENDING: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn running_winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if window.is_null() || id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 {
        return;
    }
    // Foreground-class events always post (fullscreen/menu must
    // not wait); the rest coalesce to one pending message so a
    // window-creation storm posts once.
    let immediate = matches!(
        event,
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MOVESIZEEND | EVENT_SYSTEM_DESKTOPSWITCH
    );
    if !immediate && RUNNING_PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let wake = RUNNING_WAKE_HWND.load(Ordering::SeqCst);
    if wake != 0 {
        // SAFETY: posting scalars to our bar; no STATE access.
        PostMessageW(
            hwnd(wake),
            WM_RUNNING_EVENT,
            event as WPARAM,
            window as LPARAM,
        );
    } else if !immediate {
        RUNNING_PENDING.store(false, Ordering::SeqCst);
    }
}

/// Install running hooks. Returns true on full success (caller
/// then arms the 30 s safety sweep instead of 2 s polling).
fn running_install_hooks() -> bool {
    let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
    if bar == 0 {
        return false;
    }
    RUNNING_WAKE_HWND.store(bar, Ordering::SeqCst);
    // One hook per range: create..hide, namechange, foreground,
    // movesize-end, desktop-switch. Deliberately NOT
    // locationchange (chatty) or minimize (minimized = running).
    let ranges = [
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
    ];
    let mut hooks = Vec::new();
    for (min, max) in ranges {
        // SAFETY: OUTOFCONTEXT + SKIPOWNPROCESS; callback posts only.
        let hook = unsafe {
            SetWinEventHook(
                min,
                max,
                ptr::null_mut(),
                Some(running_winevent_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_null() {
            // All-or-nothing: unhook partial set, keep polling.
            for installed in hooks {
                // SAFETY: hook from SetWinEventHook, unhooked once.
                unsafe { UnhookWinEvent(installed as HWINEVENTHOOK) };
            }
            RUNNING_WAKE_HWND.store(0, Ordering::SeqCst);
            eprintln!("Zylunara: hook indikator gagal dipasang; tetap polling 2 detik.");
            return false;
        }
        hooks.push(hook as isize);
    }
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.running_hooks = hooks;
        }
    });
    true
}

fn running_uninstall_hooks() {
    RUNNING_WAKE_HWND.store(0, Ordering::SeqCst);
    RUNNING_PENDING.store(false, Ordering::SeqCst);
    let (hooks, bar) = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|s| {
                s.running_gate.reset();
                (std::mem::take(&mut s.running_hooks), s.bar_hwnd)
            })
            .unwrap_or_default()
    });
    for hook in hooks {
        // SAFETY: hook from SetWinEventHook, unhooked once.
        unsafe { UnhookWinEvent(hook as HWINEVENTHOOK) };
    }
    if bar != 0 {
        // SAFETY: killing our debounce timer.
        unsafe { KillTimer(hwnd(bar), TIMER_RUNNING_DEBOUNCE) };
    }
}

fn running_now_ms() -> u64 {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.control_epoch.elapsed().as_millis() as u64)
            .unwrap_or(0)
    })
}

/// Schedule a debounced full refresh; SetTimer failure refreshes
/// immediately (fail open, never stale).
fn running_schedule_refresh() {
    let now = running_now_ms();
    let (delay, bar) = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|s| (s.running_gate.on_event(now), s.bar_hwnd))
            .unwrap_or((None, 0))
    });
    if let Some(delay) = delay {
        // SAFETY: our window/timer id.
        if unsafe { SetTimer(hwnd(bar), TIMER_RUNNING_DEBOUNCE, delay.max(1) as u32, None) } == 0 {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.running_gate.reset();
                }
            });
            refresh_running();
            check_alarms();
            arm_snooze_timer();
        }
    }
}

fn window_title(window: HWND) -> String {
    // SAFETY: plain title query on a (possibly foreign) window.
    unsafe {
        let len = GetWindowTextLengthW(window);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(window, buf.as_mut_ptr(), buf.len() as i32);
        if copied <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }
}

/// WM_RUNNING_EVENT handler (UI thread).
fn running_on_event(event: u32, window: HWND) {
    RUNNING_PENDING.store(false, Ordering::SeqCst);
    match event {
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MOVESIZEEND | EVENT_SYSTEM_DESKTOPSWITCH => {
            // Immediate light refresh: fullscreen hide and the
            // foreground-app menu must not wait for debounce.
            refresh_foreground();
            running_schedule_refresh();
        }
        EVENT_OBJECT_NAMECHANGE => {
            // Pre-filter: a known non-target, non-explorer process
            // renaming its title can only matter if the new title
            // exactly matches a Dock label. Without this, browsers
            // renaming constantly would re-arm debounce forever.
            // SAFETY: plain pid query.
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(window, &mut pid) };
            // Checks run inside the shared STATE borrow: no
            // DockEntry clone on this chatty path.
            let schedule = STATE.with(|cell| {
                let borrowed = cell.borrow();
                match borrowed.as_ref() {
                    Some(state) => match state.pid_cache.get(&pid) {
                        Some(name)
                            if !is_entry_process(&state.dock_items, name)
                                && !name
                                    .rsplit(['\\', '/'])
                                    .next()
                                    .unwrap_or(name)
                                    .eq_ignore_ascii_case("explorer.exe") =>
                        {
                            title_matches_any_entry(&state.dock_items, &window_title(window))
                        }
                        _ => true,
                    },
                    None => true,
                }
            });
            if schedule {
                running_schedule_refresh();
            }
        }
        _ => {
            // Create/show/destroy/hide: evict the pid from the
            // cache first (PID-reuse staleness), then refresh.
            // SAFETY: plain pid query; destroyed windows may fail.
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(window, &mut pid) };
            if pid != 0 {
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.pid_cache.remove(&pid);
                    }
                });
            }
            running_schedule_refresh();
        }
    }
}

/// TIMER_RUNNING_DEBOUNCE handler.
fn running_on_debounce_timer() {
    let bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
    if bar != 0 {
        // SAFETY: one-shot timer, kill before re-arm/refresh.
        unsafe { KillTimer(hwnd(bar), TIMER_RUNNING_DEBOUNCE) };
    }
    let now = running_now_ms();
    let (fire, rearm) = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .map(|s| {
                let fire = s.running_gate.on_timer(now);
                let rearm = if fire {
                    None
                } else {
                    s.running_gate.pending_delay(now)
                };
                (fire, rearm)
            })
            .unwrap_or((false, None))
    });
    if fire {
        refresh_running();
    } else if let Some(delay) = rearm {
        // SAFETY: our window/timer id.
        if unsafe { SetTimer(hwnd(bar), TIMER_RUNNING_DEBOUNCE, delay.max(1) as u32, None) } == 0 {
            STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.running_gate.reset();
                }
            });
            refresh_running();
        }
    }
}

/// Apply foreground facts to state; returns bar_changed.
fn apply_foreground_state(
    foreground_pid: u32,
    foreground_fullscreen: bool,
    foreground_is_explorer: bool,
) -> bool {
    STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) => {
                let foreground_app = state
                    .registered_apps
                    .iter()
                    .find(|app| app.pid == foreground_pid && foreground_pid != 0);
                let is_files = foreground_app
                    .map(|app| app.app_id == "app.files")
                    .unwrap_or(false);
                let new_foreground_pid = foreground_app.map(|app| app.pid).unwrap_or(0);
                let bar_changed = state.foreground_app_pid != new_foreground_pid;
                state.foreground_app_pid = new_foreground_pid;
                state.fallback_fullscreen = !state.appbar_registered
                    && foreground_fullscreen
                    && !is_files
                    && !foreground_is_explorer;
                bar_changed
            }
            None => false,
        }
    })
}

/// Light foreground refresh (no EnumWindows): foreground-app
/// menu, fullscreen fallback, titlebar capture.
fn refresh_foreground() {
    // SAFETY: plain queries on the foreground window.
    let (foreground, foreground_pid, covers) = unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            (fg, 0, false)
        } else {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(fg, &mut pid);
            let mut rc: RECT = std::mem::zeroed();
            let covers = GetWindowRect(fg, &mut rc) != 0
                && rc.left <= 0
                && rc.top <= 0
                && rc.right >= GetSystemMetrics(SM_CXSCREEN)
                && rc.bottom >= GetSystemMetrics(SM_CYSCREEN);
            (fg, pid, covers)
        }
    };
    // SAFETY: plain query.
    let own_pid = unsafe { GetCurrentProcessId() };
    let is_explorer = STATE
        .with(|cell| {
            cell.borrow()
                .as_ref()
                .and_then(|s| s.pid_cache.get(&foreground_pid).cloned())
        })
        .or_else(|| process_image_name(foreground_pid))
        .map(|name| {
            name.rsplit(['\\', '/'])
                .next()
                .unwrap_or(&name)
                .eq_ignore_ascii_case("explorer.exe")
        })
        .unwrap_or(false);
    let bar_changed = apply_foreground_state(
        foreground_pid,
        covers && foreground_pid != own_pid,
        is_explorer,
    );
    apply_fullscreen_visibility();
    if !foreground.is_null() {
        titlebar_capture_foreground(foreground);
    }
    if bar_changed {
        let _ = draw_bar();
    }
    follow_foreground_monitor(foreground);
}

// ---------------------------------------------------------------------------
// Quick search (Phase 3): catalog, panel, hotkey.
//
// Catalog sources, all bounded and in-memory only (never written to
// disk, never sent anywhere): Dock targets, curated settings/action
// entries, common folders, Start Menu .lnk shortcuts (per-user then
// all-users), and a bounded walk of Desktop/Documents/Downloads.
// Indexing runs on a background thread; the panel always searches
// the last completed catalog, so opening is instant. Launch payloads
// are absolute paths from enumeration (or ms-settings: URIs) — never
// bare names from index data.
// ---------------------------------------------------------------------------

fn search_usage_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| {
        PathBuf::from(appdata)
            .join("Zylunara")
            .join("search-usage.txt")
    })
}

fn now_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Load usage stats. A file with parse warnings is treated as
/// not writable: it is never overwritten (newer format or
/// user-edited), ordering just runs from what parsed cleanly.
fn load_search_usage() -> (UsageStats, bool) {
    let Some(path) = search_usage_path() else {
        return (UsageStats::new(), false);
    };
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() > 256 * 1024 => (UsageStats::new(), false),
        Ok(_) => match std::fs::read_to_string(&path) {
            Ok(text) => {
                let (stats, warnings) = UsageStats::parse_text(&text);
                (stats, warnings == 0)
            }
            Err(_) => (UsageStats::new(), false),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (UsageStats::new(), true),
        Err(_) => (UsageStats::new(), false),
    }
}

fn record_search_usage(entry_id: &str) {
    let snapshot = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        state.search_usage.record(entry_id, now_unix_seconds());
        if state.search_usage_writable {
            Some(state.search_usage.to_text())
        } else {
            None
        }
    });
    let Some(text) = snapshot else {
        return;
    };
    let Some(path) = search_usage_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Atomic temp + rename, same pattern as settings.
    let tmp = path.with_extension(format!("txt.tmp-{}", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn suggestion_ids() -> Vec<String> {
    let mut ids: Vec<String> = DEFAULT_TARGETS.iter().map(|t| t.id.to_string()).collect();
    ids.push("app.clock".to_string());
    ids.push("app.monitor".to_string());
    ids.push("setting.wifi".to_string());
    ids.push("action.theme".to_string());
    ids
}

fn dock_catalog(locale: Locale) -> Vec<CatalogEntry> {
    DEFAULT_TARGETS
        .iter()
        .map(|target| {
            let mut entry = SearchEntry::new(target.id, target.label(locale), EntryKind::App);
            entry.subtitle = match locale {
                Locale::Id => "Aplikasi".to_string(),
                Locale::En => "App".to_string(),
            };
            entry.keywords = vec![
                target.label(Locale::Id).into_owned(),
                target.label(Locale::En).into_owned(),
                target.command.trim_end_matches(".exe").to_string(),
            ];
            let launch = if target.id == "app.explorer" {
                SearchLaunch::Shell(match files_exe_path() {
                    Some(path) => path.to_string_lossy().into_owned(),
                    None => resolve_builtin_command(target.command),
                })
            } else if let Some(argv) = builtin_argv(target.id) {
                if apps_exe_path().is_some() {
                    SearchLaunch::App(argv)
                } else {
                    SearchLaunch::Shell(resolve_builtin_command(target.command))
                }
            } else {
                SearchLaunch::Shell(resolve_builtin_command(target.command))
            };
            CatalogEntry {
                entry,
                launch,
                target_path: None,
            }
        })
        .collect()
}

fn settings_catalog(locale: Locale) -> Vec<CatalogEntry> {
    SETTINGS_ENTRIES
        .iter()
        .map(|item| CatalogEntry {
            entry: item.to_search_entry(locale),
            launch: match item.target {
                SettingsTarget::Uri(uri) => SearchLaunch::Shell(uri.to_string()),
                SettingsTarget::Action(slug) => SearchLaunch::Action(slug),
            },
            target_path: None,
        })
        .collect()
}

fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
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
    // SAFETY: paired with the SHGetKnownFolderPath allocation.
    unsafe { CoTaskMemFree(raw as *const c_void) };
    let path = PathBuf::from(text);
    if path.is_absolute() {
        Some(path)
    } else {
        None
    }
}

fn folder_catalog(locale: Locale) -> Vec<CatalogEntry> {
    // Known Folders, not %USERPROFILE% guessing: Desktop/Documents/
    // Downloads are commonly redirected (OneDrive) and the search
    // catalog must point where the user's files actually are.
    let folders = [
        (
            "folder.home",
            "Rumah",
            "Home",
            known_folder(&FOLDERID_Profile),
            &["home", "rumah", "pengguna", "user"][..],
        ),
        (
            "folder.desktop",
            "Desktop",
            "Desktop",
            known_folder(&FOLDERID_Desktop),
            &["desktop", "meja"][..],
        ),
        (
            "folder.documents",
            "Dokumen",
            "Documents",
            known_folder(&FOLDERID_Documents),
            &["documents", "dokumen", "document"][..],
        ),
        (
            "folder.downloads",
            "Unduhan",
            "Downloads",
            known_folder(&FOLDERID_Downloads),
            &["downloads", "unduhan", "download"][..],
        ),
    ];
    folders
        .into_iter()
        .filter_map(|(id, title_id, title_en, path, keywords)| {
            let path = path.filter(|p| p.is_dir())?;
            Some((id, title_id, title_en, path, keywords))
        })
        .map(|(id, title_id, title_en, path, keywords)| {
            let mut entry = SearchEntry::new(
                id,
                if locale == Locale::Id {
                    title_id
                } else {
                    title_en
                },
                EntryKind::Folder,
            );
            entry.subtitle = path.to_string_lossy().into_owned();
            entry.keywords = keywords.iter().map(|k| k.to_string()).collect();
            CatalogEntry {
                entry,
                launch: SearchLaunch::Shell(path.to_string_lossy().into_owned()),
                target_path: None,
            }
        })
        .collect()
}

/// Suggestions-only catalog, built synchronously at startup so the
/// panel can open instantly before the first index finishes.
fn base_catalog(locale: Locale) -> Vec<CatalogEntry> {
    let mut catalog = dock_catalog(locale);
    catalog.extend(builtin_catalog(locale));
    catalog.extend(settings_catalog(locale));
    catalog.extend(folder_catalog(locale));
    catalog
}

/// Jam/Terminal/Monitor Aktivitas search entries (Phase 7), only
/// when zylunara-apps.exe is installed beside the shell.
fn builtin_catalog(locale: Locale) -> Vec<CatalogEntry> {
    if apps_exe_path().is_none() {
        return Vec::new();
    }
    [
        (
            "app.clock",
            "jam",
            &["jam", "clock", "alarm", "timer", "stopwatch"][..],
        ),
        (
            "app.terminal",
            "terminal",
            &["terminal", "powershell", "cmd", "konsol", "console"][..],
        ),
        (
            "app.monitor",
            "monitor",
            &[
                "monitor",
                "aktivitas",
                "activity",
                "proses",
                "process",
                "cpu",
            ][..],
        ),
    ]
    .into_iter()
    .map(|(id, argv, keywords)| {
        let mut entry = SearchEntry::new(id, i18n::t(locale, id), EntryKind::App);
        entry.subtitle = match locale {
            Locale::Id => "Aplikasi Zylunara".to_string(),
            Locale::En => "Zylunara app".to_string(),
        };
        entry.keywords = keywords.iter().map(|k| k.to_string()).collect();
        CatalogEntry {
            entry,
            launch: SearchLaunch::App(argv),
            target_path: None,
        }
    })
    .collect()
}

/// .lnk target resolver (0.19.0): one IShellLinkW + IPersistFile
/// pair reused for every shortcut in a catalog build, on the
/// indexer thread. COM is initialized once here (same apartment
/// pattern as `apps_folder_catalog`, which runs after this is
/// dropped) — never per file. Any failure leaves `target_path`
/// as `None`; the catalog itself never fails for this.
/// windows-sys has no IShellLinkW, so vtables are manual, like
/// the AppsFolder enumeration below. Win32_UI_Shell is enabled
/// in Cargo.toml, which is what makes ShellLink creatable.
#[repr(C)]
struct ShellLinkVtbl {
    query_interface: unsafe extern "system" fn(
        *mut c_void,
        *const windows_sys::core::GUID,
        *mut *mut c_void,
    ) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_path:
        unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut WIN32_FIND_DATAW, u32) -> i32,
}

#[repr(C)]
struct PersistFileVtbl {
    query_interface: usize,
    add_ref: usize,
    release: usize,
    // IPersist::GetClassID, IPersistFile::IsDirty — slot order only.
    get_class_id: usize,
    is_dirty: usize,
    load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
}

const CLSID_SHELL_LINK: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0x0002_1401,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_ISHELL_LINK_W: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0x0002_14f9,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};
const IID_IPERSIST_FILE: windows_sys::core::GUID = windows_sys::core::GUID {
    data1: 0x0000_010b,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};

struct ShortcutResolver {
    link: *mut c_void,
    persist: *mut c_void,
    com_initialized: bool,
}

impl ShortcutResolver {
    fn new() -> ShortcutResolver {
        // SAFETY: COM apartment for this indexer thread, balanced
        // in Drop when initialization succeeds (S_FALSE counts:
        // it still needs the matching CoUninitialize).
        let com_hr = unsafe { CoInitializeEx(ptr::null(), 0x2) };
        if com_hr < 0 {
            return ShortcutResolver {
                link: ptr::null_mut(),
                persist: ptr::null_mut(),
                com_initialized: false,
            };
        }
        // SAFETY: GUIDs are the documented ShellLink CLSID/IIDs;
        // every acquisition is checked and released in Drop or
        // on the failure paths below.
        unsafe {
            let mut link: *mut c_void = ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_SHELL_LINK,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ISHELL_LINK_W,
                &mut link,
            );
            if hr < 0 || link.is_null() {
                return ShortcutResolver {
                    link: ptr::null_mut(),
                    persist: ptr::null_mut(),
                    com_initialized: true,
                };
            }
            let vtbl = *(link as *const *const ShellLinkVtbl);
            let mut persist: *mut c_void = ptr::null_mut();
            let hr = ((*vtbl).query_interface)(link, &IID_IPERSIST_FILE, &mut persist);
            if hr < 0 || persist.is_null() {
                shell_release(link);
                return ShortcutResolver {
                    link: ptr::null_mut(),
                    persist: ptr::null_mut(),
                    com_initialized: true,
                };
            }
            ShortcutResolver {
                link,
                persist,
                com_initialized: true,
            }
        }
    }

    /// Absolute target path of a .lnk, or `None` on any failure
    /// (broken shortcut, relative/empty target, COM unavailable).
    fn resolve(&mut self, path: &Path) -> Option<String> {
        if self.link.is_null() || self.persist.is_null() {
            return None;
        }
        let wide_path = wide(&path.to_string_lossy());
        // SAFETY: link/persist are live COM interfaces owned by
        // self; buffers outlive the calls. STGM_READ = 0; GetPath
        // flags 0 = expanded path (no SLGP_RAWPATH env vars).
        unsafe {
            let persist_vtbl = *(self.persist as *const *const PersistFileVtbl);
            if ((*persist_vtbl).load)(self.persist, wide_path.as_ptr(), 0) < 0 {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut find_data: WIN32_FIND_DATAW = std::mem::zeroed();
            let link_vtbl = *(self.link as *const *const ShellLinkVtbl);
            if ((*link_vtbl).get_path)(
                self.link,
                buf.as_mut_ptr(),
                buf.len() as i32,
                &mut find_data,
                0,
            ) < 0
            {
                return None;
            }
            let len = buf.iter().position(|c| *c == 0)?;
            if len == 0 {
                return None;
            }
            let text = String::from_utf16_lossy(&buf[..len]);
            if Path::new(&text).is_absolute() {
                Some(text)
            } else {
                None
            }
        }
    }
}

impl Drop for ShortcutResolver {
    fn drop(&mut self) {
        // SAFETY: interfaces acquired in new(), released once;
        // CoUninitialize balances a successful CoInitializeEx.
        unsafe {
            if !self.persist.is_null() {
                shell_release(self.persist);
            }
            if !self.link.is_null() {
                shell_release(self.link);
            }
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

/// Recursive .lnk walk with hard bounds. Returns app entries in
/// walk order; caller dedupes by title (per-user tree first).
fn walk_shortcuts(
    root: &Path,
    out: &mut Vec<CatalogEntry>,
    deadline: Instant,
    resolver: &mut ShortcutResolver,
) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut visited_dirs = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= MAX_APP_ENTRIES
            || visited_dirs >= MAX_WALK_STACK
            || Instant::now() >= deadline
        {
            return;
        }
        visited_dirs += 1;
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut scanned = 0usize;
        for item in read.flatten() {
            scanned += 1;
            if scanned > MAX_SCANNED_PER_DIR {
                break;
            }
            if out.len() >= MAX_APP_ENTRIES {
                return;
            }
            let path = item.path();
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                let name = item.file_name().to_string_lossy().into_owned();
                if depth < MAX_INDEX_DEPTH
                    && !index_skip_name(&name)
                    && stack.len() < MAX_WALK_STACK
                {
                    stack.push((path, depth + 1));
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                let Some(title) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                    continue;
                };
                if is_uninstaller_title(&title) {
                    continue;
                }
                let parent = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let mut entry = SearchEntry::new(
                    format!("app.lnk:{}", path.to_string_lossy().to_ascii_lowercase()),
                    title,
                    EntryKind::App,
                );
                entry.subtitle = parent.clone();
                if !parent.is_empty() {
                    entry.keywords.push(parent);
                }
                // Honor the catalog deadline per shortcut, not
                // just per directory: resolving a target (COM
                // load + GetPath, possibly a slow/network path)
                // is the expensive step, and one directory can
                // hold hundreds. Past the deadline the entry is
                // still catalogued with no target — the icon
                // falls back to the .lnk itself and running
                // matching just has less to go on — instead of
                // holding the indexer past its budget.
                let target_path = if Instant::now() < deadline {
                    resolver.resolve(&path)
                } else {
                    None
                };
                out.push(CatalogEntry {
                    entry,
                    launch: SearchLaunch::Shell(path.to_string_lossy().into_owned()),
                    target_path,
                });
            }
        }
    }
}

/// Bounded file/folder walk of one known-folder root.
fn walk_files(root: &Path, out: &mut Vec<CatalogEntry>, budget: &mut usize, deadline: Instant) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut visited_dirs = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if *budget == 0 || visited_dirs >= MAX_WALK_STACK || Instant::now() >= deadline {
            return;
        }
        visited_dirs += 1;
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut scanned = 0usize;
        for item in read.flatten() {
            scanned += 1;
            if scanned > MAX_SCANNED_PER_DIR {
                break;
            }
            if *budget == 0 {
                return;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if index_skip_name(&name) {
                continue;
            }
            let path = item.path();
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if depth < MAX_INDEX_DEPTH && stack.len() < MAX_WALK_STACK {
                    stack.push((path.clone(), depth + 1));
                }
                // The folder itself is searchable too (not the root).
                if depth > 0 {
                    *budget -= 1;
                    let mut entry = SearchEntry::new(
                        format!("folder:{}", path.to_string_lossy().to_ascii_lowercase()),
                        name,
                        EntryKind::Folder,
                    );
                    entry.subtitle = dir.to_string_lossy().into_owned();
                    out.push(CatalogEntry {
                        entry,
                        launch: SearchLaunch::Shell(path.to_string_lossy().into_owned()),
                        target_path: None,
                    });
                }
            } else if file_type.is_file() {
                *budget -= 1;
                let mut entry = SearchEntry::new(
                    format!("file:{}", path.to_string_lossy().to_ascii_lowercase()),
                    name,
                    EntryKind::File,
                );
                entry.subtitle = dir.to_string_lossy().into_owned();
                if let Some(ext) = path.extension() {
                    entry.keywords.push(ext.to_string_lossy().into_owned());
                }
                out.push(CatalogEntry {
                    entry,
                    launch: SearchLaunch::Shell(path.to_string_lossy().into_owned()),
                    target_path: None,
                });
            }
        }
    }
}

// --- Store/UWP apps via shell AppsFolder enumeration ---
// Manual IShellFolder/IEnumIDList vtables (same pattern as the
// Files OLE objects): enumerate shell:AppsFolder, read display
// name + parsing name (AppUserModelId), launch through
// shell:AppsFolder\<aumid>. Bounded, validated, background thread.

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct ShellGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_ISHELL_FOLDER: ShellGuid = ShellGuid {
    data1: 0x0002_14e6,
    data2: 0,
    data3: 0,
    data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46],
};

type ShellQueryInterface =
    unsafe extern "system" fn(*mut c_void, *const ShellGuid, *mut *mut c_void) -> i32;
type ShellAddRef = unsafe extern "system" fn(*mut c_void) -> u32;
type ShellRelease = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct ShellFolderVtbl {
    query_interface: ShellQueryInterface,
    add_ref: ShellAddRef,
    release: ShellRelease,
    parse_display_name: unsafe extern "system" fn(
        *mut c_void,
        isize,
        *mut c_void,
        *mut u16,
        *mut u32,
        *mut *mut c_void,
        *mut u32,
    ) -> i32,
    enum_objects: unsafe extern "system" fn(*mut c_void, isize, i32, *mut *mut c_void) -> i32,
    bind_to_object: unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        *mut c_void,
        *const ShellGuid,
        *mut *mut c_void,
    ) -> i32,
    bind_to_storage: usize,
    compare_ids: usize,
    create_view_object: usize,
    get_attributes_of: usize,
    get_ui_object_of: usize,
    get_display_name_of:
        unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut StrRet) -> i32,
    set_name_of: usize,
}

#[repr(C)]
struct EnumIdListVtbl {
    query_interface: ShellQueryInterface,
    add_ref: ShellAddRef,
    release: ShellRelease,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    reset: unsafe extern "system" fn(*mut c_void) -> i32,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct StrRet {
    kind: u32,
    data: StrRetData,
}

#[repr(C)]
union StrRetData {
    ole_str: *mut u16,
    offset: u32,
    c_str: [u8; 260],
}

unsafe fn shell_release(object: *mut c_void) {
    if object.is_null() {
        return;
    }
    // IUnknown::Release is the third vtable slot for every shell
    // interface used here.
    let vtbl = *(object as *const *const ShellRelease);
    let release = *vtbl.add(2);
    release(object);
}

unsafe fn strret_to_string(strret: &StrRet, pidl: *const c_void) -> Option<String> {
    match strret.kind {
        // STRRET_WSTR: CoTaskMem string we must free.
        0 => {
            let text_ptr = strret.data.ole_str;
            if text_ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 1024 && *text_ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(text_ptr, len));
            CoTaskMemFree(text_ptr as *const c_void);
            Some(text)
        }
        // STRRET_OFFSET: ANSI string inside the PIDL.
        1 => {
            if pidl.is_null() {
                return None;
            }
            let base = (pidl as *const u8).add(strret.data.offset as usize);
            let mut len = 0usize;
            while len < 1024 && *base.add(len) != 0 {
                len += 1;
            }
            Some(String::from_utf8_lossy(std::slice::from_raw_parts(base, len)).into_owned())
        }
        // STRRET_CSTR: inline ANSI buffer.
        2 => {
            let bytes = &strret.data.c_str;
            let len = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            Some(String::from_utf8_lossy(&bytes[..len]).into_owned())
        }
        _ => None,
    }
}

fn valid_aumid(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 256
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '!' | '-' | '{' | '}'))
}

/// Enumerate Store/UWP apps from shell:AppsFolder. Runs on the
/// indexer thread; every COM object/PIDL is released exactly once.
/// Any failure yields an empty list (Start Menu catalog remains).
fn apps_folder_catalog(locale: Locale, deadline: Instant) -> Vec<CatalogEntry> {
    let mut out = Vec::new();
    // SAFETY: COM apartment for this indexer thread, balanced below
    // when initialization succeeds.
    let com_hr = unsafe { CoInitializeEx(ptr::null(), 0x2) };
    if com_hr < 0 {
        return out;
    }
    // SAFETY: all pointers checked; releases paired in this block.
    unsafe {
        let mut desktop: *mut c_void = ptr::null_mut();
        if SHGetDesktopFolder(&mut desktop) >= 0 && !desktop.is_null() {
            let desktop_vtbl = *(desktop as *const *const ShellFolderVtbl);
            let mut name: Vec<u16> = "shell:AppsFolder".encode_utf16().chain([0]).collect();
            let mut pidl: *mut c_void = ptr::null_mut();
            let hr = ((*desktop_vtbl).parse_display_name)(
                desktop,
                0,
                ptr::null_mut(),
                name.as_mut_ptr(),
                ptr::null_mut(),
                &mut pidl,
                ptr::null_mut(),
            );
            if hr >= 0 && !pidl.is_null() {
                let iid = IID_ISHELL_FOLDER;
                let mut folder: *mut c_void = ptr::null_mut();
                let hr = ((*desktop_vtbl).bind_to_object)(
                    desktop,
                    pidl,
                    ptr::null_mut(),
                    &iid,
                    &mut folder,
                );
                CoTaskMemFree(pidl as *const c_void);
                if hr >= 0 && !folder.is_null() {
                    let folder_vtbl = *(folder as *const *const ShellFolderVtbl);
                    let mut enumerator: *mut c_void = ptr::null_mut();
                    let hr = ((*folder_vtbl).enum_objects)(
                        folder,
                        0,
                        SHCONTF_FOLDERS | SHCONTF_NONFOLDERS,
                        &mut enumerator,
                    );
                    if hr >= 0 && !enumerator.is_null() {
                        let enum_vtbl = *(enumerator as *const *const EnumIdListVtbl);
                        while out.len() < 500 && Instant::now() < deadline {
                            let mut child: *mut c_void = ptr::null_mut();
                            let mut fetched: u32 = 0;
                            let hr = ((*enum_vtbl).next)(enumerator, 1, &mut child, &mut fetched);
                            if hr != 0 || fetched == 0 || child.is_null() {
                                if !child.is_null() {
                                    CoTaskMemFree(child as *const c_void);
                                }
                                break;
                            }
                            let mut title_ret = StrRet {
                                kind: 0,
                                data: StrRetData {
                                    ole_str: ptr::null_mut(),
                                },
                            };
                            let title = if ((*folder_vtbl).get_display_name_of)(
                                folder,
                                child,
                                SHGDN_NORMAL,
                                &mut title_ret,
                            ) >= 0
                            {
                                strret_to_string(&title_ret, child)
                            } else {
                                None
                            };
                            let mut parse_ret = StrRet {
                                kind: 0,
                                data: StrRetData {
                                    ole_str: ptr::null_mut(),
                                },
                            };
                            let aumid = if ((*folder_vtbl).get_display_name_of)(
                                folder,
                                child,
                                SHGDN_FORPARSING,
                                &mut parse_ret,
                            ) >= 0
                            {
                                strret_to_string(&parse_ret, child)
                            } else {
                                None
                            };
                            CoTaskMemFree(child as *const c_void);
                            let (Some(title), Some(aumid)) = (title, aumid) else {
                                continue;
                            };
                            let title = title.trim().to_string();
                            if title.is_empty()
                                || title.chars().count() > 128
                                || is_uninstaller_title(&title)
                                || !valid_aumid(&aumid)
                            {
                                continue;
                            }
                            let mut entry = SearchEntry::new(
                                format!("app.uwp:{}", aumid.to_ascii_lowercase()),
                                title,
                                EntryKind::App,
                            );
                            entry.subtitle = match locale {
                                Locale::Id => "Aplikasi Store".to_string(),
                                Locale::En => "Store app".to_string(),
                            };
                            out.push(CatalogEntry {
                                entry,
                                launch: SearchLaunch::Shell(format!("shell:AppsFolder\\{aumid}")),
                                target_path: None,
                            });
                        }
                        shell_release(enumerator);
                    }
                    shell_release(folder);
                }
            }
            shell_release(desktop);
        }
        CoUninitialize();
    }
    out
}

/// Full catalog build (background thread). Bounded everywhere;
/// cooperative yield so a big Downloads folder never hogs a core.
fn build_catalog(locale: Locale, index_files: bool) -> Vec<CatalogEntry> {
    let deadline = Instant::now() + Duration::from_secs(INDEX_DEADLINE_SECONDS);
    let mut catalog = base_catalog(locale);

    let mut apps: Vec<CatalogEntry> = Vec::new();
    // One COM resolver for both shortcut trees; dropped before
    // the AppsFolder enumeration initializes COM its own way.
    let mut resolver = ShortcutResolver::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        walk_shortcuts(
            &PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"),
            &mut apps,
            deadline,
            &mut resolver,
        );
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        walk_shortcuts(
            &PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"),
            &mut apps,
            deadline,
            &mut resolver,
        );
    }
    drop(resolver);
    // Dedupe apps by title (per-user wins), and drop shortcuts whose
    // title duplicates a Dock target label in either locale.
    let dock_titles: HashSet<String> = DEFAULT_TARGETS
        .iter()
        .flat_map(|t| {
            [
                t.label(Locale::Id).to_ascii_lowercase(),
                t.label(Locale::En).to_ascii_lowercase(),
            ]
        })
        .collect();
    let app_entries: Vec<SearchEntry> = apps.iter().map(|c| c.entry.clone()).collect();
    let keep_ids: HashSet<String> = dedupe_entries(app_entries)
        .into_iter()
        .filter(|e| !dock_titles.contains(&e.title.trim().to_ascii_lowercase()))
        .map(|e| e.id)
        .collect();
    catalog.extend(apps.into_iter().filter(|c| keep_ids.contains(&c.entry.id)));
    // Store/UWP apps not already covered by a Start Menu shortcut
    // title (dedupe by normalized title against the whole catalog).
    let known_titles: HashSet<String> = catalog
        .iter()
        .map(|c| c.entry.title.trim().to_ascii_lowercase())
        .collect();
    catalog.extend(
        apps_folder_catalog(locale, deadline)
            .into_iter()
            .filter(|c| !known_titles.contains(&c.entry.title.trim().to_ascii_lowercase())),
    );

    if index_files {
        let mut budget = MAX_FILE_ENTRIES;
        for root in [
            known_folder(&FOLDERID_Desktop),
            known_folder(&FOLDERID_Documents),
            known_folder(&FOLDERID_Downloads),
        ]
        .into_iter()
        .flatten()
        {
            if budget == 0 || Instant::now() >= deadline {
                break;
            }
            if root.is_dir() {
                // The root itself consumes budget so the total cap
                // is a hard bound, not cap + number-of-roots.
                budget -= 1;
                let mut per_root = budget.min(MAX_ENTRIES_PER_ROOT);
                let before = per_root;
                walk_files(&root, &mut catalog, &mut per_root, deadline);
                budget -= before - per_root;
                std::thread::yield_now();
            }
        }
    }
    catalog
}

/// Kick off a background index build if the refresh gate allows.
/// The panel keeps searching the stale catalog meanwhile.
fn maybe_refresh_index(force: bool) {
    let job = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        let now = state.started_at.elapsed().as_secs_f64();
        // Forced refreshes (stale-entry retry) get a shorter floor,
        // not a free pass: a failing launch must not spin the indexer.
        let gate = if force {
            RefreshGate::new(10.0)
        } else {
            state.refresh_gate
        };
        if state.index_refreshing || !gate.should_refresh(now) {
            return None;
        }
        state.index_refreshing = true;
        state.refresh_gate.mark_refreshed(now);
        Some((
            state.settings.locale,
            state.settings.search_index_files,
            Arc::clone(&state.pending_catalog),
            state.bar_hwnd,
        ))
    });
    let Some((locale, index_files, pending, bar)) = job else {
        return;
    };
    std::thread::spawn(move || {
        let catalog = build_catalog(locale, index_files);
        if let Ok(mut slot) = pending.lock() {
            *slot = Some(catalog);
        }
        // SAFETY: bar is our window; the message carries no pointers,
        // the catalog itself travels through the shared slot.
        let posted = unsafe { PostMessageW(hwnd(bar), WM_SEARCH_INDEX_READY, 0, 0) };
        if posted == 0 {
            // Bar window gone (shutdown race): drop the catalog so
            // no stale slot lingers. index_refreshing lives on the
            // UI thread and dies with the process in that case.
            if let Ok(mut slot) = pending.lock() {
                *slot = None;
            }
        }
    });
}

fn on_index_ready() {
    let catalog = STATE.with(|cell| {
        let borrowed = cell.borrow();
        borrowed
            .as_ref()
            .and_then(|state| state.pending_catalog.lock().ok().and_then(|mut s| s.take()))
    });
    let Some(catalog) = catalog else {
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.index_refreshing = false;
            }
        });
        return;
    };
    let (dock_changed, persist_pins) = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let Some(state) = borrowed.as_mut() else {
            return (false, false);
        };
        state.catalog = catalog;
        state.index_refreshing = false;
        // Rebuild an open session over the fresh catalog,
        // preserving the query being typed.
        if let Some(search) = state.search.as_mut() {
            let query = search.session.query().to_string();
            let selected = search.session.selected_index();
            let entries: Vec<SearchEntry> = state.catalog.iter().map(|c| c.entry.clone()).collect();
            search.session = SearchSession::new_with_usage(
                entries,
                suggestion_ids(),
                state.search_usage.clone(),
                now_unix_seconds(),
            );
            search.session.set_query(&query);
            // Keep the user's place: selection and hover survive
            // a background index swap (clamped to new results).
            let count = search.session.result_count();
            if count > 0 {
                search.session.select(selected.min(count - 1));
            }
            if let Some(hover) = search.hover {
                search.hover = if hover < count { Some(hover) } else { None };
            }
            search.layout =
                SearchPanelLayout::layout(state.work_area, search.session.result_count());
        }
        // Dock candidates: Start Menu shortcuts with their
        // resolved targets and search usage.
        let candidates = dock_candidates(state);
        if state.settings.dock_pins.is_none() && !state.dock_auto_selected {
            // Auto-select the Dock and persist it as pins — but
            // only when the selection contains at least one real
            // app (Shell entry). A built-in-only fallback (empty
            // or not-yet-indexed catalog) must not freeze: leave
            // pins unset and the flag clear so the next catalog
            // refresh tries again. Once persisted, later
            // refreshes never reshuffle.
            let items = select_default_dock(&candidates, state.settings.locale, MAX_DOCK_ITEMS);
            if !items
                .iter()
                .any(|entry| matches!(entry.launch, DockLaunch::Shell(_)))
            {
                return (false, false);
            }
            state.dock_auto_selected = true;
            state.settings.dock_pins = Some(items.iter().map(|entry| entry.id.clone()).collect());
            // Auto-selected pins stay marked auto (0.20.0), so a
            // later migration may refresh them; only a manual
            // pin/unpin flips this to false.
            state.settings.dock_pins_auto = true;
            state.dock_items = items;
            (true, true)
        } else if state.settings.dock_pins.is_some() {
            // Enrich existing pins with resolved target/icon (and
            // a process name for the running dot) without
            // changing order or contents.
            let mut enriched = false;
            for entry in state.dock_items.iter_mut() {
                let Some(candidate) = candidates.iter().find(|c| c.id == entry.id) else {
                    continue;
                };
                // Pins rebuilt at startup derive their title from
                // the (lowercased) shortcut path; the catalog has
                // the real display title.
                if entry.title != candidate.title {
                    entry.title = candidate.title.clone();
                    enriched = true;
                }
                if entry.target_path.is_none() && candidate.target_path.is_some() {
                    entry.target_path = candidate.target_path.clone();
                    enriched = true;
                }
                if entry.icon_path.is_none() {
                    entry.icon_path = Some(candidate.launch_path.clone());
                    enriched = true;
                }
                if entry.process_names.is_empty() {
                    if let Some(target) = &entry.target_path {
                        if let Some(name) = Path::new(target).file_name() {
                            entry
                                .process_names
                                .push(name.to_string_lossy().to_ascii_lowercase());
                            enriched = true;
                        }
                    }
                }
            }
            (enriched, false)
        } else {
            (false, false)
        }
    });
    if persist_pins {
        persist_dock_pins();
    }
    if dock_changed {
        dock_items_changed();
    }
    draw_search();
}

fn search_is_open() -> bool {
    STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.search.is_some())
            .unwrap_or(false)
    })
}

fn open_search() {
    // Capture the foreground window BEFORE closing the panel: the
    // panel holds capture/focus, so reading foreground afterwards
    // would record our own panel and focus restore would go nowhere.
    // SAFETY: plain query of the foreground window handle.
    let foreground_before = unsafe { GetForegroundWindow() } as isize;
    close_panel();
    close_control();
    maybe_refresh_index(false);
    let prepared = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        if state.search.is_some() || state.fullscreen_hidden {
            return None;
        }
        let own = [
            state.bar_hwnd,
            state.dock_hwnd,
            state.panel_hwnd,
            state.search_hwnd,
        ];
        state.prev_foreground = if foreground_before != 0 && !own.contains(&foreground_before) {
            foreground_before
        } else {
            0
        };
        let entries: Vec<SearchEntry> = state.catalog.iter().map(|c| c.entry.clone()).collect();
        let session = SearchSession::new_with_usage(
            entries,
            suggestion_ids(),
            state.search_usage.clone(),
            now_unix_seconds(),
        );
        let layout = SearchPanelLayout::layout(state.work_area, session.result_count());
        state.search = Some(SearchState {
            session,
            layout,
            hover: None,
            progress: 0.0,
            caret_on: true,
            notice: state.hotkey_notice.clone(),
        });
        Some((state.search_hwnd, state.scale, layout_rect(state)))
    });
    let Some((search_hwnd, scale, rect)) = prepared else {
        return;
    };
    // SAFETY: search window is ours; it takes focus so typing lands
    // here (unlike bar/Dock, which are WS_EX_NOACTIVATE).
    unsafe {
        SetWindowPos(
            hwnd(search_hwnd),
            ptr::null_mut(),
            (rect.x * scale).round() as i32,
            (rect.y * scale).round() as i32,
            (rect.width * scale).round() as i32,
            (rect.height * scale).round() as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    draw_search();
    // SAFETY: as above; caret timer lives only while search is open.
    let focused = unsafe {
        ShowWindow(hwnd(search_hwnd), SW_SHOWNORMAL);
        let fg = SetForegroundWindow(hwnd(search_hwnd));
        let focus = SetFocus(hwnd(search_hwnd));
        if SetTimer(hwnd(search_hwnd), TIMER_CARET, 530, None) == 0 {
            eprintln!("Zylunara: SetTimer karet pencarian gagal");
        }
        fg != 0 && !focus.is_null()
    };
    if !focused {
        // Elevated foreground app can refuse us focus: say so in the
        // panel instead of pretending typing will land here.
        STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                let locale = state.settings.locale;
                if let Some(search) = state.search.as_mut() {
                    search.notice = Some(match locale {
                        Locale::Id => {
                            "Panel tidak dapat fokus (aplikasi admin?). Klik panel untuk mengetik."
                                .to_string()
                        }
                        Locale::En => {
                            "Panel could not take focus (admin app?). Click it to type.".to_string()
                        }
                    });
                }
            }
        });
        draw_search();
    }
    redraw_dock_for_tooltip();
    ensure_anim_timer();
}

fn layout_rect(state: &AppState) -> Rect {
    state
        .search
        .as_ref()
        .map(|s| s.layout.rect)
        .unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0))
}

fn close_search(restore_focus: bool) {
    let handles = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut() {
            Some(state) if state.search.is_some() => {
                state.search = None;
                Some((state.search_hwnd, state.prev_foreground))
            }
            _ => None,
        }
    });
    if let Some((search_hwnd, prev)) = handles {
        // SAFETY: our window; restore focus only to a window that
        // still exists, is visible, and is not one of our surfaces.
        unsafe {
            KillTimer(hwnd(search_hwnd), TIMER_CARET);
            ShowWindow(hwnd(search_hwnd), SW_HIDE);
            if restore_focus
                && prev != 0
                && prev != search_hwnd
                && IsWindow(hwnd(prev)) != 0
                && IsWindowVisible(hwnd(prev)) != 0
            {
                SetForegroundWindow(hwnd(prev));
            }
        }
        redraw_dock_for_tooltip();
    }
}

fn toggle_search() {
    if search_is_open() {
        close_search(true);
    } else {
        // Never steal focus from a fullscreen app via the hotkey.
        let fullscreen = STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| s.fullscreen_hidden)
                .unwrap_or(false)
        });
        if !fullscreen {
            open_search();
        }
    }
}

/// Re-layout + reposition + redraw after query/selection changes.
fn refresh_search_panel() {
    let geometry = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        let work = state.work_area;
        let search = state.search.as_mut()?;
        search.layout = SearchPanelLayout::layout(work, search.session.result_count());
        Some((state.search_hwnd, state.scale, search.layout.rect))
    });
    if let Some((search_hwnd, scale, rect)) = geometry {
        // SAFETY: our window.
        unsafe {
            SetWindowPos(
                hwnd(search_hwnd),
                ptr::null_mut(),
                (rect.x * scale).round() as i32,
                (rect.y * scale).round() as i32,
                (rect.width * scale).round() as i32,
                (rect.height * scale).round() as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    draw_search();
}

fn draw_search() -> bool {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        let Some(state) = borrowed.as_ref() else {
            return true;
        };
        let Some(search) = state.search.as_ref() else {
            return true;
        };
        let tokens = state.tokens;
        let locale = state.settings.locale;
        let rect = search.layout.rect;
        let Some(mut canvas) = Canvas::new(rect.width, rect.height, state.scale) else {
            return false;
        };
        canvas.glass_panel(
            Rect::new(0.0, 0.0, rect.width, rect.height),
            tokens.corner_radius + 6.0,
            tokens,
        );
        // Query field.
        let query_rect = search.layout.query_rect;
        let query = search.session.query().to_string();
        let (query_text, query_color) = if query.is_empty() {
            (
                i18n::t(locale, "shell.search.placeholder").into_owned(),
                tokens.foreground_secondary,
            )
        } else {
            (query.clone(), tokens.foreground)
        };
        canvas.draw_text(
            &format!("⌕  {query_text}"),
            Rect::new(
                query_rect.x + 14.0,
                query_rect.y,
                query_rect.width - 28.0,
                query_rect.height,
            ),
            20.0,
            false,
            query_color,
            false,
        );
        // Caret after the query text (placeholder: before it).
        if search.caret_on {
            let prefix = if query.is_empty() {
                "⌕  ".to_string()
            } else {
                format!("⌕  {query}")
            };
            let caret_x = query_rect.x + 14.0 + measure_text(&prefix, 20.0, false, state.scale);
            canvas.fill_rect(
                Rect::new(caret_x, query_rect.y + 14.0, 2.0, query_rect.height - 28.0),
                tokens.accent,
            );
        }
        canvas.fill_rect(
            Rect::new(
                query_rect.x + 8.0,
                query_rect.bottom(),
                query_rect.width - 16.0,
                1.0,
            ),
            tokens.border,
        );
        // Result rows (visible window of up to 50 ranked results).
        let (visible_start, results) = search.session.visible_results();
        if results.is_empty() {
            canvas.draw_text(
                &i18n::t(locale, "shell.search.no_results"),
                Rect::new(
                    search.layout.footer_rect.x + 14.0,
                    search.layout.query_rect.bottom(),
                    search.layout.footer_rect.width - 28.0,
                    44.0,
                ),
                14.0,
                false,
                tokens.foreground_secondary,
                false,
            );
        }
        for (visible_index, (entry, row)) in results
            .iter()
            .zip(search.layout.row_rects.iter())
            .enumerate()
        {
            let index = visible_start + visible_index;
            if index == search.session.selected_index() {
                canvas.fill_rounded(*row, 10.0, tokens.accent.with_alpha(0.35));
            } else if search.hover == Some(index) {
                canvas.fill_rounded(*row, 10.0, tokens.foreground.with_alpha(0.10));
            }
            let tile = Rect::new(row.x + 10.0, row.y + 7.0, 30.0, 30.0);
            canvas.fill_rounded(tile, 8.0, tokens.accent.with_alpha(0.55));
            // Real icon from the catalog launch path when
            // extractable; glyph placeholder otherwise.
            let icon_path = state
                .catalog
                .iter()
                .find(|c| c.entry.id == entry.id)
                .and_then(|c| match &c.launch {
                    SearchLaunch::Shell(path) => Some(path.clone()),
                    SearchLaunch::App(_) => {
                        apps_exe_path().map(|p| p.to_string_lossy().into_owned())
                    }
                    SearchLaunch::Action(_) => None,
                });
            let icon = icon_path
                .as_deref()
                .and_then(|path| icon_for_path(path, 30.0, state.scale));
            match icon {
                Some(icon) => {
                    canvas.draw_image(&icon, Rect::new(tile.x + 2.0, tile.y + 2.0, 26.0, 26.0))
                }
                None => canvas.draw_text(
                    kind_glyph(entry.kind),
                    tile,
                    12.0,
                    true,
                    tokens.foreground,
                    true,
                ),
            }
            canvas.draw_text(
                &entry.title,
                Rect::new(row.x + 52.0, row.y + 3.0, row.width - 64.0, 22.0),
                15.0,
                false,
                tokens.foreground,
                false,
            );
            if !entry.subtitle.is_empty() {
                canvas.draw_text(
                    &entry.subtitle,
                    Rect::new(row.x + 52.0, row.y + 24.0, row.width - 64.0, 18.0),
                    11.0,
                    false,
                    tokens.foreground_secondary,
                    false,
                );
            }
        }
        // Scrollbar when results overflow the visible window.
        let total = search.session.result_count();
        if total > results.len() && !search.layout.row_rects.is_empty() {
            let first = search.layout.row_rects[0];
            let last = search.layout.row_rects[search.layout.row_rects.len() - 1];
            let track = Rect::new(
                first.x + first.width - 5.0,
                first.y + 2.0,
                3.0,
                last.bottom() - first.y - 4.0,
            );
            canvas.fill_rounded(track, 1.5, tokens.foreground.with_alpha(0.15));
            let thumb_h = (track.height * results.len() as f32 / total as f32).max(18.0);
            let max_offset = (total - results.len()).max(1) as f32;
            let thumb_y = track.y + (track.height - thumb_h) * (visible_start as f32 / max_offset);
            canvas.fill_rounded(
                Rect::new(track.x, thumb_y, track.width, thumb_h),
                1.5,
                tokens.foreground.with_alpha(0.45),
            );
        }
        // Footer: notice (hotkey fallback / launch failure) or hints.
        let footer_text = match &search.notice {
            Some(notice) => notice.clone(),
            None => {
                let label = if search.session.is_empty_query() {
                    i18n::t(locale, "shell.search.suggestions").into_owned()
                } else {
                    String::new()
                };
                let hint = match state.hotkey_active {
                    Some(hotkey) => format!(
                        "{} · {}",
                        i18n::t(locale, "shell.search.hint"),
                        hotkey.label()
                    ),
                    None => i18n::t(locale, "shell.search.hint").into_owned(),
                };
                let count = search.session.result_count();
                let range = if count > search.session.visible_results().1.len() {
                    format!(
                        "{}-{} / {} · ",
                        search.session.visible_results().0 + 1,
                        search.session.visible_results().0
                            + search.session.visible_results().1.len(),
                        count
                    )
                } else {
                    String::new()
                };
                if label.is_empty() {
                    format!("{range}{hint}")
                } else {
                    format!("{label} · {range}{hint}")
                }
            }
        };
        canvas.draw_text(
            &footer_text,
            Rect::new(
                search.layout.footer_rect.x + 14.0,
                search.layout.footer_rect.y,
                search.layout.footer_rect.width - 28.0,
                search.layout.footer_rect.height,
            ),
            11.0,
            false,
            tokens.foreground_secondary,
            false,
        );
        let eased = ease_out_cubic(search.progress);
        let slide = (1.0 - eased) * 8.0;
        let alpha = (eased * 255.0).round().clamp(0.0, 255.0) as u8;
        canvas.present_alpha_slide(hwnd(state.search_hwnd), rect.x, rect.y, alpha, slide)
    })
}

/// Activate the selected (or clicked) search result.
fn activate_search_result(index: Option<usize>) {
    let chosen = STATE.with(|cell| {
        let mut borrowed = cell.borrow_mut();
        let state = borrowed.as_mut()?;
        let search = state.search.as_mut()?;
        if let Some(index) = index {
            search.session.select(index);
        }
        let entry_id = search.session.selected_entry()?.id.clone();
        let title = search.session.selected_entry()?.title.clone();
        let launch = state
            .catalog
            .iter()
            .find(|c| c.entry.id == entry_id)
            .map(|c| c.launch.clone())?;
        Some((launch, title, state.settings.locale, entry_id))
    });
    let Some((launch, title, locale, entry_id)) = chosen else {
        return;
    };
    match launch {
        SearchLaunch::Shell(target) => {
            // Folder results open in Zylunara Files when it sits
            // beside the shell; everything else uses the default app.
            let opened = if Path::new(&target).is_dir() && open_in_files(&target) {
                true
            } else {
                shell_open(&target)
            };
            if opened {
                record_search_usage(&entry_id);
                close_search(false);
            } else {
                // Stale entry (deleted since index): inline error,
                // panel stays open, fresh index in the background.
                STATE.with(|cell| {
                    if let Some(search) = cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                    {
                        search.notice = Some(format!(
                            "{} {title}",
                            i18n::t(locale, "shell.search.launch_failed")
                        ));
                    }
                });
                maybe_refresh_index(true);
                draw_search();
            }
        }
        SearchLaunch::App(argv) => {
            if launch_builtin(argv) {
                record_search_usage(&entry_id);
                close_search(false);
            }
        }
        SearchLaunch::Action(slug) => {
            record_search_usage(&entry_id);
            close_search(false);
            match slug {
                "theme" => toggle_theme(),
                "quit" => quit(),
                "about" => open_panel(PanelKind::About),
                "settings-file" => {
                    if let Some(path) = STATE
                        .with(|cell| cell.borrow().as_ref().and_then(|s| s.settings_path.clone()))
                    {
                        shell_open(&path.to_string_lossy());
                    }
                }
                "settings-folder" => {
                    if let Some(dir) = STATE.with(|cell| {
                        cell.borrow().as_ref().and_then(|s| {
                            s.settings_path
                                .as_ref()
                                .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                        })
                    }) {
                        let text = dir.to_string_lossy().into_owned();
                        if !open_in_files(&text) {
                            shell_open(&text);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// Register the configured search chord, walking the fallback chain
/// on conflict. Returns (active chord, notice) — both None when
/// every chord is taken (search stays reachable from the bar).
fn register_search_hotkey(
    bar: HWND,
    configured: Hotkey,
    locale: Locale,
) -> (Option<Hotkey>, Option<String>) {
    let mut last_error = 0u32;
    for candidate in Hotkey::candidates(configured) {
        let mut modifiers = MOD_NOREPEAT;
        if candidate.ctrl {
            modifiers |= MOD_CONTROL;
        }
        if candidate.alt {
            modifiers |= MOD_ALT;
        }
        if candidate.shift {
            modifiers |= MOD_SHIFT;
        }
        if candidate.win {
            modifiers |= MOD_WIN;
        }
        // SAFETY: bar is our window; id is process-local.
        let ok = unsafe { RegisterHotKey(bar, HOTKEY_SEARCH_ID, modifiers, candidate.vk) };
        if ok != 0 {
            let notice = if candidate != configured {
                Some(match (locale, last_error == ERROR_HOTKEY_ALREADY_REGISTERED) {
                    (Locale::Id, true) => format!(
                        "Shortcut {} dipakai aplikasi lain; Zylunara memakai {}. Ubah di settings.toml.",
                        configured.label(),
                        candidate.label()
                    ),
                    (Locale::En, true) => format!(
                        "{} is used by another app; Zylunara uses {}. Change it in settings.toml.",
                        configured.label(),
                        candidate.label()
                    ),
                    (Locale::Id, false) => format!(
                        "Shortcut {} gagal didaftarkan (error {last_error}); Zylunara memakai {}.",
                        configured.label(),
                        candidate.label()
                    ),
                    (Locale::En, false) => format!(
                        "{} could not be registered (error {last_error}); Zylunara uses {}.",
                        configured.label(),
                        candidate.label()
                    ),
                })
            } else {
                None
            };
            return (Some(candidate), notice);
        }
        // SAFETY: reading the thread's last-error after the failed call.
        let error = unsafe { GetLastError() };
        last_error = error;
        eprintln!(
            "Zylunara: RegisterHotKey {} gagal (error {error}{})",
            candidate.label(),
            if error == ERROR_HOTKEY_ALREADY_REGISTERED {
                ", sudah dipakai aplikasi lain"
            } else {
                ""
            }
        );
    }
    (
        None,
        Some(match (locale, last_error == ERROR_HOTKEY_ALREADY_REGISTERED) {
            (Locale::Id, true) => {
                "Semua shortcut pencarian dipakai aplikasi lain; buka dari tombol Cari di bar."
                    .to_string()
            }
            (Locale::En, true) => {
                "All search shortcuts are taken; open search from the bar button.".to_string()
            }
            (Locale::Id, false) => format!(
                "Shortcut pencarian gagal didaftarkan (error {last_error}); buka dari tombol Cari di bar."
            ),
            (Locale::En, false) => format!(
                "Search shortcut registration failed (error {last_error}); open search from the bar button."
            ),
        }),
    )
}

// ---------------------------------------------------------------------------
// Placement, quit, launch
// ---------------------------------------------------------------------------

/// Enumerate monitors (logical px at the shell's single scale;
/// mixed-DPI per-monitor scale remains a documented limit).
fn enumerate_monitors(scale: f32) -> Vec<MonitorGeometry> {
    struct Ctx {
        scale: f32,
        monitors: Vec<MonitorGeometry>,
    }
    unsafe extern "system" fn proc(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> i32 {
        // SAFETY: lparam is &mut Ctx, EnumDisplayMonitors is sync.
        let ctx = &mut *(lparam as *mut Ctx);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let to_rect = |rc: RECT| {
                Rect::new(
                    rc.left as f32 / ctx.scale,
                    rc.top as f32 / ctx.scale,
                    (rc.right - rc.left) as f32 / ctx.scale,
                    (rc.bottom - rc.top) as f32 / ctx.scale,
                )
            };
            ctx.monitors.push(MonitorGeometry {
                screen: to_rect(info.rcMonitor),
                work_area: to_rect(info.rcWork),
                primary: info.dwFlags & 1 != 0,
            });
        }
        1
    }
    let mut ctx = Ctx {
        scale,
        monitors: Vec::new(),
    };
    // SAFETY: callback + context live across the synchronous call.
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(proc),
            &mut ctx as *mut Ctx as LPARAM,
        );
    }
    ctx.monitors
}

/// Relocate bar+Dock to a monitor (active-display shell): update
/// geometry, re-negotiate the AppBar on that monitor's top edge,
/// reposition and redraw. No-op if already there.
fn relocate_to_monitor(monitor: MonitorGeometry) {
    let snapshot = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.screen,
                s.scale,
                s.bar_hwnd,
                s.appbar_registered,
                s.settings.menu_bar_visible,
            )
        })
    });
    let Some((current_screen, scale, bar, registered, bar_visible)) = snapshot else {
        return;
    };
    if current_screen == monitor.screen {
        return;
    }
    close_panel();
    close_search(false);
    close_control();
    let bar_rect = if registered && bar_visible {
        appbar_set_pos(hwnd(bar), monitor.screen, scale)
    } else {
        proposed_appbar_rect(monitor.screen, ScreenEdge::Top, BAR_HEIGHT)
    };
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.screen = monitor.screen;
            state.work_area = monitor.work_area;
            state.bar_rect = bar_rect;
            // Hover described the old monitor's geometry; the
            // new work area may also clamp the icon size.
            state.dock_hover_index = None;
            state.dock_hover_x = None;
            recompute_dock_metrics(state);
        }
    });
    LAST_WINDOW_RECT.with(|cell| cell.borrow_mut().clear());
    place_windows();
    let _ = draw_bar();
    let _ = draw_dock();
}

/// Follow the foreground window's monitor (multi-monitor shell).
fn follow_foreground_monitor(foreground: HWND) {
    if foreground.is_null() {
        return;
    }
    // SAFETY: plain rect/pid queries.
    let (center, pid) = unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(foreground, &mut rc) == 0 {
            return;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(foreground, &mut pid);
        (
            (
                (rc.left + rc.right) as f32 / 2.0,
                (rc.top + rc.bottom) as f32 / 2.0,
            ),
            pid,
        )
    };
    // SAFETY: plain query.
    if pid == unsafe { GetCurrentProcessId() } {
        return;
    }
    let scale = state_scale();
    let monitors = enumerate_monitors(scale);
    let center_logical = (center.0 / scale, center.1 / scale);
    if let Some(index) = choose_active_monitor(&monitors, Some(center_logical)) {
        if let Some(monitor) = monitors.get(index).copied() {
            relocate_to_monitor(monitor);
        }
    }
}

fn place_windows() {
    let geometry = STATE.with(|cell| {
        let borrowed = cell.borrow();
        borrowed.as_ref().map(|state| {
            let placed = dock_placement_position(
                state.work_area,
                &state.dock_metrics,
                state.settings.dock_position,
                8.0,
            );
            (
                state.bar_hwnd,
                state.dock_hwnd,
                state.scale,
                state.bar_rect,
                placed,
            )
        })
    });
    let Some((bar, dock, scale, bar_rect, placed)) = geometry else {
        return;
    };
    // SAFETY: window handles are ours; flags keep z-order/activation.
    unsafe {
        SetWindowPos(
            hwnd(bar),
            ptr::null_mut(),
            (bar_rect.x * scale).round() as i32,
            (bar_rect.y * scale).round() as i32,
            (bar_rect.width * scale).round() as i32,
            (bar_rect.height * scale).round() as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        SetWindowPos(
            hwnd(dock),
            ptr::null_mut(),
            (placed.x * scale).round() as i32,
            (placed.y * scale).round() as i32,
            (placed.width * scale).round() as i32,
            (placed.height * scale).round() as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Recompute screen/work-area geometry after a display or work-area
/// change, re-negotiate the AppBar, and reposition everything.
/// No-ops when nothing actually changed, which also breaks any
/// feedback loop with the shell's own change notifications.
fn refresh_geometry() {
    let snapshot = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.scale,
                s.screen,
                s.work_area,
                s.bar_hwnd,
                s.appbar_registered,
                s.settings.menu_bar_visible,
            )
        })
    });
    let Some((scale, old_screen, old_work, bar, registered, bar_visible)) = snapshot else {
        return;
    };
    // Geometry of the monitor the shell currently lives on
    // (falls back to primary if it vanished).
    let monitors = enumerate_monitors(scale);
    let active = monitors
        .iter()
        .find(|m| m.screen == old_screen)
        .copied()
        .or_else(|| choose_active_monitor(&monitors, None).and_then(|i| monitors.get(i).copied()));
    let (screen, work) = match active {
        Some(monitor) => (monitor.screen, monitor.work_area),
        None => screen_geometry(scale),
    };
    if screen == old_screen && work == old_work {
        return;
    }
    close_panel();
    close_search(false);
    close_control();
    let bar_rect = if registered && bar_visible {
        appbar_set_pos(hwnd(bar), screen, scale)
    } else {
        proposed_appbar_rect(screen, ScreenEdge::Top, BAR_HEIGHT)
    };
    // Work area may have shifted again after AppBar negotiation;
    // re-read the active monitor (primary fallback only).
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.screen = screen;
            state.work_area = work;
            state.bar_rect = bar_rect;
            // Stale hover + work-area icon clamp, as on relocate.
            state.dock_hover_index = None;
            state.dock_hover_x = None;
            recompute_dock_metrics(state);
        }
    });
    place_windows();
    draw_bar();
    draw_dock();
}

// ---------------------------------------------------------------------------
// Tray icon (0.20.0): an always-findable exit path next to the
// clock. Right-click opens a native menu (search / Pengaturan /
// Keluar dari Zylunara); double-click opens quick search. The
// icon is drawn programmatically — dark rounded square with
// white Z bars — no asset file, no borrowed branding.
// ---------------------------------------------------------------------------

const TRAY_ICON_ID: u32 = 1;
const TRAY_CMD_SEARCH: usize = 1;
const TRAY_CMD_SETTINGS: usize = 2;
const TRAY_CMD_EXIT: usize = 3;

thread_local! {
    /// Owned tray HICON (destroyed after NIM_DELETE in quit).
    static TRAY_ICON: RefCell<Option<isize>> = const { RefCell::new(None) };
    /// Registered "TaskbarCreated" message id (0 = unregistered).
    static TASKBAR_CREATED_MSG: RefCell<u32> = const { RefCell::new(0) };
}

/// The shell broadcasts this registered message when Explorer
/// (re)starts and the notification area is rebuilt empty; the
/// tray icon must be re-added then.
fn taskbar_created_msg() -> u32 {
    TASKBAR_CREATED_MSG.with(|cell| {
        let mut cached = cell.borrow_mut();
        if *cached == 0 {
            let name = wide("TaskbarCreated");
            // SAFETY: name buffer outlives the call.
            *cached = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        }
        *cached
    })
}

/// Programmatic 32x32 tray icon: dark rounded square, white Z
/// (top bar, diagonal, bottom bar), transparent corners.
fn make_tray_icon() -> HICON {
    const SIZE_PX: i32 = 32;
    let mut pixels = [0u32; (SIZE_PX * SIZE_PX) as usize];
    for y in 0..SIZE_PX {
        for x in 0..SIZE_PX {
            // Rounded corners, radius 7.
            let cx = x.clamp(7, SIZE_PX - 8);
            let cy = y.clamp(7, SIZE_PX - 8);
            let (dx, dy) = (x - cx, y - cy);
            if dx * dx + dy * dy > 49 {
                continue;
            }
            let top_bar = (9..13).contains(&y) && (9..23).contains(&x);
            let bottom_bar = (19..23).contains(&y) && (9..23).contains(&x);
            // Diagonal from top-right to bottom-left.
            let diag_center = 23 - (y - 9) * 14 / 10;
            let diagonal = (9..23).contains(&y) && (x - diag_center).abs() <= 2;
            pixels[(y * SIZE_PX + x) as usize] = if top_bar || bottom_bar || diagonal {
                0xFFFF_FFFF
            } else {
                // Dark tile (28, 28, 32), opaque, premultiplied.
                (255 << 24) | (28 << 16) | (28 << 8) | 32
            };
        }
    }
    // SAFETY: standard DIB-section creation; every handle is
    // checked and released after CreateIconIndirect copies the
    // bitmaps into the icon.
    unsafe {
        let screen_dc = GetDC(ptr::null_mut());
        if screen_dc.is_null() {
            return ptr::null_mut();
        }
        let hdc = CreateCompatibleDC(screen_dc);
        ReleaseDC(ptr::null_mut(), screen_dc);
        if hdc.is_null() {
            return ptr::null_mut();
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE_PX,
            biHeight: -SIZE_PX,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        info.bmiColors = [RGBQUAD {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbReserved: 0,
        }];
        let mut bits: *mut c_void = ptr::null_mut();
        let color = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        DeleteDC(hdc);
        if color.is_null() || bits.is_null() {
            if !color.is_null() {
                DeleteObject(color);
            }
            return ptr::null_mut();
        }
        ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
        // 1bpp mask, all zero (alpha channel carries the shape).
        let mask_bits = [0u8; (SIZE_PX * 4) as usize];
        let mask = CreateBitmap(SIZE_PX, SIZE_PX, 1, 1, mask_bits.as_ptr() as *const c_void);
        if mask.is_null() {
            DeleteObject(color);
            return ptr::null_mut();
        }
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(mask);
        DeleteObject(color);
        icon
    }
}

/// Add (or, after TaskbarCreated, re-add) the tray icon on the
/// bar window. Failure is logged, never fatal: the menus remain
/// as exit paths.
fn tray_add(bar: isize) {
    if bar == 0 {
        return;
    }
    // Register TaskbarCreated up front so the wnd_proc check is
    // a plain comparison from the first message on.
    let _ = taskbar_created_msg();
    let icon = TRAY_ICON.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let created = make_tray_icon();
            if !created.is_null() {
                *slot = Some(created as isize);
            }
        }
        *slot
    });
    let Some(icon) = icon else {
        eprintln!("Zylunara: ikon tray gagal dibuat; menu tetap jadi jalur keluar");
        return;
    };
    // SAFETY: data is fully initialized below; tooltip fits the
    // 128-wide szTip with room to spare.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd(bar);
    data.uID = TRAY_ICON_ID;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY_ICON;
    data.hIcon = icon as HICON;
    let tip = wide("Zylunara — klik kanan untuk keluar");
    let tip_len = tip.len().min(data.szTip.len());
    data.szTip[..tip_len].copy_from_slice(&tip[..tip_len]);
    // SAFETY: data outlives the call; the shell copies it.
    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        eprintln!("Zylunara: Shell_NotifyIconW NIM_ADD gagal");
    }
}

/// Remove the tray icon (NIM_DELETE) and destroy its HICON.
/// Called from quit() before any window is destroyed, and once
/// more from run_shell teardown (no-op the second time).
fn tray_remove(bar: isize) {
    let icon = TRAY_ICON.with(|cell| cell.borrow_mut().take());
    let Some(icon) = icon else {
        return;
    };
    if bar != 0 {
        // SAFETY: data identifies our icon by (hWnd, uID).
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd(bar);
        data.uID = TRAY_ICON_ID;
        // SAFETY: data outlives the call.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
    // SAFETY: icon created by make_tray_icon, destroyed once.
    unsafe {
        DestroyIcon(icon as HICON);
    }
}

/// Native tray context menu at the cursor. Labels: i18n where a
/// key exists (`app.settings`, `menu.exit`); "Buka Pencarian"
/// has no key yet, so it follows the existing literal style.
fn show_tray_menu(bar: isize) {
    // TrackPopupMenu pumps messages reentrantly; never stack a
    // second tray menu inside the first (audit M1).
    static TRAY_MENU_OPEN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if TRAY_MENU_OPEN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    show_tray_menu_inner(bar);
    TRAY_MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
}

fn show_tray_menu_inner(bar: isize) {
    let locale = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|state| state.settings.locale)
            .unwrap_or(Locale::Id)
    });
    let search_label = wide(match locale {
        Locale::En => "Open Search",
        Locale::Id => "Buka Pencarian",
    });
    let settings_label = wide(&i18n::t(locale, "app.settings"));
    let exit_label = wide(&i18n::t(locale, "menu.exit"));
    // SAFETY: menu handle checked; label buffers outlive the
    // AppendMenuW calls (the menu copies them) and TrackPopupMenu.
    let command = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(menu, MF_STRING, TRAY_CMD_SEARCH, search_label.as_ptr());
        AppendMenuW(menu, MF_STRING, TRAY_CMD_SETTINGS, settings_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        AppendMenuW(menu, MF_STRING, TRAY_CMD_EXIT, exit_label.as_ptr());
        let mut cursor = POINT { x: 0, y: 0 };
        GetCursorPos(&mut cursor);
        // The owner must be foreground or the menu will not
        // dismiss on click-away (documented TrackPopupMenu
        // requirement for notification-area menus).
        SetForegroundWindow(hwnd(bar));
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            0,
            hwnd(bar),
            ptr::null(),
        );
        DestroyMenu(menu);
        // Documented companion to the foreground trick above.
        // A reentrant quit (--quit signal) may have destroyed
        // the owner mid-menu; never post to a dead HWND.
        if IsWindow(hwnd(bar)) != 0 {
            PostMessageW(hwnd(bar), 0, 0, 0); // WM_NULL
        }
        command
    };
    match command as usize {
        TRAY_CMD_SEARCH => open_search(),
        TRAY_CMD_SETTINGS => launch_builtin_id("app.settings"),
        TRAY_CMD_EXIT => quit(),
        _ => {}
    }
}

fn quit() {
    // Tray icon out first (0.20.0): NIM_DELETE before any window
    // is destroyed, so no ghost icon lingers by the clock.
    let tray_bar = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0));
    tray_remove(tray_bar);
    stop_pacing_thread();
    running_uninstall_hooks();
    close_panel();
    close_search(false);
    close_control();
    // Phase 6 restore contract first: overlay hidden, hooks out,
    // caption attributes reset while we still can.
    titlebar_shutdown();
    // Join control workers (audit H1): no COM callback may touch
    // freed state while the process tears down.
    let workers = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|state| state.control_workers.take())
    });
    if let Some(workers) = workers {
        workers.shutdown_and_join();
    }
    let handles = STATE.with(|cell| {
        cell.borrow().as_ref().map(|state| {
            (
                state.bar_hwnd,
                state.dock_hwnd,
                state.panel_hwnd,
                state.appbar_registered,
            )
        })
    });
    match handles {
        Some((bar, dock, panel, registered)) => {
            // Release the global hotkey and AppBar first so neither
            // outlives us even if window destruction hiccups.
            if bar != 0 {
                // SAFETY: our hotkey id on our window.
                unsafe {
                    UnregisterHotKey(hwnd(bar), HOTKEY_SEARCH_ID);
                }
            }
            // Unregister the AppBar first so the reserved strip is
            // released even if window destruction hiccups.
            if registered && bar != 0 {
                appbar_unregister(hwnd(bar));
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.appbar_registered = false;
                    }
                });
            }
            // Destroying the bar or Dock posts WM_QUIT via WM_DESTROY.
            // SAFETY: handles are our own windows (or already null).
            let search =
                STATE.with(|cell| cell.borrow().as_ref().map(|s| s.search_hwnd).unwrap_or(0));
            let control =
                STATE.with(|cell| cell.borrow().as_ref().map(|s| s.control_hwnd).unwrap_or(0));
            let overlay =
                STATE.with(|cell| cell.borrow().as_ref().map(|s| s.overlay_hwnd).unwrap_or(0));
            unsafe {
                if overlay != 0 {
                    DestroyWindow(hwnd(overlay));
                }
                if control != 0 {
                    DestroyWindow(hwnd(control));
                }
                if search != 0 {
                    DestroyWindow(hwnd(search));
                }
                if panel != 0 {
                    DestroyWindow(hwnd(panel));
                }
                if dock != 0 {
                    DestroyWindow(hwnd(dock));
                }
                if bar != 0 {
                    DestroyWindow(hwnd(bar));
                }
            }
        }
        None => {
            // SAFETY: PostQuitMessage is always safe on this thread.
            unsafe { PostQuitMessage(0) };
        }
    }
}

/// The Windows directory (e.g. `C:\\Windows`), for resolving
/// built-in targets to absolute paths. Bare exe names would be
/// resolved through the shell search order, which can include the
/// current directory — a planted `notepad.exe` next to wherever
/// Zylunara was started from must never win.
fn windows_dir() -> Option<PathBuf> {
    let mut buf = vec![0u16; 512];
    // SAFETY: buf is writable and sized as passed; return is length.
    let len = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || len as usize >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

/// Resolve a built-in Dock command to an absolute path under the
/// Windows directory. `explorer.exe` lives in the Windows dir;
/// `notepad.exe`/`calc.exe` resolve via their System32 stubs (which
/// hand off to the Store apps on Windows 11). URIs pass through.
fn resolve_builtin_command(command: &str) -> String {
    if command.contains(':') && !command.contains(":\\") {
        return command.to_string(); // ms-settings: style URI
    }
    if let Some(dir) = windows_dir() {
        let candidate = if command.eq_ignore_ascii_case("explorer.exe") {
            dir.join(command)
        } else {
            dir.join("System32").join(command)
        };
        return candidate.to_string_lossy().into_owned();
    }
    // Fail closed: never hand a bare exe name to ShellExecuteW,
    // where the search order could pick a planted binary.
    String::new()
}

/// `zylunara-files.exe` beside the shell binary, if present.
fn files_exe_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("zylunara-files.exe");
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// `zylunara-apps.exe` beside the shell binary, if present.
fn apps_exe_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("zylunara-apps.exe");
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Dock target id -> built-in app argv (Phase 7). Tiles without a
/// built-in equivalent keep their Windows fallback.
fn builtin_argv(target_id: &str) -> Option<&'static str> {
    match target_id {
        "app.settings" => Some("pengaturan"),
        "app.notepad" => Some("catatan"),
        "app.calculator" => Some("kalkulator"),
        _ => None,
    }
}

/// Launch a built-in app by argv. False when zylunara-apps.exe is
/// not beside the shell, so callers use the Windows fallback.
fn launch_builtin(argv: &str) -> bool {
    match apps_exe_path() {
        Some(apps) => shell_open_args(&apps.to_string_lossy(), Some(argv)),
        None => false,
    }
}

/// Open a path in Zylunara Files (folder opens there, file opens its
/// parent with the file selected). False when Files is not installed
/// beside the shell, so callers fall back to Explorer/default app.
fn open_in_files(path: &str) -> bool {
    let Some(files) = files_exe_path() else {
        return false;
    };
    // If Files is already connected, ask it over IPC (new tab in the
    // running window); otherwise launch it with the path argument.
    let files_pid = STATE.with(|cell| {
        cell.borrow().as_ref().and_then(|state| {
            state
                .registered_apps
                .iter()
                .find(|app| app.app_id == "app.files")
                .map(|app| app.pid)
        })
    });
    if let Some(pid) = files_pid {
        ipc_send_to(
            pid,
            &Message::OpenPath {
                path: path.to_string(),
            },
        );
        return true;
    }
    shell_open_args(&files.to_string_lossy(), Some(path))
}

/// ShellExecuteW "open" on an absolute path or URI. Returns false on
/// the documented error convention (return value <= 32).
fn shell_open(target: &str) -> bool {
    shell_open_args(target, None)
}

fn shell_open_args(target: &str, args: Option<&str>) -> bool {
    if target.is_empty() {
        eprintln!("Zylunara: target kosong, tidak dijalankan");
        return false;
    }
    let verb = wide("open");
    let command = wide(target);
    let params = args.map(|a| wide(&format!("\"{}\"", a.replace('"', ""))));
    // SAFETY: buffers outlive the call; ShellExecuteW copies what it
    // needs.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            command.as_ptr(),
            params.as_ref().map(|p| p.as_ptr()).unwrap_or(ptr::null()),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        eprintln!(
            "Zylunara: gagal menjalankan {target} (kode {})",
            result as isize
        );
        false
    } else {
        true
    }
}

fn launch(index: usize) {
    let entry = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|state| state.dock_items.get(index).cloned())
    });
    let Some(entry) = entry else {
        return;
    };
    match &entry.launch {
        DockLaunch::Builtin(id) => launch_builtin_id(id),
        DockLaunch::Shell(path) => {
            if shell_open(path) && entry.id.starts_with("app.lnk:") {
                record_search_usage(&entry.id);
            }
        }
    }
}

/// Built-in tile launch by id (the pre-0.19.0 `launch` body):
/// Zylunara Files/apps when installed beside the shell, the
/// Windows app as the honest fallback.
fn launch_builtin_id(id: &str) {
    if id == "app.explorer" {
        if let Some(files) = files_exe_path() {
            if shell_open(&files.to_string_lossy()) {
                return;
            }
        }
    }
    if let Some(argv) = builtin_argv(id) {
        if launch_builtin(argv) {
            return;
        }
    }
    if let Some(target) = DEFAULT_TARGETS.iter().find(|t| t.id == id) {
        shell_open(&resolve_builtin_command(target.command));
    }
}

fn track_leave(window: HWND) {
    let mut event = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: window,
        dwHoverTime: 0,
    };
    // SAFETY: event is a valid TRACKMOUSEEVENT for our window.
    unsafe {
        TrackMouseEvent(&mut event);
    }
}

fn mouse_pos(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam & 0xFFFF) as i16 as f32 / scale;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as f32 / scale;
    (x, y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    Bar,
    Dock,
    Panel,
    Search,
    Control,
    Overlay,
    Other,
}

fn surface_of(window: HWND) -> Surface {
    STATE.with(|cell| {
        let borrowed = cell.borrow();
        match borrowed.as_ref() {
            Some(state) if window as isize == state.bar_hwnd => Surface::Bar,
            Some(state) if window as isize == state.dock_hwnd => Surface::Dock,
            Some(state) if window as isize == state.panel_hwnd => Surface::Panel,
            Some(state) if window as isize == state.search_hwnd => Surface::Search,
            Some(state) if window as isize == state.control_hwnd => Surface::Control,
            Some(state) if window as isize == state.overlay_hwnd => Surface::Overlay,
            _ => Surface::Other,
        }
    })
}

fn state_scale() -> f32 {
    STATE.with(|cell| cell.borrow().as_ref().map(|s| s.scale).unwrap_or(1.0))
}

/// Milliseconds until just after the next minute boundary.
fn clock_timer_ms() -> u32 {
    let now = now_broken_down();
    ((60 - now.second.min(59)) * 1000 + 50).clamp(250, 60_050)
}

// ---------------------------------------------------------------------------
// Window procedure
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Explorer restarted: the notification area was rebuilt
    // empty, so re-add the tray icon (0.20.0). Dynamic message
    // id, checked before the static match.
    let taskbar_created = taskbar_created_msg();
    if taskbar_created != 0 && msg == taskbar_created {
        if surface_of(window) == Surface::Bar {
            tray_add(window as isize);
        }
        return 0;
    }
    match msg {
        WM_TRAY_ICON => {
            // lparam carries the mouse message over the icon.
            match lparam as u32 {
                WM_RBUTTONUP => show_tray_menu(window as isize),
                WM_LBUTTONDBLCLK => open_search(),
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            // Closing the bar or Dock exits the whole app cleanly;
            // panel/search are popups and never exit by themselves.
            if !matches!(
                surface_of(window),
                Surface::Panel | Surface::Search | Surface::Control | Surface::Overlay
            ) {
                PostQuitMessage(0);
            }
            0
        }
        WM_CLOSE => {
            match surface_of(window) {
                Surface::Panel => close_panel(),
                Surface::Search => close_search(true),
                Surface::Control => close_control(),
                Surface::Overlay => titlebar_hide_overlay(),
                _ => quit(),
            }
            0
        }
        APPBAR_CALLBACK => {
            if wparam == ABN_POSCHANGED {
                refresh_geometry();
            } else if wparam == ABN_FULLSCREENAPP {
                // Hide bar/Dock under fullscreen apps (games, video);
                // show them again when fullscreen ends. The helper
                // also closes panel/search on entry.
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.appbar_fullscreen = lparam != 0;
                    }
                });
                apply_fullscreen_visibility();
            }
            0
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_SEARCH_ID {
                toggle_search();
            }
            0
        }
        WM_SEARCH_INDEX_READY => {
            on_index_ready();
            0
        }
        WM_IPC_READY => {
            drain_ipc();
            0
        }
        WM_CONTROL_READY => {
            drain_control_events();
            0
        }
        WM_TITLEBAR_EVENT => {
            titlebar_on_event(wparam as u32, hwnd(lparam));
            0
        }
        WM_NCHITTEST => {
            // Overlay click-through: only the three circles (plus
            // slop) capture the mouse; gaps fall through to the
            // caption underneath so dragging still works there.
            if surface_of(window) == Surface::Overlay {
                let sx = (lparam & 0xFFFF) as i16 as f32;
                let sy = ((lparam >> 16) & 0xFFFF) as i16 as f32;
                let hit = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .and_then(|s| s.titlebar.layout)
                        .and_then(|layout| layout.hit_test(sx, sy))
                });
                if hit.is_some() {
                    HTCLIENT as LRESULT
                } else {
                    HTTRANSPARENT as LRESULT
                }
            } else if gpu_active()
                && matches!(
                    surface_of(window),
                    Surface::Dock | Surface::Panel | Surface::Search | Surface::Control
                )
            {
                // No per-pixel alpha hit shape on DComp: return
                // HTTRANSPARENT in the transparent rounded corners
                // so clicks fall through (audit M5; CPU layered
                // windows already click through transparent px).
                let sx = (lparam & 0xFFFF) as i16 as f32;
                let sy = ((lparam >> 16) & 0xFFFF) as i16 as f32;
                let surface = surface_of(window);
                let inside = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|state| {
                            // SAFETY: plain rect query on our window.
                            let mut rc: RECT = unsafe { std::mem::zeroed() };
                            if unsafe { GetWindowRect(window, &mut rc) } == 0 {
                                return true;
                            }
                            let x = (sx - rc.left as f32) / state.scale;
                            let y = (sy - rc.top as f32) / state.scale;
                            let w = (rc.right - rc.left) as f32 / state.scale;
                            let h = (rc.bottom - rc.top) as f32 / state.scale;
                            if surface == Surface::Dock {
                                // The pill captures, expanded into
                                // the tooltip strip exactly as far
                                // as core hover_index reaches, so
                                // hover/magnification start where
                                // the mouse is captured: bottom
                                // 14px above the pill, vertical 8px
                                // beside it. Everything beyond is
                                // click-through. The pill itself —
                                // including the 4px auto-hide reveal
                                // strip left inside the work-area
                                // edge — is HTCLIENT, so touching
                                // the strip reveals the Dock.
                                // Hit area follows the DRAWN
                                // dynamic pill, not the full
                                // magnification window, or ~45px
                                // of transparent glass at each
                                // end captures clicks (audit H2).
                                let pill = state.dock_metrics.pill_rect_for_slots(
                                    &current_dock_slots(state),
                                    state.settings.dock_position,
                                );
                                let expanded = match state.settings.dock_position {
                                    DockPosition::Bottom => Rect::new(
                                        pill.x,
                                        pill.y - 14.0,
                                        pill.width,
                                        pill.height + 14.0,
                                    ),
                                    DockPosition::Left => {
                                        Rect::new(pill.x, pill.y, pill.width + 8.0, pill.height)
                                    }
                                    DockPosition::Right => Rect::new(
                                        pill.x - 8.0,
                                        pill.y,
                                        pill.width + 8.0,
                                        pill.height,
                                    ),
                                };
                                expanded.contains(x, y)
                            } else {
                                let r = match surface {
                                    Surface::Search | Surface::Control => {
                                        state.tokens.corner_radius + 6.0
                                    }
                                    _ => state.tokens.corner_radius,
                                };
                                Rect::new(0.0, 0.0, w, h).contains_rounded(r, x, y)
                            }
                        })
                        .unwrap_or(true)
                });
                if inside {
                    HTCLIENT as LRESULT
                } else {
                    HTTRANSPARENT as LRESULT
                }
            } else {
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
        WM_SIGNAL_QUIT => {
            quit();
            0
        }
        WM_ANIM_FRAME => {
            if wparam == 1 {
                on_pacing_dead();
            } else {
                step_animation();
            }
            0
        }
        WM_GPU_FALLBACK => {
            gpu_fallback(wparam as u64, lparam);
            0
        }
        WM_RUNNING_EVENT => {
            running_on_event(wparam as u32, hwnd(lparam));
            0
        }
        WM_POWERBROADCAST => {
            if matches!(wparam, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                on_display_or_resume();
            }
            0
        }
        WM_DWMCOMPOSITIONCHANGED | WM_DEVICECHANGE => {
            on_display_or_resume();
            0
        }
        WM_SIGNAL_SEARCH => {
            // Second instance asked us to surface quick search.
            if !search_is_open() {
                toggle_search();
            }
            0
        }
        WM_ACTIVATE => {
            // Search losing activation = click-away: close it.
            // (WA_INACTIVE == 0 in the low word.)
            if surface_of(window) == Surface::Search && (wparam & 0xFFFF) == 0 {
                close_search(false);
            }
            if surface_of(window) == Surface::Control && (wparam & 0xFFFF) == 0 {
                close_control();
            }
            0
        }
        WM_CHAR => {
            if surface_of(window) == Surface::Search {
                if let Some(c) = char::from_u32(wparam as u32) {
                    let changed = STATE.with(|cell| {
                        cell.borrow_mut()
                            .as_mut()
                            .and_then(|s| s.search.as_mut())
                            .map(|search| {
                                search.notice = None;
                                search.session.push_char(c)
                            })
                            .unwrap_or(false)
                    });
                    if changed {
                        refresh_search_panel();
                    }
                }
                0
            } else {
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            // Device check + acrylic re-apply + redraw even when
            // geometry is unchanged (audit H5/L6: transparency
            // toggle, DWM restart, driver reset).
            on_display_or_resume();
            // Windows theme may have changed in Settings (or by our
            // own toggle broadcast): sync snapshot + tokens.
            let os_dark = os_prefers_dark();
            let changed = STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.os_prefers_dark != os_dark)
                    .unwrap_or(false)
            });
            if changed {
                sync_dark_mode(os_dark, false);
            }
            0
        }
        WM_KEYDOWN => {
            if surface_of(window) == Surface::Control {
                match wparam as u16 {
                    VK_ESCAPE => close_control(),
                    VK_LEFT | VK_RIGHT => {
                        // Arrows adjust volume; Shift+arrows brightness.
                        // SAFETY: plain key-state query.
                        let shift = unsafe { GetKeyState(0x10) } < 0;
                        let delta: i32 = if wparam as u16 == VK_LEFT { -5 } else { 5 };
                        if shift {
                            let current = STATE.with(|cell| {
                                cell.borrow()
                                    .as_ref()
                                    .and_then(|s| s.control_snapshot.brightness.display_value())
                            });
                            if let Some(current) = current {
                                let percent = (i32::from(current) + delta).clamp(0, 100) as u8;
                                optimistic_brightness(percent);
                                send_control(ControlCommand::SetBrightness(percent));
                                draw_control();
                            }
                        } else {
                            let current = STATE.with(|cell| {
                                cell.borrow().as_ref().and_then(|s| {
                                    s.control_snapshot.volume.display_value().map(|v| v.percent)
                                })
                            });
                            if let Some(current) = current {
                                let percent = (i32::from(current) + delta).clamp(0, 100) as u8;
                                optimistic_volume(percent);
                                send_control(ControlCommand::SetVolume(percent));
                                draw_control();
                            }
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            if surface_of(window) == Surface::Search {
                match wparam as u16 {
                    VK_ESCAPE => close_search(true),
                    VK_RETURN => activate_search_result(None),
                    VK_DOWN => {
                        STATE.with(|cell| {
                            if let Some(search) =
                                cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                            {
                                search.session.move_down();
                            }
                        });
                        draw_search();
                    }
                    VK_UP => {
                        STATE.with(|cell| {
                            if let Some(search) =
                                cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                            {
                                search.session.move_up();
                            }
                        });
                        draw_search();
                    }
                    VK_NEXT => {
                        STATE.with(|cell| {
                            if let Some(search) =
                                cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                            {
                                search.session.page_down();
                            }
                        });
                        draw_search();
                    }
                    VK_PRIOR => {
                        STATE.with(|cell| {
                            if let Some(search) =
                                cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                            {
                                search.session.page_up();
                            }
                        });
                        draw_search();
                    }
                    VK_BACK => {
                        // SAFETY: plain key-state query.
                        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
                        let changed = STATE.with(|cell| {
                            cell.borrow_mut()
                                .as_mut()
                                .and_then(|s| s.search.as_mut())
                                .map(|search| {
                                    if ctrl {
                                        search.session.delete_word()
                                    } else {
                                        search.session.backspace()
                                    }
                                })
                                .unwrap_or(false)
                        });
                        if changed {
                            refresh_search_panel();
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            if wparam == VK_ESCAPE as WPARAM {
                // Esc closes an open menu first; with no menu open it
                // is the documented exit gesture.
                let panel_open = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|s| s.panel.is_some())
                        .unwrap_or(false)
                });
                if control_is_open() {
                    close_control();
                } else if panel_open {
                    close_panel();
                } else {
                    quit();
                }
                0
            } else {
                DefWindowProcW(window, msg, wparam, lparam)
            }
        }
        WM_TIMER => {
            match wparam {
                TIMER_CLOCK => {
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut() {
                            Some(state) => {
                                let text = format_clock(state.settings.locale, &now_broken_down());
                                if text != state.clock_text {
                                    state.clock_text = text;
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if changed {
                        let _ = draw_bar();
                    }
                    // Re-arm aligned to the next minute (idle
                    // wakeups: ~1/min, not 1/s — audit M9).
                    // SAFETY: our window/timer id.
                    unsafe {
                        SetTimer(window, TIMER_CLOCK, clock_timer_ms(), None);
                    }
                    check_alarms();
                }
                TIMER_RUNNING => refresh_running(),
                TIMER_RUNNING_DEBOUNCE => running_on_debounce_timer(),
                TIMER_ALARM => on_alarm_timer(),
                TIMER_CARET => {
                    STATE.with(|cell| {
                        if let Some(search) =
                            cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                        {
                            search.caret_on = !search.caret_on;
                        }
                    });
                    draw_search();
                }
                TIMER_ANIM => step_animation(),
                TIMER_CONTROL => tick_control_timeouts(),
                _ => {}
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_pos(lparam, state_scale());
            track_leave(window);
            match surface_of(window) {
                Surface::Bar => {
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut() {
                            Some(state) => {
                                let (layout, _) = bar_layout(state);
                                let hover = layout.hit_test(x, y);
                                if hover != state.bar_hover {
                                    state.bar_hover = hover;
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if changed {
                        draw_bar();
                    }
                }
                Surface::Dock => {
                    let hover_changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut() {
                            Some(state) => {
                                // Axis coordinate: x for bottom Dock,
                                // y for left/right. Entering the reveal
                                // strip also un-hides via step_animation.
                                let axis = if state.settings.dock_position.is_vertical() {
                                    y
                                } else {
                                    x
                                };
                                if state.dock_hover_x.is_none()
                                    && state.dock_strength_spring.value < 0.05
                                {
                                    state.dock_cursor_spring.snap_to(axis);
                                }
                                state.dock_hover_x = Some(axis);
                                // Tooltip target from the slots as
                                // currently displayed.
                                let slots = current_dock_slots(state);
                                let hover = state.dock_metrics.hover_index(
                                    &slots,
                                    state.settings.dock_position,
                                    x,
                                    y,
                                );
                                if hover != state.dock_hover_index {
                                    state.dock_hover_index = hover;
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if hover_changed {
                        // Tooltip follows the hovered tile even
                        // when magnification has settled (no
                        // animation frames at idle otherwise).
                        let _ = draw_dock();
                    }
                    ensure_anim_timer();
                }
                Surface::Panel => {
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut().and_then(|s| s.panel.as_mut()) {
                            Some(panel) => {
                                let hover = panel.layout.hit_test(&panel.menu, x, y);
                                if hover != panel.hover {
                                    panel.hover = hover;
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if changed {
                        draw_panel();
                    }
                }
                Surface::Search => {
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut().and_then(|s| s.search.as_mut()) {
                            Some(search) => {
                                let hover = search
                                    .layout
                                    .hit_test(x, y)
                                    .map(|row| row + search.session.scroll_offset());
                                if hover != search.hover {
                                    search.hover = hover;
                                    if let Some(index) = hover {
                                        search.session.select(index);
                                    }
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if changed {
                        draw_search();
                    }
                }
                Surface::Control => {
                    let dragging = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .and_then(|s| s.control_ui.as_ref())
                            .map(|ui| (ui.dragging.is_some(), ui.layout.rect))
                    });
                    if let Some((true, rect)) = dragging {
                        control_drag_to(x + rect.x, false);
                    } else {
                        let changed = STATE.with(|cell| {
                            let mut borrowed = cell.borrow_mut();
                            match borrowed.as_mut().and_then(|s| s.control_ui.as_mut()) {
                                Some(ui) => {
                                    let hit = ui.layout.hit_test(
                                        ui.tab,
                                        x + ui.layout.rect.x,
                                        y + ui.layout.rect.y,
                                    );
                                    if ui.hover != Some(hit) {
                                        ui.hover = Some(hit);
                                        true
                                    } else {
                                        false
                                    }
                                }
                                None => false,
                            }
                        });
                        if changed {
                            draw_control();
                        }
                    }
                }
                Surface::Overlay => {
                    // Physical local coords for the overlay (its
                    // scale is the target window's, not the shell's).
                    let px = (lparam & 0xFFFF) as i16 as f32;
                    let py = ((lparam >> 16) & 0xFFFF) as i16 as f32;
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut() {
                            Some(state) => {
                                let hover = state
                                    .titlebar
                                    .layout
                                    .and_then(|layout| layout.hit_test_local(px, py));
                                if hover != state.titlebar.overlay.hover {
                                    state.titlebar.overlay.apply(OverlayEvent::Hover(hover));
                                    true
                                } else {
                                    false
                                }
                            }
                            None => false,
                        }
                    });
                    if changed {
                        titlebar_refresh_overlay();
                    }
                }
                Surface::Other => {}
            }
            0
        }
        WM_MOUSELEAVE => {
            match surface_of(window) {
                Surface::Bar => {
                    STATE.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            state.bar_hover = None;
                        }
                    });
                    draw_bar();
                }
                Surface::Dock => {
                    STATE.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            state.dock_hover_x = None;
                            state.dock_hover_index = None;
                        }
                    });
                    // Magnification springs back to flat; the
                    // animation redraws without the tooltip.
                    ensure_anim_timer();
                }
                Surface::Panel => {
                    let changed = STATE.with(|cell| {
                        let mut borrowed = cell.borrow_mut();
                        match borrowed.as_mut().and_then(|s| s.panel.as_mut()) {
                            Some(panel) if panel.hover.is_some() => {
                                panel.hover = None;
                                true
                            }
                            _ => false,
                        }
                    });
                    if changed {
                        draw_panel();
                    }
                }
                Surface::Search => {
                    STATE.with(|cell| {
                        if let Some(search) =
                            cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                        {
                            search.hover = None;
                        }
                    });
                    draw_search();
                }
                Surface::Control => {
                    STATE.with(|cell| {
                        if let Some(ui) = cell
                            .borrow_mut()
                            .as_mut()
                            .and_then(|s| s.control_ui.as_mut())
                        {
                            ui.hover = None;
                        }
                    });
                    draw_control();
                }
                Surface::Overlay => {
                    STATE.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            state.titlebar.overlay.apply(OverlayEvent::Hover(None));
                        }
                    });
                    titlebar_refresh_overlay();
                }
                Surface::Other => {}
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_pos(lparam, state_scale());
            match surface_of(window) {
                Surface::Bar => {
                    let zone = STATE.with(|cell| {
                        cell.borrow().as_ref().and_then(|state| {
                            let (layout, _) = bar_layout(state);
                            layout.hit_test(x, y)
                        })
                    });
                    match zone {
                        Some(BarZoneKind::AppName) => toggle_panel(PanelKind::BarMenu(0)),
                        Some(BarZoneKind::Menu(i)) => toggle_panel(PanelKind::BarMenu(i + 1)),
                        Some(BarZoneKind::Search) => toggle_search(),
                        Some(BarZoneKind::Control) => toggle_control(ControlTab::Controls),
                        Some(BarZoneKind::Clock) => toggle_control(ControlTab::Notifications),
                        _ => {
                            close_panel();
                            close_control();
                        }
                    }
                }
                Surface::Dock => {
                    let hit = STATE.with(|cell| {
                        cell.borrow().as_ref().and_then(|state| {
                            let slots = current_dock_slots(state);
                            state.dock_metrics.hit_test_position(
                                &slots,
                                state.settings.dock_position,
                                x,
                                y,
                            )
                        })
                    });
                    if let Some(index) = hit {
                        close_search(false);
                        launch(index);
                    }
                }
                Surface::Panel => {
                    // With capture, clicks anywhere land here; a click
                    // outside an enabled item is click-away = close.
                    let chosen = STATE.with(|cell| {
                        let borrowed = cell.borrow();
                        let panel = borrowed.as_ref()?.panel.as_ref()?;
                        let index = panel.layout.hit_test(&panel.menu, x, y)?;
                        let item = panel.menu.items.get(index)?;
                        if !item.enabled || item.id.is_empty() {
                            return None;
                        }
                        Some((item.id.clone(), panel.kind))
                    });
                    match chosen {
                        Some((id, kind)) => match action_for_id(&id) {
                            Some(action) => handle_panel_action(action, kind),
                            None => {
                                // Registered app menu item: forward
                                // to the foreground app over IPC.
                                close_panel();
                                let pid = STATE.with(|cell| {
                                    cell.borrow()
                                        .as_ref()
                                        .map(|s| s.foreground_app_pid)
                                        .unwrap_or(0)
                                });
                                if pid != 0 {
                                    ipc_send_to(pid, &Message::MenuAction { action_id: id });
                                }
                            }
                        },
                        None => close_panel(),
                    }
                }
                Surface::Search => {
                    let hit = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .and_then(|s| s.search.as_ref())
                            .and_then(|search| {
                                search
                                    .layout
                                    .hit_test(x, y)
                                    .map(|row| row + search.session.scroll_offset())
                            })
                    });
                    if let Some(index) = hit {
                        activate_search_result(Some(index));
                    }
                }
                Surface::Control => {
                    // Capture means outside clicks land here too:
                    // outside the panel = click-away close.
                    let hit = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .and_then(|s| s.control_ui.as_ref())
                            .map(|ui| {
                                let px = x + ui.layout.rect.x;
                                let py = y + ui.layout.rect.y;
                                if ui.layout.rect.contains(px, py) {
                                    Some(ui.layout.hit_test(ui.tab, px, py))
                                } else {
                                    None
                                }
                            })
                    });
                    match hit {
                        Some(Some(hit)) => control_action(hit),
                        _ => close_control(),
                    }
                }
                Surface::Overlay => {
                    let px = (lparam & 0xFFFF) as i16 as f32;
                    let py = ((lparam >> 16) & 0xFFFF) as i16 as f32;
                    let button = STATE.with(|cell| {
                        cell.borrow()
                            .as_ref()
                            .and_then(|s| s.titlebar.layout)
                            .and_then(|layout| layout.hit_test_local(px, py))
                    });
                    if let Some(button) = button {
                        titlebar_overlay_click(button);
                    }
                }
                Surface::Other => {}
            }
            0
        }
        WM_LBUTTONUP => {
            if surface_of(window) == Surface::Control {
                let (x, _y) = mouse_pos(lparam, state_scale());
                let rect_x = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .and_then(|s| s.control_ui.as_ref().map(|ui| ui.layout.rect.x))
                });
                if let Some(rect_x) = rect_x {
                    control_drag_to(x + rect_x, true);
                }
                STATE.with(|cell| {
                    if let Some(ui) = cell
                        .borrow_mut()
                        .as_mut()
                        .and_then(|s| s.control_ui.as_mut())
                    {
                        ui.dragging = None;
                        ui.last_drag_sent = None;
                    }
                });
            }
            0
        }
        WM_MOUSEWHEEL => {
            if surface_of(window) == Surface::Search {
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                let rows = if delta > 0 { -3 } else { 3 };
                STATE.with(|cell| {
                    if let Some(search) = cell.borrow_mut().as_mut().and_then(|s| s.search.as_mut())
                    {
                        search.session.scroll_by(rows);
                        search.hover = None;
                    }
                });
                draw_search();
                return 0;
            }
            if surface_of(window) == Surface::Control {
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                let step: i32 = if delta > 0 { 2 } else { -2 };
                let current = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .and_then(|s| s.control_snapshot.volume.display_value().map(|v| v.percent))
                });
                if let Some(current) = current {
                    let percent = (i32::from(current) + step).clamp(0, 100) as u8;
                    optimistic_volume(percent);
                    send_control(ControlCommand::SetVolume(percent));
                    draw_control();
                }
            }
            0
        }
        WM_RBUTTONDOWN => {
            let (x, y) = mouse_pos(lparam, state_scale());
            match surface_of(window) {
                // Right-click on the bar opens the Zylunara menu
                // (documented change from 2a's right-click-exit).
                Surface::Bar => toggle_panel(PanelKind::BarMenu(0)),
                Surface::Dock => {
                    let hit = STATE.with(|cell| {
                        cell.borrow().as_ref().and_then(|state| {
                            let slots = current_dock_slots(state);
                            state.dock_metrics.hit_test_position(
                                &slots,
                                state.settings.dock_position,
                                x,
                                y,
                            )
                        })
                    });
                    match hit {
                        Some(index) => toggle_panel(PanelKind::DockContext(index)),
                        None => toggle_panel(PanelKind::ShellAboveDock),
                    }
                }
                Surface::Panel => close_panel(),
                Surface::Control => close_control(),
                Surface::Search | Surface::Overlay => {}
                Surface::Other => {}
            }
            0
        }
        WM_DPICHANGED => {
            let new_scale = (wparam & 0xFFFF) as f32 / 96.0;
            if new_scale > 0.0 {
                close_panel();
                close_search(false);
                close_control();
                let snapshot = STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|s| (s.bar_hwnd, s.appbar_registered, s.settings.menu_bar_visible))
                });
                let (screen, _) = screen_geometry(new_scale);
                let bar_rect = match snapshot {
                    Some((bar, true, true)) => appbar_set_pos(hwnd(bar), screen, new_scale),
                    _ => proposed_appbar_rect(screen, ScreenEdge::Top, BAR_HEIGHT),
                };
                let (_, work) = screen_geometry(new_scale);
                STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.scale = new_scale;
                        state.screen = screen;
                        state.work_area = work;
                        state.bar_rect = bar_rect;
                        // Hover coordinates were in the old
                        // scale/geometry; the new work area may
                        // also clamp the icon size.
                        state.dock_hover_index = None;
                        state.dock_hover_x = None;
                        recompute_dock_metrics(state);
                    }
                });
                place_windows();
                draw_bar();
                draw_dock();
            }
            0
        }
        _ => DefWindowProcW(window, msg, wparam, lparam),
    }
}

fn register_class(instance: HINSTANCE, name: &str) -> Result<Vec<u16>, String> {
    let class_name = wide(name);
    let window_class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: ptr::null_mut(),
        // SAFETY: IDC_ARROW is a system cursor id; null instance is
        // the documented way to load it.
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    // SAFETY: window_class and class_name outlive the call; RegisterClassW
    // copies the name.
    if unsafe { RegisterClassW(&window_class) } == 0 {
        return Err(format!("RegisterClassW gagal untuk {name}"));
    }
    Ok(class_name)
}

fn create_surface(
    instance: HINSTANCE,
    class_name: &[u16],
    title: &str,
    no_activate: bool,
    layered: bool,
) -> Result<HWND, String> {
    let title_wide = wide(title);
    // SAFETY: buffers outlive the call. Borderless popup + layered +
    // topmost + tool window: floats over the desktop, no taskbar
    // button, hides nothing. Bar/Dock are WS_EX_NOACTIVATE so they
    // never steal focus from the user's app; panel/search activate
    // because they need keyboard input.
    // GPU surfaces: NOREDIRECTIONBITMAP (DComp owns pixels, no
    // layered alpha). Overlay always layered (explicit flag,
    // audit L8 — never inferred from the title).
    let ex_style = if layered {
        WS_EX_LAYERED
    } else {
        WS_EX_NOREDIRECTIONBITMAP
    } | WS_EX_TOPMOST
        | WS_EX_TOOLWINDOW
        | if no_activate { WS_EX_NOACTIVATE } else { 0 };
    let window = unsafe {
        CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title_wide.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null::<c_void>(),
        )
    };
    if window.is_null() {
        return Err(format!("CreateWindowExW gagal untuk {title}"));
    }
    Ok(window)
}

/// Entry with Phase 8 flags. `quit_signal` is `zylunara.exe
/// --quit`: signal the running instance to exit gracefully
/// (installer/updater/uninstaller path) instead of starting.
pub fn run_with_options(
    autostart: bool,
    after_update: Option<String>,
    quit_signal: bool,
) -> Result<(), String> {
    // Single-instance guard: a second Zylunara would double-register
    // AppBars/hotkeys and race settings writes. Named mutex in the
    // per-session namespace; held for the whole run.
    let mutex_name = wide(r"Local\ZylunaraShell");
    // SAFETY: name buffer outlives the call; handle closed at exit.
    let instance_mutex: HANDLE = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    if instance_mutex.is_null() {
        // Fail closed: running unguarded risks two shells fighting
        // over the AppBar strip and settings file.
        // SAFETY: reading last-error right after CreateMutexW.
        let error = unsafe { GetLastError() };
        return Err(format!(
            "CreateMutexW gagal (error {error}); Zylunara tidak dijalankan tanpa penjaga satu-instance"
        ));
    }
    // SAFETY: reading last-error right after CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: closing our handle to the existing mutex.
        unsafe { CloseHandle(instance_mutex) };
        // Signal the running instance to open quick search, so a
        // second launch does something useful instead of nothing.
        let class_name = wide("ZylunaraBar");
        // SAFETY: class name buffer outlives the call.
        let existing = unsafe { FindWindowW(class_name.as_ptr(), ptr::null()) };
        if !existing.is_null() {
            // SAFETY: posting our private signal to the first
            // instance's bar window; no pointers cross processes.
            unsafe {
                PostMessageW(
                    existing,
                    if quit_signal {
                        WM_SIGNAL_QUIT
                    } else {
                        WM_SIGNAL_SEARCH
                    },
                    0,
                    0,
                );
            }
        }
        if quit_signal {
            eprintln!("Zylunara: sinyal keluar dikirim ke instance yang jalan.");
        } else {
            eprintln!("Zylunara sudah jalan; instance kedua keluar.");
        }
        return Ok(());
    }
    if quit_signal {
        // No instance was running (we just created the mutex):
        // --quit is a successful no-op for the installer.
        // SAFETY: handle acquired above, closed exactly once.
        unsafe { CloseHandle(instance_mutex) };
        return Ok(());
    }
    let result = run_shell(autostart, after_update);
    // SAFETY: handle acquired above, closed exactly once.
    unsafe { CloseHandle(instance_mutex) };
    result
}

fn run_shell(autostart: bool, after_update: Option<String>) -> Result<(), String> {
    let (settings, settings_path, settings_writable) = load_settings();
    if let Err(errors) = settings.validate() {
        return Err(format!("pengaturan tidak valid: {errors:?}"));
    }
    // Phase 8 autostart crash-loop guard: a marker file exists
    // while the shell runs and is removed on clean exit; finding
    // it at an --autostart launch means the previous run died
    // abnormally. Three abnormal exits in ten minutes stops
    // autostart (manual launch still works and clears the list).
    let crash_state = autostart_state_path();
    if autostart {
        let now = unix_now();
        let mut failures = read_abnormal_exits(&crash_state);
        if crash_state
            .as_ref()
            .is_some_and(|path| path.with_extension("running").is_file())
        {
            failures.push(now);
        }
        failures = zylunara_core::update::prune_abnormal_exits(&failures, now);
        write_abnormal_exits(&crash_state, &failures);
        if !zylunara_core::update::autostart_allowed(&failures, now) {
            eprintln!(
                "Zylunara: {}",
                zylunara_core::i18n::t(settings.locale, "update.autostart_crash_loop")
            );
            return Ok(());
        }
    } else if crash_state.is_some() {
        // Manual launch: user is here, reset the guard.
        write_abnormal_exits(&crash_state, &[]);
    }
    if let Some(path) = &crash_state {
        let _ = std::fs::write(path.with_extension("running"), "running\n");
    }
    // Update check is opt-in and fail-closed in this build: no
    // signing key is embedded yet, so there is nothing to fetch
    // that could ever verify. Log honestly instead of pretending.
    if settings.update_check
        && zylunara_core::update::check_due(
            settings.last_update_check,
            unix_now(),
            zylunara_core::update::UPDATE_CHECK_INTERVAL_SECS,
        )
    {
        eprintln!(
            "Zylunara: cek pembaruan aktif, tapi kunci publik penandatangan              belum tertanam di build ini; pemeriksaan dilewati (fail-closed)."
        );
    }
    // DPI awareness before renderer/window creation (audit L7).
    // SAFETY: must be set before creating windows; failure
    // (already set) is harmless and ignored.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    init_renderer(&settings);
    let os_dark = os_prefers_dark();
    let tokens = ThemeTokens::from_settings(&settings, os_dark);
    let locale: Locale = settings.locale;
    let bar_visible = settings.menu_bar_visible;

    // SAFETY: null module name = this process's executable.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(ptr::null()) };
    if instance.is_null() {
        return Err("GetModuleHandleW gagal".to_string());
    }

    let bar_class = register_class(instance, "ZylunaraBar")?;
    let dock_class = register_class(instance, "ZylunaraDock")?;
    let panel_class = register_class(instance, "ZylunaraPanel")?;
    let search_class = register_class(instance, "ZylunaraSearch")?;
    let control_class = register_class(instance, "ZylunaraControl")?;
    let overlay_class = register_class(instance, "ZylunaraTitlebarOverlay")?;
    let bar = create_surface(instance, &bar_class, "Zylunara — Bar", true, !gpu_active())?;
    let dock = match create_surface(
        instance,
        &dock_class,
        "Zylunara — Dock",
        true,
        !gpu_active(),
    ) {
        Ok(dock) => dock,
        Err(message) => {
            // SAFETY: bar is our window; don't leak it on the error path.
            unsafe { DestroyWindow(bar) };
            return Err(message);
        }
    };
    let panel = match create_surface(
        instance,
        &panel_class,
        "Zylunara — Menu",
        false,
        !gpu_active(),
    ) {
        Ok(panel) => panel,
        Err(message) => {
            // SAFETY: both are our windows; don't leak them.
            unsafe {
                DestroyWindow(dock);
                DestroyWindow(bar);
            }
            return Err(message);
        }
    };
    // Search panel is pre-created hidden so opening it is a show +
    // blit, not window creation (the <100 ms budget).
    let search = match create_surface(
        instance,
        &search_class,
        "Zylunara — Pencarian",
        false,
        !gpu_active(),
    ) {
        Ok(search) => search,
        Err(message) => {
            // SAFETY: our windows; don't leak them.
            unsafe {
                DestroyWindow(panel);
                DestroyWindow(dock);
                DestroyWindow(bar);
            }
            return Err(message);
        }
    };

    // Control panel likewise pre-created hidden.
    let control = match create_surface(
        instance,
        &control_class,
        "Zylunara — Pusat Kontrol",
        false,
        !gpu_active(),
    ) {
        Ok(control) => control,
        Err(message) => {
            // SAFETY: our windows; don't leak them.
            unsafe {
                DestroyWindow(search);
                DestroyWindow(panel);
                DestroyWindow(dock);
                DestroyWindow(bar);
            }
            return Err(message);
        }
    };

    // Phase 6 overlay: pre-created hidden, no-activate. It only
    // ever shows over an allowlisted foreground window while the
    // feature is enabled in settings (default off).
    let overlay = match create_surface(instance, &overlay_class, "Zylunara — Title Bar", true, true)
    {
        Ok(overlay) => overlay,
        Err(message) => {
            // SAFETY: our windows; don't leak them.
            unsafe {
                DestroyWindow(control);
                DestroyWindow(search);
                DestroyWindow(panel);
                DestroyWindow(dock);
                DestroyWindow(bar);
            }
            return Err(message);
        }
    };

    // SAFETY: bar is a live window; DPI 0 means "unknown", treated as 96.
    let dpi = unsafe { GetDpiForWindow(bar) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let (screen, _) = screen_geometry(scale);

    // Reserve the top edge before showing anything, so maximized
    // windows never slide under the bar. Failure falls back to the
    // 2a floating bar.
    let appbar_registered = bar_visible && appbar_register(bar);
    let bar_rect = if appbar_registered {
        appbar_set_pos(bar, screen, scale)
    } else {
        proposed_appbar_rect(screen, ScreenEdge::Top, BAR_HEIGHT)
    };
    let (_, work_area) = screen_geometry(scale);

    let dock_items = initial_dock_items(&settings);
    let base = effective_dock_base(
        dock_items.len(),
        settings.dock_icon_size as f32,
        settings.dock_magnification,
        settings.dock_position,
        work_area,
    );
    let dock_metrics = dock_window_metrics_with_separator(
        dock_items.len().max(1),
        base,
        base * DOCK_MAGNIFICATION,
        DOCK_SPACING,
        settings.dock_magnification,
        if dock_items.len() > 1 { Some(0) } else { None },
    );
    let dock_item_count = dock_items.len();

    let (hotkey_active, hotkey_notice) =
        register_search_hotkey(bar, settings.search_hotkey, locale);
    let catalog = base_catalog(locale);
    let (search_usage, search_usage_writable) = load_search_usage();
    let ipc_queue: Arc<Mutex<Vec<(IpcRole, u32, Message)>>> = Arc::new(Mutex::new(Vec::new()));
    let ipc_writers: IpcWriters = Arc::new(Mutex::new(HashMap::new()));
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(AppState {
            settings,
            settings_path,
            settings_writable,
            os_prefers_dark: os_dark,
            tokens,
            bar_hwnd: bar as isize,
            dock_hwnd: dock as isize,
            panel_hwnd: panel as isize,
            search_hwnd: search as isize,
            control_hwnd: control as isize,
            overlay_hwnd: overlay as isize,
            titlebar: TitlebarUi::default(),
            scale,
            screen,
            work_area,
            bar_rect,
            appbar_registered,
            dock_metrics,
            dock_items,
            dock_hover_index: None,
            dock_auto_selected: false,
            dock_hover_x: None,
            bar_hover: None,
            clock_text: format_clock(locale, &now_broken_down()),
            panel: None,
            running: vec![false; dock_item_count],
            dock_cursor_spring: Spring::new(dock_metrics.width / 2.0, 0.09),
            dock_strength_spring: Spring::new(0.0, 0.12),
            dock_hide_progress: 0.0,
            anim_timer_running: false,
            last_anim_tick: None,
            search: None,
            catalog,
            search_usage,
            search_usage_writable,
            pending_catalog: Arc::new(Mutex::new(None)),
            index_refreshing: false,
            refresh_gate: RefreshGate::new(INDEX_REFRESH_MIN_SECONDS),
            started_at: Instant::now(),
            hotkey_active,
            hotkey_notice,
            prev_foreground: 0,
            fullscreen_hidden: false,
            appbar_fullscreen: false,
            fallback_fullscreen: false,
            pid_cache: HashMap::new(),
            running_hooks: Vec::new(),
            running_gate: RunningRefreshGate::new(),
            ipc_queue: Arc::clone(&ipc_queue),
            ipc_writers: Arc::clone(&ipc_writers),
            registered_apps: Vec::new(),
            foreground_app_pid: 0,
            active_window: None,
            last_settings_reload: None,
            files_badge: 0,
            control_snapshot: {
                let mut snapshot = ControlSnapshot::default();
                snapshot.dark_mode.on_os_value(os_dark);
                snapshot
            },
            notifications: NotificationCenter::default(),
            control_ui: None,
            control_workers: None,
            control_epoch: Instant::now(),
            ringing_alarm: None,
            alarm_beeps: 0,
            snoozed_alarm: load_persisted_snooze(),
        });
    });
    // Files (or a future built-in app) connects here to register its
    // menu; absence/failure leaves fallback menus, never blocks.
    spawn_ipc_server(
        bar as isize,
        Arc::clone(&ipc_queue),
        Some(ipc_writers),
        IpcRole::App,
    );
    // Helper pipe exists from the start so a future signed helper
    // can connect without squatting the app pipe (audit H2); with
    // no helper installed it simply never gets a valid peer.
    spawn_ipc_server(bar as isize, ipc_queue, None, IpcRole::Helper);
    // Phase 5 workers: audio + system threads idle on channels;
    // initial refresh fills the snapshot before first panel open.
    let workers = crate::windows_control::spawn(bar as isize, WM_CONTROL_READY);
    workers.send(ControlCommand::RefreshAll);
    STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.control_workers = Some(workers);
        }
    });
    if STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.hotkey_notice.is_some())
            .unwrap_or(false)
    }) {
        push_internal_notification("notifications.internal.hotkey", "");
    }

    // Phase 6: hooks + harmonisation only when the user enabled
    // title bars with a non-empty allowlist in settings.
    let titlebar_active = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.settings.titlebar_enabled && !s.settings.titlebar_allowlist.is_empty())
            .unwrap_or(false)
    });
    if titlebar_active {
        titlebar_install_hooks();
        titlebar_sweep();
        // SAFETY: plain foreground query.
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_null() {
            titlebar_on_foreground(foreground);
        }
    }

    place_windows();
    apply_acrylic_all();
    draw_bar();
    draw_dock();
    // Tray icon (0.20.0): always-findable exit next to the
    // clock, even when the menu bar is hidden.
    tray_add(bar as isize);
    refresh_running();
    check_alarms();
    arm_snooze_timer();

    // SAFETY: all windows are ours. Show without stealing focus; the
    // panel stays hidden until a menu opens. The 1s clock timer only
    // redraws when the minute changes; the 2s running timer only
    // redraws the Dock when indicators change — idle CPU stays ~0.
    unsafe {
        if bar_visible {
            ShowWindow(bar, SW_SHOWNOACTIVATE);
        }
        ShowWindow(dock, SW_SHOWNOACTIVATE);
        if SetTimer(bar, TIMER_CLOCK, clock_timer_ms(), None) == 0 {
            eprintln!("Zylunara: SetTimer jam gagal");
        }
        // WinEvent hooks drive indicators; poll is a 30 s safety
        // sweep on success, exact 2 s polling on failure.
        if STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| s.settings.dock_auto_hide)
                .unwrap_or(false)
        }) {
            ensure_anim_timer();
        }
        let running_interval = if running_install_hooks() {
            30_000
        } else {
            2_000
        };
        if SetTimer(bar, TIMER_RUNNING, running_interval, None) == 0 {
            eprintln!("Zylunara: SetTimer indikator gagal");
        }
    }
    // Phase 8 health marker: bar/Dock are up, so an updater
    // waiting on this file may delete its backup.
    if let Some(from) = &after_update {
        if let Some(dir) = local_appdata_dir().map(|d| d.join("Zylunara").join("update")) {
            if std::fs::create_dir_all(&dir).is_ok() {
                let marker = dir.join(format!(
                    "healthy-{}",
                    zylunara_core::update::CURRENT_VERSION
                ));
                let _ = std::fs::write(&marker, format!("from {from}\n"));
            }
        }
    }
    // First full index in the background; panel already works with
    // the suggestions catalog meanwhile.
    maybe_refresh_index(true);

    // Standard message loop. GetMessageW returns 0 on WM_QUIT and -1
    // on error; both end the loop, error is reported. On the way out,
    // make sure the AppBar strip is released whatever happened.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    let mut loop_error: Option<String> = None;
    loop {
        // SAFETY: msg is a valid MSG buffer.
        let result = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if result == 0 {
            break;
        }
        if result == -1 {
            loop_error = Some("GetMessageW gagal".to_string());
            break;
        }
        // SAFETY: msg was filled by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Restore contract + worker join even when the loop ended via
    // a path that bypassed quit() (bar destroyed, GetMessage error).
    tray_remove(STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bar_hwnd).unwrap_or(0)));
    stop_pacing_thread();
    running_uninstall_hooks();
    titlebar_shutdown();
    // Detach DComp targets before windows/state go away (L4).
    let surface_handles = STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            [
                s.bar_hwnd,
                s.dock_hwnd,
                s.panel_hwnd,
                s.search_hwnd,
                s.control_hwnd,
            ]
        })
    });
    if let Some(handles) = surface_handles {
        GPU.with(|cell| {
            if let Some(renderer) = cell.borrow_mut().as_mut() {
                for handle in handles {
                    if handle != 0 {
                        // SAFETY: our surfaces, previously attached.
                        unsafe { renderer.detach(handle) };
                    }
                }
            }
        });
    }
    let workers = STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|state| state.control_workers.take())
    });
    if let Some(workers) = workers {
        workers.shutdown_and_join();
    }
    let still_registered = STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| (s.appbar_registered, s.bar_hwnd))
            .unwrap_or((false, 0))
    });
    if still_registered.0 && still_registered.1 != 0 {
        appbar_unregister(hwnd(still_registered.1));
    }
    if still_registered.1 != 0 {
        // SAFETY: releasing our hotkey registration (no-op if none).
        unsafe {
            UnregisterHotKey(hwnd(still_registered.1), HOTKEY_SEARCH_ID);
        }
    }
    if let Some(path) = &crash_state {
        let _ = std::fs::remove_file(path.with_extension("running"));
    }
    match loop_error {
        Some(message) => Err(message),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Phase 8 helpers: autostart crash-loop state, local appdata paths
// ---------------------------------------------------------------------------

fn local_appdata_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

fn autostart_state_path() -> Option<PathBuf> {
    local_appdata_dir().map(|dir| dir.join("Zylunara").join("autostart-failures.txt"))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_abnormal_exits(path: &Option<PathBuf>) -> Vec<i64> {
    let Some(path) = path else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|line| line.trim().parse::<i64>().ok())
                .take(64)
                .collect()
        })
        .unwrap_or_default()
}

fn write_abnormal_exits(path: &Option<PathBuf>, failures: &[i64]) {
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = failures
        .iter()
        .map(|t| t.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(path, text);
}
