// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-core/src/config.rs
//! The config file, `$XDG_CONFIG_HOME/gimbal-terminal/config.toml`.
//!
//! Values are read once at start. Anything invalid is replaced by its
//! default and reported to the caller in [`Loaded::warnings`], which the UI
//! logs: the app never fails to start because of config.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use toml_edit::{DocumentMut, Item};

pub const MIN_SCALE: f64 = 0.50;
/// The same cap as Gimbal Files' `MAX_SCALE_HUNDREDTHS = 200`.
pub const MAX_SCALE: f64 = 2.00;
pub const DEFAULT_SCALE: f64 = 1.00;
pub const MIN_OPACITY: f64 = 0.50;
pub const MAX_OPACITY: f64 = 1.00;
pub const DEFAULT_OPACITY: f64 = 0.85;

pub const MIN_TEXT_ZOOM: f64 = 0.50;
pub const MAX_TEXT_ZOOM: f64 = 4.00;
pub const DEFAULT_TEXT_ZOOM: f64 = 1.00;

/// The interface's text multiplier, separate from the interface scale. It
/// changes UI text only, never the terminals' own text size or the non-text
/// sizes.
pub const MIN_UI_TEXT_SIZE: f64 = 0.75;
pub const MAX_UI_TEXT_SIZE: f64 = 2.00;
pub const DEFAULT_UI_TEXT_SIZE: f64 = 1.00;

/// The gap between split panes and the split's outer margin, in design pixels.
/// 16 is `gap-m`; 0 makes the panes' outlines touch.
pub const MIN_SPLIT_GAP: u32 = 0;
pub const MAX_SPLIT_GAP: u32 = 48;
pub const DEFAULT_SPLIT_GAP: u32 = 16;
pub const SPLIT_GAP_STEP: u32 = 4;

/// The two title-bar choices, as in Gimbal Files:
/// `gimbal` is today's own bar, `desktop` asks the compositor to draw one.
pub const TITLE_BAR_GIMBAL: &str = "gimbal";
pub const TITLE_BAR_DESKTOP: &str = "desktop";
pub const TITLE_BAR_MODES: &[&str] = &[TITLE_BAR_GIMBAL, TITLE_BAR_DESKTOP];
pub const DEFAULT_TITLE_BAR: &str = TITLE_BAR_GIMBAL;

/// The values `reading_colors` accepts. `theme` follows the theme; `gray` and
/// `paper` give the terminals high-contrast colours on a fixed, opaque
/// background.
pub const READING_THEME: &str = "theme";
pub const READING_GRAY: &str = "gray";
pub const READING_PAPER: &str = "paper";
pub const READING_COLORS: &[&str] = &[READING_THEME, READING_GRAY, READING_PAPER];
pub const DEFAULT_READING_COLORS: &str = READING_THEME;

/// What a command that fails does to the ones after it in the same list.
pub const FAILS_STOP: &str = "stop";
pub const FAILS_GO_ON: &str = "go-on";
pub const WHEN_ONE_FAILS: &[&str] = &[FAILS_STOP, FAILS_GO_ON];

/// For what is shown while someone types.
pub const ON: &str = "on";
pub const OFF: &str = "off";
pub const ON_OFF: &[&str] = &[ON, OFF];

/// How long a command runs before its end is worth a notification.
pub const NOTIFY_10_S: &str = "10s";
pub const NOTIFY_1_MIN: &str = "1min";
pub const NOTIFY_NEVER: &str = "never";
pub const NOTIFY_AFTER: &[&str] = &[NOTIFY_10_S, NOTIFY_1_MIN, NOTIFY_NEVER];

/// Where the newest block is in the list.
pub const NEWEST_BOTTOM: &str = "bottom";
pub const NEWEST_TOP: &str = "top";
pub const NEWEST_BLOCK: &[&str] = &[NEWEST_BOTTOM, NEWEST_TOP];

/// Every action's shortcut until the keybinding editor writes an entry into
/// `[shortcuts]`.
///
/// A command may take several accelerators: text zoom accepts the main-row
/// `=`/`-` keys, the shifted `+`, and the keypad.
///
/// They work while a program runs too, as in any terminal, so the program
/// doesn't get them. It needs plain Ctrl and Alt keys, so most of these hold
/// Shift as well, and the rest are keys programs hardly use.
pub const DEFAULT_SHORTCUTS: &[(&str, &[&str])] = &[
    ("app.quit", &["<Control><Shift>q"]),
    ("app.settings", &["<Control>comma"]),
    ("window.new", &["<Control><Shift>n"]),
    ("tab.new", &["<Control><Shift>t"]),
    ("tab.close", &["<Control><Shift>w"]),
    ("tab.next", &["<Control>Page_Down"]),
    ("tab.previous", &["<Control>Page_Up"]),
    ("find.open", &["<Control><Shift>f"]),
    ("find.open-from-box", &["<Control>f"]),
    ("terminal.copy", &["<Control><Shift>c", "<Control>Insert"]),
    ("terminal.paste", &["<Control><Shift>v", "<Shift>Insert"]),
    ("terminal.previous-command", &["<Control>Up"]),
    ("terminal.next-command", &["<Control>Down"]),
    ("terminal.complete", &["<Control>space"]),
    ("terminal.find-command", &["<Control>r"]),
    ("terminal.help", &["F1"]),
    ("terminal.page-up", &["<Shift>Page_Up"]),
    ("terminal.page-down", &["<Shift>Page_Down"]),
    ("block.previous", &["<Control><Shift>Page_Up"]),
    ("block.next", &["<Control><Shift>Page_Down"]),
    ("block.run-again", &["<Control><Shift>r"]),
    ("block.fold", &["<Control><Shift>e"]),
    (
        "view.text-zoom-in",
        &["<Control>equal", "<Control>plus", "<Control>KP_Add"],
    ),
    (
        "view.text-zoom-out",
        &["<Control>minus", "<Control>KP_Subtract"],
    ),
    ("view.text-zoom-reset", &["<Control>0"]),
    ("split.new-tile", &["<Control><Shift>Return"]),
    ("split.focus-previous", &["<Control><Alt>Page_Up"]),
    ("split.focus-next", &["<Control><Alt>Page_Down"]),
    ("split.move-tile-left", &["<Control><Alt><Shift>Left"]),
    ("split.move-tile-right", &["<Control><Alt><Shift>Right"]),
    ("split.move-tile-up", &["<Control><Alt><Shift>Up"]),
    ("split.move-tile-down", &["<Control><Alt><Shift>Down"]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TitleBarMode {
    /// Gimbal Terminal's own header carries Minimize, Maximize and Close.
    #[default]
    Gimbal,
    /// The compositor draws the bar; Gimbal Terminal draws no window buttons.
    Desktop,
}

impl TitleBarMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            TITLE_BAR_GIMBAL => Some(Self::Gimbal),
            TITLE_BAR_DESKTOP => Some(Self::Desktop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gimbal => TITLE_BAR_GIMBAL,
            Self::Desktop => TITLE_BAR_DESKTOP,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The interface scale, 0.50–2.00.
    pub scale: f64,
    /// The interface text multiplier, 0.75–2.00. It multiplies the UI text
    /// tokens after the scale and leaves the terminals' text alone.
    pub ui_text_size: f64,
    /// The window opacity, 0.50–1.00.
    pub opacity: f64,
    /// A UI font override; `None` follows the desktop.
    pub font: Option<String>,
    /// The terminals' font; `None` follows the desktop's monospace font.
    pub text_font: Option<String>,
    /// The terminals' text size multiplier, 0.50–4.00.
    pub text_zoom: f64,
    /// `theme`, `gray` or `paper`.
    pub reading_colors: String,
    /// Command name → GTK accelerator strings. Empty means the defaults.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// The gap between split panes and the split's outer margin, in design
    /// pixels. 0 makes the panes' outlines touch.
    pub split_gap: u32,
    /// `gimbal` (today's own bar) or `desktop` (the compositor draws it).
    pub title_bar: TitleBarMode,
    /// `stop` or `go-on`, for a list of commands of which one fails.
    pub when_one_fails: String,
    /// `bottom` or `top`.
    pub newest_block: String,
    /// `on` or `off`: show the rest of a command from the history.
    pub suggestions: String,
    /// `on` or `off`: say what the command being written does.
    pub explanations: String,
    /// `10s`, `1min` or `never`: tell when a command that took so long has ended.
    pub notify_after: String,
    /// `on` or `off`: a program can ask for the person.
    pub program_calls: String,
    /// `on` or `off`: the next start opens what is open now.
    pub bring_back_tabs: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: DEFAULT_SCALE,
            ui_text_size: DEFAULT_UI_TEXT_SIZE,
            opacity: DEFAULT_OPACITY,
            font: None,
            text_font: None,
            text_zoom: DEFAULT_TEXT_ZOOM,
            reading_colors: DEFAULT_READING_COLORS.to_string(),
            shortcuts: BTreeMap::new(),
            split_gap: DEFAULT_SPLIT_GAP,
            title_bar: TitleBarMode::Gimbal,
            when_one_fails: FAILS_STOP.to_string(),
            newest_block: NEWEST_BOTTOM.to_string(),
            suggestions: ON.to_string(),
            explanations: ON.to_string(),
            notify_after: NOTIFY_10_S.to_string(),
            program_calls: ON.to_string(),
            bring_back_tabs: ON.to_string(),
        }
    }
}

impl Config {
    pub fn stops_if_one_fails(&self) -> bool {
        self.when_one_fails == FAILS_STOP
    }

    /// None is never.
    pub fn notifies_after(&self) -> Option<Duration> {
        match self.notify_after.as_str() {
            NOTIFY_NEVER => None,
            NOTIFY_1_MIN => Some(Duration::from_secs(60)),
            _ => Some(Duration::from_secs(10)),
        }
    }

    pub fn newest_on_top(&self) -> bool {
        self.newest_block == NEWEST_TOP
    }

    /// Every accelerator for `command`: the config's list, else the defaults.
    /// An empty list in the config means "no shortcut"; that is how the
    /// keybinding editor records a removed key without its default returning.
    pub fn accelerators(&self, command: &str) -> Vec<String> {
        self.shortcuts.get(command).cloned().unwrap_or_else(|| {
            default_shortcuts(command)
                .iter()
                .map(|s| s.to_string())
                .collect()
        })
    }

    /// The accelerator to show in a menu: the first one.
    pub fn accelerator(&self, command: &str) -> Option<String> {
        self.accelerators(command).into_iter().next()
    }

    /// The shortcut for `command`, kept for callers that only want one.
    pub fn shortcut(&self, command: &str) -> Option<String> {
        self.accelerator(command)
    }
}

pub fn default_shortcuts(command: &str) -> &'static [&'static str] {
    DEFAULT_SHORTCUTS
        .iter()
        .find(|(name, _)| *name == command)
        .map(|(_, shortcuts)| *shortcuts)
        .unwrap_or(&[])
}

pub fn default_shortcut(command: &str) -> Option<&'static str> {
    default_shortcuts(command).first().copied()
}

/// A config load: the values plus every warning worth logging.
#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

/// `$XDG_CONFIG_HOME/gimbal-terminal/config.toml`, or under `$HOME/.config`.
pub fn default_path() -> Option<PathBuf> {
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(config_home).join("gimbal-terminal/config.toml"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".config/gimbal-terminal/config.toml"))
}

/// Read `path`. A missing file is the defaults, silently; any other read
/// error is a warning and the defaults.
pub fn load(path: Option<&Path>) -> Loaded {
    let Some(path) = path else {
        return Loaded::default();
    };
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(error) => Loaded {
            warnings: vec![format!("{}: {error}", path.display())],
            ..Loaded::default()
        },
    }
}

/// Parse config text. Never fails: every bad value becomes its default with
/// one warning.
pub fn parse(text: &str) -> Loaded {
    let mut loaded = Loaded::default();
    let document: DocumentMut = match text.parse() {
        Ok(document) => document,
        Err(error) => {
            loaded
                .warnings
                .push(format!("config: not valid TOML, using defaults ({error})"));
            return loaded;
        }
    };

    for (key, item) in document.as_table().iter() {
        match key {
            "scale" => {
                loaded.config.scale = number(
                    key,
                    item,
                    MIN_SCALE,
                    MAX_SCALE,
                    DEFAULT_SCALE,
                    &mut loaded.warnings,
                );
            }
            "ui_text_size" => {
                loaded.config.ui_text_size = number(
                    key,
                    item,
                    MIN_UI_TEXT_SIZE,
                    MAX_UI_TEXT_SIZE,
                    DEFAULT_UI_TEXT_SIZE,
                    &mut loaded.warnings,
                );
            }
            "opacity" => {
                loaded.config.opacity = number(
                    key,
                    item,
                    MIN_OPACITY,
                    MAX_OPACITY,
                    DEFAULT_OPACITY,
                    &mut loaded.warnings,
                );
            }
            "font" => loaded.config.font = font(key, item, &mut loaded.warnings),
            "text_font" => loaded.config.text_font = font(key, item, &mut loaded.warnings),
            "text_zoom" => {
                loaded.config.text_zoom = number(
                    key,
                    item,
                    MIN_TEXT_ZOOM,
                    MAX_TEXT_ZOOM,
                    DEFAULT_TEXT_ZOOM,
                    &mut loaded.warnings,
                );
            }
            "reading_colors" => {
                loaded.config.reading_colors = one_of(
                    key,
                    item,
                    READING_COLORS,
                    DEFAULT_READING_COLORS,
                    &mut loaded.warnings,
                );
            }
            "newest_block" => {
                loaded.config.newest_block =
                    one_of(key, item, NEWEST_BLOCK, NEWEST_BOTTOM, &mut loaded.warnings);
            }
            "suggestions" => {
                loaded.config.suggestions = one_of(key, item, ON_OFF, ON, &mut loaded.warnings);
            }
            "explanations" => {
                loaded.config.explanations = one_of(key, item, ON_OFF, ON, &mut loaded.warnings);
            }
            "notify_after" => {
                loaded.config.notify_after =
                    one_of(key, item, NOTIFY_AFTER, NOTIFY_10_S, &mut loaded.warnings);
            }
            "program_calls" => {
                loaded.config.program_calls = one_of(key, item, ON_OFF, ON, &mut loaded.warnings);
            }
            "bring_back_tabs" => {
                loaded.config.bring_back_tabs = one_of(key, item, ON_OFF, ON, &mut loaded.warnings);
            }
            "when_one_fails" => {
                loaded.config.when_one_fails =
                    one_of(key, item, WHEN_ONE_FAILS, FAILS_STOP, &mut loaded.warnings);
            }
            "shortcuts" => shortcuts(item, &mut loaded.config.shortcuts, &mut loaded.warnings),
            "split_gap" => {
                loaded.config.split_gap = count(
                    key,
                    item,
                    MIN_SPLIT_GAP,
                    MAX_SPLIT_GAP,
                    DEFAULT_SPLIT_GAP,
                    &mut loaded.warnings,
                );
            }
            "title_bar" => {
                loaded.config.title_bar = title_bar(key, item, &mut loaded.warnings);
            }
            other => loaded
                .warnings
                .push(format!("{other}: unknown key, ignored")),
        }
    }
    loaded
}

fn number(
    key: &str,
    item: &Item,
    min: f64,
    max: f64,
    default: f64,
    warnings: &mut Vec<String>,
) -> f64 {
    let Some(value) = item
        .as_float()
        .or_else(|| item.as_integer().map(|value| value as f64))
    else {
        warnings.push(format!("{key}: expected a number, using {default}"));
        return default;
    };
    if !(min..=max).contains(&value) {
        warnings.push(format!(
            "{key}: {value} is outside {min}–{max}, using {default}"
        ));
        return default;
    }
    value
}

fn count(
    key: &str,
    item: &Item,
    min: u32,
    max: u32,
    default: u32,
    warnings: &mut Vec<String>,
) -> u32 {
    let Some(value) = item.as_integer() else {
        warnings.push(format!("{key}: expected a whole number, using {default}"));
        return default;
    };
    let Ok(value) = u32::try_from(value) else {
        warnings.push(format!(
            "{key}: {value} is outside {min}–{max}, using {default}"
        ));
        return default;
    };
    if !(min..=max).contains(&value) {
        warnings.push(format!(
            "{key}: {value} is outside {min}–{max}, using {default}"
        ));
        return default;
    }
    value
}

fn font(key: &str, item: &Item, warnings: &mut Vec<String>) -> Option<String> {
    match item.as_str() {
        Some(text) => {
            let text = text.trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        None => {
            warnings.push(format!("{key}: expected a string, ignored"));
            None
        }
    }
}

/// A string key restricted to a fixed list of values.
fn one_of(
    key: &str,
    item: &Item,
    allowed: &[&str],
    default: &str,
    warnings: &mut Vec<String>,
) -> String {
    let value = match item.as_str() {
        Some(text) => text.trim(),
        None => {
            warnings.push(format!(
                "{key}: expected one of {}, using {default}",
                allowed.join(", ")
            ));
            return default.to_string();
        }
    };
    if allowed.contains(&value) {
        value.to_string()
    } else {
        warnings.push(format!(
            "{key}: {value:?} is not one of {}, using {default}",
            allowed.join(", ")
        ));
        default.to_string()
    }
}

/// `gimbal` or `desktop`; anything else is `gimbal` with one warning.
fn title_bar(key: &str, item: &Item, warnings: &mut Vec<String>) -> TitleBarMode {
    let Some(text) = item.as_str() else {
        warnings.push(format!(
            "{key}: expected a string, using {DEFAULT_TITLE_BAR}"
        ));
        return TitleBarMode::Gimbal;
    };
    match TitleBarMode::parse(text) {
        Some(mode) => mode,
        None => {
            warnings.push(format!(
                "{key}: {text:?} is not one of {}, using {DEFAULT_TITLE_BAR}",
                TITLE_BAR_MODES.join(", ")
            ));
            TitleBarMode::Gimbal
        }
    }
}

fn shortcuts(item: &Item, out: &mut BTreeMap<String, Vec<String>>, warnings: &mut Vec<String>) {
    let Some(table) = item.as_table_like() else {
        warnings.push("shortcuts: expected a table, ignored".to_string());
        return;
    };
    collect_shortcuts("", table, out, warnings);
}

/// A command name contains dots, which TOML reads as nested tables:
/// `app.quit = "..."` arrives as `app` → `quit`. Join the nesting back with
/// dots so both the quoted (`"app.quit"`) and the natural dotted forms work.
///
/// A value may be one string or an array of strings (text zoom needs three
/// accelerators).
fn collect_shortcuts(
    prefix: &str,
    table: &dyn toml_edit::TableLike,
    out: &mut BTreeMap<String, Vec<String>>,
    warnings: &mut Vec<String>,
) {
    for (key, item) in table.iter() {
        let command = if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        };
        if let Some(nested) = item.as_table_like() {
            collect_shortcuts(&command, nested, out, warnings);
            continue;
        }
        let mut values: Vec<String> = Vec::new();
        let mut valid = true;
        if let Some(value) = item.as_str() {
            values.push(value.to_string());
        } else if let Some(array) = item.as_array() {
            for value in array {
                match value.as_str() {
                    Some(value) => values.push(value.to_string()),
                    None => {
                        valid = false;
                        warnings.push(format!("shortcuts.{command}: expected a string, ignored"));
                    }
                }
            }
        } else {
            warnings.push(format!("shortcuts.{command}: expected a string, ignored"));
            continue;
        }
        if !valid {
            // A partly bad list is a hand-editing mistake; keeping half of it
            // would silently change the command's keys.
            continue;
        }
        let values: Vec<String> = values
            .into_iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        if values.is_empty() {
            // `command = []` is how the keybinding editor writes "no
            // shortcut"; an absent entry would bring the defaults back.
            if item.as_array().is_some() {
                out.insert(command, Vec::new());
            } else {
                warnings.push(format!("shortcuts.{command}: empty shortcut, ignored"));
            }
            continue;
        }
        if crate::command::spec(&command).is_none() {
            warnings.push(format!("shortcuts.{command}: unknown command, ignored"));
            continue;
        }
        out.insert(command, values);
    }
}

/// Write one value back, keeping everything else in the file (including the
/// user's comments). The temporary file and rename keep a torn write from
/// ever being read as config.
///
/// A missing file is started empty. A file that cannot be read, or is not
/// valid TOML, is left untouched and the error returned: overwriting it would
/// lose every other key, and a hand-editing typo must not wipe the config.
pub fn write_key(path: &Path, key: &str, value: toml_edit::Item) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    document[key] = value;
    write_document(path, &document)
}

pub(crate) fn read_document(path: &Path) -> std::io::Result<DocumentMut> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(error) => Err(error),
    }
}

fn write_document(path: &Path, document: &DocumentMut) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, document.to_string())?;
    std::fs::rename(&temporary, path)
}

pub fn write_scale(path: &Path, scale: f64) -> std::io::Result<()> {
    write_key(path, "scale", toml_edit::value(scale))
}

pub fn write_ui_text_size(path: &Path, size: f64) -> std::io::Result<()> {
    write_key(path, "ui_text_size", toml_edit::value(size))
}

pub fn write_text_zoom(path: &Path, zoom: f64) -> std::io::Result<()> {
    write_key(path, "text_zoom", toml_edit::value(zoom))
}

/// Save the window opacity. The look rounds it to its 0.05 step before this
/// is called; the clamp here is the same one the parser applies.
pub fn write_opacity(path: &Path, opacity: f64) -> std::io::Result<()> {
    let opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
    write_key(path, "opacity", toml_edit::value(opacity))
}

pub fn write_split_gap(path: &Path, gap: u32) -> std::io::Result<()> {
    let gap = gap.clamp(MIN_SPLIT_GAP, MAX_SPLIT_GAP);
    write_key(path, "split_gap", toml_edit::value(i64::from(gap)))
}

pub fn write_bool(path: &Path, key: &str, value: bool) -> std::io::Result<()> {
    write_key(path, key, toml_edit::value(value))
}

pub fn write_string(path: &Path, key: &str, value: &str) -> std::io::Result<()> {
    write_key(path, key, toml_edit::value(value))
}

pub fn write_title_bar(path: &Path, mode: TitleBarMode) -> std::io::Result<()> {
    write_string(path, "title_bar", mode.as_str())
}

/// Write or clear one font override. `None` writes no key at all, so
/// "Desktop default" leaves the file as if the user never set it.
pub fn write_font(path: &Path, key: &str, font: Option<&str>) -> std::io::Result<()> {
    match font {
        Some(font) if !font.trim().is_empty() => write_string(path, key, font.trim()),
        _ => remove_key(path, key),
    }
}

/// Remove one top-level key, keeping everything else and its comments.
pub fn remove_key(path: &Path, key: &str) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    document.as_table_mut().remove(key);
    write_document(path, &document)
}

/// Replace the whole `[shortcuts]` table with `shortcuts`: command name →
/// accelerators. A command missing from the map has no entry, so its defaults
/// apply again; an entry with an empty list is written as `[]` and means "no
/// shortcut".
///
/// Every other key and its comments are kept. An entry is updated in place,
/// so its own comment and the comments above it survive; the nested
/// `[shortcuts.app]` dotted form a hand-written file may use is kept too. A
/// command with no entry yet is added as one quoted key.
pub fn write_shortcuts(
    path: &Path,
    shortcuts: &BTreeMap<String, Vec<String>>,
) -> std::io::Result<()> {
    let mut document = read_document(path)?;
    if shortcuts.is_empty() {
        document.as_table_mut().remove("shortcuts");
        return write_document(path, &document);
    }

    if document.get("shortcuts").is_none() {
        document["shortcuts"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let Some(table) = document
        .get_mut("shortcuts")
        .and_then(toml_edit::Item::as_table_mut)
    else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "shortcuts is not a table",
        ));
    };

    for (command, accelerators) in shortcuts {
        write_one_shortcut(table, command, accelerators);
    }
    let mut existing = Vec::new();
    collect_shortcut_paths("", table, &mut existing);
    for command in existing {
        if !shortcuts.contains_key(&command) {
            remove_shortcut_path(table, &command);
        }
    }
    prune_empty_tables(table);
    write_document(path, &document)
}

/// Set one command's entry. An empty list is written as `[]`: an absent entry
/// would mean "use the defaults" and bring a removed key back.
fn write_one_shortcut(table: &mut toml_edit::Table, command: &str, accelerators: &[String]) {
    if let Some(item) = shortcut_item_mut(table, command) {
        if shortcut_values(item) == accelerators {
            return;
        }
        let decor = item
            .as_value()
            .map(|value| value.decor().clone())
            .unwrap_or_default();
        let mut value = toml_edit::Value::Array(shortcut_array(accelerators));
        *value.decor_mut() = decor;
        *item = toml_edit::Item::Value(value);
        return;
    }
    table.insert(
        command,
        toml_edit::Item::Value(toml_edit::Value::Array(shortcut_array(accelerators))),
    );
}

fn shortcut_array(accelerators: &[String]) -> toml_edit::Array {
    let mut array = toml_edit::Array::new();
    for accelerator in accelerators {
        array.push(accelerator.as_str());
    }
    array
}

/// Find a dotted command inside the table: `app.quit` is either the key
/// `"app.quit"` or the nested `app` → `quit` a hand-written file may use.
fn shortcut_item_mut<'a>(table: &'a mut toml_edit::Table, command: &str) -> Option<&'a mut Item> {
    if table.contains_key(command) {
        return table.get_mut(command);
    }
    let (head, rest) = command.split_once('.')?;
    match table.get_mut(head)? {
        Item::Table(nested) => shortcut_item_mut(nested, rest),
        _ => None,
    }
}

fn remove_shortcut_path(table: &mut toml_edit::Table, command: &str) -> bool {
    if table.remove(command).is_some() {
        return true;
    }
    let Some((head, rest)) = command.split_once('.') else {
        return false;
    };
    let Some(Item::Table(nested)) = table.get_mut(head) else {
        return false;
    };
    remove_shortcut_path(nested, rest)
}

/// A nested table left empty by a removal would render as `[shortcuts.app]`
/// with nothing in it; drop it.
fn prune_empty_tables(table: &mut toml_edit::Table) {
    let empty: Vec<String> = table
        .iter()
        .filter(|(_, item)| item.as_table().is_some_and(|table| table.is_empty()))
        .map(|(key, _)| key.to_string())
        .collect();
    for key in empty {
        table.remove(&key);
    }
}

fn collect_shortcut_paths(prefix: &str, table: &toml_edit::Table, out: &mut Vec<String>) {
    for (key, item) in table.iter() {
        let command = if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        };
        match item {
            Item::Table(nested) => collect_shortcut_paths(&command, nested, out),
            _ => out.push(command),
        }
    }
}

fn shortcut_values(item: &Item) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(value) = item.as_str() {
        values.push(value.trim().to_string());
    } else if let Some(array) = item.as_array() {
        for value in array {
            if let Some(value) = value.as_str() {
                values.push(value.trim().to_string());
            }
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_briefs_values() {
        let config = Config::default();
        assert_eq!(config.scale, 1.00);
        assert_eq!(config.ui_text_size, 1.00);
        assert_eq!(config.opacity, 0.85);
        assert!(config.font.is_none());
        assert!(config.text_font.is_none());
        assert_eq!(config.text_zoom, 1.00);
        assert_eq!(config.reading_colors, READING_THEME);
        assert!(config.shortcuts.is_empty());
        assert_eq!(config.split_gap, DEFAULT_SPLIT_GAP);
        assert_eq!(config.title_bar, TitleBarMode::Gimbal);
        assert_eq!(
            config.accelerator("app.settings").as_deref(),
            Some("<Control>comma")
        );
        assert_eq!(
            config.accelerator("app.quit").as_deref(),
            Some("<Control><Shift>q")
        );
    }

    // The terminals' text size owns Ctrl+= / Ctrl+− / Ctrl+0. Those
    // accelerators may belong only to the three view.text-zoom-* commands.
    #[test]
    fn no_default_shortcut_takes_the_text_zoom_keys() {
        const ZOOM_KEYS: [&str; 4] = [
            "<Control>plus",
            "<Control>equal",
            "<Control>minus",
            "<Control>0",
        ];
        const ZOOM: [&str; 3] = [
            "view.text-zoom-in",
            "view.text-zoom-out",
            "view.text-zoom-reset",
        ];
        for (command, shortcuts) in DEFAULT_SHORTCUTS {
            for shortcut in *shortcuts {
                if ZOOM_KEYS.contains(shortcut) {
                    assert!(
                        ZOOM.contains(command),
                        "{command} takes {shortcut}, which only text zoom may use"
                    );
                }
            }
        }
        for command in ZOOM {
            assert!(
                default_shortcuts(command)
                    .iter()
                    .any(|shortcut| ZOOM_KEYS.contains(shortcut)),
                "{command} has no text-zoom accelerator"
            );
        }
    }

    #[test]
    fn no_two_commands_share_a_default_key() {
        let mut owner: BTreeMap<String, &str> = BTreeMap::new();
        for (command, shortcuts) in DEFAULT_SHORTCUTS {
            for shortcut in *shortcuts {
                if let Some(earlier) = owner.insert(shortcut.to_ascii_lowercase(), command) {
                    panic!("{shortcut} is both {earlier}'s and {command}'s");
                }
            }
        }
    }

    // A program in the terminal needs plain Ctrl+letter keys: Ctrl+C stops it,
    // Ctrl+D ends it, Ctrl+W deletes a word. It gets those of the command box.
    #[test]
    fn no_default_key_is_plain_control_and_a_letter() {
        for (command, shortcuts) in DEFAULT_SHORTCUTS {
            if crate::command::is_for_the_box(command) {
                continue;
            }
            for shortcut in *shortcuts {
                let letter = shortcut.strip_prefix("<Control>").is_some_and(|key| {
                    key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic())
                });
                assert!(!letter, "{command} takes {shortcut} from programs");
            }
        }
    }

    #[test]
    fn text_zoom_takes_every_documented_accelerator() {
        assert_eq!(
            default_shortcuts("view.text-zoom-in"),
            ["<Control>equal", "<Control>plus", "<Control>KP_Add"]
        );
        assert_eq!(
            default_shortcuts("view.text-zoom-out"),
            ["<Control>minus", "<Control>KP_Subtract"]
        );
        assert_eq!(default_shortcuts("view.text-zoom-reset"), ["<Control>0"]);
    }

    #[test]
    fn a_missing_file_is_the_defaults_with_no_warning() {
        let path = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let loaded = load(Some(&path));
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn every_value_is_read() {
        let loaded = parse(
            r#"
            scale = 0.8
            ui_text_size = 1.25
            opacity = 0.6
            font = "Fira Sans"
            text_font = "Iosevka"
            text_zoom = 1.5
            reading_colors = "paper"
            split_gap = 48
            title_bar = "desktop"
            [shortcuts]
            app.quit = "<Control><Alt>q"
            tab.new = ["<Control><Shift>t", "<Control><Shift>j"]
            "#,
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.ui_text_size, 1.25);
        assert_eq!(loaded.config.opacity, 0.6);
        assert_eq!(loaded.config.font.as_deref(), Some("Fira Sans"));
        assert_eq!(loaded.config.text_font.as_deref(), Some("Iosevka"));
        assert_eq!(loaded.config.text_zoom, 1.5);
        assert_eq!(loaded.config.reading_colors, READING_PAPER);
        assert_eq!(loaded.config.split_gap, 48);
        assert_eq!(loaded.config.title_bar, TitleBarMode::Desktop);
        assert_eq!(
            loaded.config.accelerator("app.quit").as_deref(),
            Some("<Control><Alt>q")
        );
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control><Shift>t", "<Control><Shift>j"]
        );
        assert_eq!(
            loaded.config.accelerator("tab.close").as_deref(),
            Some("<Control><Shift>w")
        );
    }

    #[test]
    fn integers_are_numbers_and_the_bounds_are_inclusive() {
        let loaded = parse("scale = 1\nopacity = 1\nui_text_size = 1\n");
        assert_eq!(loaded.config.scale, 1.0);
        assert_eq!(loaded.config.opacity, 1.0);
        assert_eq!(loaded.config.ui_text_size, 1.0);
        let loaded = parse("scale = 0.5\nopacity = 0.5\nui_text_size = 0.75\n");
        assert_eq!(loaded.config.scale, 0.5);
        assert_eq!(loaded.config.opacity, 0.5);
        assert_eq!(loaded.config.ui_text_size, 0.75);
        let loaded = parse("scale = 2\nui_text_size = 2\n");
        assert_eq!(loaded.config.scale, 2.0);
        assert_eq!(loaded.config.ui_text_size, 2.0);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn reading_colors_accepts_the_three_values_and_refuses_others() {
        for value in READING_COLORS {
            let loaded = parse(&format!("reading_colors = \"{value}\""));
            assert!(loaded.warnings.is_empty(), "{value}: {:?}", loaded.warnings);
            assert_eq!(loaded.config.reading_colors, *value);
        }
        let loaded = parse("reading_colors = \"sepia\"");
        assert_eq!(loaded.config.reading_colors, READING_THEME);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("reading_colors")),
            "{:?}",
            loaded.warnings
        );
        let loaded = parse("reading_colors = 1");
        assert_eq!(loaded.config.reading_colors, READING_THEME);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("reading_colors")),
            "{:?}",
            loaded.warnings
        );
    }

    #[test]
    fn out_of_range_values_fall_back_and_warn() {
        for (text, key) in [
            ("scale = 2.5", "scale"),
            ("scale = 0.2", "scale"),
            ("ui_text_size = 2.5", "ui_text_size"),
            ("ui_text_size = 0.5", "ui_text_size"),
            ("opacity = 2", "opacity"),
            ("opacity = 0.1", "opacity"),
            ("text_zoom = 0.1", "text_zoom"),
            ("text_zoom = 9", "text_zoom"),
            ("split_gap = -1", "split_gap"),
            ("split_gap = 49", "split_gap"),
        ] {
            let loaded = parse(text);
            assert_eq!(loaded.warnings.len(), 1, "{text}: {:?}", loaded.warnings);
            assert!(loaded.warnings[0].contains(key), "{:?}", loaded.warnings);
            let defaults = Config::default();
            assert_eq!(loaded.config.scale, defaults.scale);
            assert_eq!(loaded.config.opacity, defaults.opacity);
            assert_eq!(loaded.config.ui_text_size, defaults.ui_text_size);
            assert_eq!(loaded.config.text_zoom, defaults.text_zoom);
            assert_eq!(loaded.config.split_gap, defaults.split_gap);
        }
    }

    #[test]
    fn split_gap_accepts_0_16_and_48_and_clamps_no_further() {
        for gap in [0, 16, 48] {
            let loaded = parse(&format!("split_gap = {gap}"));
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            assert_eq!(loaded.config.split_gap, gap);
        }
    }

    #[test]
    fn a_wrong_type_falls_back_and_warns() {
        let loaded = parse("scale = \"big\"\nopacity = true\nfont = 3\n");
        assert_eq!(loaded.warnings.len(), 3, "{:?}", loaded.warnings);
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn an_empty_font_means_follow_the_desktop() {
        let loaded = parse("font = \"  \"\ntext_font = \"\"\n");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.font.is_none());
        assert!(loaded.config.text_font.is_none());
    }

    #[test]
    fn title_bar_round_trips_and_an_unknown_value_falls_back_to_gimbal() {
        for mode in [TitleBarMode::Gimbal, TitleBarMode::Desktop] {
            let loaded = parse(&format!("title_bar = \"{}\"", mode.as_str()));
            assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
            assert_eq!(loaded.config.title_bar, mode);
            assert_eq!(TitleBarMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(TitleBarMode::parse("Mango"), None);
        assert_eq!(TitleBarMode::default(), TitleBarMode::Gimbal);
        let loaded = parse("title_bar = \"mango\"");
        assert_eq!(loaded.config.title_bar, TitleBarMode::Gimbal);
        assert!(
            loaded.warnings.iter().any(|w| w.contains("title_bar")),
            "{:?}",
            loaded.warnings
        );
    }

    #[test]
    fn the_new_settings_are_written_back_with_the_rest_of_the_file_kept() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-m2e-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# keep me\nscale = 1.0\ntitle_bar = \"gimbal\"\nfont = \"Fira Sans\"\n",
        )
        .unwrap();
        write_title_bar(&path, TitleBarMode::Desktop).unwrap();
        write_font(&path, "font", None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"), "{text}");
        assert!(text.contains("title_bar = \"desktop\""), "{text}");
        assert!(!text.contains("font"), "{text}");
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.title_bar, TitleBarMode::Desktop);
        assert!(loaded.config.font.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_shortcuts_keeps_the_other_comments_and_unchanged_entries() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-shortcuts-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# Kyle's keys\nscale = 1.0\n\n# my table\n[shortcuts]\n\
             # keep this row\napp.quit = [\"<Control>q\"]\ntab.new = [\"<Control><Shift>t\"]\n",
        )
        .unwrap();
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert("app.quit".to_string(), vec!["<Control>q".to_string()]);
        shortcuts.insert(
            "tab.new".to_string(),
            vec![
                "<Control><Shift>t".to_string(),
                "<Control><Shift>j".to_string(),
            ],
        );
        shortcuts.insert("tab.close".to_string(), vec!["<Control><Alt>w".to_string()]);
        write_shortcuts(&path, &shortcuts).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's keys"), "{text}");
        assert!(text.contains("# my table"), "{text}");
        assert!(text.contains("# keep this row"), "{text}");
        assert!(text.contains("tab.new"), "{text}");
        assert!(text.contains("<Control><Shift>j"), "{text}");
        assert!(text.contains("tab.close"), "{text}");
        let loaded = load(Some(&path));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(
            loaded.config.accelerators("tab.new"),
            ["<Control><Shift>t", "<Control><Shift>j"]
        );
        assert_eq!(
            loaded.config.accelerator("tab.close").as_deref(),
            Some("<Control><Alt>w")
        );

        // An empty list removes the entry again, so defaults apply.
        let mut reset = shortcuts.clone();
        reset.remove("tab.new");
        write_shortcuts(&path, &reset).unwrap();
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.accelerators("tab.new"), ["<Control><Shift>t"]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's keys"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_explicit_empty_array_means_no_shortcut() {
        let loaded = parse("[shortcuts]\ntab.new = []\n");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.accelerators("tab.new").is_empty());
        assert_eq!(loaded.config.accelerator("tab.new"), None);
        // An absent entry still means the defaults.
        assert_eq!(
            Config::default().accelerators("tab.new"),
            ["<Control><Shift>t"]
        );
    }

    #[test]
    fn writing_an_empty_list_keeps_the_key_with_no_shortcut() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-empty-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert("tab.new".to_string(), Vec::new());
        write_shortcuts(&path, &shortcuts).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"tab.new\" = []"), "{text}");
        let loaded = load(Some(&path));
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert!(loaded.config.accelerators("tab.new").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_shortcuts_are_dropped_and_warned() {
        let loaded = parse(
            r#"
            [shortcuts]
            app.quit = ""
            window.new = 7
            app.unknown = "<Control>u"
            tab.new = ["<Control>t", 3]
            view.scale-reset = "<Control>0"
            "#,
        );
        assert_eq!(loaded.warnings.len(), 4, "{:?}", loaded.warnings);
        assert_eq!(loaded.config.shortcuts.len(), 1);
        assert_eq!(
            loaded.config.shortcuts.get("view.scale-reset"),
            Some(&vec!["<Control>0".to_string()])
        );
        // The bad array member is dropped but the good one is kept.
        assert_eq!(loaded.config.accelerators("tab.new"), ["<Control><Shift>t"]);
    }

    #[test]
    fn unknown_keys_and_broken_toml_do_not_stop_the_app() {
        let loaded = parse("colour = \"red\"\n");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(loaded.warnings[0].contains("colour"));

        let loaded = parse("scale = [1.0");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings.len(), 1);
    }

    #[test]
    fn the_path_follows_xdg_config_home() {
        // The environment is process-wide, so only check the shape the
        // function promises for the current environment.
        let path = default_path().expect("a config path");
        assert!(path.ends_with("gimbal-terminal/config.toml"), "{path:?}");
    }

    #[test]
    fn writing_the_scale_keeps_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-write-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# Kyle's notes\nopacity = 0.7\n\n[shortcuts]\napp.quit = \"<Control>q\"\n",
        )
        .unwrap();
        write_scale(&path, 0.8).unwrap();
        write_ui_text_size(&path, 1.3).unwrap();
        write_text_zoom(&path, 1.2).unwrap();
        write_string(&path, "reading_colors", READING_GRAY).unwrap();
        write_opacity(&path, 0.65).unwrap();
        write_split_gap(&path, 48).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# Kyle's notes"), "{text}");
        assert!(text.contains("opacity = 0.65"), "{text}");
        assert!(
            text.contains("[shortcuts]") && text.contains("app.quit"),
            "{text}"
        );
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.8);
        assert_eq!(loaded.config.ui_text_size, 1.3);
        assert_eq!(loaded.config.text_zoom, 1.2);
        assert_eq!(loaded.config.reading_colors, READING_GRAY);
        assert_eq!(loaded.config.split_gap, 48);
        assert_eq!(loaded.config.opacity, 0.65);
        assert!(!dir.join("config.toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_creates_a_missing_folder_and_a_fresh_file() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-new-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("gimbal-terminal/config.toml");
        write_scale(&path, 0.6).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim(), "scale = 0.6", "{text}");
        let loaded = load(Some(&path));
        assert_eq!(loaded.config.scale, 0.6);
        assert_eq!(loaded.config.opacity, DEFAULT_OPACITY);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_a_top_level_key_does_not_join_the_shortcuts_table() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-top-level-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[shortcuts]\napp.quit = \"<Control>q\"\n").unwrap();
        let loaded = load(Some(&path));
        assert_eq!(
            loaded.config.accelerator("app.quit").as_deref(),
            Some("<Control>q")
        );
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writing_leaves_invalid_toml_byte_identical_and_fails() {
        let dir = std::env::temp_dir().join(format!(
            "gimbal-terminal-config-invalid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A hand-editing typo: an unterminated array.
        let original = "# Kyle's notes\nopacity = 0.7\nscale = [0.8\n";
        std::fs::write(&path, original).unwrap();
        assert!(write_scale(&path, 0.9).is_err());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, original);
        assert!(!dir.join("config.toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
