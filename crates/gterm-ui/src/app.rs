// SPDX-License-Identifier: GPL-3.0-or-later
// After gimbal-text bdf9adb crates/gt-ui/src/app.rs
//! What all windows share: the settings, the shortcuts and the commands.
//!
//! Menus, buttons and shortcuts all go through [`State::dispatch`], with the
//! names in `gterm_core::command`.

mod tabs;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::help::{self, Help};
use crate::look::Look;
use crate::shortcuts::same_accelerator;
use crate::terminal::{Shared, Start, What};
use crate::window::TerminalWindow;
use gterm_core::command::{self, ArgValue, Caller, Invocation};
use gterm_core::config::{
    self, Config, DEFAULT_OPACITY, DEFAULT_SCALE, DEFAULT_SPLIT_GAP, DEFAULT_TEXT_ZOOM,
    DEFAULT_UI_TEXT_SIZE, MAX_OPACITY, MAX_SCALE, MAX_SPLIT_GAP, MAX_TEXT_ZOOM, MAX_UI_TEXT_SIZE,
    MIN_OPACITY, MIN_SCALE, MIN_TEXT_ZOOM, MIN_UI_TEXT_SIZE, NEWEST_BLOCK, NOTIFY_AFTER, ON_OFF,
    READING_COLORS, SPLIT_GAP_STEP, TitleBarMode, WHEN_ONE_FAILS,
};
use gterm_core::desktop_keys::{self, KeyBind};
use gterm_core::history::{self, History};
use gterm_core::news::Told;
use gterm_core::snippets::{self, Snippet};
use gterm_core::workspace::{FocusDir, TabId};

/// One step of each setting.
const SIZE_STEP: f64 = 0.05;
const ZOOM_STEP: f64 = 0.10;
const OPACITY_STEP: f64 = 0.05;

/// A shortcut that stays with the app while a program runs.
#[derive(Clone, Copy)]
struct Accelerator {
    key: gdk::Key,
    mods: gdk::ModifierType,
    /// Also while the program has all of the terminal.
    in_full_screen: bool,
}

pub struct State {
    application: adw::Application,
    config: RefCell<Config>,
    /// `None` in tests, which never write a person's settings.
    config_path: Option<PathBuf>,
    pub look: Rc<Look>,
    /// What the terminals go by.
    pub shared: Rc<Shared>,
    windows: RefCell<Vec<Rc<TerminalWindow>>>,
    last_focused: RefCell<Weak<TerminalWindow>>,
    next_tab_id: Cell<u64>,
    /// The person is logging out: windows close without a question.
    session_ending: Cell<bool>,
    /// Every window is about to close.
    is_closing_all: Cell<bool>,
    pub keeping: tabs::Keeping,
    /// The shortcut editor is waiting for a key.
    accelerators_suspended: Cell<bool>,
    /// The installed shortcuts, parsed: a running program doesn't get these.
    accelerators: RefCell<Vec<Accelerator>>,
    desktop_keys: Vec<KeyBind>,
    /// Shows that somebody has clicked on a notification. It comes just before the
    /// click itself.
    click_token: RefCell<Option<String>>,
    /// Hears of those, for as long as it's there.
    tokens: RefCell<Option<gio::SignalSubscription>>,
    /// The notifications that are out, by their terminal.
    notifications: RefCell<BTreeSet<u64>>,
    /// What a test would have put on the person's desktop.
    #[cfg(test)]
    pub told: RefCell<Vec<(u64, Told)>>,
    /// Nobody waits ten seconds in a test.
    #[cfg(test)]
    pub tells_after: Cell<Option<std::time::Duration>>,
}

impl State {
    pub fn new(application: &adw::Application) -> Rc<Self> {
        let config_path = if cfg!(test) {
            None
        } else {
            config::default_path()
        };
        let loaded = config::load(config_path.as_deref());
        for warning in &loaded.warnings {
            crate::log!("config", "{warning}");
        }
        let desktop_keys = desktop_keys::load_live();
        for warning in &desktop_keys.warnings {
            crate::log!("desktop-keys", "{warning}");
        }
        let config = loaded.config;
        crate::log!(
            "config",
            "scale {:.2}, interface text {:.2}, opacity {:.2}, terminal text {:.2}, font {:?}, \
             terminal font {:?}, reading colours {:?}, {} shortcut(s)",
            config.scale,
            config.ui_text_size,
            config.opacity,
            config.text_zoom,
            config.font,
            config.text_font,
            config.reading_colors,
            config.shortcuts.len()
        );
        // A test never reads the person's commands, or adds to them.
        let history = if cfg!(test) {
            History::nowhere()
        } else {
            let bash = glib::home_dir().join(".bash_history");
            History::new(history::default_path(), Some(bash))
        };
        // An app for one program runs beside the one that has the tabs.
        let is_alone = !application
            .flags()
            .contains(gio::ApplicationFlags::NON_UNIQUE);
        let tabs_file = history::default_path().filter(|_| is_alone && !cfg!(test));
        let tabs_file = tabs_file.as_deref().map(gterm_core::tabs::path_beside);
        let look = Look::new(&config);
        let help = Help::new(help::examples_file(), "man".into());
        let snippets_file = config_path.as_deref().map(snippets::path_beside);
        let state = Rc::new(Self {
            application: application.clone(),
            shared: Shared::new(look.clone(), history, help, snippets_file, &config),
            look,
            config: RefCell::new(config),
            config_path,
            windows: RefCell::default(),
            last_focused: RefCell::default(),
            next_tab_id: Cell::new(0),
            session_ending: Cell::new(false),
            is_closing_all: Cell::new(false),
            keeping: tabs::Keeping::new(tabs_file),
            accelerators_suspended: Cell::new(false),
            accelerators: RefCell::default(),
            desktop_keys: desktop_keys.keys,
            click_token: RefCell::default(),
            tokens: RefCell::default(),
            notifications: RefCell::default(),
            #[cfg(test)]
            told: RefCell::default(),
            #[cfg(test)]
            tells_after: Cell::default(),
        });
        state.install_actions();
        state.hear_clicks();
        let weak = Rc::downgrade(&state);
        state.look.set_on_scheme_change(move || {
            if let Some(state) = weak.upgrade() {
                state.restyle();
            }
        });
        let weak = Rc::downgrade(&state);
        state.application.connect_query_end(move |_| {
            if let Some(state) = weak.upgrade() {
                state.closes_all();
                state.session_ending.set(true);
                crate::log!("window", "the session is ending; windows close at once");
            }
        });
        state
    }

    pub fn config(&self) -> std::cell::Ref<'_, Config> {
        self.config.borrow()
    }

    fn save(&self, write: impl FnOnce(&Path) -> std::io::Result<()>) {
        if let Some(path) = &self.config_path
            && let Err(error) = write(path)
        {
            crate::log!("config", "cannot write {}: {error}", path.display());
        }
    }

    /// A number for a new terminal. Never used twice.
    pub fn next_tab_id(&self) -> u64 {
        let id = self.next_tab_id.get() + 1;
        self.next_tab_id.set(id);
        id
    }

    // ----- notifications --------------------------------------------------

    /// What a click on a notification does, and the token that comes with it. Mango
    /// lets a window come to the front only with that, and GLib 2.90.1 leaves it out
    /// (gio/gfdonotificationbackend.c, notify_signal).
    fn hear_clicks(self: &Rc<Self>) {
        let action = gio::SimpleAction::new(SHOW_TERMINAL, Some(glib::VariantTy::UINT64));
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, id| {
            if let Some(state) = weak.upgrade()
                && let Some(id) = id.and_then(|id| id.get::<u64>())
            {
                state.notifications.borrow_mut().remove(&id);
                state.show_terminal(id);
            }
        });
        self.application.add_action(&action);
        if cfg!(test) {
            return; // it would be the desktop's own bus
        }
        let weak = Rc::downgrade(self);
        let tokens = self.application.dbus_connection().map(|bus| {
            bus.subscribe_to_signal(
                Some(NOTIFICATIONS),
                Some(NOTIFICATIONS),
                Some("ActivationToken"),
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let token = signal.parameters.get::<(u32, String)>();
                    if let (Some(state), Some((_, token))) = (weak.upgrade(), token) {
                        *state.click_token.borrow_mut() = Some(token);
                    }
                },
            )
        });
        *self.tokens.borrow_mut() = tokens;
    }

    /// Bring a terminal to the front, in whichever window it is.
    fn show_terminal(self: &Rc<Self>, id: u64) {
        let token = self.click_token.take();
        let id = TabId::from_raw(id);
        let window = self
            .window_list()
            .into_iter()
            .find(|window| window.has_terminal(id));
        if let Some(window) = window {
            window.answer(id, token.as_deref());
        }
    }

    /// Tell the person something about a terminal. It takes the place of what was
    /// told about that before.
    pub fn send_notification(&self, terminal: u64, told: &Told) {
        self.notifications.borrow_mut().insert(terminal);
        // What it says can be a program's words, so that isn't for the log.
        crate::log!("news", "told about tile {terminal}");
        #[cfg(test)]
        self.told.borrow_mut().push((terminal, told.clone()));
        if cfg!(test) {
            return;
        }
        let notification = gio::Notification::new(&told.title);
        notification.set_body(Some(&told.body));
        notification.set_default_action_and_target_value(
            &format!("app.{SHOW_TERMINAL}"),
            Some(&terminal.to_variant()),
        );
        self.application
            .send_notification(Some(&notification_id(terminal)), &notification);
    }

    #[cfg(test)]
    pub fn has_notification(&self, terminal: u64) -> bool {
        self.notifications.borrow().contains(&terminal)
    }

    /// Click on one, as the desktop does it.
    #[cfg(test)]
    pub fn click_notification(&self, terminal: u64) {
        self.application
            .activate_action(SHOW_TERMINAL, Some(&terminal.to_variant()));
    }

    /// It has been seen, or its terminal is gone.
    pub fn withdraw_notification(&self, terminal: u64) {
        if self.notifications.borrow_mut().remove(&terminal) {
            self.application
                .withdraw_notification(&notification_id(terminal));
        }
    }

    // ----- shortcuts ------------------------------------------------------

    /// One GAction for each command that takes nothing, for the shortcuts.
    fn install_actions(self: &Rc<Self>) {
        for command in command::COMMANDS
            .iter()
            .filter(|command| command.args.is_empty())
        {
            let action = gio::SimpleAction::new(&action_name(command.name), None);
            let weak = Rc::downgrade(self);
            let name = command.name;
            action.connect_activate(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.dispatch(Caller::Hotkey, Invocation::new(name));
                }
            });
            self.application.add_action(&action);
        }
        self.apply_shortcuts();
    }

    fn apply_shortcuts(&self) {
        // The shortcut editor owns the keyboard: don't bring back what it has
        // just cleared.
        if self.accelerators_suspended.get() {
            return;
        }
        let mut parsed = Vec::new();
        for name in command::bindable_commands() {
            let keys = self.config.borrow().accelerators(name);
            let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
            self.set_accelerators(name, &keys);
            if !command::is_for_the_box(name) {
                let in_full_screen = !command::is_for_the_blocks(name);
                let keys = keys.iter().filter_map(|key| gtk::accelerator_parse(*key));
                parsed.extend(keys.map(|(key, mods)| Accelerator {
                    key,
                    mods,
                    in_full_screen,
                }));
            }
        }
        *self.accelerators.borrow_mut() = parsed;
    }

    fn set_accelerators(&self, command: &str, keys: &[&str]) {
        let action = format!("app.{}", action_name(command));
        self.application.set_accels_for_action(&action, keys);
    }

    /// Whether this key press is a shortcut of the app that a running program
    /// doesn't get. It is told apart as GTK tells its own shortcuts (gtk-4.22.4/gtk/gtkshortcuttrigger.c).
    pub fn is_shortcut(&self, event: &gdk::KeyEvent, full_screen: bool) -> bool {
        self.accelerators.borrow().iter().any(|it| {
            (it.in_full_screen || !full_screen)
                && event.matches(it.key, it.mods) == gdk::KeyMatch::Exact
        })
    }

    /// Clear every shortcut while the shortcut editor waits for a key. GTK runs
    /// the application's before the Settings dialog sees the key, so a bound
    /// one would run its command instead.
    pub fn suspend_shortcuts(&self) {
        if self.accelerators_suspended.replace(true) {
            return;
        }
        for name in command::bindable_commands() {
            self.set_accelerators(name, &[]);
        }
        self.accelerators.borrow_mut().clear();
    }

    /// Put them back. Harmless if they were never away.
    pub fn restore_shortcuts(&self) {
        if self.accelerators_suspended.replace(false) {
            self.apply_shortcuts();
        }
    }

    /// The desktop's own shortcuts, read at start, for the editor's warnings.
    pub fn desktop_keys(&self) -> &[KeyBind] {
        &self.desktop_keys
    }

    /// `shortcut.set`: give a key to a command, and take it from any other.
    pub fn set_shortcut(&self, accelerator: &str, command: &str) {
        if !command::is_bindable(command) {
            crate::log!("shortcut", "{command} is not bindable");
            return;
        }
        let mut shortcuts = self.without_key(accelerator);
        let mut keys = shortcuts
            .remove(command)
            .unwrap_or_else(|| self.config.borrow().accelerators(command));
        keys.push(accelerator.to_string());
        shortcuts.insert(command.to_string(), keys);
        self.write_shortcuts(shortcuts);
    }

    /// `shortcut.remove`. The command keeps an explicit empty list, so its
    /// default key does not come back on the next start.
    pub fn remove_shortcut(&self, accelerator: &str) {
        self.write_shortcuts(self.without_key(accelerator));
    }

    /// `shortcut.reset`: drop one command's entry, so its defaults apply.
    pub fn reset_shortcut(&self, command: &str) {
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        if shortcuts.remove(command).is_some() {
            self.write_shortcuts(shortcuts);
        }
    }

    /// `shortcut.reset-all`. Hand-written entries for commands the editor does
    /// not list stay.
    pub fn reset_all_shortcuts(&self) {
        let mut shortcuts = self.config.borrow().shortcuts.clone();
        shortcuts.retain(|name, _| !command::is_bindable(name));
        self.write_shortcuts(shortcuts);
    }

    /// The settings' shortcuts with this key taken from whichever command has
    /// it. If that is a default, the rest of its defaults are written out.
    fn without_key(&self, accelerator: &str) -> BTreeMap<String, Vec<String>> {
        let config = self.config.borrow();
        let mut shortcuts = config.shortcuts.clone();
        for keys in shortcuts.values_mut() {
            keys.retain(|key| !same_accelerator(key, accelerator));
        }
        for name in command::bindable_commands() {
            if shortcuts.contains_key(name) {
                continue;
            }
            let mut keys = config.accelerators(name);
            let before = keys.len();
            keys.retain(|key| !same_accelerator(key, accelerator));
            if keys.len() != before {
                shortcuts.insert(name.to_string(), keys);
            }
        }
        shortcuts
    }

    fn write_shortcuts(&self, shortcuts: BTreeMap<String, Vec<String>>) {
        self.save(|path| config::write_shortcuts(path, &shortcuts));
        self.config.borrow_mut().shortcuts = shortcuts;
        self.apply_shortcuts();
    }

    // ----- the look -------------------------------------------------------

    pub fn scale(&self) -> f64 {
        self.look.scale()
    }

    pub fn set_scale(&self, scale: f64) {
        let scale = hundredths(scale.clamp(MIN_SCALE, MAX_SCALE));
        if same(scale, self.scale()) {
            return;
        }
        self.config.borrow_mut().scale = scale;
        self.look.set_scale(scale);
        for window in self.window_list() {
            window.set_scale(scale);
        }
        crate::log!("scale", "interface {scale:.2}");
        self.save(|path| config::write_scale(path, scale));
    }

    pub fn ui_text_size(&self) -> f64 {
        self.look.ui_text_size()
    }

    pub fn set_ui_text_size(&self, size: f64) {
        let size = hundredths(size.clamp(MIN_UI_TEXT_SIZE, MAX_UI_TEXT_SIZE));
        if same(size, self.ui_text_size()) {
            return;
        }
        self.config.borrow_mut().ui_text_size = size;
        self.look.set_ui_text_size(size);
        for window in self.window_list() {
            window.ui_text_changed();
        }
        crate::log!("scale", "interface text {size:.2}");
        self.save(|path| config::write_ui_text_size(path, size));
    }

    /// The terminals' own text size.
    pub fn set_text_zoom(&self, zoom: f64) {
        let zoom = hundredths(zoom.clamp(MIN_TEXT_ZOOM, MAX_TEXT_ZOOM));
        if same(zoom, self.look.text_zoom()) {
            return;
        }
        self.config.borrow_mut().text_zoom = zoom;
        self.look.set_text_zoom(zoom);
        crate::log!("scale", "terminal text {zoom:.2}");
        self.save(|path| config::write_text_zoom(path, zoom));
    }

    pub fn split_gap(&self) -> u32 {
        self.config.borrow().split_gap
    }

    pub fn set_split_gap(&self, gap: u32) {
        let gap = gap.min(MAX_SPLIT_GAP);
        if gap == self.split_gap() {
            return;
        }
        self.config.borrow_mut().split_gap = gap;
        for window in self.window_list() {
            window.split_gap_changed();
        }
        self.save(|path| config::write_split_gap(path, gap));
    }

    pub fn opacity(&self) -> f64 {
        self.look.opacity()
    }

    /// Show an opacity and save it. The slider has shown it already by then
    /// ([`Self::preview_opacity`]), so what is saved is compared on its own.
    pub fn set_opacity(&self, opacity: f64) {
        let opacity = round_opacity(opacity);
        self.preview_opacity(opacity);
        if same(opacity, self.config.borrow().opacity) {
            return;
        }
        self.config.borrow_mut().opacity = opacity;
        crate::log!("opacity", "{opacity:.2}");
        self.save(|path| config::write_opacity(path, opacity));
    }

    /// The slider on its way: every window follows, and nothing is saved.
    pub fn preview_opacity(&self, opacity: f64) {
        let opacity = round_opacity(opacity);
        if same(opacity, self.opacity()) {
            return;
        }
        self.look.set_opacity(opacity);
        for window in self.window_list() {
            window.set_opacity(opacity);
        }
    }

    pub fn reading_colors(&self) -> String {
        self.look.reading_colors()
    }

    pub fn set_reading_colors(&self, value: &str) {
        if self.reading_colors() == value {
            return;
        }
        self.config.borrow_mut().reading_colors = value.to_string();
        self.look.set_reading_colors(value);
        self.save(|path| config::write_string(path, "reading_colors", value));
    }

    fn next_reading_colors(&self) {
        self.set_reading_colors(next_of(READING_COLORS, &self.reading_colors()));
    }

    pub fn save_snippet(&self, old: Option<&Snippet>, new: &Snippet) -> std::io::Result<()> {
        self.shared.save_snippet(old, new)
    }

    pub fn delete_snippet(&self, snippet: &Snippet) -> std::io::Result<()> {
        self.shared.delete_snippet(snippet)
    }

    /// Set one of the settings the terminals go by.
    fn set_shared(&self, key: &str, value: &str) {
        let mut config = self.config.borrow_mut();
        match key {
            "when_one_fails" => config.when_one_fails = value.to_string(),
            "suggestions" => config.suggestions = value.to_string(),
            "explanations" => config.explanations = value.to_string(),
            "notify_after" => config.notify_after = value.to_string(),
            "program_calls" => config.program_calls = value.to_string(),
            "bring_back_tabs" => config.bring_back_tabs = value.to_string(),
            "newest_block" => config.newest_block = value.to_string(),
            _ => return,
        }
        self.shared.take(&config);
        drop(config);
        for window in self.window_list() {
            window.settings_changed();
        }
        self.save(|path| config::write_string(path, key, value));
    }

    pub fn title_bar_mode(&self) -> TitleBarMode {
        self.config.borrow().title_bar
    }

    /// A window is built for one kind of title bar, so this is for the next
    /// one. Settings says so.
    fn set_title_bar(&self, mode: TitleBarMode) {
        self.config.borrow_mut().title_bar = mode;
        self.save(|path| config::write_title_bar(path, mode));
    }

    /// Set a font by its family. `None` is the desktop's.
    fn set_font(&self, terminal: bool, family: Option<&str>) {
        let family = family.map(str::trim).filter(|family| !family.is_empty());
        let owned = family.map(str::to_string);
        let key = if terminal {
            self.config.borrow_mut().text_font = owned;
            self.look.set_text_font(family);
            "text_font"
        } else {
            self.config.borrow_mut().font = owned;
            self.look.set_font(family);
            "font"
        };
        self.save(|path| config::write_font(path, key, family));
    }

    /// The theme or the reading colours changed.
    fn restyle(&self) {
        for window in self.window_list() {
            window.restyle();
        }
    }

    // ----- windows --------------------------------------------------------

    /// A new window with one terminal.
    pub fn new_window(self: &Rc<Self>, start: Start) -> Rc<TerminalWindow> {
        let window = TerminalWindow::new(self, &self.application, start);
        self.register_window(&window);
        window.present();
        window
    }

    pub fn register_window(self: &Rc<Self>, window: &Rc<TerminalWindow>) {
        self.windows.borrow_mut().push(window.clone());
        self.note_focused(window);
        self.windows_changed();
    }

    /// The window is closing for certain. A second call does nothing.
    pub fn unregister_window(self: &Rc<Self>, window: &gtk::ApplicationWindow) {
        self.windows
            .borrow_mut()
            .retain(|open| open.gtk_window() != window);
        crate::log!("window", "{} still open", self.windows.borrow().len());
        self.windows_changed();
    }

    pub fn note_focused(self: &Rc<Self>, window: &Rc<TerminalWindow>) {
        *self.last_focused.borrow_mut() = Rc::downgrade(window);
        self.tabs_changed();
    }

    /// Every window closes from here on. What is open now is what comes back.
    fn closes_all(&self) {
        self.keep_for_next_start();
        self.is_closing_all.set(true);
    }

    pub fn session_ending(&self) -> bool {
        self.session_ending.get()
    }

    pub fn window_list(&self) -> Vec<Rc<TerminalWindow>> {
        self.windows.borrow().clone()
    }

    fn is_open(&self, window: &Rc<TerminalWindow>) -> bool {
        self.windows
            .borrow()
            .iter()
            .any(|open| Rc::ptr_eq(open, window))
    }

    /// The window a command is meant for: the one used last.
    pub fn active_window(&self) -> Option<Rc<TerminalWindow>> {
        self.last_focused
            .borrow()
            .upgrade()
            .filter(|window| self.is_open(window))
            .or_else(|| self.windows.borrow().last().cloned())
    }

    /// Close every window, after one question for all that still runs in them.
    /// The application ends with its last window.
    fn quit(self: &Rc<Self>) {
        let windows = self.window_list();
        let running: Vec<String> = windows.iter().flat_map(|window| window.running()).collect();
        let Some(asking) = self.active_window() else {
            return;
        };
        let state = self.clone();
        asking.ask_to_end("Quit Gimbal Terminal?", "Quit", &running, move || {
            state.closes_all();
            for window in &windows {
                window.close_at_once();
            }
        });
    }

    // ----- commands -------------------------------------------------------

    /// Run one command, for whoever asks.
    pub fn dispatch(self: &Rc<Self>, caller: Caller, invocation: Invocation) {
        if let Err(error) = command::validate(&invocation) {
            crate::log!("command", "{caller}: {error}");
            return;
        }
        crate::log_verbose!("command", "{caller} ran {}", invocation.name());
        let text = |name: &str| match invocation.get(name) {
            Some(ArgValue::Text(text)) => text.as_str(),
            _ => "",
        };
        let decimal = |name: &str| match invocation.get(name) {
            Some(ArgValue::Decimal(value)) => Some(*value),
            _ => None,
        };
        let look = &self.look;
        match invocation.name() {
            "app.quit" => self.quit(),
            "shortcut.set" => self.set_shortcut(text("accelerator"), text("command")),
            "shortcut.remove" => self.remove_shortcut(text("accelerator")),
            "shortcut.reset" => self.reset_shortcut(text("command")),
            "shortcut.reset-all" => self.reset_all_shortcuts(),
            "view.scale-up" => self.set_scale(self.scale() + SIZE_STEP),
            "view.scale-down" => self.set_scale(self.scale() - SIZE_STEP),
            "view.scale-reset" => self.set_scale(DEFAULT_SCALE),
            "view.ui-text-larger" => self.set_ui_text_size(self.ui_text_size() + SIZE_STEP),
            "view.ui-text-smaller" => self.set_ui_text_size(self.ui_text_size() - SIZE_STEP),
            "view.ui-text-reset" => self.set_ui_text_size(DEFAULT_UI_TEXT_SIZE),
            "view.text-zoom-in" => self.set_text_zoom(look.text_zoom() + ZOOM_STEP),
            "view.text-zoom-out" => self.set_text_zoom(look.text_zoom() - ZOOM_STEP),
            "view.text-zoom-reset" => self.set_text_zoom(DEFAULT_TEXT_ZOOM),
            "view.split-gap-larger" => self.set_split_gap(self.split_gap() + SPLIT_GAP_STEP),
            "view.split-gap-smaller" => {
                self.set_split_gap(self.split_gap().saturating_sub(SPLIT_GAP_STEP));
            }
            "view.split-gap-reset" => self.set_split_gap(DEFAULT_SPLIT_GAP),
            "view.set-opacity" => {
                if let Some(value) = decimal("value") {
                    self.set_opacity(value);
                }
            }
            "view.opacity-up" => self.set_opacity(self.opacity() + OPACITY_STEP),
            "view.opacity-down" => self.set_opacity(self.opacity() - OPACITY_STEP),
            "view.opacity-reset" => self.set_opacity(DEFAULT_OPACITY),
            "view.reading-colors" => self.set_reading_colors(text("value")),
            "view.reading-colors-next" => self.next_reading_colors(),
            "view.title-bar" => {
                if let Some(mode) = TitleBarMode::parse(text("value")) {
                    self.set_title_bar(mode);
                }
            }
            "terminal.when-one-fails" => self.set_shared("when_one_fails", text("value")),
            "terminal.when-one-fails-next" => {
                let now = self.config.borrow().when_one_fails.clone();
                self.set_shared("when_one_fails", next_of(WHEN_ONE_FAILS, &now));
            }
            "terminal.suggestions" => self.set_shared("suggestions", text("value")),
            "terminal.suggestions-next" => {
                let now = self.config.borrow().suggestions.clone();
                self.set_shared("suggestions", next_of(ON_OFF, &now));
            }
            "terminal.explanations" => self.set_shared("explanations", text("value")),
            "terminal.explanations-next" => {
                let now = self.config.borrow().explanations.clone();
                self.set_shared("explanations", next_of(ON_OFF, &now));
            }
            "terminal.notify-after" => self.set_shared("notify_after", text("value")),
            "terminal.notify-after-next" => {
                let now = self.config.borrow().notify_after.clone();
                self.set_shared("notify_after", next_of(NOTIFY_AFTER, &now));
            }
            "terminal.program-calls" => self.set_shared("program_calls", text("value")),
            "terminal.program-calls-next" => {
                let now = self.config.borrow().program_calls.clone();
                self.set_shared("program_calls", next_of(ON_OFF, &now));
            }
            "tab.bring-back" => {
                self.set_shared("bring_back_tabs", text("value"));
                self.bring_back_changed();
            }
            "tab.bring-back-next" => {
                let now = self.config.borrow().bring_back_tabs.clone();
                self.set_shared("bring_back_tabs", next_of(ON_OFF, &now));
                self.bring_back_changed();
            }
            "terminal.newest-block" => self.set_shared("newest_block", text("value")),
            "terminal.newest-block-next" => {
                let now = self.config.borrow().newest_block.clone();
                self.set_shared("newest_block", next_of(NEWEST_BLOCK, &now));
            }
            "view.interface-font" => self.set_font(false, Some(text("font"))),
            "view.interface-font-default" => self.set_font(false, None),
            "view.text-font" => self.set_font(true, Some(text("font"))),
            "view.text-font-default" => self.set_font(true, None),
            _ => {
                if let Some(window) = self.active_window() {
                    self.window_command(&window, &invocation);
                }
            }
        }
    }

    /// The commands that are about one window.
    fn window_command(self: &Rc<Self>, window: &Rc<TerminalWindow>, invocation: &Invocation) {
        let number = |name: &str| match invocation.get(name) {
            Some(ArgValue::Number(value)) => usize::try_from(*value).unwrap_or(0),
            _ => 0,
        };
        let text = |name: &str| match invocation.get(name) {
            Some(ArgValue::Text(text)) => text.as_str(),
            _ => "",
        };
        match invocation.name() {
            "app.settings" => window.show_settings(),
            "window.new" => {
                self.new_window(Start::shell(&window.current_folder()));
            }
            "tab.new" => window.new_tab(),
            "tab.close" => window.close_focused(),
            "tab.next" => window.next_tab(true),
            "tab.previous" => window.next_tab(false),
            "tab.move" => window.move_tab(number("from"), number("to")),
            "find.open" | "find.open-from-box" => window.find_text(),
            "link.open" => window.focused_terminal().act_on_link(false),
            "link.copy" => window.focused_terminal().act_on_link(true),
            "terminal.copy" => window.focused_terminal().copy(),
            "terminal.paste" => window.focused_terminal().paste(),
            "terminal.previous-command" => window.focused_terminal().walk_history(true),
            "terminal.next-command" => window.focused_terminal().walk_history(false),
            "terminal.complete" => window.focused_terminal().complete(),
            "terminal.find-command" => window.focused_terminal().find_command(),
            "terminal.help" => window.focused_terminal().show_help(),
            "terminal.manual" => window.focused_terminal().open_manual(),
            "snippet.new" => {
                crate::snippets::ask(window, None, "");
            }
            "snippet.save" => {
                let command = window.focused_terminal().command_to_save();
                crate::snippets::ask(window, None, &command);
            }
            "snippet.edit" => {
                let name = text("name");
                let all = self.shared.snippets.borrow();
                let old = all.iter().find(|it| it.name == name).cloned();
                drop(all);
                if old.is_some() {
                    crate::snippets::ask(window, old, "");
                }
            }
            "snippet.delete" => crate::snippets::delete(window, text("name")),
            "terminal.page-up" => window.focused_terminal().go_by_page(true),
            "terminal.page-down" => window.focused_terminal().go_by_page(false),
            "block.previous" => window.focused_terminal().go(true),
            "block.next" => window.focused_terminal().go(false),
            "block.copy" => window.focused_terminal().copy_block(What::Both),
            "block.copy-command" => window.focused_terminal().copy_block(What::Command),
            "block.copy-output" => window.focused_terminal().copy_block(What::Output),
            "block.run-again" => window.focused_terminal().run_again(),
            "block.fold" => window.focused_terminal().fold_block(),
            "block.fold-all" => window.focused_terminal().fold_all(true),
            "block.unfold-all" => window.focused_terminal().fold_all(false),
            "group.split" => window.group_split(),
            "group.add-tab" => window.group_add_tab(number("index")),
            "group.close" => window.close_focused_group(),
            "group.rename" => {
                if let Some(ArgValue::Text(name)) = invocation.get("name") {
                    window.group_rename(name);
                }
            }
            "split.new-tile" => window.new_pane(),
            "split.add-column" => window.add_column(),
            "split.move-to-own-tab" => window.move_to_own_tab(),
            "split.move-tile-left" => window.move_tile(FocusDir::Left),
            "split.move-tile-right" => window.move_tile(FocusDir::Right),
            "split.move-tile-up" => window.move_tile(FocusDir::Up),
            "split.move-tile-down" => window.move_tile(FocusDir::Down),
            "split.focus-left" => window.focus_tile(FocusDir::Left),
            "split.focus-right" => window.focus_tile(FocusDir::Right),
            "split.focus-up" => window.focus_tile(FocusDir::Up),
            "split.focus-down" => window.focus_tile(FocusDir::Down),
            "split.focus-previous" => window.focus_reading(false),
            "split.focus-next" => window.focus_reading(true),
            other => crate::log!("command", "{other} does nothing yet"),
        }
    }
}

/// The value after this one, and after the last the first.
fn next_of(values: &[&'static str], now: &str) -> &'static str {
    let at = values.iter().position(|value| *value == now);
    values[at.map_or(0, |at| (at + 1) % values.len())]
}

/// The action behind a notification, and who shows those.
const SHOW_TERMINAL: &str = "show-terminal";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

fn notification_id(terminal: u64) -> String {
    format!("terminal-{terminal}")
}

fn action_name(command: &str) -> String {
    command.replace('.', "-")
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < f64::EPSILON
}

/// Repeated steps leave dust behind the second decimal.
fn hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// In the config's range, in the slider's 5 % steps.
fn round_opacity(opacity: f64) -> f64 {
    hundredths((opacity.clamp(MIN_OPACITY, MAX_OPACITY) * 20.0).round() / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::hidden_window;

    #[test]
    fn opacity_stays_in_range_in_steps_of_five_percent() {
        assert_eq!(round_opacity(0.63), 0.65);
        assert_eq!(round_opacity(0.62), 0.60);
        assert_eq!(round_opacity(0.0), 0.50);
        assert_eq!(round_opacity(2.0), 1.00);
        assert_eq!(round_opacity(0.5 + 0.05 + 0.05), 0.60);
    }

    #[gtk::test]
    fn an_opacity_the_slider_has_shown_is_still_saved() {
        let ui = hidden_window();
        let state = ui.state();
        state.preview_opacity(0.6);
        assert_eq!((state.opacity(), state.config().opacity), (0.6, 0.85));
        state.set_opacity(0.6);
        assert_eq!((state.opacity(), state.config().opacity), (0.6, 0.6));
    }

    #[gtk::test]
    fn a_program_gets_the_keys_that_are_for_the_command_box() {
        let ui = hidden_window();
        let accelerators = ui.state().accelerators.borrow();
        let kept = |key: &str| {
            let key = gtk::accelerator_parse(key).expect("a key");
            accelerators.iter().any(|it| (it.key, it.mods) == key)
        };
        assert!(kept("<Control><Shift>v") && kept("<Control>Page_Up"));
        assert!(!kept("<Control>Up") && !kept("<Control>Down"));
        // These are about the list of blocks, which a full-screen program hides.
        let in_full_screen = |key: &str| {
            let key = gtk::accelerator_parse(key).expect("a key");
            let mut all = accelerators.iter();
            all.any(|it| (it.key, it.mods) == key && it.in_full_screen)
        };
        assert!(kept("<Shift>Page_Up") && !in_full_screen("<Shift>Page_Up"));
        assert!(!in_full_screen("<Control><Shift>r"));
        assert!(in_full_screen("<Control><Shift>v"));
    }

    #[gtk::test]
    fn the_switch_for_a_list_reaches_every_terminal() {
        let ui = hidden_window();
        let state = ui.state();
        assert!(state.shared.stop_if_one_fails.get(), "on from the start");
        state.dispatch(Caller::Ui, Invocation::new("terminal.when-one-fails-next"));
        assert!(!state.shared.stop_if_one_fails.get());
        assert_eq!(state.config().when_one_fails, "go-on");
        let stop = Invocation::new("terminal.when-one-fails").arg("value", "stop");
        state.dispatch(Caller::Ui, stop);
        assert!(state.shared.stop_if_one_fails.get());
    }

    #[gtk::test]
    fn sizes_step_and_stop_at_their_ends() {
        let ui = hidden_window();
        let state = ui.state();
        let run = |name: &str| state.dispatch(Caller::Ui, Invocation::new(name));
        for _ in 0..40 {
            run("view.text-zoom-in");
            run("view.scale-down");
            run("view.split-gap-larger");
        }
        assert_eq!(state.look.text_zoom(), MAX_TEXT_ZOOM);
        assert_eq!(state.scale(), MIN_SCALE);
        assert_eq!(state.split_gap(), MAX_SPLIT_GAP);
        for name in ["view.text-zoom-reset", "view.scale-reset"] {
            run(name);
        }
        run("view.scale-up");
        assert_eq!(state.config().scale, 1.05);
        assert_eq!(state.config().text_zoom, 1.0);
    }

    /// A key has one command. Taking it from a default leaves that command its
    /// other keys.
    #[gtk::test]
    fn a_shortcut_moves_from_one_command_to_another() {
        let ui = hidden_window();
        let state = ui.state();
        let keys = |command: &str| state.config().accelerators(command);
        state.set_shortcut("<Shift><Control>v", "split.focus-up");
        assert_eq!(keys("split.focus-up"), ["<Shift><Control>v"]);
        assert_eq!(keys("terminal.paste"), ["<Shift>Insert"]);
        state.set_shortcut("<Alt>p", "terminal.paste");
        assert_eq!(keys("terminal.paste"), ["<Shift>Insert", "<Alt>p"]);
        state.remove_shortcut("<Shift>Insert");
        state.remove_shortcut("<Alt>p");
        assert!(keys("terminal.paste").is_empty());
        state.reset_shortcut("terminal.paste");
        assert_eq!(keys("terminal.paste").len(), 2);
        state.reset_all_shortcuts();
        assert!(keys("split.focus-up").is_empty());
        assert!(state.config().shortcuts.is_empty());
        state.set_shortcut("<Alt>p", "group.rename");
        assert!(state.config().shortcuts.is_empty(), "it needs a name");
    }
}
