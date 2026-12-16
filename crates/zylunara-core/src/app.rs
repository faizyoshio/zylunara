//! Built-in application registry (Phase 7).
//!
//! Zylunara's own apps ship in one binary and are selected by a single
//! argument (`zylunara catatan`, `zylunara kalkulator`, ...). This module
//! is the single source of truth for those apps: stable id, command-line
//! token, placeholder tile glyph/color, and the single-instance names the
//! platform layer uses. It also owns argument parsing and each app's menu
//! model, so the shell, Dock, search, and the apps themselves never drift
//! apart on names or action ids.
//!
//! Like the rest of core this is plain data and pure functions: no Win32,
//! no process spawning. The platform layer creates the mutex/pipe, draws
//! the menu, and dispatches the chosen action id back to the app.

use crate::i18n::{self, Locale};
use crate::menu::{Menu, MenuItem};
use crate::theme::Color;
use std::borrow::Cow;

/// One built-in app. All fields are `'static` so the registry can be a
/// plain `const` table shared by every consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinApp {
    /// Stable identifier, never a display string. Doubles as the i18n
    /// key for the app's label (`app.settings`, ...), the same
    /// convention `crate::launch::LaunchTarget` uses.
    pub id: &'static str,
    /// Canonical command-line token selecting this app, Indonesian-first
    /// like the rest of the project (`pengaturan`, `catatan`, ...).
    /// English names and the full id are accepted as aliases by
    /// [`app_by_argv`], but this is the form usage text advertises.
    pub argv: &'static str,
    /// Placeholder tile glyph (initials) until real icons exist.
    pub glyph: &'static str,
    /// Placeholder tile color, original to this project.
    pub tile_color: Color,
    /// Single-instance named mutex. The `Local\` prefix puts it in the
    /// per-session namespace, matching the shell's `Local\ZylunaraShell`
    /// and the file manager's `Local\ZylunaraFiles-{session}`.
    pub mutex_name: &'static str,
    /// Base name for the app's named pipe (a second launch forwards its
    /// request here and exits). Named pipes live in a machine-wide
    /// namespace, so the platform layer must append `-{session_id}`
    /// before creating it, exactly as the existing shell/file-manager
    /// pipes do; this constant alone is not the full pipe path.
    pub pipe_name: &'static str,
}

impl BuiltinApp {
    /// Display label from i18n: the app id IS the i18n key.
    pub fn label(&self, locale: Locale) -> Cow<'static, str> {
        i18n::t(locale, self.id)
    }
}

/// The Phase 7 built-in apps, in display order.
///
/// Note: `app.monitor` has no i18n entry yet, so its label falls back to
/// the key itself until the coordinator adds the translation.
pub const BUILTIN_APPS: &[BuiltinApp] = &[
    BuiltinApp {
        id: "app.settings",
        argv: "pengaturan",
        glyph: "Pe",
        tile_color: Color::rgba(167, 139, 250, 255),
        mutex_name: r"Local\ZylunaraAppSettings",
        pipe_name: r"\\.\pipe\ZylunaraApp-settings",
    },
    BuiltinApp {
        id: "app.notes",
        argv: "catatan",
        glyph: "Ca",
        tile_color: Color::rgba(96, 165, 250, 255),
        mutex_name: r"Local\ZylunaraAppNotes",
        pipe_name: r"\\.\pipe\ZylunaraApp-notes",
    },
    BuiltinApp {
        id: "app.calculator",
        argv: "kalkulator",
        glyph: "Ka",
        tile_color: Color::rgba(52, 199, 123, 255),
        mutex_name: r"Local\ZylunaraAppCalculator",
        pipe_name: r"\\.\pipe\ZylunaraApp-calculator",
    },
    BuiltinApp {
        id: "app.clock",
        argv: "jam",
        glyph: "Ja",
        tile_color: Color::rgba(245, 176, 65, 255),
        mutex_name: r"Local\ZylunaraAppClock",
        pipe_name: r"\\.\pipe\ZylunaraApp-clock",
    },
    BuiltinApp {
        id: "app.terminal",
        argv: "terminal",
        glyph: "Te",
        tile_color: Color::rgba(100, 116, 139, 255),
        mutex_name: r"Local\ZylunaraAppTerminal",
        pipe_name: r"\\.\pipe\ZylunaraApp-terminal",
    },
    BuiltinApp {
        id: "app.monitor",
        argv: "monitor",
        glyph: "Mo",
        tile_color: Color::rgba(45, 212, 191, 255),
        mutex_name: r"Local\ZylunaraAppMonitor",
        pipe_name: r"\\.\pipe\ZylunaraApp-monitor",
    },
];

/// Look an app up by its stable id (`"app.notes"`). Exact match only;
/// use [`app_by_argv`] for anything a human typed.
pub fn app_by_id(id: &str) -> Option<&'static BuiltinApp> {
    BUILTIN_APPS.iter().find(|app| app.id == id)
}

/// Resolve a command-line token to a built-in app.
///
/// Accepts the canonical Indonesian token (`catatan`), the English name
/// (`notes`), and the full stable id (`app.notes`). Matching trims
/// surrounding whitespace and ignores ASCII case, so `Catatan` and
/// ` NOTES ` both work. Anything else is `None`.
pub fn app_by_argv(arg: &str) -> Option<&'static BuiltinApp> {
    let token = arg.trim().to_ascii_lowercase();
    BUILTIN_APPS
        .iter()
        .find(|app| token == app.argv || token == app.id || token == english_name(app))
}

/// The English alias for an app: the id without its `app.` prefix
/// (`app.calculator` -> `calculator`). For `terminal` and `monitor`
/// this equals the canonical token, which is fine.
fn english_name(app: &BuiltinApp) -> &'static str {
    app.id.strip_prefix("app.").unwrap_or(app.id)
}

/// True when `args` is exactly a help request (`--help` or `-h`).
///
/// [`parse_argv`] returns `Ok(None)` for both "no app requested" and
/// "help requested"; callers that need to tell them apart (print usage
/// vs. start the shell) check this first.
pub fn wants_help(args: &[String]) -> bool {
    matches!(args, [only] if only == "--help" || only == "-h")
}

/// Parse the arguments after the program name
/// (`std::env::args().skip(1)` collected into a `Vec`).
///
/// - `[]` -> `Ok(None)`: no app requested; the caller decides what that
///   means (start the shell).
/// - `["--help"]` / `["-h"]` -> `Ok(None)`: help requested. Use
///   [`wants_help`] to distinguish this from the empty case, and
///   [`usage`] for the text to print.
/// - `["catatan"]` (or any alias [`app_by_argv`] accepts) ->
///   `Ok(Some(app))`.
/// - Anything else -> `Err(message)`: an unknown app name, or more
///   than one argument. The message is Indonesian-first and includes
///   the usage text, ready to print to stderr.
pub fn parse_argv(args: &[String]) -> Result<Option<&'static BuiltinApp>, String> {
    match args {
        [] => Ok(None),
        [only] if only == "--help" || only == "-h" => Ok(None),
        [only] => match app_by_argv(only) {
            Some(app) => Ok(Some(app)),
            None => Err(format!(
                "aplikasi bawaan tidak dikenal: {only}\n{}",
                usage(Locale::Id)
            )),
        },
        [_, extra, ..] => Err(format!("argumen berlebih: {extra}\n{}", usage(Locale::Id))),
    }
}

/// Usage text listing every built-in app by its canonical token.
pub fn usage(locale: Locale) -> String {
    let header = match locale {
        Locale::Id => "Penggunaan: zylunara [aplikasi]\nAplikasi bawaan:",
        Locale::En => "Usage: zylunara [app]\nBuilt-in apps:",
    };
    let mut text = String::from(header);
    for app in BUILTIN_APPS {
        text.push_str("\n  ");
        text.push_str(app.argv);
        text.push_str(" — ");
        text.push_str(&app.label(locale));
    }
    text
}

// Stable menu action ids. The platform layer reports the chosen id back
// and the owning app dispatches on these constants, never on labels.

/// About dialog for whichever app's menu it appears in.
pub const ACTION_APP_ABOUT: &str = "app.about";
/// Close the app's window.
pub const ACTION_APP_CLOSE: &str = "app.close";
/// Quit the app entirely.
pub const ACTION_APP_QUIT: &str = "app.quit";

pub const ACTION_SETTINGS_SEARCH: &str = "settings.search";
pub const ACTION_SETTINGS_RESET: &str = "settings.reset";
pub const ACTION_NOTES_NEW: &str = "notes.new";
pub const ACTION_NOTES_OPEN: &str = "notes.open";
pub const ACTION_NOTES_SAVE: &str = "notes.save";
pub const ACTION_CALCULATOR_CLEAR: &str = "calculator.clear";
pub const ACTION_CALCULATOR_COPY_RESULT: &str = "calculator.copy_result";
pub const ACTION_CLOCK_WORLD: &str = "clock.world";
pub const ACTION_CLOCK_STOPWATCH: &str = "clock.stopwatch";
pub const ACTION_CLOCK_TIMER: &str = "clock.timer";
pub const ACTION_TERMINAL_NEW_TAB: &str = "terminal.new_tab";
pub const ACTION_TERMINAL_CLEAR: &str = "terminal.clear";
pub const ACTION_TERMINAL_COPY: &str = "terminal.copy";
pub const ACTION_MONITOR_REFRESH: &str = "monitor.refresh";
pub const ACTION_MONITOR_SORT_CPU: &str = "monitor.sort_cpu";
pub const ACTION_MONITOR_SORT_MEMORY: &str = "monitor.sort_memory";

/// Pick the label for `locale`. App-menu strings that have no i18n key
/// yet live here as an Indonesian/English pair, the same pattern
/// `crate::settings_entries` uses for its titles.
fn text(locale: Locale, id: &'static str, en: &'static str) -> &'static str {
    match locale {
        Locale::Id => id,
        Locale::En => en,
    }
}

/// The app-specific items at the top of an app's menu, before the
/// shared about/close/quit tail.
fn app_specific_items(app: &BuiltinApp, locale: Locale) -> Vec<MenuItem> {
    match app.id {
        "app.settings" => vec![
            MenuItem::action(
                ACTION_SETTINGS_SEARCH,
                text(locale, "Cari Pengaturan", "Search Settings"),
            )
            .with_shortcut("Ctrl+F"),
            MenuItem::action(
                ACTION_SETTINGS_RESET,
                text(locale, "Atur Ulang Pengaturan…", "Reset Settings…"),
            ),
        ],
        "app.notes" => vec![
            MenuItem::action(ACTION_NOTES_NEW, text(locale, "Catatan Baru", "New Note"))
                .with_shortcut("Ctrl+N"),
            MenuItem::action(ACTION_NOTES_OPEN, i18n::t(locale, "menu.file.open"))
                .with_shortcut("Ctrl+O"),
            MenuItem::action(ACTION_NOTES_SAVE, text(locale, "Simpan", "Save"))
                .with_shortcut("Ctrl+S"),
        ],
        "app.calculator" => vec![
            MenuItem::action(ACTION_CALCULATOR_CLEAR, text(locale, "Bersihkan", "Clear"))
                .with_shortcut("Esc"),
            MenuItem::action(
                ACTION_CALCULATOR_COPY_RESULT,
                text(locale, "Salin Hasil", "Copy Result"),
            )
            .with_shortcut("Ctrl+Shift+C"),
        ],
        "app.clock" => vec![
            MenuItem::action(ACTION_CLOCK_WORLD, text(locale, "Jam Dunia", "World Clock")),
            MenuItem::action(ACTION_CLOCK_STOPWATCH, "Stopwatch"),
            MenuItem::action(ACTION_CLOCK_TIMER, text(locale, "Pengatur Waktu", "Timer")),
        ],
        "app.terminal" => vec![
            MenuItem::action(ACTION_TERMINAL_NEW_TAB, text(locale, "Tab Baru", "New Tab"))
                .with_shortcut("Ctrl+Shift+T"),
            MenuItem::action(ACTION_TERMINAL_CLEAR, text(locale, "Bersihkan", "Clear"))
                .with_shortcut("Ctrl+L"),
            MenuItem::action(ACTION_TERMINAL_COPY, i18n::t(locale, "menu.edit.copy"))
                .with_shortcut("Ctrl+Shift+C"),
        ],
        "app.monitor" => vec![
            MenuItem::action(
                ACTION_MONITOR_REFRESH,
                text(locale, "Muat Ulang", "Refresh"),
            )
            .with_shortcut("F5"),
            MenuItem::action(
                ACTION_MONITOR_SORT_CPU,
                text(locale, "Urutkan menurut CPU", "Sort by CPU"),
            ),
            MenuItem::action(
                ACTION_MONITOR_SORT_MEMORY,
                text(locale, "Urutkan menurut Memori", "Sort by Memory"),
            ),
        ],
        // An app added to the registry without menu items yet still
        // gets the shared tail below instead of an empty menu.
        _ => Vec::new(),
    }
}

/// Build an app's own menu: app-specific actions, then the shared
/// about/close/quit tail. This is the first menu of the menu bar by
/// the convention in `crate::menu`; the shell owns the rest.
pub fn app_menu(app: &BuiltinApp, locale: Locale) -> Menu {
    let label = app.label(locale);
    let about = match locale {
        Locale::Id => format!("Tentang {label}"),
        Locale::En => format!("About {label}"),
    };
    let quit = match locale {
        Locale::Id => format!("Keluar dari {label}"),
        Locale::En => format!("Quit {label}"),
    };

    let mut items = app_specific_items(app, locale);
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::action(ACTION_APP_ABOUT, about));
    items.push(MenuItem::separator());
    items.push(
        MenuItem::action(
            ACTION_APP_CLOSE,
            text(locale, "Tutup Jendela", "Close Window"),
        )
        .with_shortcut("Ctrl+W"),
    );
    items.push(MenuItem::action(ACTION_APP_QUIT, quit).with_shortcut("Ctrl+Q"));

    Menu::new(label.into_owned(), items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_is_unique_and_complete() {
        assert_eq!(BUILTIN_APPS.len(), 6);
        let mut ids = HashSet::new();
        let mut argvs = HashSet::new();
        let mut mutexes = HashSet::new();
        let mut pipes = HashSet::new();
        for app in BUILTIN_APPS {
            assert!(ids.insert(app.id), "duplicate id {}", app.id);
            assert!(argvs.insert(app.argv), "duplicate argv {}", app.argv);
            assert!(
                mutexes.insert(app.mutex_name),
                "duplicate mutex {}",
                app.mutex_name
            );
            assert!(
                pipes.insert(app.pipe_name),
                "duplicate pipe {}",
                app.pipe_name
            );
            assert!(!app.glyph.is_empty());
            assert!(app.id.starts_with("app."));
            assert!(app.mutex_name.starts_with(r"Local\ZylunaraApp"));
            assert!(app.pipe_name.starts_with(r"\\.\pipe\ZylunaraApp-"));
            // Every app must round-trip through both lookups.
            assert_eq!(app_by_id(app.id), Some(app));
            assert_eq!(app_by_argv(app.argv), Some(app));
        }
    }

    #[test]
    fn labels_follow_locale() {
        let settings = app_by_id("app.settings").expect("settings registered");
        assert_eq!(settings.label(Locale::Id), "Pengaturan");
        assert_eq!(settings.label(Locale::En), "Settings");
        // app.monitor has no i18n entry yet; its label must at least
        // never be blank (it falls back to the key until one is added).
        for app in BUILTIN_APPS {
            assert!(!app.label(Locale::Id).is_empty());
            assert!(!app.label(Locale::En).is_empty());
        }
    }

    #[test]
    fn argv_accepts_indonesian_english_and_id() {
        let cases: &[(&str, &str)] = &[
            ("pengaturan", "app.settings"),
            ("settings", "app.settings"),
            ("app.settings", "app.settings"),
            ("catatan", "app.notes"),
            ("notes", "app.notes"),
            ("app.notes", "app.notes"),
            ("kalkulator", "app.calculator"),
            ("calculator", "app.calculator"),
            ("app.calculator", "app.calculator"),
            ("jam", "app.clock"),
            ("clock", "app.clock"),
            ("app.clock", "app.clock"),
            ("terminal", "app.terminal"),
            ("app.terminal", "app.terminal"),
            ("monitor", "app.monitor"),
            ("app.monitor", "app.monitor"),
            // Human typing: case and stray whitespace are forgiven.
            ("Catatan", "app.notes"),
            (" NOTES ", "app.notes"),
            ("Jam", "app.clock"),
        ];
        for (token, id) in cases {
            assert_eq!(
                app_by_argv(token).map(|app| app.id),
                Some(*id),
                "token {token:?}"
            );
        }
        for token in ["", "berkas", "files", "app.files", "pengaturan2", "--help"] {
            assert_eq!(app_by_argv(token), None, "token {token:?}");
        }
    }

    fn args(tokens: &[&str]) -> Vec<String> {
        tokens.iter().map(|token| token.to_string()).collect()
    }

    #[test]
    fn parse_argv_table() {
        // No app requested and help requested both parse to Ok(None);
        // wants_help tells them apart.
        assert_eq!(parse_argv(&args(&[])), Ok(None));
        assert!(!wants_help(&args(&[])));
        for help in ["--help", "-h"] {
            assert_eq!(parse_argv(&args(&[help])), Ok(None));
            assert!(wants_help(&args(&[help])));
        }
        assert!(!wants_help(&args(&["catatan"])));
        assert!(!wants_help(&args(&["catatan", "--help"])));

        assert_eq!(
            parse_argv(&args(&["catatan"])).map(|app| app.map(|a| a.id)),
            Ok(Some("app.notes"))
        );
        assert_eq!(
            parse_argv(&args(&["monitor"])).map(|app| app.map(|a| a.id)),
            Ok(Some("app.monitor"))
        );

        // Unknown app and extra arguments are errors that carry usage.
        let unknown = parse_argv(&args(&["berkas"])).expect_err("unknown app");
        assert!(unknown.contains("berkas"), "{unknown}");
        assert!(unknown.contains("pengaturan"), "{unknown}");
        let extra = parse_argv(&args(&["catatan", "jam"])).expect_err("extra arg");
        assert!(extra.contains("jam"), "{extra}");
        assert!(parse_argv(&args(&["catatan", "--help"])).is_err());
    }

    #[test]
    fn usage_lists_every_app() {
        for locale in [Locale::Id, Locale::En] {
            let text = usage(locale);
            for app in BUILTIN_APPS {
                assert!(text.contains(app.argv), "{text}");
            }
        }
    }

    #[test]
    fn menu_ids_unique_per_app_with_shared_tail() {
        for app in BUILTIN_APPS {
            for locale in [Locale::Id, Locale::En] {
                let menu = app_menu(app, locale);
                assert_eq!(menu.title, app.label(locale));
                let mut seen = HashSet::new();
                for item in &menu.items {
                    if item.is_separator() {
                        continue;
                    }
                    assert!(
                        seen.insert(item.id.clone()),
                        "duplicate action {} in {} menu",
                        item.id,
                        app.id
                    );
                    assert!(!item.label.is_empty(), "blank label for {}", item.id);
                    assert!(item.enabled, "{} should be enabled", item.id);
                }
                // Shared tail is always present and reachable.
                for id in [ACTION_APP_ABOUT, ACTION_APP_CLOSE, ACTION_APP_QUIT] {
                    assert!(menu.find(id).is_some(), "{id} missing for {}", app.id);
                }
                // At least one app-specific action besides the tail.
                assert!(
                    menu.enabled_actions().len() > 3,
                    "{} menu has no app-specific items",
                    app.id
                );
            }
        }
    }

    #[test]
    fn menu_labels_follow_locale() {
        let notes = app_by_id("app.notes").expect("notes registered");
        let id_menu = app_menu(notes, Locale::Id);
        assert_eq!(
            id_menu
                .find(ACTION_NOTES_NEW)
                .map(|item| item.label.as_str()),
            Some("Catatan Baru")
        );
        assert_eq!(
            id_menu
                .find(ACTION_APP_ABOUT)
                .map(|item| item.label.as_str()),
            Some("Tentang Catatan")
        );
        let en_menu = app_menu(notes, Locale::En);
        assert_eq!(
            en_menu
                .find(ACTION_NOTES_NEW)
                .map(|item| item.label.as_str()),
            Some("New Note")
        );
        assert_eq!(
            en_menu
                .find(ACTION_APP_QUIT)
                .map(|item| item.label.as_str()),
            Some("Quit Notes")
        );
    }
}
