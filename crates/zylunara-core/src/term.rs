//! A small VT terminal grid: the pure-Rust core of the Phase 7 terminal.
//!
//! [`TermGrid`] consumes a byte stream from a PTY (ConPTY on Windows) via
//! [`TermGrid::feed`] and maintains a cell grid the renderer can draw. It
//! implements the subset of VT100/xterm behaviour a shell and full-screen
//! TUI apps actually exercise:
//!
//! * printable UTF-8 (incremental, lossy on invalid bytes), deferred
//!   autowrap, CR / LF / VT / FF / BS / TAB / BEL;
//! * CSI cursor movement (`A B C D E F G H f d` plus `` ` ``, `a`, `e`),
//!   erase (`J K X`), insert/delete lines and chars (`L M P @`), scroll
//!   (`S T`), scroll regions (`r`, DECSTBM), insert mode (`4h/l`);
//! * SGR (`m`): reset, bold, inverse, the 16 ANSI colours, 256-colour
//!   (`38;5;n`) and 24-bit colour (`38;2;r;g;b`, colon forms included);
//! * private modes: alternate screen (`?1049`, `?1047`, `?47`), save /
//!   restore cursor (`?1048`), cursor visibility (`?25`), autowrap (`?7`),
//!   application cursor keys (`?1`), bracketed paste (`?2004`);
//! * ESC sequences: save/restore cursor (`7`/`8`), IND/NEL/RI (`D`/`E`/`M`),
//!   full reset (`c`); charset designation and other ESC finals are consumed
//!   and ignored;
//! * OSC strings are consumed; `OSC 0/1/2` window titles are captured (see
//!   [`TermGrid::title`]), everything else (hyperlinks, clipboard, …) is
//!   dropped. DCS/APC/PM/SOS strings are likewise consumed and dropped.
//!
//! The parser is stateful across `feed` calls: a CSI sequence, OSC string or
//! multi-byte UTF-8 character split across two reads is buffered and only
//! acted on once complete. Malformed input never panics — unknown or
//! oversized sequences are discarded and parsing resynchronises at the next
//! final byte. Buffer sizes are capped (CSI parameters, OSC payload,
//! scrollback) so a hostile or buggy program cannot grow memory without
//! bound.
//!
//! Known limits (deliberate subset, not bugs):
//!
//! * East-Asian wide/fullwidth characters and common emoji occupy two
//!   cells (head + spacer, `Cell::width` 2/0); combining marks attach to
//!   the previous cell (`Cell::combining`, one mark stored) without
//!   advancing. ZWJ emoji sequences and rare scripts may still render
//!   as separate glyphs — width accounting stays bounded and safe.
//! * Only bold and inverse attributes are stored. Dim, italic, underline,
//!   blink, strikethrough and cursor-shape requests are parsed and ignored.
//! * DEC special-graphics charset mapping is not applied: after
//!   `ESC ( 0`, `q` prints as `q`, not as a line-drawing glyph.
//! * Mouse reporting (`?1000/1002/1003` + SGR `?1006`, legacy X10
//!   otherwise) and focus events (`?1004`) are implemented; see
//!   [`TermGrid::encode_mouse`]. Kitty keyboard protocol, sixel/kitty
//!   graphics and OSC 8 hyperlinks are not implemented; their
//!   mode-setting sequences are consumed harmlessly.
//! * Scrollback is only fed by line-feed/wrap scrolling of the full screen
//!   (not by `CSI S`, insert/delete lines, or scrolling inside a region or
//!   the alternate screen), matching xterm closely enough for shells.
//! * Grid dimensions are clamped to `1..=1000` per axis and the scrollback
//!   cap to `100_000` lines.

use std::collections::VecDeque;

/// Largest grid dimension (columns or rows) the grid will allocate.
pub const MAX_DIM: usize = 1000;
/// Default number of scrollback lines retained.
pub const DEFAULT_SCROLLBACK_CAP: usize = 2000;
/// Hard ceiling for the scrollback cap, whatever the caller asks for.
pub const MAX_SCROLLBACK_CAP: usize = 100_000;
/// Hard ceiling for one paste, in bytes of clipboard text. Larger
/// pastes are truncated on a char boundary (and flagged via
/// [`PasteAssessment::truncated`] so the host can warn first): an
/// unbounded paste blocks the UI thread on a synchronous PTY write
/// and can flood the shell (audit H3/M4).
pub const MAX_PASTE_BYTES: usize = 64 * 1024;

/// A terminal colour: the renderer's default, an xterm palette index
/// (0–15 are the standard/bright ANSI colours, 16–231 the 6×6×6 cube,
/// 232–255 greyscale), or a 24-bit RGB triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TermColor {
    #[default]
    Default,
    Ansi(u8),
    Rgb(u8, u8, u8),
}

/// One character cell of the grid.
///
/// `fg`/`bg` are stored as requested by the program; when `inverse` is set
/// the renderer swaps them (resolving [`TermColor::Default`] against its
/// theme first). Bold is a flag, not a colour change — whether bold also
/// brightens the foreground is a renderer/theme decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    /// One combining mark attached to `ch`, or `'\0'` for none.
    pub combining: char,
    /// Display width: 2 for a wide head, 0 for its spacer, else 1.
    pub width: u8,
    pub fg: TermColor,
    pub bg: TermColor,
    pub bold: bool,
    pub inverse: bool,
}

/// Display width of `ch` in terminal cells: 0 for combining marks,
/// variation selectors and zero-width joiners, 2 for East-Asian
/// wide/fullwidth ranges and common emoji, else 1.
pub fn char_width(ch: char) -> u8 {
    let c = ch as u32;
    if c < 0x20 || (0x7f..0xa0).contains(&c) {
        return 0;
    }
    if matches!(c,
        0x0300..=0x036f | 0x0483..=0x0489 | 0x0591..=0x05bd | 0x0610..=0x061a
        | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x0e31 | 0x0e34..=0x0e3a
        | 0x0e47..=0x0e4e | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200b..=0x200f
        | 0x20d0..=0x20ff | 0x3099..=0x309a | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f
        | 0xfeff | 0x1f3fb..=0x1f3ff | 0xe0100..=0xe01ef)
    {
        return 0;
    }
    if matches!(c,
        0x1100..=0x115f | 0x2329..=0x232a | 0x2e80..=0x303e | 0x3041..=0x33ff
        | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xa000..=0xa4cf | 0xac00..=0xd7a3
        | 0xf900..=0xfaff | 0xfe10..=0xfe19 | 0xfe30..=0xfe6f | 0xff00..=0xff60
        | 0xffe0..=0xffe6 | 0x16fe0..=0x16fe4 | 0x17000..=0x187f7
        | 0x18800..=0x18cd5 | 0x1b000..=0x1b152 | 0x1f004 | 0x1f0cf
        | 0x1f18e | 0x1f191..=0x1f19a | 0x1f200..=0x1f320 | 0x1f32d..=0x1f335
        | 0x1f337..=0x1f37c | 0x1f37e..=0x1f393 | 0x1f3a0..=0x1f3ca
        | 0x1f3cf..=0x1f3d3 | 0x1f3e0..=0x1f3f0 | 0x1f3f4 | 0x1f3f8..=0x1f43e
        | 0x1f440 | 0x1f442..=0x1f4fc | 0x1f4ff..=0x1f53d | 0x1f54b..=0x1f54e
        | 0x1f550..=0x1f567 | 0x1f57a | 0x1f595..=0x1f596 | 0x1f5a4
        | 0x1f5fb..=0x1f64f | 0x1f680..=0x1f6c5 | 0x1f6cc | 0x1f6d0..=0x1f6d2
        | 0x1f6d5..=0x1f6d7 | 0x1f6dc..=0x1f6df | 0x1f6eb..=0x1f6ec
        | 0x1f6f4..=0x1f6fc | 0x1f7e0..=0x1f7eb | 0x1f7f0 | 0x1f90c..=0x1f93a
        | 0x1f93c..=0x1f945 | 0x1f947..=0x1f9ff | 0x1fa70..=0x1fa74
        | 0x1fa78..=0x1fa7c | 0x1fa80..=0x1fa86 | 0x1fa90..=0x1faac
        | 0x1fab0..=0x1faba | 0x1fac0..=0x1fac5 | 0x1fad0..=0x1fad9
        | 0x1fae0..=0x1fae7 | 0x1faf0..=0x1faf6 | 0x20000..=0x2fffd
        | 0x30000..=0x3fffd)
    {
        return 2;
    }
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseMode {
    #[default]
    None,
    /// ?1000: press/release only.
    Normal,
    /// ?1002: press/release + drag while a button is held.
    ButtonEvent,
    /// ?1003: press/release + drag + motion with no button.
    AnyEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Drag,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub button: MouseButton,
    pub action: MouseAction,
    /// 0-based cell coordinates.
    pub x: usize,
    pub y: usize,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Cell {
    /// A blank cell with default colours and no attributes.
    pub const BLANK: Cell = Cell {
        ch: ' ',
        combining: '\0',
        width: 1,
        fg: TermColor::Default,
        bg: TermColor::Default,
        bold: false,
        inverse: false,
    };

    pub fn new(ch: char) -> Self {
        Cell {
            ch,
            width: char_width(ch).max(1),
            ..Cell::BLANK
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell::BLANK
    }
}

/// Cursor + rendition snapshot for DECSC/DECRC (`ESC 7` / `ESC 8`) and the
/// `?1049`/`?1048` save/restore modes.
#[derive(Debug, Clone, Copy)]
struct SavedCursor {
    x: usize,
    y: usize,
    fg: TermColor,
    bg: TermColor,
    bold: bool,
    inverse: bool,
    wrap_pending: bool,
}

impl Default for SavedCursor {
    fn default() -> Self {
        SavedCursor {
            x: 0,
            y: 0,
            fg: TermColor::Default,
            bg: TermColor::Default,
            bold: false,
            inverse: false,
            wrap_pending: false,
        }
    }
}

/// Parser state, retained between `feed` calls so escape sequences may be
/// split across reads at any byte boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    /// ESC followed by intermediate bytes (0x20–0x2F), awaiting a final.
    EscapeIntermediate,
    /// ESC ( ) * + - . / — awaiting the single charset-designate byte.
    Charset,
    Csi,
    Osc,
    /// ESC seen inside an OSC string; `\` terminates, anything else aborts.
    OscEscape,
    /// DCS / APC / PM / SOS string payload, consumed and dropped.
    String,
    StringEscape,
}

/// Caps so malformed input cannot buffer without bound. Excess bytes are
/// dropped; the sequence is still consumed up to its terminator.
const MAX_CSI_PARAMS: usize = 256;
const MAX_OSC_PAYLOAD: usize = 4096;
const MAX_TITLE_CHARS: usize = 256;

/// The terminal screen: a `cols`×`rows` cell grid, a cursor, scrollback,
/// and the incremental VT parser.
///
/// The public fields are the renderer's read model. They are writable for
/// convenience (tests, snapshots), but the invariants — `cells.len() ==
/// cols * rows`, cursor inside the grid, dimensions within `1..=MAX_DIM` —
/// are re-established at the start of every [`feed`](TermGrid::feed) and
/// [`resize`](TermGrid::resize), so even a caller that scribbles on the
/// fields cannot make the parser panic.
#[derive(Debug, Clone)]
pub struct TermGrid {
    pub cols: usize,
    pub rows: usize,
    /// Row-major cells, `cells[y * cols + x]`.
    pub cells: Vec<Cell>,
    pub cursor_x: usize,
    pub cursor_y: usize,
    /// Lines scrolled off the top of the main screen, oldest first.
    pub scrollback: VecDeque<Vec<Cell>>,

    scrollback_cap: usize,
    // Current rendition (SGR state) applied to newly printed cells.
    cur_fg: TermColor,
    cur_bg: TermColor,
    cur_bold: bool,
    cur_inverse: bool,
    // Modes.
    cursor_visible: bool,
    autowrap: bool,
    insert_mode: bool,
    bracketed_paste: bool,
    application_cursor_keys: bool,
    mouse_mode: MouseMode,
    sgr_mouse: bool,
    focus_events: bool,
    has_wide: bool,
    /// Deferred wrap: the last column was just filled; the next printable
    /// character wraps first. Cleared by cursor motion and controls.
    wrap_pending: bool,
    // Scroll region (DECSTBM), inclusive row bounds.
    scroll_top: usize,
    scroll_bottom: usize,
    // Alternate screen bookkeeping.
    alt_screen: bool,
    saved_main_cells: Option<Vec<Cell>>,
    stored_alt_cells: Option<Vec<Cell>>,
    alt_saved_cursor: Option<SavedCursor>,
    saved_cursor: SavedCursor,
    // Parser state.
    state: ParserState,
    csi_params: Vec<u8>,
    csi_intermediates: Vec<u8>,
    csi_overflow: bool,
    osc_payload: Vec<u8>,
    utf8_pending: Vec<u8>,
    // Captured side effects for the host.
    title: String,
    bell_pending: bool,
}

impl TermGrid {
    /// A blank grid with the default scrollback cap.
    pub fn new(cols: usize, rows: usize) -> Self {
        Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK_CAP)
    }

    /// A blank grid retaining at most `scrollback_cap` scrolled-off lines
    /// (0 disables scrollback). Dimensions and cap are clamped to the
    /// documented maxima.
    pub fn with_scrollback(cols: usize, rows: usize, scrollback_cap: usize) -> Self {
        let cols = cols.clamp(1, MAX_DIM);
        let rows = rows.clamp(1, MAX_DIM);
        TermGrid {
            cols,
            rows,
            cells: vec![Cell::BLANK; cols * rows],
            cursor_x: 0,
            cursor_y: 0,
            scrollback: VecDeque::new(),
            scrollback_cap: scrollback_cap.min(MAX_SCROLLBACK_CAP),
            cur_fg: TermColor::Default,
            cur_bg: TermColor::Default,
            cur_bold: false,
            cur_inverse: false,
            cursor_visible: true,
            autowrap: true,
            insert_mode: false,
            bracketed_paste: false,
            application_cursor_keys: false,
            mouse_mode: MouseMode::None,
            sgr_mouse: false,
            focus_events: false,
            has_wide: false,
            wrap_pending: false,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            alt_screen: false,
            saved_main_cells: None,
            stored_alt_cells: None,
            alt_saved_cursor: None,
            saved_cursor: SavedCursor::default(),
            state: ParserState::Ground,
            csi_params: Vec::new(),
            csi_intermediates: Vec::new(),
            csi_overflow: false,
            osc_payload: Vec::new(),
            utf8_pending: Vec::new(),
            title: String::new(),
            bell_pending: false,
        }
    }

    /// Cell at (`x`, `y`), or `None` outside the grid.
    pub fn cell(&self, x: usize, y: usize) -> Option<&Cell> {
        if x >= self.cols || y >= self.rows {
            return None;
        }
        self.cells
            .get(y.saturating_mul(self.cols).saturating_add(x))
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt_screen
    }

    /// Whether the program enabled bracketed paste (`?2004h`); the host
    /// should wrap pasted text with [`encode_paste`] only when this is set
    /// (or use [`paste_bytes`](TermGrid::paste_bytes), which checks).
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.bracketed_paste
    }

    /// Whether application cursor-key mode (`?1h`, DECCKM) is active.
    pub fn application_cursor_keys(&self) -> bool {
        self.application_cursor_keys
    }

    pub fn mouse_mode(&self) -> MouseMode {
        self.mouse_mode
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.mouse_mode != MouseMode::None
    }

    /// Encode a mouse event for the PTY, or `None` when the program
    /// did not enable reporting for this event kind. Coordinates are
    /// clamped into the grid. SGR (?1006) is preferred when enabled;
    /// otherwise legacy X10 bytes are produced.
    pub fn encode_mouse(&self, event: MouseEvent) -> Option<Vec<u8>> {
        let allowed = match self.mouse_mode {
            MouseMode::None => false,
            MouseMode::Normal => matches!(event.action, MouseAction::Press | MouseAction::Release),
            MouseMode::ButtonEvent => event.action != MouseAction::Motion,
            MouseMode::AnyEvent => true,
        };
        if !allowed {
            return None;
        }
        if matches!(event.button, MouseButton::WheelUp | MouseButton::WheelDown)
            && event.action != MouseAction::Press
        {
            return None;
        }
        let x = event.x.min(self.cols.saturating_sub(1));
        let y = event.y.min(self.rows.saturating_sub(1));
        let mut code: u32 = match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
        };
        if event.action == MouseAction::Motion {
            code = 3;
        }
        if matches!(event.action, MouseAction::Drag | MouseAction::Motion) {
            code += 32;
        }
        if event.shift {
            code += 4;
        }
        if event.alt {
            code += 8;
        }
        if event.ctrl {
            code += 16;
        }
        if self.sgr_mouse {
            let final_byte = if event.action == MouseAction::Release {
                'm'
            } else {
                'M'
            };
            return Some(format!("\x1b[<{};{};{}{}", code, x + 1, y + 1, final_byte).into_bytes());
        }
        // Legacy X10: release is button 3, coordinates saturate.
        let legacy_code = if event.action == MouseAction::Release {
            3 + (code & 0b11100)
        } else {
            code
        };
        Some(vec![
            0x1b,
            b'[',
            b'M',
            (legacy_code.min(223) + 32) as u8,
            (x.min(222) + 33) as u8,
            (y.min(222) + 33) as u8,
        ])
    }

    /// Focus in/out report bytes when ?1004 is enabled.
    pub fn focus_bytes(&self, focused: bool) -> Option<Vec<u8>> {
        if !self.focus_events {
            return None;
        }
        Some(if focused {
            b"\x1b[I".to_vec()
        } else {
            b"\x1b[O".to_vec()
        })
    }

    /// Last window title set via `OSC 0/1/2`, empty if none.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Returns `true` once per BEL received since the last call.
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell_pending)
    }

    pub fn scrollback_cap(&self) -> usize {
        self.scrollback_cap
    }

    /// Change the scrollback cap, immediately evicting oldest lines past it.
    pub fn set_scrollback_cap(&mut self, cap: usize) {
        self.scrollback_cap = cap.min(MAX_SCROLLBACK_CAP);
        while self.scrollback.len() > self.scrollback_cap {
            self.scrollback.pop_front();
        }
    }

    /// Screen contents as text lines, trailing spaces trimmed. This is the
    /// snapshot format for tests and simple UIs; use `cells` for colours.
    pub fn lines(&self) -> Vec<String> {
        (0..self.rows)
            .map(|y| {
                let mut line = String::new();
                for x in 0..self.cols {
                    if let Some(cell) = self.cell(x, y) {
                        if cell.width != 0 {
                            line.push(cell.ch);
                            if cell.combining != '\0' {
                                line.push(cell.combining);
                            }
                        }
                    } else {
                        line.push(' ');
                    }
                }
                line.trim_end().to_string()
            })
            .collect()
    }

    /// Scrollback contents as text lines, oldest first, trailing spaces
    /// trimmed. Lines keep the width they had when they scrolled off.
    pub fn scrollback_lines(&self) -> Vec<String> {
        self.scrollback
            .iter()
            .map(|row| {
                let mut line = String::new();
                for cell in row {
                    if cell.width != 0 {
                        line.push(cell.ch);
                        if cell.combining != '\0' {
                            line.push(cell.combining);
                        }
                    }
                }
                line.trim_end().to_string()
            })
            .collect()
    }

    /// Resize the grid, preserving the top-left content (both the visible
    /// screen and the stored alternate/main screen), padding with blanks,
    /// and clamping the cursor into the new bounds. The scroll region
    /// resets to the full screen, as on xterm. Scrollback lines are left
    /// at their original width.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.ensure_invariants();
        let cols = cols.clamp(1, MAX_DIM);
        let rows = rows.clamp(1, MAX_DIM);
        if cols == self.cols && rows == self.rows {
            return;
        }
        let (old_cols, old_rows) = (self.cols, self.rows);
        self.cells = resize_cells(&self.cells, old_cols, old_rows, cols, rows);
        if let Some(main) = self.saved_main_cells.take() {
            self.saved_main_cells = Some(resize_cells(&main, old_cols, old_rows, cols, rows));
        }
        if let Some(alt) = self.stored_alt_cells.take() {
            self.stored_alt_cells = Some(resize_cells(&alt, old_cols, old_rows, cols, rows));
        }
        self.cols = cols;
        self.rows = rows;
        self.cursor_x = self.cursor_x.min(cols - 1);
        self.cursor_y = self.cursor_y.min(rows - 1);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
        if self.has_wide {
            self.sanitize_wide_cells();
        }
    }

    /// Clear the visible screen and home the cursor. Scrollback, title and
    /// modes are untouched (unlike the `ESC c` full reset).
    pub fn clear(&mut self) {
        self.ensure_invariants();
        let blank = self.blank_cell();
        for cell in self.cells.iter_mut() {
            *cell = blank;
        }
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.wrap_pending = false;
    }

    /// Feed raw PTY output. Partial escape sequences and partial UTF-8
    /// characters at the end of `bytes` are buffered for the next call.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.ensure_invariants();
        for &byte in bytes {
            self.process_byte(byte);
        }
        if self.has_wide {
            self.sanitize_wide_cells();
        }
    }

    /// Repair wide head/spacer pairs split by erase/insert/delete
    /// operations: an orphan half becomes a blank. Only runs when a
    /// wide character has actually been printed.
    fn sanitize_wide_cells(&mut self) {
        let blank = Cell::BLANK;
        let mut any = false;
        for y in 0..self.rows {
            for x in 0..self.cols {
                let idx = y * self.cols + x;
                let Some(cell) = self.cells.get(idx).copied() else {
                    continue;
                };
                let orphan = match cell.width {
                    2 => x + 1 >= self.cols || self.cells.get(idx + 1).map(|c| c.width) != Some(0),
                    0 => x == 0 || self.cells.get(idx - 1).map(|c| c.width) != Some(2),
                    _ => false,
                };
                if orphan {
                    if let Some(slot) = self.cells.get_mut(idx) {
                        *slot = blank;
                    }
                } else if cell.width == 2 {
                    any = true;
                }
            }
        }
        self.has_wide = any;
    }

    /// Encode a key press for the PTY, honouring this grid's application
    /// cursor-key mode. See the free [`encode_key`] for the base encoding.
    pub fn key_bytes(&self, key: TermKey, ctrl: bool, alt: bool) -> Vec<u8> {
        if self.application_cursor_keys && !ctrl && !alt {
            let ss3 = match key {
                TermKey::Up => Some(b'A'),
                TermKey::Down => Some(b'B'),
                TermKey::Right => Some(b'C'),
                TermKey::Left => Some(b'D'),
                TermKey::Home => Some(b'H'),
                TermKey::End => Some(b'F'),
                _ => None,
            };
            if let Some(final_byte) = ss3 {
                return vec![0x1B, b'O', final_byte];
            }
        }
        encode_key(key, ctrl, alt)
    }

    /// Bytes to send for pasted text: bracketed-paste wrapped when the
    /// program asked for it, sanitized raw text otherwise. Either way
    /// the paste is capped at [`MAX_PASTE_BYTES`]; see
    /// [`sanitize_paste`] for what is stripped. Callers should check
    /// [`assess_paste`] first and confirm with the user when it asks.
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        if self.bracketed_paste {
            encode_paste(text)
        } else {
            sanitize_paste(text).into_bytes()
        }
    }

    // -- invariants -------------------------------------------------------

    /// Re-establish grid invariants after possible external mutation of the
    /// public fields. Cheap when nothing is wrong.
    fn ensure_invariants(&mut self) {
        self.cols = self.cols.clamp(1, MAX_DIM);
        self.rows = self.rows.clamp(1, MAX_DIM);
        let want = self.cols * self.rows;
        if self.cells.len() != want {
            self.cells.resize(want, Cell::BLANK);
        }
        self.cursor_x = self.cursor_x.min(self.cols - 1);
        self.cursor_y = self.cursor_y.min(self.rows - 1);
        if self.scroll_top > self.scroll_bottom || self.scroll_bottom >= self.rows {
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
        if self.scrollback.len() > self.scrollback_cap {
            while self.scrollback.len() > self.scrollback_cap {
                self.scrollback.pop_front();
            }
        }
    }

    fn blank_cell(&self) -> Cell {
        // Background-colour erase: blanks take the current background, as on
        // xterm, so e.g. a coloured status bar erases to its own colour.
        Cell {
            bg: self.cur_bg,
            ..Cell::BLANK
        }
    }

    // -- byte dispatch ----------------------------------------------------

    fn process_byte(&mut self, byte: u8) {
        // CAN / SUB abort any in-progress sequence (VT behaviour) and are
        // ignored in ground state.
        if byte == 0x18 || byte == 0x1A {
            self.state = ParserState::Ground;
            self.utf8_pending.clear();
            return;
        }
        match self.state {
            ParserState::Ground => self.process_ground_byte(byte),
            ParserState::Escape => self.process_escape_byte(byte),
            ParserState::EscapeIntermediate => {
                if (0x20..=0x2F).contains(&byte) {
                    if self.csi_intermediates.len() < 4 {
                        self.csi_intermediates.push(byte);
                    }
                } else if (0x30..=0x7E).contains(&byte) {
                    // e.g. ESC # 8 (DECALN), ESC % G — consumed, ignored.
                    self.state = ParserState::Ground;
                } else {
                    self.state = ParserState::Ground;
                    self.process_ground_byte(byte);
                }
            }
            ParserState::Charset => {
                self.state = ParserState::Ground;
                if byte < 0x20 || byte == 0x7F {
                    self.process_ground_byte(byte);
                }
                // Otherwise the designate byte is consumed and ignored; no
                // DEC special-graphics mapping is applied.
            }
            ParserState::Csi => self.process_csi_byte(byte),
            ParserState::Osc => match byte {
                0x07 => {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                }
                0x1B => self.state = ParserState::OscEscape,
                0x00..=0x1F | 0x7F => {} // stray controls dropped
                _ => {
                    if self.osc_payload.len() < MAX_OSC_PAYLOAD {
                        self.osc_payload.push(byte);
                    }
                }
            },
            ParserState::OscEscape => {
                if byte == b'\\' {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                } else {
                    // Unterminated OSC aborted by a new escape sequence.
                    self.osc_payload.clear();
                    self.state = ParserState::Escape;
                    self.process_escape_byte(byte);
                }
            }
            ParserState::String => match byte {
                0x07 => self.state = ParserState::Ground, // tolerate BEL
                0x1B => self.state = ParserState::StringEscape,
                _ => {}
            },
            ParserState::StringEscape => {
                if byte == b'\\' {
                    self.state = ParserState::Ground;
                } else {
                    self.state = ParserState::Escape;
                    self.process_escape_byte(byte);
                }
            }
        }
    }

    fn process_ground_byte(&mut self, byte: u8) {
        if !self.utf8_pending.is_empty() {
            if (0x80..=0xBF).contains(&byte) {
                self.utf8_pending.push(byte);
                let expected = utf8_expected_len(self.utf8_pending[0]);
                if self.utf8_pending.len() >= expected {
                    let pending = std::mem::take(&mut self.utf8_pending);
                    let ch = std::str::from_utf8(&pending)
                        .ok()
                        .and_then(|s| s.chars().next())
                        .unwrap_or('\u{FFFD}');
                    self.print_char(ch);
                }
                return;
            }
            // Incomplete sequence interrupted: one replacement char, then
            // the new byte is processed on its own merits.
            self.utf8_pending.clear();
            self.print_char('\u{FFFD}');
        }
        match byte {
            0x1B => self.state = ParserState::Escape,
            0x00..=0x1F => self.execute_control(byte),
            0x20..=0x7E => self.print_char(byte as char),
            0x7F => {} // DEL ignored
            0xC0..=0xF4 => self.utf8_pending.push(byte),
            // Lone continuation bytes and impossible lead bytes.
            _ => self.print_char('\u{FFFD}'),
        }
    }

    fn execute_control(&mut self, byte: u8) {
        match byte {
            0x07 => self.bell_pending = true, // BEL
            0x08 => {
                // BS
                self.cursor_x = self.cursor_x.saturating_sub(1);
                self.wrap_pending = false;
            }
            0x09 => {
                // TAB: next multiple-of-8 stop, clamped to the last column.
                let next = (self.cursor_x / 8 + 1) * 8;
                self.cursor_x = next.min(self.cols - 1);
                self.wrap_pending = false;
            }
            0x0A..=0x0C => self.line_feed(), // LF / VT / FF
            0x0D => {
                // CR
                self.cursor_x = 0;
                self.wrap_pending = false;
            }
            _ => {} // NUL and the rest: ignored
        }
    }

    fn print_char(&mut self, ch: char) {
        let width = char_width(ch);
        if width == 0 {
            // Combining mark: attach to the previously printed cell
            // (one mark stored), never advance the cursor.
            let (px, py) = if self.wrap_pending {
                (self.cols - 1, self.cursor_y)
            } else if self.cursor_x > 0 {
                (self.cursor_x - 1, self.cursor_y)
            } else {
                return;
            };
            // If the previous cell is a wide spacer, attach to its head.
            let px = if self.cell(px, py).map(|c| c.width) == Some(0) && px > 0 {
                px - 1
            } else {
                px
            };
            let idx = py * self.cols + px;
            if let Some(cell) = self.cells.get_mut(idx) {
                if cell.combining == '\0' && cell.ch != ' ' {
                    cell.combining = ch;
                }
            }
            return;
        }
        if self.wrap_pending && self.autowrap {
            self.cursor_x = 0;
            self.line_feed();
        }
        self.wrap_pending = false;
        if width == 2 && self.cursor_x + 1 >= self.cols {
            if self.autowrap && self.cols >= 2 {
                self.cursor_x = 0;
                self.line_feed();
            } else {
                // No room and no wrap: leave a blank in the last
                // column rather than splitting the glyph.
                let idx = self.cursor_y * self.cols + self.cursor_x;
                self.clear_wide_at(self.cursor_x, self.cursor_y);
                if let Some(cell) = self.cells.get_mut(idx) {
                    *cell = Cell {
                        ch: ' ',
                        combining: '\0',
                        width: 1,
                        fg: self.cur_fg,
                        bg: self.cur_bg,
                        bold: self.cur_bold,
                        inverse: self.cur_inverse,
                    };
                }
                if self.autowrap {
                    self.wrap_pending = true;
                }
                return;
            }
        }
        if self.insert_mode {
            self.insert_blank_chars(width as usize);
        }
        self.clear_wide_at(self.cursor_x, self.cursor_y);
        if width == 2 {
            self.clear_wide_at(self.cursor_x + 1, self.cursor_y);
            self.has_wide = true;
        }
        let idx = self.cursor_y * self.cols + self.cursor_x;
        if let Some(cell) = self.cells.get_mut(idx) {
            *cell = Cell {
                ch,
                combining: '\0',
                width,
                fg: self.cur_fg,
                bg: self.cur_bg,
                bold: self.cur_bold,
                inverse: self.cur_inverse,
            };
        }
        if width == 2 {
            if let Some(cell) = self.cells.get_mut(idx + 1) {
                *cell = Cell {
                    ch: ' ',
                    combining: '\0',
                    width: 0,
                    fg: self.cur_fg,
                    bg: self.cur_bg,
                    bold: self.cur_bold,
                    inverse: self.cur_inverse,
                };
            }
        }
        if self.cursor_x + width as usize >= self.cols {
            self.cursor_x = self.cols - 1;
            if self.autowrap {
                self.wrap_pending = true;
            }
        } else {
            self.cursor_x += width as usize;
        }
    }

    /// Blank the other half of a wide pair touching (x, y), so
    /// overwriting one half never leaves an orphan glyph.
    fn clear_wide_at(&mut self, x: usize, y: usize) {
        let idx = y * self.cols + x;
        let Some(cell) = self.cells.get(idx).copied() else {
            return;
        };
        let blank = self.blank_cell();
        match cell.width {
            0 if x > 0 => {
                if let Some(head) = self.cells.get_mut(idx - 1) {
                    *head = blank;
                }
            }
            2 if x + 1 < self.cols => {
                if let Some(spacer) = self.cells.get_mut(idx + 1) {
                    *spacer = blank;
                }
            }
            _ => {}
        }
    }

    /// Move down one line, scrolling the region when at its bottom margin.
    /// The column is unchanged (no implicit CR).
    fn line_feed(&mut self) {
        self.wrap_pending = false;
        if self.cursor_y == self.scroll_bottom {
            self.scroll_region_up(1, true);
        } else if self.cursor_y + 1 < self.rows {
            self.cursor_y += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.cursor_y == self.scroll_top {
            self.scroll_region_down(1);
        } else {
            self.cursor_y = self.cursor_y.saturating_sub(1);
        }
    }

    // -- scrolling / editing primitives ------------------------------------
    //
    // All ranges are derived from clamped cursor/region state and checked
    // against `cells.len()` before slicing, so none of these can panic.

    fn push_scrollback_row(&mut self, y: usize) {
        if self.scrollback_cap == 0 {
            return;
        }
        let start = y * self.cols;
        let end = start + self.cols;
        if end > self.cells.len() {
            return;
        }
        let row: Vec<Cell> = self.cells[start..end].to_vec();
        while self.scrollback.len() >= self.scrollback_cap {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(row);
    }

    /// Scroll the region up `n` lines (content moves up, blanks at the
    /// region bottom). `save` lines go to scrollback only when the region
    /// starts at the top of the main screen.
    fn scroll_region_up(&mut self, n: usize, save: bool) {
        let height = self.scroll_bottom + 1 - self.scroll_top;
        let n = n.min(height);
        if n == 0 {
            return;
        }
        if save && self.scroll_top == 0 && !self.alt_screen {
            for i in 0..n {
                self.push_scrollback_row(i);
            }
        }
        let start = self.scroll_top * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        let shift = n * self.cols;
        if end > self.cells.len() || start + shift > end {
            return;
        }
        self.cells.copy_within(start + shift..end, start);
        let blank = self.blank_cell();
        for cell in &mut self.cells[end - shift..end] {
            *cell = blank;
        }
    }

    fn scroll_region_down(&mut self, n: usize) {
        let height = self.scroll_bottom + 1 - self.scroll_top;
        let n = n.min(height);
        if n == 0 {
            return;
        }
        let start = self.scroll_top * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        let shift = n * self.cols;
        if end > self.cells.len() || start + shift > end {
            return;
        }
        self.cells.copy_within(start..end - shift, start + shift);
        let blank = self.blank_cell();
        for cell in &mut self.cells[start..start + shift] {
            *cell = blank;
        }
    }

    fn insert_lines(&mut self, n: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom + 1 - self.cursor_y);
        if n == 0 {
            return;
        }
        let start = self.cursor_y * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        let shift = n * self.cols;
        if end > self.cells.len() || start + shift > end {
            return;
        }
        self.cells.copy_within(start..end - shift, start + shift);
        let blank = self.blank_cell();
        for cell in &mut self.cells[start..start + shift] {
            *cell = blank;
        }
    }

    fn delete_lines(&mut self, n: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom + 1 - self.cursor_y);
        if n == 0 {
            return;
        }
        let start = self.cursor_y * self.cols;
        let end = (self.scroll_bottom + 1) * self.cols;
        let shift = n * self.cols;
        if end > self.cells.len() || start + shift > end {
            return;
        }
        self.cells.copy_within(start + shift..end, start);
        let blank = self.blank_cell();
        for cell in &mut self.cells[end - shift..end] {
            *cell = blank;
        }
    }

    fn insert_blank_chars(&mut self, n: usize) {
        let n = n.min(self.cols - self.cursor_x);
        if n == 0 {
            return;
        }
        let start = self.cursor_y * self.cols + self.cursor_x;
        let end = (self.cursor_y + 1) * self.cols;
        if end > self.cells.len() || start + n > end {
            return;
        }
        self.cells.copy_within(start..end - n, start + n);
        let blank = self.blank_cell();
        for cell in &mut self.cells[start..start + n] {
            *cell = blank;
        }
    }

    fn delete_chars(&mut self, n: usize) {
        let n = n.min(self.cols - self.cursor_x);
        if n == 0 {
            return;
        }
        let start = self.cursor_y * self.cols + self.cursor_x;
        let end = (self.cursor_y + 1) * self.cols;
        if end > self.cells.len() || start + n > end {
            return;
        }
        self.cells.copy_within(start + n..end, start);
        let blank = self.blank_cell();
        for cell in &mut self.cells[end - n..end] {
            *cell = blank;
        }
    }

    fn erase_range(&mut self, start: usize, end_exclusive: usize) {
        let blank = self.blank_cell();
        let end = end_exclusive.min(self.cells.len());
        for idx in start.min(end)..end {
            if let Some(cell) = self.cells.get_mut(idx) {
                *cell = blank;
            }
        }
    }

    fn erase_in_display(&mut self, mode: u32) {
        let cursor_idx = self.cursor_y * self.cols + self.cursor_x;
        match mode {
            0 => self.erase_range(cursor_idx, self.cells.len()),
            1 => self.erase_range(0, cursor_idx + 1),
            2 => self.erase_range(0, self.cells.len()),
            3 => {
                self.erase_range(0, self.cells.len());
                self.scrollback.clear();
            }
            _ => {}
        }
    }

    fn erase_in_line(&mut self, mode: u32) {
        let row_start = self.cursor_y * self.cols;
        let row_end = row_start + self.cols;
        let cursor_idx = row_start + self.cursor_x;
        match mode {
            0 => self.erase_range(cursor_idx, row_end),
            1 => self.erase_range(row_start, cursor_idx + 1),
            2 => self.erase_range(row_start, row_end),
            _ => {}
        }
    }

    // -- ESC sequences ------------------------------------------------------

    fn process_escape_byte(&mut self, byte: u8) {
        match byte {
            b'[' => {
                self.csi_params.clear();
                self.csi_intermediates.clear();
                self.csi_overflow = false;
                self.state = ParserState::Csi;
            }
            b']' => {
                self.osc_payload.clear();
                self.state = ParserState::Osc;
            }
            b'P' | b'X' | b'^' | b'_' => self.state = ParserState::String,
            b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' => {
                self.state = ParserState::Charset;
            }
            0x20..=0x2F => {
                self.csi_intermediates.clear();
                self.csi_intermediates.push(byte);
                self.state = ParserState::EscapeIntermediate;
            }
            0x00..=0x1F | 0x7F => {
                // Control inside an escape: abort the escape, run control.
                self.state = ParserState::Ground;
                self.execute_control(byte);
            }
            _ => {
                self.state = ParserState::Ground;
                match byte {
                    b'7' => self.saved_cursor = self.snapshot_cursor(),
                    b'8' => {
                        let saved = self.saved_cursor;
                        self.restore_cursor(saved);
                    }
                    b'D' => self.line_feed(), // IND
                    b'E' => {
                        // NEL
                        self.cursor_x = 0;
                        self.line_feed();
                    }
                    b'M' => self.reverse_index(), // RI
                    b'c' => self.full_reset(),    // RIS
                    // H (tab set), = / > (keypad), \ (ST), l, etc.: ignored.
                    _ => {}
                }
            }
        }
    }

    fn snapshot_cursor(&self) -> SavedCursor {
        SavedCursor {
            x: self.cursor_x,
            y: self.cursor_y,
            fg: self.cur_fg,
            bg: self.cur_bg,
            bold: self.cur_bold,
            inverse: self.cur_inverse,
            wrap_pending: self.wrap_pending,
        }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.cursor_x = saved.x.min(self.cols - 1);
        self.cursor_y = saved.y.min(self.rows - 1);
        self.cur_fg = saved.fg;
        self.cur_bg = saved.bg;
        self.cur_bold = saved.bold;
        self.cur_inverse = saved.inverse;
        self.wrap_pending = saved.wrap_pending;
    }

    fn full_reset(&mut self) {
        self.cells = vec![Cell::BLANK; self.cols * self.rows];
        self.saved_main_cells = None;
        self.stored_alt_cells = None;
        self.alt_saved_cursor = None;
        self.alt_screen = false;
        self.scrollback.clear();
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.cur_fg = TermColor::Default;
        self.cur_bg = TermColor::Default;
        self.cur_bold = false;
        self.cur_inverse = false;
        self.cursor_visible = true;
        self.autowrap = true;
        self.insert_mode = false;
        self.bracketed_paste = false;
        self.application_cursor_keys = false;
        self.mouse_mode = MouseMode::None;
        self.sgr_mouse = false;
        self.focus_events = false;
        self.has_wide = false;
        self.wrap_pending = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.saved_cursor = SavedCursor::default();
        self.title.clear();
        self.bell_pending = false;
        self.utf8_pending.clear();
        self.state = ParserState::Ground;
    }

    // -- CSI sequences ------------------------------------------------------

    fn process_csi_byte(&mut self, byte: u8) {
        match byte {
            0x40..=0x7E => {
                let params = std::mem::take(&mut self.csi_params);
                let intermediates = std::mem::take(&mut self.csi_intermediates);
                let overflow = self.csi_overflow;
                self.csi_overflow = false;
                self.state = ParserState::Ground;
                if !overflow {
                    self.dispatch_csi(&params, &intermediates, byte);
                }
            }
            0x30..=0x3F => {
                if self.csi_params.len() < MAX_CSI_PARAMS {
                    self.csi_params.push(byte);
                } else {
                    self.csi_overflow = true;
                }
            }
            0x20..=0x2F => {
                if self.csi_intermediates.len() < 4 {
                    self.csi_intermediates.push(byte);
                } else {
                    self.csi_overflow = true;
                }
            }
            0x1B => self.state = ParserState::Escape, // abort, new escape
            0x00..=0x1F => self.execute_control(byte),
            _ => {} // DEL and high bytes inside CSI: dropped
        }
    }

    fn dispatch_csi(&mut self, raw_params: &[u8], intermediates: &[u8], final_byte: u8) {
        // DECSTR soft reset is the one intermediate-bearing sequence handled.
        if intermediates == b"!" && final_byte == b'p' {
            self.cur_fg = TermColor::Default;
            self.cur_bg = TermColor::Default;
            self.cur_bold = false;
            self.cur_inverse = false;
            self.insert_mode = false;
            self.autowrap = true;
            self.cursor_visible = true;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            self.saved_cursor = SavedCursor::default();
            return;
        }
        if !intermediates.is_empty() {
            return; // cursor style, etc.: consumed, ignored
        }
        let Some(parsed) = parse_csi_params(raw_params) else {
            return; // malformed parameters: ignore the whole sequence
        };
        let params = &parsed.values;
        // Count parameter: absent or 0 means 1 for movement/edit commands.
        let count = param_count(params, 0);
        match final_byte {
            b'A' => self.move_cursor(0, -(count as i64)),
            b'B' | b'e' => self.move_cursor(0, count as i64),
            b'C' | b'a' => self.move_cursor(count as i64, 0),
            b'D' => self.move_cursor(-(count as i64), 0),
            b'E' => {
                self.move_cursor(0, count as i64);
                self.cursor_x = 0;
            }
            b'F' => {
                self.move_cursor(0, -(count as i64));
                self.cursor_x = 0;
            }
            b'G' | b'`' => {
                self.cursor_x = (count - 1).min(self.cols - 1);
                self.wrap_pending = false;
            }
            b'd' => {
                self.cursor_y = (count - 1).min(self.rows - 1);
                self.wrap_pending = false;
            }
            b'H' | b'f' => {
                let row = param_count(params, 0);
                let col = param_count(params, 1);
                self.cursor_y = (row - 1).min(self.rows - 1);
                self.cursor_x = (col - 1).min(self.cols - 1);
                self.wrap_pending = false;
            }
            b'J' => self.erase_in_display(param_or(params, 0, 0)),
            b'K' => self.erase_in_line(param_or(params, 0, 0)),
            b'L' => self.insert_lines(count),
            b'M' => self.delete_lines(count),
            b'P' => self.delete_chars(count),
            b'@' => self.insert_blank_chars(count),
            b'X' => {
                let n = count.min(self.cols - self.cursor_x);
                let start = self.cursor_y * self.cols + self.cursor_x;
                self.erase_range(start, start + n);
            }
            b'S' => self.scroll_region_up(count, false),
            b'T' => {
                // CSI T with several parameters is title-stack manipulation
                // on xterm, not scroll-down; only the bare form scrolls.
                if params.len() <= 1 {
                    self.scroll_region_down(count);
                }
            }
            b'r' => {
                // DECSTBM scroll region; cursor homes (no origin mode).
                let top = param_count(params, 0);
                let bottom = match params.get(1).copied().flatten() {
                    Some(v) if v > 0 => v as usize,
                    _ => self.rows,
                };
                if top < bottom && top <= self.rows {
                    self.scroll_top = top - 1;
                    self.scroll_bottom = bottom.min(self.rows) - 1;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.cursor_x = 0;
                self.cursor_y = 0;
                self.wrap_pending = false;
            }
            b'm' => self.apply_sgr(&parsed),
            b'h' => self.set_modes(&parsed, true),
            b'l' => self.set_modes(&parsed, false),
            // n (device status), c (DA), q, s/u handled below, rest ignored.
            b's' => self.saved_cursor = self.snapshot_cursor(), // SCP
            b'u' => {
                // RCP — but CSI > … u / CSI = … u are kitty-keyboard flags.
                if parsed.prefix.is_none() {
                    let saved = self.saved_cursor;
                    self.restore_cursor(saved);
                }
            }
            _ => {}
        }
    }

    fn move_cursor(&mut self, dx: i64, dy: i64) {
        self.cursor_x = clamp_move(self.cursor_x, dx, self.cols);
        self.cursor_y = clamp_move(self.cursor_y, dy, self.rows);
        self.wrap_pending = false;
    }

    fn apply_sgr(&mut self, parsed: &CsiParams) {
        if parsed.prefix.is_some() {
            return;
        }
        let params = &parsed.values;
        if params.is_empty() {
            self.reset_rendition();
            return;
        }
        let mut i = 0;
        while i < params.len() {
            let code = params[i].unwrap_or(0);
            match code {
                0 => self.reset_rendition(),
                1 => self.cur_bold = true,
                7 => self.cur_inverse = true,
                21 | 22 => self.cur_bold = false,
                27 => self.cur_inverse = false,
                30..=37 => self.cur_fg = TermColor::Ansi((code - 30) as u8),
                39 => self.cur_fg = TermColor::Default,
                40..=47 => self.cur_bg = TermColor::Ansi((code - 40) as u8),
                49 => self.cur_bg = TermColor::Default,
                90..=97 => self.cur_fg = TermColor::Ansi((code - 90 + 8) as u8),
                100..=107 => self.cur_bg = TermColor::Ansi((code - 100 + 8) as u8),
                38 | 48 => {
                    let (color, consumed) = parse_extended_color(parsed, i);
                    if let Some(color) = color {
                        if code == 38 {
                            self.cur_fg = color;
                        } else {
                            self.cur_bg = color;
                        }
                    }
                    i += consumed.max(1);
                    continue;
                }
                // Dim/italic/underline/blink/strike and everything else:
                // parsed, not stored (see module limits).
                _ => {}
            }
            i += 1;
        }
    }

    fn reset_rendition(&mut self) {
        self.cur_fg = TermColor::Default;
        self.cur_bg = TermColor::Default;
        self.cur_bold = false;
        self.cur_inverse = false;
    }

    fn set_modes(&mut self, parsed: &CsiParams, set: bool) {
        match parsed.prefix {
            Some(b'?') => {
                for value in &parsed.values {
                    match value {
                        Some(1) => self.application_cursor_keys = set,
                        Some(7) => {
                            self.autowrap = set;
                            if !set {
                                self.wrap_pending = false;
                            }
                        }
                        Some(25) => self.cursor_visible = set,
                        Some(47) => self.switch_alt_screen(set, false, false),
                        Some(1047) => self.switch_alt_screen(set, true, false),
                        Some(1048) => {
                            if set {
                                self.saved_cursor = self.snapshot_cursor();
                            } else {
                                let saved = self.saved_cursor;
                                self.restore_cursor(saved);
                            }
                        }
                        Some(1049) => self.switch_alt_screen(set, true, true),
                        Some(1000) => {
                            self.mouse_mode = if set {
                                MouseMode::Normal
                            } else {
                                MouseMode::None
                            }
                        }
                        Some(1002) => {
                            self.mouse_mode = if set {
                                MouseMode::ButtonEvent
                            } else {
                                MouseMode::None
                            }
                        }
                        Some(1003) => {
                            self.mouse_mode = if set {
                                MouseMode::AnyEvent
                            } else {
                                MouseMode::None
                            }
                        }
                        Some(1004) => self.focus_events = set,
                        Some(1006) => self.sgr_mouse = set,
                        Some(2004) => self.bracketed_paste = set,
                        // Origin (?6), blink (?12), etc.: ignored.
                        _ => {}
                    }
                }
            }
            None => {
                for value in &parsed.values {
                    if *value == Some(4) {
                        self.insert_mode = set;
                    }
                    // 20 (LNM) and friends: ignored.
                }
            }
            _ => {} // CSI > … h and friends: ignored
        }
    }

    /// Enter/leave the alternate screen. `clear` wipes the alternate buffer
    /// on entry (1047/1049); `save_cursor` is the 1049 behaviour of saving
    /// the cursor on entry and restoring it on exit. The cursor otherwise
    /// does not move, matching xterm; applications home it themselves.
    fn switch_alt_screen(&mut self, enter: bool, clear: bool, save_cursor: bool) {
        if enter {
            if save_cursor {
                self.alt_saved_cursor = Some(self.snapshot_cursor());
            }
            if self.alt_screen {
                if clear {
                    let blank = self.blank_cell();
                    for cell in self.cells.iter_mut() {
                        *cell = blank;
                    }
                }
                return;
            }
            let main = std::mem::replace(
                &mut self.cells,
                self.stored_alt_cells
                    .take()
                    .unwrap_or_else(|| vec![Cell::BLANK; self.cols * self.rows]),
            );
            self.saved_main_cells = Some(main);
            self.alt_screen = true;
            if clear {
                let blank = self.blank_cell();
                for cell in self.cells.iter_mut() {
                    *cell = blank;
                }
            }
        } else {
            if !self.alt_screen {
                return;
            }
            let alt = std::mem::replace(
                &mut self.cells,
                self.saved_main_cells
                    .take()
                    .unwrap_or_else(|| vec![Cell::BLANK; self.cols * self.rows]),
            );
            self.stored_alt_cells = Some(alt);
            self.alt_screen = false;
            if save_cursor {
                if let Some(saved) = self.alt_saved_cursor.take() {
                    self.restore_cursor(saved);
                }
            }
        }
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.wrap_pending = false;
    }

    // -- OSC ----------------------------------------------------------------

    fn finish_osc(&mut self) {
        let payload = std::mem::take(&mut self.osc_payload);
        let text = String::from_utf8_lossy(&payload);
        let Some((code, rest)) = text.split_once(';') else {
            return;
        };
        if matches!(code, "0" | "1" | "2") {
            self.title = rest.chars().take(MAX_TITLE_CHARS).collect();
        }
        // OSC 8 hyperlinks, 52 clipboard, 777 notifications, …: dropped.
    }
}

// -- free helpers -----------------------------------------------------------

fn clamp_move(pos: usize, delta: i64, limit: usize) -> usize {
    let next = pos as i64 + delta;
    next.clamp(0, limit.saturating_sub(1) as i64) as usize
}

fn resize_cells(
    cells: &[Cell],
    old_cols: usize,
    old_rows: usize,
    new_cols: usize,
    new_rows: usize,
) -> Vec<Cell> {
    let mut out = vec![Cell::BLANK; new_cols * new_rows];
    for y in 0..old_rows.min(new_rows) {
        for x in 0..old_cols.min(new_cols) {
            if let (Some(src), Some(dst)) =
                (cells.get(y * old_cols + x), out.get_mut(y * new_cols + x))
            {
                *dst = *src;
            }
        }
    }
    out
}

fn utf8_expected_len(lead: u8) -> usize {
    match lead {
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// Parsed CSI parameter bytes. `values[i]` is `None` for an omitted
/// parameter (`CSI ;5H`); `separators[i]` is the byte before it (`;` or
/// `:`), needed to tell colon sub-parameters (`38:2::r:g:b`) from ordinary
/// semicolon parameters that follow an extended colour.
struct CsiParams {
    prefix: Option<u8>,
    values: Vec<Option<u32>>,
    separators: Vec<u8>,
}

/// Parse raw CSI parameter bytes (0x30–0x3F). Returns `None` for malformed
/// input such as a `?` in the middle or a `<`/`=`/`>` anywhere but the
/// front; the caller then ignores the sequence.
fn parse_csi_params(raw: &[u8]) -> Option<CsiParams> {
    let (prefix, rest) = match raw.first() {
        Some(&b @ (b'?' | b'<' | b'=' | b'>')) => (Some(b), &raw[1..]),
        _ => (None, raw),
    };
    if rest.iter().any(|b| matches!(b, b'?' | b'<' | b'=' | b'>')) {
        return None;
    }
    if rest.is_empty() {
        return Some(CsiParams {
            prefix,
            values: Vec::new(),
            separators: Vec::new(),
        });
    }
    let mut values = Vec::new();
    let mut separators = Vec::new();
    let mut current: Option<u32> = None;
    let mut separator = 0u8;
    for &byte in rest {
        match byte {
            b';' | b':' => {
                values.push(current.take());
                separators.push(separator);
                separator = byte;
            }
            b'0'..=b'9' => {
                let digit = (byte - b'0') as u32;
                let value = current.unwrap_or(0);
                // Saturate far beyond any grid size; commands clamp.
                current = Some(value.saturating_mul(10).saturating_add(digit).min(65_535));
            }
            _ => return None,
        }
    }
    values.push(current);
    separators.push(separator);
    Some(CsiParams {
        prefix,
        values,
        separators,
    })
}

/// Parameter `idx`, or `default` when omitted.
fn param_or(params: &[Option<u32>], idx: usize, default: u32) -> u32 {
    params.get(idx).copied().flatten().unwrap_or(default)
}

/// Count-style parameter: omitted or 0 both mean 1.
fn param_count(params: &[Option<u32>], idx: usize) -> usize {
    match params.get(idx).copied().flatten() {
        Some(v) if v > 0 => v as usize,
        _ => 1,
    }
}

/// Parse the extended colour starting at `params[start]` (38 or 48).
/// Returns the colour (if well-formed) and how many parameters it consumed,
/// so following SGR codes are still applied.
fn parse_extended_color(parsed: &CsiParams, start: usize) -> (Option<TermColor>, usize) {
    let params = &parsed.values;
    let component =
        |idx: usize| -> u8 { params.get(idx).copied().flatten().unwrap_or(0).min(255) as u8 };
    match params.get(start + 1).copied().flatten() {
        Some(5) => {
            if start + 2 < params.len() {
                (Some(TermColor::Ansi(component(start + 2))), 3)
            } else {
                (None, params.len() - start)
            }
        }
        Some(2) => {
            // Colon form: 38:2:r:g:b or 38:2:cs:r:g:b (cs may be empty).
            // The sub-parameters are exactly the colon-connected run.
            if parsed.separators.get(start + 1) == Some(&b':') {
                let mut end = start + 2;
                while end < params.len() && parsed.separators.get(end) == Some(&b':') {
                    end += 1;
                }
                let sub = &params[start + 2..end];
                let rgb = match sub.len() {
                    3 => Some((
                        component(start + 2),
                        component(start + 3),
                        component(start + 4),
                    )),
                    4 => Some((
                        component(start + 3),
                        component(start + 4),
                        component(start + 5),
                    )),
                    _ => None,
                };
                (rgb.map(|(r, g, b)| TermColor::Rgb(r, g, b)), end - start)
            } else if start + 4 < params.len() {
                (
                    Some(TermColor::Rgb(
                        component(start + 2),
                        component(start + 3),
                        component(start + 4),
                    )),
                    5,
                )
            } else {
                (None, params.len() - start)
            }
        }
        _ => (None, 1),
    }
}

// -- input encoding -----------------------------------------------------------

/// A key press to encode for the PTY. `Char` carries the already-shifted
/// character (the host's keyboard layer resolves layout/shift); Ctrl and Alt
/// are passed separately to [`encode_key`]. There is deliberately no Shift
/// parameter: shifted navigation keys have no legacy encoding, and shifted
/// characters arrive as their shifted `char`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Delete,
    PageUp,
    PageDown,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
}

/// Encode a key press as the byte sequence a VT/xterm-compatible program
/// expects on its stdin.
///
/// * `Char` sends UTF-8; Ctrl+letter sends the C0 control byte
///   (Ctrl+A = 0x01 … Ctrl+Z = 0x1A, plus Ctrl+Space/@ = NUL, Ctrl+[ = ESC,
///   Ctrl+\ ] ^ _ / - = 0x1C–0x1F, Ctrl+? = DEL). Ctrl with a character that
///   has no control mapping sends the character unchanged.
/// * Alt prefixes ESC (the legacy meta encoding), including Alt+Ctrl+letter
///   and Alt+Enter/Backspace/Tab/Esc.
/// * Enter sends CR (Ctrl+Enter sends LF), Backspace sends DEL
///   (Ctrl+Backspace sends BS), Tab sends HT (Ctrl+Tab has no legacy
///   encoding and also sends HT).
/// * Arrows/Home/End send `CSI A/B/C/D/H/F`, or `CSI 1;{mod}…` with
///   modifiers (mod = 1 + 2·Alt + 4·Ctrl). Delete/PageUp/PageDown send
///   `CSI 3~/5~/6~` (modified: `CSI 3;{mod}~` etc.).
/// * F1–F4 send SS3 `P/Q/R/S` unmodified and `CSI 1;{mod}P…` modified;
///   F5–F12 send `CSI 15~/17~/18~/19~/20~/21~/23~/24~`.
///
/// For application cursor-key mode (`?1h`) use
/// [`TermGrid::key_bytes`], which switches unmodified arrows/Home/End to
/// SS3 form.
pub fn encode_key(key: TermKey, ctrl: bool, alt: bool) -> Vec<u8> {
    let modifier = 1 + if alt { 2 } else { 0 } + if ctrl { 4 } else { 0 };
    let modified = modifier > 1;
    let mut out: Vec<u8> = Vec::new();
    match key {
        TermKey::Char(ch) => {
            if alt {
                out.push(0x1B);
            }
            match ctrl.then(|| control_byte(ch)).flatten() {
                Some(byte) => out.push(byte),
                None => {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        TermKey::Enter => {
            if alt {
                out.push(0x1B);
            }
            out.push(if ctrl { b'\n' } else { b'\r' });
        }
        TermKey::Backspace => {
            if alt {
                out.push(0x1B);
            }
            out.push(if ctrl { 0x08 } else { 0x7F });
        }
        TermKey::Tab => {
            if alt {
                out.push(0x1B);
            }
            out.push(b'\t');
        }
        TermKey::Esc => {
            if alt {
                out.push(0x1B);
            }
            out.push(0x1B);
        }
        TermKey::Up
        | TermKey::Down
        | TermKey::Right
        | TermKey::Left
        | TermKey::Home
        | TermKey::End => {
            let final_byte = match key {
                TermKey::Up => b'A',
                TermKey::Down => b'B',
                TermKey::Right => b'C',
                TermKey::Left => b'D',
                TermKey::Home => b'H',
                _ => b'F',
            };
            out.extend_from_slice(b"\x1b[");
            if modified {
                out.extend_from_slice(format!("1;{modifier}").as_bytes());
            }
            out.push(final_byte);
        }
        TermKey::Delete | TermKey::PageUp | TermKey::PageDown => {
            let code = match key {
                TermKey::Delete => 3,
                TermKey::PageUp => 5,
                _ => 6,
            };
            out.extend_from_slice(b"\x1b[");
            if modified {
                out.extend_from_slice(format!("{code};{modifier}~").as_bytes());
            } else {
                out.extend_from_slice(format!("{code}~").as_bytes());
            }
        }
        TermKey::F1 | TermKey::F2 | TermKey::F3 | TermKey::F4 => {
            let final_byte = match key {
                TermKey::F1 => b'P',
                TermKey::F2 => b'Q',
                TermKey::F3 => b'R',
                _ => b'S',
            };
            if modified {
                out.extend_from_slice(format!("\x1b[1;{modifier}").as_bytes());
                out.push(final_byte);
            } else {
                out.extend_from_slice(b"\x1bO");
                out.push(final_byte);
            }
        }
        TermKey::F5
        | TermKey::F6
        | TermKey::F7
        | TermKey::F8
        | TermKey::F9
        | TermKey::F10
        | TermKey::F11
        | TermKey::F12 => {
            let code = match key {
                TermKey::F5 => 15,
                TermKey::F6 => 17,
                TermKey::F7 => 18,
                TermKey::F8 => 19,
                TermKey::F9 => 20,
                TermKey::F10 => 21,
                TermKey::F11 => 23,
                _ => 24,
            };
            if modified {
                out.extend_from_slice(format!("\x1b[{code};{modifier}~").as_bytes());
            } else {
                out.extend_from_slice(format!("\x1b[{code}~").as_bytes());
            }
        }
    }
    out
}

/// The C0 byte for Ctrl+`ch`, if one exists.
fn control_byte(ch: char) -> Option<u8> {
    match ch {
        'a'..='z' => Some(ch as u8 - b'a' + 1),
        'A'..='Z' => Some(ch as u8 - b'A' + 1),
        ' ' | '@' => Some(0x00),
        '[' => Some(0x1B),
        '\\' => Some(0x1C),
        ']' => Some(0x1D),
        '^' => Some(0x1E),
        '_' | '/' | '-' => Some(0x1F),
        '?' => Some(0x7F),
        _ => None,
    }
}

/// What the host should know about a paste before sending it
/// (audit H3/M4). Pure policy: the host shows the confirmation, this
/// module decides when one is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PasteAssessment {
    /// The paste must be confirmed with the user first: it contains
    /// a line break (`\r` or `\n` — a lone CR executes just as surely
    /// as LF) or another control character while bracketed paste is
    /// off, or it exceeds [`MAX_PASTE_BYTES`] and will be truncated
    /// (a truncated command must never run unannounced).
    pub needs_confirmation: bool,
    /// The text contains `\r` or `\n`.
    pub has_line_break: bool,
    /// The text contains a control character other than tab
    /// (including CR/LF, ESC, Ctrl-C, DEL, and C1 controls).
    pub has_control: bool,
    /// The text is longer than [`MAX_PASTE_BYTES`] and will be cut.
    pub truncated: bool,
}

/// Assess clipboard `text` for pasting. `bracketed` is the grid's
/// bracketed-paste mode: with it on, the receiving program gets the
/// text as one paste and line breaks/controls inside cannot execute
/// as keystrokes, so only truncation still needs confirmation.
pub fn assess_paste(text: &str, bracketed: bool) -> PasteAssessment {
    let mut assessment = PasteAssessment {
        truncated: text.len() > MAX_PASTE_BYTES,
        ..PasteAssessment::default()
    };
    for ch in text.chars() {
        if ch == '\r' || ch == '\n' {
            assessment.has_line_break = true;
            assessment.has_control = true;
        } else if ch != '\t' && ch.is_control() {
            assessment.has_control = true;
        }
        if assessment.has_line_break && assessment.has_control {
            // Keep scanning only if truncation is still undecided;
            // it is decided by length above, so we can stop.
            break;
        }
    }
    assessment.needs_confirmation = assessment.truncated || (!bracketed && assessment.has_control);
    assessment
}

/// `text` cut to at most [`MAX_PASTE_BYTES`] bytes on a char
/// boundary.
pub fn truncate_paste(text: &str) -> &str {
    if text.len() <= MAX_PASTE_BYTES {
        return text;
    }
    let mut end = MAX_PASTE_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Sanitize clipboard text for a *non-bracketed* paste: cap it at
/// [`MAX_PASTE_BYTES`] and strip every control character except tab,
/// CR, and LF. CR/LF survive because the user confirmed a paste that
/// may execute (see [`assess_paste`]); ESC, Ctrl-C, NUL, DEL, and C1
/// controls do not — they are how pastejacking smuggles keystrokes
/// and escape sequences past the confirmation.
pub fn sanitize_paste(text: &str) -> String {
    truncate_paste(text)
        .chars()
        .filter(|&ch| matches!(ch, '\t' | '\r' | '\n') || !ch.is_control())
        .collect()
}

/// Wrap pasted text in bracketed-paste markers (`ESC [ 200 ~` …
/// `ESC [ 201 ~`). Any embedded start/end markers are stripped first, so
/// pasted content cannot terminate the paste early and smuggle keystrokes
/// past the receiving program. The text is otherwise sent verbatim
/// (including newlines) up to [`MAX_PASTE_BYTES`]; callers should only
/// use this when [`TermGrid::bracketed_paste_enabled`] is set — or call
/// [`TermGrid::paste_bytes`], which decides.
pub fn encode_paste(text: &str) -> Vec<u8> {
    let mut sanitized = truncate_paste(text).to_string();
    while sanitized.contains("\x1b[201~") || sanitized.contains("\x1b[200~") {
        sanitized = sanitized.replace("\x1b[201~", "").replace("\x1b[200~", "");
    }
    let mut out = Vec::with_capacity(sanitized.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(sanitized.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize, rows: usize) -> TermGrid {
        TermGrid::new(cols, rows)
    }

    /// Screen text with trailing blank rows dropped, for compact asserts.
    fn text(g: &TermGrid) -> Vec<String> {
        let mut lines = g.lines();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines
    }

    #[test]
    fn plain_text_and_deferred_wrap() {
        let mut g = grid(5, 3);
        g.feed(b"hello");
        assert_eq!(text(&g), ["hello"]);
        // Cursor rests on the last column until the next printable char.
        assert_eq!((g.cursor_x, g.cursor_y), (4, 0));
        g.feed(b"!");
        assert_eq!(text(&g), ["hello", "!"]);
        assert_eq!((g.cursor_x, g.cursor_y), (1, 1));
    }

    #[test]
    fn exact_width_line_then_crlf_has_no_blank_line() {
        let mut g = grid(5, 3);
        g.feed(b"hello\r\nworld");
        assert_eq!(text(&g), ["hello", "world"]);
    }

    #[test]
    fn crlf_and_lf_keeps_column() {
        let mut g = grid(10, 4);
        g.feed(b"ab\ncd\r\nX");
        assert_eq!(text(&g), ["ab", "  cd", "X"]);
        g.feed(b"\rY");
        assert_eq!(text(&g), ["ab", "  cd", "Y"]);
    }

    #[test]
    fn tab_backspace_bell() {
        let mut g = grid(20, 2);
        g.feed(b"a\tb\x08c\x07");
        assert_eq!(text(&g), ["a       c"]);
        assert!(g.take_bell());
        assert!(!g.take_bell());
        // Tab clamps at the last column instead of wrapping.
        let mut g = grid(10, 2);
        g.feed(b"\t\tX");
        assert_eq!(text(&g), ["         X"]);
    }

    #[test]
    fn sgr_colours_and_attributes() {
        let mut g = grid(10, 2);
        g.feed(b"\x1b[1;31mR\x1b[0mN\x1b[7mI\x1b[27mJ");
        let r = g.cell(0, 0).copied().unwrap_or_default();
        assert_eq!((r.ch, r.fg, r.bold), ('R', TermColor::Ansi(1), true));
        let n = g.cell(1, 0).copied().unwrap_or_default();
        assert_eq!(
            (n.fg, n.bold, n.inverse),
            (TermColor::Default, false, false)
        );
        assert!(g.cell(2, 0).is_some_and(|c| c.inverse));
        assert!(g.cell(3, 0).is_some_and(|c| !c.inverse));

        // Bright colours, default resets, 256-colour and RGB (both forms),
        // and a code following an extended colour still applies.
        g.feed(b"\r\n\x1b[92;103mA\x1b[39;49mB\x1b[38;5;196;1mC");
        assert_eq!(
            g.cell(0, 1).map(|c| (c.fg, c.bg)),
            Some((TermColor::Ansi(10), TermColor::Ansi(11)))
        );
        assert_eq!(
            g.cell(1, 1).map(|c| (c.fg, c.bg)),
            Some((TermColor::Default, TermColor::Default))
        );
        assert_eq!(
            g.cell(2, 1).map(|c| (c.fg, c.bold)),
            Some((TermColor::Ansi(196), true))
        );

        let mut g = grid(10, 2);
        g.feed(b"\x1b[38;2;10;20;30;48:2::1:2:3mX\x1b[38:5:42mY");
        assert_eq!(
            g.cell(0, 0).map(|c| (c.fg, c.bg)),
            Some((TermColor::Rgb(10, 20, 30), TermColor::Rgb(1, 2, 3)))
        );
        assert_eq!(g.cell(1, 0).map(|c| c.fg), Some(TermColor::Ansi(42)));
        // Bare CSI m resets; 22 clears bold only.
        g.feed(b"\x1b[1m\x1b[22mZ\x1b[mW");
        assert!(g
            .cell(2, 0)
            .is_some_and(|c| !c.bold && c.fg == TermColor::Ansi(42)));
        assert!(g.cell(3, 0).is_some_and(|c| c.fg == TermColor::Default));
    }

    #[test]
    fn cursor_addressing_and_overwrite() {
        let mut g = grid(10, 4);
        g.feed(b"hello\x1b[1;1HX");
        assert_eq!(text(&g), ["Xello"]);
        g.feed(b"\x1b[3;4H*");
        assert_eq!(text(&g), ["Xello", "", "   *"]);
        // Relative moves clamp at the edges.
        g.feed(b"\x1b[99A\x1b[99D@");
        assert_eq!(text(&g)[0], "@ello");
        g.feed(b"\x1b[2B\x1b[3C#");
        assert_eq!(text(&g)[2], "   *#");
        // G / d absolute column/row, E / F line starts.
        g.feed(b"\x1b[5G\x1b[2d$");
        assert_eq!(text(&g)[1], "    $");
        g.feed(b"\x1b[1E%");
        assert_eq!(text(&g)[2], "%  *#");
        g.feed(b"\x1b[2F^");
        assert_eq!(text(&g)[0], "^ello");
        // Home with omitted parameters.
        g.feed(b"\x1b[H~");
        assert_eq!(text(&g)[0], "~ello");
    }

    #[test]
    fn erase_display_and_line() {
        let mut g = grid(6, 3);
        g.feed(b"aaa\r\nbbb\r\nccc\x1b[2;2H\x1b[J");
        assert_eq!(text(&g), ["aaa", "b"]);
        g.feed(b"\x1b[2J");
        assert_eq!(text(&g), Vec::<String>::new());
        g.feed(b"\x1b[Habcde\x1b[2D\x1b[K");
        assert_eq!(text(&g), ["abc"]);
        g.feed(b"\x1b[Habcde\x1b[3D\x1b[1K");
        assert_eq!(text(&g), ["   de"]);
        g.feed(b"\x1b[Hxyz\x1b[2K");
        assert_eq!(text(&g), Vec::<String>::new());
        // Erase-in-display 1 clears from the start through the cursor.
        g.feed(b"aaa\r\nbbb\x1b[2;2H\x1b[1J");
        assert_eq!(text(&g), ["", "  b"]);
    }

    #[test]
    fn insert_delete_chars_and_lines() {
        let mut g = grid(8, 4);
        g.feed(b"abcd\x1b[1;2H\x1b[P");
        assert_eq!(text(&g), ["acd"]);
        g.feed(b"\x1b[2@");
        assert_eq!(text(&g), ["a  cd"]);
        g.feed(b"\x1b[2X");
        assert_eq!(text(&g), ["a  cd"]); // erased blanks, text unchanged
                                         // Insert mode shifts instead of overwriting.
        g.feed(b"\x1b[H\x1b[4hZ\x1b[4l");
        assert_eq!(text(&g), ["Za  cd"]);

        let mut g = grid(6, 4);
        g.feed(b"one\r\ntwo\r\nthree\x1b[2;1H\x1b[L");
        assert_eq!(text(&g), ["one", "", "two", "three"]);
        g.feed(b"\x1b[M");
        assert_eq!(text(&g), ["one", "two", "three"]);
        g.feed(b"\x1b[2M");
        assert_eq!(text(&g), ["one"]);
    }

    #[test]
    fn scroll_up_down_sequences() {
        let mut g = grid(6, 3);
        g.feed(b"a\r\nb\r\nc\x1b[S");
        assert_eq!(text(&g), ["b", "c"]);
        g.feed(b"\x1b[2T");
        assert_eq!(text(&g), ["", "", "b"]);
        // CSI S/T do not feed scrollback.
        assert!(g.scrollback.is_empty());
    }

    #[test]
    fn scrollback_collects_and_evicts() {
        let mut g = TermGrid::with_scrollback(10, 3, 2);
        g.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert_eq!(text(&g), ["4", "5", "6"]);
        // Cap of 2: line "1" was evicted.
        assert_eq!(g.scrollback_lines(), ["2", "3"]);
        // CSI 3 J clears scrollback as well as the screen.
        g.feed(b"\x1b[3J");
        assert!(g.scrollback.is_empty());
        assert_eq!(text(&g), Vec::<String>::new());
        // Shrinking the cap evicts immediately.
        let mut g = grid(10, 2);
        g.feed(b"a\r\nb\r\nc\r\nd");
        assert_eq!(g.scrollback_lines(), ["a", "b"]);
        g.set_scrollback_cap(1);
        assert_eq!(g.scrollback_lines(), ["b"]);
        g.set_scrollback_cap(0);
        assert!(g.scrollback.is_empty());
    }

    #[test]
    fn alt_screen_restores_main_and_cursor() {
        let mut g = grid(10, 3);
        g.feed(b"main\x1b[2;3H");
        g.feed(b"\x1b[?1049h");
        assert!(g.is_alt_screen());
        assert_eq!(text(&g), Vec::<String>::new());
        g.feed(b"\x1b[HALT\r\nx\r\ny\r\nz");
        assert_eq!(text(&g), ["x", "y", "z"]);
        // Alternate-screen scrolling never reaches scrollback.
        assert!(g.scrollback.is_empty());
        g.feed(b"\x1b[?1049l");
        assert!(!g.is_alt_screen());
        assert_eq!(text(&g), ["main"]);
        assert_eq!((g.cursor_x, g.cursor_y), (2, 1));
        // Leaving when not in alt, and re-entering, are harmless.
        g.feed(b"\x1b[?1049l\x1b[?47h\x1b[Hhi\x1b[?47l");
        assert_eq!(text(&g), ["main"]);
    }

    #[test]
    fn cursor_visibility_and_other_modes() {
        let mut g = grid(10, 2);
        assert!(g.cursor_visible());
        g.feed(b"\x1b[?25l");
        assert!(!g.cursor_visible());
        g.feed(b"\x1b[?25h");
        assert!(g.cursor_visible());
        // Autowrap off: printing sticks in the last column.
        let mut g = grid(3, 2);
        g.feed(b"\x1b[?7labcd");
        assert_eq!(text(&g), ["abd"]);
        // Application cursor keys change key encoding.
        g.feed(b"\x1b[?1h");
        assert!(g.application_cursor_keys());
        assert_eq!(g.key_bytes(TermKey::Up, false, false), b"\x1bOA");
        assert_eq!(g.key_bytes(TermKey::Up, true, false), b"\x1b[1;5A");
        g.feed(b"\x1b[?1l");
        assert_eq!(g.key_bytes(TermKey::Up, false, false), b"\x1b[A");
    }

    #[test]
    fn scroll_region_and_reverse_index() {
        let mut g = grid(6, 4);
        g.feed(b"top\r\na\r\nb\r\nbot");
        // Region = rows 2..3 (1-based); cursor homes on DECSTBM.
        g.feed(b"\x1b[2;3r\x1b[3;1H\n");
        assert_eq!(text(&g), ["top", "b", "", "bot"]);
        assert!(g.scrollback.is_empty());
        // RI at the region top scrolls the region down.
        g.feed(b"\x1b[2;1H\x1bM");
        assert_eq!(text(&g), ["top", "", "b", "bot"]);
        // Resetting the region restores full-screen scrolling.
        g.feed(b"\x1b[r\x1b[4;1H\n");
        assert_eq!(text(&g), ["", "b", "bot"]);
        assert_eq!(g.scrollback_lines(), ["top"]);
    }

    #[test]
    fn save_restore_cursor_and_reset() {
        let mut g = grid(10, 3);
        g.feed(b"\x1b[31mab\x1b7\x1b[32m\r\ncd\x1b8X");
        // Restored position (after "ab") and red rendition.
        assert_eq!(text(&g), ["abX", "cd"]);
        assert_eq!(g.cell(2, 0).map(|c| c.fg), Some(TermColor::Ansi(1)));
        // Full reset clears screen, modes, title and scrollback.
        g.feed(b"\x1b]2;hello\x07\x1b[?25l\x1bc");
        assert_eq!(text(&g), Vec::<String>::new());
        assert!(g.cursor_visible());
        assert_eq!(g.title(), "");
        assert_eq!((g.cursor_x, g.cursor_y), (0, 0));
    }

    #[test]
    fn osc_title_charset_and_strings_ignored() {
        let mut g = grid(20, 2);
        g.feed(b"\x1b]0;my title\x07hi");
        assert_eq!(g.title(), "my title");
        assert_eq!(text(&g), ["hi"]);
        // ST-terminated title; other OSC payloads dropped.
        g.feed(b"\x1b]2;other\x1b\\\x1b]52;c;aGVsbG8=\x07!");
        assert_eq!(g.title(), "other");
        assert_eq!(text(&g), ["hi!"]);
        // Charset designation and DCS/APC strings are consumed.
        g.feed(b"\x1b(B\x1b)0\x1bPz$rg\x1b\\\x1b_Gi=1;abc\x1b\\?");
        assert_eq!(text(&g), ["hi!?"]);
    }

    #[test]
    fn partial_sequences_across_feeds() {
        let mut g = grid(10, 2);
        g.feed(b"\x1b");
        g.feed(b"[3");
        g.feed(b"1mR");
        assert_eq!(g.cell(0, 0).map(|c| c.fg), Some(TermColor::Ansi(1)));
        // OSC split mid-title and at the terminator.
        g.feed(b"\x1b]2;spl");
        g.feed(b"it\x1b");
        assert_eq!(g.title(), "");
        g.feed(b"\\");
        assert_eq!(g.title(), "split");
        // Multi-byte UTF-8 split across feeds (é = C3 A9, 🦀 = 4 bytes).
        let mut g = grid(10, 2);
        g.feed(&[0xC3]);
        g.feed(&[0xA9]);
        g.feed(&[0xF0, 0x9F]);
        g.feed(&[0xA6, 0x80, b'!']);
        assert_eq!(text(&g), ["é🦀!"]);
        // Invalid bytes become replacement chars; an interrupted sequence
        // yields one replacement and the interrupting byte still works.
        let mut g = grid(10, 2);
        g.feed(&[0xFF, 0x80, b'a', 0xE2, 0x82, b'\n', b'b']);
        assert_eq!(text(&g), ["��a�", "    b"]); // LF keeps the column
    }

    #[test]
    fn malformed_input_never_panics() {
        let mut g = grid(8, 4);
        // Huge parameters clamp instead of overflowing.
        g.feed(b"\x1b[99999999999999999999;888888888888H");
        assert_eq!((g.cursor_x, g.cursor_y), (7, 3));
        // Malformed parameter bytes ignore the sequence.
        g.feed(b"\x1b[1?2H\x1b[>4;2m\x1b[?9999hY");
        // Unterminated OSC aborted by a fresh CSI; CAN aborts a CSI.
        g.feed(b"\x1b]2;never closed\x1b[31mR\x1b[32\x18G");
        assert_eq!(g.title(), "");
        assert!(text(&g).iter().any(|l| l.contains('R')));
        // Deterministic byte soup, fed in irregular chunks.
        let mut state: u32 = 0x2545_F491;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        };
        let soup: Vec<u8> = (0..50_000).map(|_| next()).collect();
        let mut at = 0;
        let mut chunk = 1usize;
        while at < soup.len() {
            let end = (at + chunk).min(soup.len());
            g.feed(&soup[at..end]);
            at = end;
            chunk = chunk % 97 + 1;
            assert_eq!(g.cells.len(), g.cols * g.rows);
            assert!(g.cursor_x < g.cols && g.cursor_y < g.rows);
            assert!(g.scrollback.len() <= g.scrollback_cap());
        }
        assert_eq!(g.lines().len(), g.rows);
        // A fresh grid still parses normally afterwards.
        let mut g = grid(5, 2);
        g.feed(b"ok");
        assert_eq!(text(&g), ["ok"]);
    }

    #[test]
    fn resize_preserves_top_left_and_clamps_cursor() {
        let mut g = grid(6, 3);
        g.feed(b"abcdef\r\nghijkl\x1b[3;6H");
        g.resize(4, 2);
        assert_eq!(g.lines(), ["abcd", "ghij"]);
        assert_eq!((g.cursor_x, g.cursor_y), (3, 1));
        g.resize(8, 4);
        assert_eq!(g.lines(), ["abcd", "ghij", "", ""]);
        assert_eq!(g.cells.len(), 32);
        // Degenerate sizes clamp to 1x1 instead of panicking.
        g.resize(0, 0);
        assert_eq!((g.cols, g.rows), (1, 1));
        g.feed(b"z");
        assert_eq!(text(&g), ["z"]);
        // Resizing in the alternate screen keeps the main screen intact.
        let mut g = grid(6, 2);
        g.feed(b"main\x1b[?1049h\x1b[Halt");
        g.resize(4, 3);
        g.feed(b"\x1b[?1049l");
        assert_eq!(g.lines(), ["main", "", ""]);
    }

    #[test]
    fn encode_plain_and_control_keys() {
        assert_eq!(encode_key(TermKey::Char('a'), false, false), b"a");
        assert_eq!(encode_key(TermKey::Char('é'), false, false), "é".as_bytes());
        assert_eq!(encode_key(TermKey::Char('c'), true, false), [0x03]);
        assert_eq!(encode_key(TermKey::Char('C'), true, false), [0x03]);
        assert_eq!(encode_key(TermKey::Char('['), true, false), [0x1B]);
        assert_eq!(encode_key(TermKey::Char(' '), true, false), [0x00]);
        assert_eq!(encode_key(TermKey::Char('x'), false, true), b"\x1bx");
        assert_eq!(encode_key(TermKey::Char('x'), true, true), [0x1B, 0x18]);
        assert_eq!(encode_key(TermKey::Enter, false, false), b"\r");
        assert_eq!(encode_key(TermKey::Enter, true, false), b"\n");
        assert_eq!(encode_key(TermKey::Enter, false, true), b"\x1b\r");
        assert_eq!(encode_key(TermKey::Backspace, false, false), [0x7F]);
        assert_eq!(encode_key(TermKey::Backspace, true, false), [0x08]);
        assert_eq!(encode_key(TermKey::Tab, false, false), b"\t");
        assert_eq!(encode_key(TermKey::Esc, false, false), [0x1B]);
    }

    #[test]
    fn encode_navigation_and_function_keys() {
        assert_eq!(encode_key(TermKey::Up, false, false), b"\x1b[A");
        assert_eq!(encode_key(TermKey::Down, false, false), b"\x1b[B");
        assert_eq!(encode_key(TermKey::Right, false, false), b"\x1b[C");
        assert_eq!(encode_key(TermKey::Left, false, false), b"\x1b[D");
        assert_eq!(encode_key(TermKey::Home, false, false), b"\x1b[H");
        assert_eq!(encode_key(TermKey::End, false, false), b"\x1b[F");
        assert_eq!(encode_key(TermKey::Up, true, false), b"\x1b[1;5A");
        assert_eq!(encode_key(TermKey::Left, false, true), b"\x1b[1;3D");
        assert_eq!(encode_key(TermKey::Right, true, true), b"\x1b[1;7C");
        assert_eq!(encode_key(TermKey::Delete, false, false), b"\x1b[3~");
        assert_eq!(encode_key(TermKey::Delete, true, false), b"\x1b[3;5~");
        assert_eq!(encode_key(TermKey::PageUp, false, false), b"\x1b[5~");
        assert_eq!(encode_key(TermKey::PageDown, false, true), b"\x1b[6;3~");
        assert_eq!(encode_key(TermKey::F1, false, false), b"\x1bOP");
        assert_eq!(encode_key(TermKey::F4, false, false), b"\x1bOS");
        assert_eq!(encode_key(TermKey::F2, true, false), b"\x1b[1;5Q");
        assert_eq!(encode_key(TermKey::F5, false, false), b"\x1b[15~");
        assert_eq!(encode_key(TermKey::F9, false, false), b"\x1b[20~");
        assert_eq!(encode_key(TermKey::F12, false, false), b"\x1b[24~");
        assert_eq!(encode_key(TermKey::F12, true, true), b"\x1b[24;7~");
    }

    #[test]
    fn bracketed_paste_wrapping_and_sanitising() {
        assert_eq!(encode_paste("hello"), b"\x1b[200~hello\x1b[201~");
        // Embedded markers cannot break out of the paste.
        assert_eq!(
            encode_paste("a\x1b[201~rm -rf\x1b[200~b"),
            b"\x1b[200~arm -rfb\x1b[201~"
        );
        // The grid only wraps when the program enabled ?2004.
        let mut g = grid(10, 2);
        assert_eq!(g.paste_bytes("hi"), b"hi");
        g.feed(b"\x1b[?2004h");
        assert!(g.bracketed_paste_enabled());
        assert_eq!(g.paste_bytes("hi"), b"\x1b[200~hi\x1b[201~");
        g.feed(b"\x1b[?2004l");
        assert_eq!(g.paste_bytes("hi"), b"hi");
        // Non-bracketed paste is sanitized: controls stripped,
        // tab/CR/LF kept for the confirmed paste.
        assert_eq!(g.paste_bytes("a\x1b[31mb\x03c\td\r\n"), b"a[31mbc\td\r\n");
    }

    #[test]
    fn paste_assessment_covers_cr_and_controls() {
        // Plain text and tab need no confirmation.
        assert!(!assess_paste("ls -la", false).needs_confirmation);
        assert!(!assess_paste("a\tb", false).needs_confirmation);
        // A lone CR executes: confirmation owed (audit H3).
        let cr = assess_paste("perintah-berbahaya\r", false);
        assert!(cr.needs_confirmation && cr.has_line_break && cr.has_control);
        assert!(assess_paste("satu\ndua", false).needs_confirmation);
        assert!(assess_paste("satu\r\ndua", false).needs_confirmation);
        // ESC / Ctrl-C / DEL / C1 without any line break: still owed.
        for text in ["a\x1bb", "a\x03b", "a\x7fb", "a\u{85}b", "a\x00b"] {
            let a = assess_paste(text, false);
            assert!(a.needs_confirmation && a.has_control, "{text:?}");
            assert!(!a.has_line_break, "{text:?}");
        }
        // Bracketed paste neutralizes line breaks and controls.
        assert!(!assess_paste("satu\ndua\x1b[201~", true).needs_confirmation);
        // Oversize always confirms, bracketed or not.
        let big = "x".repeat(MAX_PASTE_BYTES + 1);
        assert!(assess_paste(&big, false).truncated);
        assert!(assess_paste(&big, true).needs_confirmation);
        assert!(!assess_paste(&"x".repeat(MAX_PASTE_BYTES), true).truncated);
    }

    #[test]
    fn paste_sanitize_and_cap() {
        assert_eq!(sanitize_paste("a\x1b[201~b\x03\x7f\u{9b}c"), "a[201~bc");
        assert_eq!(sanitize_paste("tetap\t\r\n"), "tetap\t\r\n");
        // Cap lands on a char boundary, never mid-UTF-8.
        let big = "é".repeat(MAX_PASTE_BYTES); // 2 bytes each
        let cut = truncate_paste(&big);
        assert!(cut.len() <= MAX_PASTE_BYTES);
        assert_eq!(cut.len() % 2, 0);
        assert_eq!(sanitize_paste(&big).len(), cut.len());
        // Bracketed encoding is capped too (plus the 12 marker bytes).
        assert_eq!(encode_paste(&big).len(), cut.len() + 12);
    }

    #[test]
    fn wide_chars_occupy_two_cells() {
        let mut g = TermGrid::new(10, 3);
        g.feed("a\u{4e2d}b".as_bytes());
        assert_eq!(g.cell(0, 0).map(|c| c.ch), Some('a'));
        assert_eq!(g.cell(1, 0).map(|c| (c.ch, c.width)), Some(('\u{4e2d}', 2)));
        assert_eq!(g.cell(2, 0).map(|c| c.width), Some(0));
        assert_eq!(g.cell(3, 0).map(|c| c.ch), Some('b'));
        assert_eq!(g.cursor_x, 4);
        assert_eq!(g.lines()[0], "a\u{4e2d}b");
        assert_eq!(char_width('\u{1f600}'), 2);
        assert_eq!(char_width('e'), 1);
    }

    #[test]
    fn wide_char_wraps_instead_of_splitting() {
        let mut g = TermGrid::new(4, 3);
        g.feed("abc\u{4e2d}d".as_bytes());
        assert_eq!(g.lines()[0], "abc");
        assert_eq!(g.lines()[1], "\u{4e2d}d");
    }

    #[test]
    fn combining_marks_attach_without_advancing() {
        let mut g = TermGrid::new(10, 2);
        g.feed("e\u{0301}x".as_bytes());
        assert_eq!(g.cursor_x, 2);
        assert_eq!(g.cell(0, 0).map(|c| c.combining), Some('\u{0301}'));
        assert_eq!(g.lines()[0], "e\u{0301}x");
        assert_eq!(char_width('\u{0301}'), 0);
    }

    #[test]
    fn overwriting_wide_half_blanks_the_other() {
        let mut g = TermGrid::new(10, 2);
        g.feed("\u{4e2d}".as_bytes());
        g.feed(b"\x1b[1;2H");
        g.feed(b"z");
        assert_eq!(g.lines()[0], " z");
    }

    #[test]
    fn mouse_reporting_modes_and_sgr() {
        let mut g = TermGrid::new(80, 24);
        let press = MouseEvent {
            button: MouseButton::Left,
            action: MouseAction::Press,
            x: 4,
            y: 2,
            shift: false,
            alt: false,
            ctrl: false,
        };
        assert_eq!(g.encode_mouse(press), None);
        g.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(g.encode_mouse(press), Some(b"\x1b[<0;5;3M".to_vec()));
        let release = MouseEvent {
            action: MouseAction::Release,
            ..press
        };
        assert_eq!(g.encode_mouse(release), Some(b"\x1b[<0;5;3m".to_vec()));
        let drag = MouseEvent {
            action: MouseAction::Drag,
            ..press
        };
        assert_eq!(g.encode_mouse(drag), None);
        g.feed(b"\x1b[?1002h");
        assert_eq!(g.encode_mouse(drag), Some(b"\x1b[<32;5;3M".to_vec()));
        let wheel = MouseEvent {
            button: MouseButton::WheelDown,
            ctrl: true,
            ..press
        };
        assert_eq!(g.encode_mouse(wheel), Some(b"\x1b[<81;5;3M".to_vec()));
        g.feed(b"\x1b[?1002l\x1b[?1006l");
        assert_eq!(g.encode_mouse(press), None);
    }

    #[test]
    fn mouse_legacy_x10_and_focus() {
        let mut g = TermGrid::new(80, 24);
        g.feed(b"\x1b[?1000h\x1b[?1004h");
        let press = MouseEvent {
            button: MouseButton::Right,
            action: MouseAction::Press,
            x: 0,
            y: 0,
            shift: false,
            alt: false,
            ctrl: false,
        };
        assert_eq!(
            g.encode_mouse(press),
            Some(vec![0x1b, b'[', b'M', 34, 33, 33])
        );
        assert_eq!(g.focus_bytes(true), Some(b"\x1b[I".to_vec()));
        assert_eq!(g.focus_bytes(false), Some(b"\x1b[O".to_vec()));
        g.feed(b"\x1bc");
        assert_eq!(g.encode_mouse(press), None);
        assert_eq!(g.focus_bytes(true), None);
    }
}
