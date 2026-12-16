//! Versioned binary framing for Zylunara shell <-> app IPC.
//!
//! This crate is intentionally transport-agnostic: it only turns
//! [`Message`] values into bytes and back. The Windows shell is expected to
//! carry those bytes over a named pipe, but nothing here touches the OS, so
//! the codec is fully testable on any platform.
//!
//! # Wire format
//!
//! Every frame is laid out as:
//!
//! ```text
//! +----------------+----------------+----------------+------------------+
//! | payload_len    | version        | kind           | payload          |
//! | u32 LE         | u16 LE         | u16 LE         | payload_len bytes|
//! +----------------+----------------+----------------+------------------+
//! ```
//!
//! * `payload_len` counts only the payload bytes that follow the 8-byte
//!   header (length + version + kind), so the total frame size is
//!   `8 + payload_len`.
//! * `version` is [`PROTOCOL_VERSION`] for frames this crate produces.
//! * `kind` identifies the [`Message`] variant (see the `KIND_*` constants
//!   in the source; values are stable and must never be reused).
//! * Inside the payload, strings are `u32 LE byte length + UTF-8 bytes`,
//!   booleans are a single byte (`0` = false, `1` = true; any non-zero byte
//!   decodes as true), counts and other integers are `u32 LE`, and
//!   sequences are a `u32 LE` element count followed by each element.
//!
//! A whole frame (header + payload) may not exceed [`MAX_FRAME_BYTES`].
//! [`encode`] refuses to produce a larger frame and [`decode`] refuses to
//! accept one, which bounds the memory a hostile or buggy peer can make the
//! shell allocate while reading from the pipe.
//!
//! # Stream reading
//!
//! On a byte stream (such as a named pipe in byte mode) a reader should
//! first read exactly 4 bytes, pass them to [`frame_len`] to learn the
//! total frame size, then read the remaining `total - 4` bytes and hand the
//! complete frame to [`decode`]. If [`frame_len`] returns `None` the peer
//! is not speaking this protocol (or is hostile) and the connection should
//! be dropped.

/// Current wire protocol version. Bump only for incompatible changes;
/// decoders reject any other version with [`DecodeError::UnknownVersion`].
pub const PROTOCOL_VERSION: u16 = 1;

/// Maximum total frame size in bytes, header included (64 KiB).
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

/// Bytes before the payload: 4 (length) + 2 (version) + 2 (kind).
const HEADER_BYTES: usize = 8;

// Message kind tags. These values are part of the wire protocol: never
// renumber or reuse them, only append new ones.
const KIND_REGISTER_APP: u16 = 1;
const KIND_MENU_ACTION: u16 = 2;
const KIND_OPEN_PATH: u16 = 3;
const KIND_SET_BADGE: u16 = 4;
const KIND_APP_EXITING: u16 = 5;
const KIND_SETTINGS_CHANGED: u16 = 6;
// Phase 5: notification-helper messages. The helper is a future signed
// packaged process (Windows notification capture requires package
// identity); these types exist so the shell side is ready and tested,
// not because capture works unpackaged.
const KIND_NOTIFICATION_POSTED: u16 = 7;
const KIND_NOTIFICATION_REMOVED: u16 = 8;
const KIND_CAPTURE_STATUS: u16 = 9;

/// One entry of an application's menu, as sent to the shell at registration.
///
/// Labels are carried in both supported locales so the shell can re-render
/// the menu on a locale change without asking the app again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemWire {
    /// Stable identifier echoed back in [`Message::MenuAction`].
    pub id: String,
    /// Label in Indonesian (`id` locale).
    pub label_id: String,
    /// Label in English (`en` locale).
    pub label_en: String,
    /// Whether the item can be activated.
    pub enabled: bool,
    /// Whether this entry is a visual separator rather than an action.
    pub separator: bool,
    /// Human-readable shortcut hint (e.g. `"Ctrl+Q"`), empty if none.
    pub shortcut: String,
}

/// A single IPC message between the shell and an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// App -> shell: announce the app, its process, and its menu.
    RegisterApp {
        app_id: String,
        pid: u32,
        menu: Vec<MenuItemWire>,
    },
    /// Shell -> app: the user activated the menu item with this id.
    MenuAction { action_id: String },
    /// Shell -> app (or app -> shell): open this filesystem path.
    OpenPath { path: String },
    /// App -> shell: set the dock badge count for an app (`0` clears it).
    SetBadge { app_id: String, count: u32 },
    /// App -> shell: the app is about to exit and should be deregistered.
    AppExiting { app_id: String },
    /// Settings changed; re-render accordingly. Shell -> app when
    /// the shell toggled a setting; app -> shell (Phase 7 Settings
    /// app) as a *hint* only — the shell reloads settings.toml
    /// itself and never trusts the claimed values.
    SettingsChanged { appearance: String, locale: String },
    /// Helper -> shell: a Windows notification was posted/updated.
    /// `id` is the helper's stable id for dedupe/removal; timestamps
    /// are Unix milliseconds. Contents are personal data: the shell
    /// keeps them in memory only and never logs them.
    NotificationPosted {
        id: u64,
        app: String,
        title: String,
        body: String,
        created_ms: u64,
    },
    /// Helper -> shell: notification `id` left the Action Center.
    NotificationRemoved { id: u64 },
    /// Helper -> shell: capture state. 0 = helper/package missing,
    /// 1 = permission denied, 2 = active. Unknown values decode as-is
    /// and the shell treats them as unavailable.
    CaptureStatus { state: u32 },
}

impl Message {
    fn kind(&self) -> u16 {
        match self {
            Message::RegisterApp { .. } => KIND_REGISTER_APP,
            Message::MenuAction { .. } => KIND_MENU_ACTION,
            Message::OpenPath { .. } => KIND_OPEN_PATH,
            Message::SetBadge { .. } => KIND_SET_BADGE,
            Message::AppExiting { .. } => KIND_APP_EXITING,
            Message::SettingsChanged { .. } => KIND_SETTINGS_CHANGED,
            Message::NotificationPosted { .. } => KIND_NOTIFICATION_POSTED,
            Message::NotificationRemoved { .. } => KIND_NOTIFICATION_REMOVED,
            Message::CaptureStatus { .. } => KIND_CAPTURE_STATUS,
        }
    }
}

/// Which pipe a connection arrived on. The shell serves two pipes
/// (app + notification helper) so a built-in app can never inject
/// fake notifications and the future helper can never register menus
/// or open paths (Phase 5 audit H2). Role is decided by the pipe,
/// never by anything the peer claims in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcRole {
    /// Built-in apps (Files today, Phase 7 apps later).
    App,
    /// The future signed notification helper.
    Helper,
}

impl Message {
    /// Whether this message kind is allowed from `role`. MenuAction
    /// is shell-only and allowed from neither; SettingsChanged may
    /// come from an app as a reload hint (see variant docs).
    pub fn allowed_from(&self, role: IpcRole) -> bool {
        match role {
            IpcRole::App => matches!(
                self,
                Message::RegisterApp { .. }
                    | Message::OpenPath { .. }
                    | Message::SetBadge { .. }
                    | Message::AppExiting { .. }
                    | Message::SettingsChanged { .. }
            ),
            IpcRole::Helper => matches!(
                self,
                Message::NotificationPosted { .. }
                    | Message::NotificationRemoved { .. }
                    | Message::CaptureStatus { .. }
                    | Message::AppExiting { .. }
            ),
        }
    }
}

/// Extensions that execute code (or shell verbs) when handed to
/// ShellExecute "open". An IPC OpenPath must never launch these:
/// the app role may ask the shell to *show* a folder/document, not
/// to run a program (Phase 5 audit H2).
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe",
    "bat",
    "cmd",
    "com",
    "scr",
    "msi",
    "msp",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "lnk",
    "url",
    "reg",
    "jar",
    "appx",
    "appxbundle",
    "msix",
    "msixbundle",
    "cpl",
    "inf",
    "gadget",
    "application",
    "xbap",
    "workflow",
    "diagcab",
    "scf",
    "pif",
    "ade",
    "adp",
    "chm",
    "ins",
    "isp",
    "lib",
    "mde",
    "msc",
    "msh",
    "nsh",
    "sfx",
    "vb",
    "vxd",
    "wsc",
];

/// Syntactic safety check for an IPC `OpenPath` target. The host
/// additionally checks the path exists before opening. Rules: an
/// absolute local path (`C:\...` or `\\?\C:\...`), no UNC/network
/// paths, no shell-namespace tricks (`::{...}`, `shell:`), no
/// control characters or quotes, bounded length, and no executable
/// extension (including double extensions like `x.txt.exe` and
/// trailing-dot/space tricks Windows strips).
pub fn open_path_is_safe(path: &str) -> bool {
    let path = path.trim();
    if path.is_empty() || path.len() > 4096 {
        return false;
    }
    if path
        .chars()
        .any(|c| c.is_control() || c == '"' || c == '<' || c == '>' || c == '|')
    {
        return false;
    }
    // Absolute local path only. `\\?\` verbatim prefix is allowed
    // when followed by a drive path; plain UNC `\\server\share`
    // is not (network content must not be opened on IPC request).
    let rest = if let Some(stripped) = path.strip_prefix(r"\\?\") {
        stripped
    } else if path.starts_with(r"\\") || path.starts_with("//") {
        return false;
    } else {
        path
    };
    let bytes = rest.as_bytes();
    let drive_absolute = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if !drive_absolute {
        return false;
    }
    // Alternate data streams (`file.txt:evil`) and trailing dots or
    // spaces (stripped by Win32) must not smuggle an extension past
    // the check.
    let last = rest.rsplit(['\\', '/']).next().unwrap_or(rest);
    if last.contains(':') {
        return false;
    }
    let trimmed = last.trim_end_matches(['.', ' ']);
    if let Some((_, ext)) = trimmed.rsplit_once('.') {
        if EXECUTABLE_EXTENSIONS
            .iter()
            .any(|bad| ext.eq_ignore_ascii_case(bad))
        {
            return false;
        }
    }
    true
}

/// Why a frame could not be decoded.
///
/// Decoding never panics, however hostile the input: every length is
/// checked against [`MAX_FRAME_BYTES`] and against the bytes actually
/// present before it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// Fewer than the 8 header bytes were supplied.
    TooShort,
    /// The frame (or the length it declares) exceeds [`MAX_FRAME_BYTES`].
    FrameTooLarge,
    /// The version field is not [`PROTOCOL_VERSION`].
    UnknownVersion(u16),
    /// The kind field does not name a known [`Message`] variant.
    UnknownKind(u16),
    /// The frame ends before the declared payload, or a field inside the
    /// payload runs past the end of the payload.
    Truncated,
    /// A string field is not valid UTF-8.
    InvalidUtf8,
    /// Extra bytes follow the frame, or the payload has bytes left over
    /// after the message's fields.
    TrailingBytes,
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            DecodeError::TooShort => write!(f, "frame shorter than the 8-byte header"),
            DecodeError::FrameTooLarge => {
                write!(f, "frame exceeds the {MAX_FRAME_BYTES}-byte limit")
            }
            DecodeError::UnknownVersion(v) => write!(f, "unknown protocol version {v}"),
            DecodeError::UnknownKind(k) => write!(f, "unknown message kind {k}"),
            DecodeError::Truncated => write!(f, "frame ends before its declared contents"),
            DecodeError::InvalidUtf8 => write!(f, "string field is not valid UTF-8"),
            DecodeError::TrailingBytes => write!(f, "unexpected trailing bytes"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Total frame size implied by the first 4 bytes of a frame, for stream
/// reading: read 4 bytes, call this, then read the rest.
///
/// Returns `None` if fewer than 4 bytes are given or if the declared
/// payload would make the frame larger than [`MAX_FRAME_BYTES`] (including
/// length fields so large the total would overflow). Extra bytes beyond
/// the first 4 are ignored.
pub fn frame_len(header: &[u8]) -> Option<usize> {
    let payload_len = read_u32_le(header.get(0..4)?)? as usize;
    let total = HEADER_BYTES.checked_add(payload_len)?;
    if total > MAX_FRAME_BYTES {
        None
    } else {
        Some(total)
    }
}

/// Encode a message into one complete frame.
///
/// Returns `None` if the encoded frame would exceed [`MAX_FRAME_BYTES`]
/// (or a string/sequence is too long for its `u32` length prefix). The
/// size is computed before anything is allocated for the output, so an
/// oversized message is rejected without building a huge buffer first.
pub fn encode(msg: &Message) -> Option<Vec<u8>> {
    let payload_len = payload_size(msg)?;
    let total = HEADER_BYTES.checked_add(payload_len)?;
    if total > MAX_FRAME_BYTES {
        return None;
    }
    // payload_len <= MAX_FRAME_BYTES - HEADER_BYTES here, so it fits u32.
    let payload_len_u32 = u32::try_from(payload_len).ok()?;

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&payload_len_u32.to_le_bytes());
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&msg.kind().to_le_bytes());
    write_payload(msg, &mut out);
    debug_assert_eq!(out.len(), total);
    Some(out)
}

/// Decode one complete frame.
///
/// `frame` must contain exactly one frame: a shorter slice is
/// [`DecodeError::Truncated`] (or [`DecodeError::TooShort`] if it cannot
/// even hold the header) and extra bytes after the frame are
/// [`DecodeError::TrailingBytes`]. Use [`frame_len`] to slice frames out
/// of a stream first.
pub fn decode(frame: &[u8]) -> Result<Message, DecodeError> {
    if frame.len() > MAX_FRAME_BYTES {
        return Err(DecodeError::FrameTooLarge);
    }
    // A declared length that is implausible on its own is reported as
    // FrameTooLarge even if the slice is also too short to hold the frame.
    let total = match frame_len(frame) {
        Some(total) => total,
        None => {
            return Err(if frame.len() < 4 {
                DecodeError::TooShort
            } else {
                DecodeError::FrameTooLarge
            });
        }
    };
    if frame.len() < HEADER_BYTES {
        return Err(DecodeError::TooShort);
    }
    if frame.len() < total {
        return Err(DecodeError::Truncated);
    }
    if frame.len() > total {
        return Err(DecodeError::TrailingBytes);
    }

    let version =
        read_u16_le(frame.get(4..6).ok_or(DecodeError::TooShort)?).ok_or(DecodeError::TooShort)?;
    if version != PROTOCOL_VERSION {
        return Err(DecodeError::UnknownVersion(version));
    }
    let kind =
        read_u16_le(frame.get(6..8).ok_or(DecodeError::TooShort)?).ok_or(DecodeError::TooShort)?;
    let payload = frame
        .get(HEADER_BYTES..total)
        .ok_or(DecodeError::Truncated)?;
    let mut reader = Reader::new(payload);

    let msg = match kind {
        KIND_REGISTER_APP => {
            let app_id = reader.string()?;
            let pid = reader.u32()?;
            let menu_len = reader.u32()? as usize;
            // Each item needs at least 4 length prefixes + 2 bool bytes, so
            // a count larger than the remaining bytes can never be satisfied;
            // reject it before looping or allocating on its say-so.
            if menu_len > reader.remaining() {
                return Err(DecodeError::Truncated);
            }
            let mut menu = Vec::with_capacity(menu_len);
            for _ in 0..menu_len {
                menu.push(MenuItemWire {
                    id: reader.string()?,
                    label_id: reader.string()?,
                    label_en: reader.string()?,
                    enabled: reader.bool()?,
                    separator: reader.bool()?,
                    shortcut: reader.string()?,
                });
            }
            Message::RegisterApp { app_id, pid, menu }
        }
        KIND_MENU_ACTION => Message::MenuAction {
            action_id: reader.string()?,
        },
        KIND_OPEN_PATH => Message::OpenPath {
            path: reader.string()?,
        },
        KIND_SET_BADGE => Message::SetBadge {
            app_id: reader.string()?,
            count: reader.u32()?,
        },
        KIND_APP_EXITING => Message::AppExiting {
            app_id: reader.string()?,
        },
        KIND_SETTINGS_CHANGED => Message::SettingsChanged {
            appearance: reader.string()?,
            locale: reader.string()?,
        },
        KIND_NOTIFICATION_POSTED => Message::NotificationPosted {
            id: reader.u64()?,
            app: reader.string()?,
            title: reader.string()?,
            body: reader.string()?,
            created_ms: reader.u64()?,
        },
        KIND_NOTIFICATION_REMOVED => Message::NotificationRemoved { id: reader.u64()? },
        KIND_CAPTURE_STATUS => Message::CaptureStatus {
            state: reader.u32()?,
        },
        other => return Err(DecodeError::UnknownKind(other)),
    };

    if reader.remaining() != 0 {
        return Err(DecodeError::TrailingBytes);
    }
    Ok(msg)
}

// ---- encoding helpers ----------------------------------------------------

/// Encoded size of a length-prefixed string, or `None` on overflow / if it
/// cannot be represented with a `u32` length.
fn string_size(s: &str) -> Option<usize> {
    if s.len() > u32::MAX as usize {
        return None;
    }
    4usize.checked_add(s.len())
}

fn menu_item_size(item: &MenuItemWire) -> Option<usize> {
    let mut size = 2usize; // enabled + separator
    size = size.checked_add(string_size(&item.id)?)?;
    size = size.checked_add(string_size(&item.label_id)?)?;
    size = size.checked_add(string_size(&item.label_en)?)?;
    size = size.checked_add(string_size(&item.shortcut)?)?;
    Some(size)
}

/// Exact payload size for `msg`, or `None` if any length overflows.
fn payload_size(msg: &Message) -> Option<usize> {
    match msg {
        Message::RegisterApp { app_id, menu, .. } => {
            if menu.len() > u32::MAX as usize {
                return None;
            }
            let mut size = string_size(app_id)?;
            size = size.checked_add(4)?; // pid
            size = size.checked_add(4)?; // menu count
            for item in menu {
                size = size.checked_add(menu_item_size(item)?)?;
                // Early exit: anything past the frame limit is rejected by
                // the caller anyway; stop summing huge menus early.
                if size > MAX_FRAME_BYTES {
                    return Some(size);
                }
            }
            Some(size)
        }
        Message::MenuAction { action_id } => string_size(action_id),
        Message::OpenPath { path } => string_size(path),
        Message::SetBadge { app_id, .. } => string_size(app_id)?.checked_add(4),
        Message::AppExiting { app_id } => string_size(app_id),
        Message::SettingsChanged { appearance, locale } => {
            string_size(appearance)?.checked_add(string_size(locale)?)
        }
        Message::NotificationPosted {
            app, title, body, ..
        } => {
            let mut size = 16usize; // id + created_ms
            size = size.checked_add(string_size(app)?)?;
            size = size.checked_add(string_size(title)?)?;
            size.checked_add(string_size(body)?)
        }
        Message::NotificationRemoved { .. } => Some(8),
        Message::CaptureStatus { .. } => Some(4),
    }
}

fn write_string(out: &mut Vec<u8>, s: &str) {
    // payload_size() has already verified s.len() fits in u32.
    let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn write_payload(msg: &Message, out: &mut Vec<u8>) {
    match msg {
        Message::RegisterApp { app_id, pid, menu } => {
            write_string(out, app_id);
            out.extend_from_slice(&pid.to_le_bytes());
            let count = u32::try_from(menu.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&count.to_le_bytes());
            for item in menu {
                write_string(out, &item.id);
                write_string(out, &item.label_id);
                write_string(out, &item.label_en);
                out.push(u8::from(item.enabled));
                out.push(u8::from(item.separator));
                write_string(out, &item.shortcut);
            }
        }
        Message::MenuAction { action_id } => write_string(out, action_id),
        Message::OpenPath { path } => write_string(out, path),
        Message::SetBadge { app_id, count } => {
            write_string(out, app_id);
            out.extend_from_slice(&count.to_le_bytes());
        }
        Message::AppExiting { app_id } => write_string(out, app_id),
        Message::SettingsChanged { appearance, locale } => {
            write_string(out, appearance);
            write_string(out, locale);
        }
        Message::NotificationPosted {
            id,
            app,
            title,
            body,
            created_ms,
        } => {
            out.extend_from_slice(&id.to_le_bytes());
            write_string(out, app);
            write_string(out, title);
            write_string(out, body);
            out.extend_from_slice(&created_ms.to_le_bytes());
        }
        Message::NotificationRemoved { id } => {
            out.extend_from_slice(&id.to_le_bytes());
        }
        Message::CaptureStatus { state } => {
            out.extend_from_slice(&state.to_le_bytes());
        }
    }
}

// ---- decoding helpers ----------------------------------------------------

fn read_u16_le(bytes: &[u8]) -> Option<u16> {
    let arr: [u8; 2] = bytes.get(0..2)?.try_into().ok()?;
    Some(u16::from_le_bytes(arr))
}

fn read_u32_le(bytes: &[u8]) -> Option<u32> {
    let arr: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

/// Bounds-checked cursor over a payload slice. Every read validates the
/// remaining length first; nothing here can panic on hostile input.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Truncated)?;
        let slice = self.buf.get(self.pos..end).ok_or(DecodeError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        read_u32_le(self.take(4)?).ok_or(DecodeError::Truncated)
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let arr: [u8; 8] = self
            .take(8)?
            .try_into()
            .map_err(|_| DecodeError::Truncated)?;
        Ok(u64::from_le_bytes(arr))
    }

    fn bool(&mut self) -> Result<bool, DecodeError> {
        let byte = self
            .take(1)?
            .first()
            .copied()
            .ok_or(DecodeError::Truncated)?;
        Ok(byte != 0)
    }

    fn string(&mut self) -> Result<String, DecodeError> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        let s = core::str::from_utf8(bytes).map_err(|_| DecodeError::InvalidUtf8)?;
        Ok(s.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_menu() -> Vec<MenuItemWire> {
        vec![
            MenuItemWire {
                id: "about".to_string(),
                label_id: "Tentang".to_string(),
                label_en: "About".to_string(),
                enabled: true,
                separator: false,
                shortcut: String::new(),
            },
            MenuItemWire {
                id: String::new(),
                label_id: String::new(),
                label_en: String::new(),
                enabled: false,
                separator: true,
                shortcut: String::new(),
            },
            MenuItemWire {
                id: "quit".to_string(),
                label_id: "Keluar".to_string(),
                label_en: "Quit".to_string(),
                enabled: false,
                separator: false,
                shortcut: "Ctrl+Q".to_string(),
            },
        ]
    }

    fn all_variants() -> Vec<Message> {
        vec![
            Message::RegisterApp {
                app_id: "com.example.editor".to_string(),
                pid: 4242,
                menu: sample_menu(),
            },
            Message::MenuAction {
                action_id: "quit".to_string(),
            },
            Message::OpenPath {
                path: r"C:\Users\Mason\Dokumen\catatan.txt".to_string(),
            },
            Message::SetBadge {
                app_id: "com.example.mail".to_string(),
                count: 7,
            },
            Message::AppExiting {
                app_id: "com.example.editor".to_string(),
            },
            Message::SettingsChanged {
                appearance: "dark".to_string(),
                locale: "id".to_string(),
            },
            Message::NotificationPosted {
                id: u64::MAX - 1,
                app: "Contoh".to_string(),
                title: "Judul".to_string(),
                body: "Isi".to_string(),
                created_ms: 1_767_000_000_000,
            },
            Message::NotificationRemoved { id: 42 },
            Message::CaptureStatus { state: 2 },
        ]
    }

    fn round_trip(msg: &Message) -> Vec<u8> {
        let frame = encode(msg).expect("sample message must encode");
        assert_eq!(frame_len(&frame), Some(frame.len()));
        let decoded = decode(&frame).expect("encoded frame must decode");
        assert_eq!(&decoded, msg);
        frame
    }

    /// Hand-build a frame with arbitrary version/kind/payload.
    fn raw_frame(version: u16, kind: u16, payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(&version.to_le_bytes());
        frame.extend_from_slice(&kind.to_le_bytes());
        frame.extend_from_slice(payload);
        frame
    }

    fn raw_string(s: &str) -> Vec<u8> {
        let mut out = (s.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(s.as_bytes());
        out
    }

    #[test]
    fn round_trip_every_variant() {
        for msg in all_variants() {
            round_trip(&msg);
        }
    }

    #[test]
    fn round_trip_empty_strings_and_zero_values() {
        round_trip(&Message::RegisterApp {
            app_id: String::new(),
            pid: 0,
            menu: Vec::new(),
        });
        round_trip(&Message::MenuAction {
            action_id: String::new(),
        });
        round_trip(&Message::OpenPath {
            path: String::new(),
        });
        round_trip(&Message::SetBadge {
            app_id: String::new(),
            count: 0,
        });
        round_trip(&Message::AppExiting {
            app_id: String::new(),
        });
        round_trip(&Message::SettingsChanged {
            appearance: String::new(),
            locale: String::new(),
        });
    }

    #[test]
    fn round_trip_unicode_and_extreme_numbers() {
        round_trip(&Message::OpenPath {
            path: r"C:\Pengguna\日本語\📁 berkas — éè.txt".to_string(),
        });
        round_trip(&Message::RegisterApp {
            app_id: "aplikasi.📱".to_string(),
            pid: u32::MAX,
            menu: vec![MenuItemWire {
                id: "simpan".to_string(),
                label_id: "Simpan 💾".to_string(),
                label_en: "Save 💾".to_string(),
                enabled: true,
                separator: false,
                shortcut: "Ctrl+S".to_string(),
            }],
        });
        round_trip(&Message::SetBadge {
            app_id: "a".to_string(),
            count: u32::MAX,
        });
    }

    #[test]
    fn frame_layout_is_as_specified() {
        let frame = round_trip(&Message::MenuAction {
            action_id: "quit".to_string(),
        });
        // payload = 4 (string len) + 4 ("quit") = 8; total = 8 + 8 = 16.
        assert_eq!(frame.len(), 16);
        assert_eq!(&frame[0..4], &8u32.to_le_bytes());
        assert_eq!(&frame[4..6], &PROTOCOL_VERSION.to_le_bytes());
        assert_eq!(&frame[6..8], &KIND_MENU_ACTION.to_le_bytes());
        assert_eq!(&frame[8..12], &4u32.to_le_bytes());
        assert_eq!(&frame[12..16], b"quit");
    }

    #[test]
    fn kind_tags_are_distinct() {
        let mut kinds: Vec<u16> = all_variants().iter().map(Message::kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), 9);
    }

    #[test]
    fn encode_at_exact_limit_succeeds_and_one_over_fails() {
        // OpenPath payload = 4 + path.len(); total = 8 + 4 + path.len().
        let max_path = MAX_FRAME_BYTES - HEADER_BYTES - 4;
        let at_limit = Message::OpenPath {
            path: "a".repeat(max_path),
        };
        let frame = encode(&at_limit).expect("frame exactly at the limit must encode");
        assert_eq!(frame.len(), MAX_FRAME_BYTES);
        assert_eq!(decode(&frame).unwrap(), at_limit);

        let over_limit = Message::OpenPath {
            path: "a".repeat(max_path + 1),
        };
        assert_eq!(encode(&over_limit), None);
    }

    #[test]
    fn encode_oversized_menu_is_none() {
        let item = MenuItemWire {
            id: "x".repeat(1024),
            label_id: String::new(),
            label_en: String::new(),
            enabled: true,
            separator: false,
            shortcut: String::new(),
        };
        let msg = Message::RegisterApp {
            app_id: "app".to_string(),
            pid: 1,
            menu: vec![item; 128],
        };
        assert_eq!(encode(&msg), None);
    }

    #[test]
    fn frame_len_reads_header_only() {
        let frame = round_trip(&Message::AppExiting {
            app_id: "app".to_string(),
        });
        assert_eq!(frame_len(&frame[0..4]), Some(frame.len()));
        // Extra bytes past the first 4 are ignored.
        assert_eq!(frame_len(&frame), Some(frame.len()));
        // An empty payload is plausible: total is just the header.
        assert_eq!(frame_len(&0u32.to_le_bytes()), Some(HEADER_BYTES));
        // Exactly at the limit is plausible; one byte over is not.
        let max_payload = (MAX_FRAME_BYTES - HEADER_BYTES) as u32;
        assert_eq!(frame_len(&max_payload.to_le_bytes()), Some(MAX_FRAME_BYTES));
        assert_eq!(frame_len(&(max_payload + 1).to_le_bytes()), None);
    }

    #[test]
    fn frame_len_rejects_short_and_hostile_headers() {
        assert_eq!(frame_len(&[]), None);
        assert_eq!(frame_len(&[1]), None);
        assert_eq!(frame_len(&[1, 2, 3]), None);
        assert_eq!(frame_len(&u32::MAX.to_le_bytes()), None);
        assert_eq!(frame_len(&(u32::MAX - 4).to_le_bytes()), None);
        assert_eq!(frame_len(&[0xFF, 0xFF, 0xFF, 0x7F]), None);
    }

    #[test]
    fn decode_too_short() {
        assert_eq!(decode(&[]), Err(DecodeError::TooShort));
        assert_eq!(decode(&[0]), Err(DecodeError::TooShort));
        assert_eq!(decode(&[0, 0, 0]), Err(DecodeError::TooShort));
        // Plausible length but the header itself is incomplete.
        assert_eq!(decode(&0u32.to_le_bytes()), Err(DecodeError::TooShort));
        assert_eq!(decode(&[0, 0, 0, 0, 1, 0, 1]), Err(DecodeError::TooShort));
    }

    #[test]
    fn decode_frame_too_large() {
        // Declared payload alone busts the limit, however short the slice.
        let mut frame = u32::MAX.to_le_bytes().to_vec();
        frame.extend_from_slice(&[0; 4]);
        assert_eq!(decode(&frame), Err(DecodeError::FrameTooLarge));
        assert_eq!(
            decode(&u32::MAX.to_le_bytes()),
            Err(DecodeError::FrameTooLarge)
        );

        let just_over = ((MAX_FRAME_BYTES - HEADER_BYTES + 1) as u32).to_le_bytes();
        assert_eq!(decode(&just_over), Err(DecodeError::FrameTooLarge));

        // A physically oversized slice is rejected even with a small header.
        let mut big = raw_frame(PROTOCOL_VERSION, KIND_MENU_ACTION, &raw_string("x"));
        big.resize(MAX_FRAME_BYTES + 1, 0);
        assert_eq!(decode(&big), Err(DecodeError::FrameTooLarge));
    }

    #[test]
    fn decode_truncated_frame() {
        let frame = round_trip(&Message::OpenPath {
            path: "/some/path".to_string(),
        });
        for cut in HEADER_BYTES..frame.len() {
            assert_eq!(
                decode(&frame[..cut]),
                Err(DecodeError::Truncated),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn decode_trailing_bytes_after_frame() {
        let mut frame = round_trip(&Message::MenuAction {
            action_id: "quit".to_string(),
        });
        frame.push(0);
        assert_eq!(decode(&frame), Err(DecodeError::TrailingBytes));
    }

    #[test]
    fn decode_unknown_version_and_kind() {
        let payload = raw_string("quit");
        for version in [0u16, 2, u16::MAX] {
            let frame = raw_frame(version, KIND_MENU_ACTION, &payload);
            assert_eq!(decode(&frame), Err(DecodeError::UnknownVersion(version)));
        }
        for kind in [0u16, 10, 999, u16::MAX] {
            let frame = raw_frame(PROTOCOL_VERSION, kind, &payload);
            assert_eq!(decode(&frame), Err(DecodeError::UnknownKind(kind)));
        }
    }

    #[test]
    fn decode_invalid_utf8() {
        let mut payload = 2u32.to_le_bytes().to_vec();
        payload.extend_from_slice(&[0xFF, 0xFE]);
        let frame = raw_frame(PROTOCOL_VERSION, KIND_OPEN_PATH, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::InvalidUtf8));

        // A lone continuation byte / truncated multi-byte sequence.
        let mut payload = 1u32.to_le_bytes().to_vec();
        payload.push(0xC3);
        let frame = raw_frame(PROTOCOL_VERSION, KIND_MENU_ACTION, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::InvalidUtf8));
    }

    #[test]
    fn decode_hostile_inner_lengths() {
        // String length claims far more than the payload holds.
        let payload = u32::MAX.to_le_bytes().to_vec();
        let frame = raw_frame(PROTOCOL_VERSION, KIND_OPEN_PATH, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::Truncated));

        let mut payload = 1000u32.to_le_bytes().to_vec();
        payload.extend_from_slice(b"short");
        let frame = raw_frame(PROTOCOL_VERSION, KIND_OPEN_PATH, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::Truncated));

        // Menu count claims billions of items.
        let mut payload = raw_string("app");
        payload.extend_from_slice(&1u32.to_le_bytes()); // pid
        payload.extend_from_slice(&u32::MAX.to_le_bytes()); // menu count
        let frame = raw_frame(PROTOCOL_VERSION, KIND_REGISTER_APP, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::Truncated));

        // Menu count plausible in size but items run out mid-way.
        let mut payload = raw_string("app");
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&2u32.to_le_bytes()); // two items...
        payload.extend_from_slice(&raw_string("only-one-field"));
        let frame = raw_frame(PROTOCOL_VERSION, KIND_REGISTER_APP, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::Truncated));
    }

    #[test]
    fn decode_empty_payload_for_every_kind_is_truncated() {
        for kind in 1..=6u16 {
            let frame = raw_frame(PROTOCOL_VERSION, kind, &[]);
            assert_eq!(decode(&frame), Err(DecodeError::Truncated), "kind {kind}");
        }
    }

    #[test]
    fn decode_payload_trailing_bytes() {
        // Valid string, then junk inside the declared payload.
        let mut payload = raw_string("quit");
        payload.push(0xAB);
        let frame = raw_frame(PROTOCOL_VERSION, KIND_MENU_ACTION, &payload);
        assert_eq!(decode(&frame), Err(DecodeError::TrailingBytes));

        // SetBadge missing its count is truncated, not trailing.
        let frame = raw_frame(PROTOCOL_VERSION, KIND_SET_BADGE, &raw_string("app"));
        assert_eq!(decode(&frame), Err(DecodeError::Truncated));
    }

    #[test]
    fn decode_nonzero_bool_byte_is_true() {
        let mut payload = raw_string("app");
        payload.extend_from_slice(&9u32.to_le_bytes()); // pid
        payload.extend_from_slice(&1u32.to_le_bytes()); // one item
        payload.extend_from_slice(&raw_string("id"));
        payload.extend_from_slice(&raw_string("label"));
        payload.extend_from_slice(&raw_string("label"));
        payload.push(0x7F); // enabled: non-zero
        payload.push(0); // separator: false
        payload.extend_from_slice(&raw_string(""));
        let frame = raw_frame(PROTOCOL_VERSION, KIND_REGISTER_APP, &payload);
        match decode(&frame).unwrap() {
            Message::RegisterApp { menu, .. } => {
                assert!(menu[0].enabled);
                assert!(!menu[0].separator);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn decode_never_panics_on_garbage() {
        // Deterministic pseudo-random fuzzing over short inputs, plus every
        // prefix and single-byte corruption of a real frame.
        let mut state: u32 = 0x1234_5678;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        for len in 0..96usize {
            for _ in 0..64 {
                let buf: Vec<u8> = (0..len).map(|_| next()).collect();
                let _ = decode(&buf);
                let _ = frame_len(&buf);
            }
        }

        let frame = round_trip(&Message::RegisterApp {
            app_id: "app".to_string(),
            pid: 3,
            menu: sample_menu(),
        });
        for cut in 0..=frame.len() {
            let _ = decode(&frame[..cut]);
        }
        for i in 0..frame.len() {
            for value in [0u8, 1, 0x7F, 0xFF] {
                let mut corrupted = frame.clone();
                corrupted[i] = value;
                let _ = decode(&corrupted);
            }
        }
    }

    #[test]
    fn stream_of_frames_splits_with_frame_len() {
        let messages = all_variants();
        let mut stream = Vec::new();
        for msg in &messages {
            stream.extend_from_slice(&encode(msg).unwrap());
        }
        let mut offset = 0;
        let mut decoded = Vec::new();
        while offset < stream.len() {
            let total = frame_len(&stream[offset..]).expect("plausible header");
            decoded.push(decode(&stream[offset..offset + total]).unwrap());
            offset += total;
        }
        assert_eq!(decoded, messages);
    }

    #[test]
    fn error_display_is_nonempty() {
        for err in [
            DecodeError::TooShort,
            DecodeError::FrameTooLarge,
            DecodeError::UnknownVersion(9),
            DecodeError::UnknownKind(9),
            DecodeError::Truncated,
            DecodeError::InvalidUtf8,
            DecodeError::TrailingBytes,
        ] {
            assert!(!err.to_string().is_empty());
        }
    }
    #[test]
    fn role_separation_rejects_cross_role_kinds() {
        let notif = Message::NotificationPosted {
            id: 1,
            app: "a".into(),
            title: "t".into(),
            body: "b".into(),
            created_ms: 0,
        };
        assert!(!notif.allowed_from(IpcRole::App));
        assert!(notif.allowed_from(IpcRole::Helper));
        let open = Message::OpenPath {
            path: r"C:\Users\x".into(),
        };
        assert!(open.allowed_from(IpcRole::App));
        assert!(!open.allowed_from(IpcRole::Helper));
        let menu = Message::MenuAction {
            action_id: "x".into(),
        };
        assert!(!menu.allowed_from(IpcRole::App));
        assert!(!menu.allowed_from(IpcRole::Helper));
        let settings = Message::SettingsChanged {
            appearance: "dark".into(),
            locale: "id".into(),
        };
        assert!(settings.allowed_from(IpcRole::App));
        assert!(!settings.allowed_from(IpcRole::Helper));
    }

    #[test]
    fn open_path_validation_blocks_executables_and_tricks() {
        assert!(open_path_is_safe(r"C:\Users\mason\Documents"));
        assert!(open_path_is_safe(r"D:\foto\liburan.jpg"));
        assert!(open_path_is_safe(r"\\?\C:\Users\mason\a.txt"));
        assert!(!open_path_is_safe(r"C:\Users\mason\evil.exe"));
        assert!(!open_path_is_safe(r"C:\Users\mason\evil.txt.bat"));
        assert!(!open_path_is_safe(r"C:\Users\mason\evil.EXE "));
        assert!(!open_path_is_safe(r"C:\Users\mason\evil.exe."));
        assert!(!open_path_is_safe(r"C:\Users\mason\x.lnk"));
        assert!(!open_path_is_safe(r"\\server\share\doc.txt"));
        assert!(!open_path_is_safe("shell:Downloads"));
        assert!(!open_path_is_safe(
            r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
        ));
        assert!(!open_path_is_safe(r"relative\path.txt"));
        assert!(!open_path_is_safe(r"C:relative.txt"));
        assert!(!open_path_is_safe(r"C:\a.txt:hidden"));
        assert!(!open_path_is_safe(""));
    }
}
