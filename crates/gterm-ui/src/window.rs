// SPDX-License-Identifier: GPL-3.0-or-later
// After gimbal-text bdf9adb crates/gt-ui/src/window.rs
//! One window: its tabs, the groups and columns they form, and the terminals
//! in them.
//!
//! `gterm_core::workspace` decides what goes where. This keeps the terminals,
//! shows what the model says, and asks before it ends a program.

mod find;
mod menus;
mod news;
#[cfg(test)]
pub mod tests;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::app::State;
use crate::header::Header;
use crate::look::blur::Blur;
use crate::look::tokens::{DEFAULT_H, DEFAULT_W, scaled};
use crate::split::{SplitView, TileInfo};
use crate::terminal::{Notice, Start, TerminalTile};
use crate::title_bar::{
    TitleBarShell, WindowDecoration, compositor_draws_title_bars, gtk_client_decorated,
    title_bar_shell, window_decoration,
};
use gterm_core::APP_NAME;
use gterm_core::command::{Caller, Invocation};
use gterm_core::config::TitleBarMode;
use gterm_core::news::Mark;
use gterm_core::tabs::{OpenTab, OpenWindow};
use gterm_core::workspace::{
    self, AddColumn, Drop, FocusDir, GroupId, SplitLayout, TabId, WorkspaceError, add_column_plan,
};

/// A pill, as the header draws it: one tab, or a group with its panes.
pub struct GroupView {
    pub id: GroupId,
    pub title: String,
    pub tooltip: String,
    pub active: bool,
    pub selected: bool,
    pub split: bool,
    /// What happened in it since somebody last looked.
    pub mark: Option<Mark>,
}

pub struct TerminalWindow {
    window: gtk::ApplicationWindow,
    state: Rc<State>,
    title_bar: TitleBarMode,
    compositor_can_draw: bool,
    header: Rc<Header>,
    /// Holds the terminal that shows, or the split view.
    area: gtk::Box,
    split_view: RefCell<Option<Rc<SplitView>>>,
    /// A split that is turning into a single terminal, until the motion ends.
    dissolving: RefCell<Option<Rc<SplitView>>>,
    shown_group: Cell<Option<GroupId>>,
    model: RefCell<workspace::Window>,
    /// In no order. The model has the order.
    terminals: RefCell<Vec<Rc<TerminalTile>>>,
    find: find::Find,
    toast: adw::ToastOverlay,
    blur: RefCell<Blur>,
    /// The window may go: nothing runs in it, or the person said so.
    closing: Cell<bool>,
    /// It goes because its terminals were closed.
    emptied: Cell<bool>,
    /// A question is up.
    asking: Cell<bool>,
    /// On the tests' display no window is ever in front.
    #[cfg(test)]
    pretends_active: Cell<bool>,
}

fn id_of(terminal: &TerminalTile) -> TabId {
    TabId::from_raw(terminal.id())
}

impl TerminalWindow {
    /// A window with one terminal.
    pub fn new(state: &Rc<State>, application: &adw::Application, start: Start) -> Rc<Self> {
        let first = TerminalTile::new(state.next_tab_id(), start, &state.shared);
        let model = workspace::Window::new(id_of(&first));
        Self::with(state, application, vec![first], model)
    }

    /// A window that was open before. None if it had no terminal.
    pub fn again(
        state: &Rc<State>,
        application: &adw::Application,
        saved: OpenWindow,
    ) -> Option<Rc<Self>> {
        let mut terminals = Vec::new();
        let mut open = |tab: OpenTab| {
            let start = Start { tab, program: None };
            let terminal = TerminalTile::new(state.next_tab_id(), start, &state.shared);
            let id = id_of(&terminal);
            terminals.push(terminal);
            id
        };
        let groups = saved.groups.into_iter();
        let groups = groups.map(|group| group.map(&mut open)).collect();
        let model = workspace::Window::restored(groups, saved.focused)?;
        Some(Self::with(state, application, terminals, model))
    }

    /// What the next start needs to know of it.
    pub fn to_keep(&self) -> OpenWindow {
        let (groups, focused) = self.model.borrow().saved();
        let tab = |id| self.terminal(id).map(|it| it.to_keep()).unwrap_or_default();
        OpenWindow {
            groups: groups.into_iter().map(|group| group.map(tab)).collect(),
            focused,
        }
    }

    /// A window with these terminals, which the model knows.
    fn with(
        state: &Rc<State>,
        application: &adw::Application,
        terminals: Vec<Rc<TerminalTile>>,
        model: workspace::Window,
    ) -> Rc<Self> {
        let scale = state.scale();
        let title_bar = state.title_bar_mode();
        let compositor_can_draw = compositor_draws_title_bars();
        let window = if title_bar_shell(title_bar, compositor_can_draw) == TitleBarShell::Gimbal {
            adw::ApplicationWindow::builder()
                .application(application)
                .title(APP_NAME)
                .build()
                .upcast::<gtk::ApplicationWindow>()
        } else {
            // Without a title bar of its own, GTK leaves it to the compositor.
            gtk::ApplicationWindow::builder()
                .application(application)
                .title(APP_NAME)
                .build()
        };
        window.set_default_size(
            scaled(f64::from(DEFAULT_W), scale),
            scaled(f64::from(DEFAULT_H), scale),
        );
        window.add_css_class("gimbal-look");

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let toast = adw::ToastOverlay::new();
        toast.set_child(Some(&root));
        if let Some(window) = window.downcast_ref::<adw::ApplicationWindow>() {
            window.set_content(Some(&toast));
        } else {
            window.set_child(Some(&toast));
        }
        let header = Header::new();
        root.append(header.widget());
        let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        area.set_hexpand(true);
        area.set_vexpand(true);
        let find = find::Find::new();
        let over = gtk::Overlay::new();
        over.set_child(Some(&area));
        over.add_overlay(&find.panel);
        root.append(&over);

        let ui = Rc::new(Self {
            blur: RefCell::new(Blur::attach(window.upcast_ref(), scale, state.opacity())),
            window,
            state: state.clone(),
            title_bar,
            compositor_can_draw,
            header: header.clone(),
            area,
            split_view: RefCell::default(),
            dissolving: RefCell::default(),
            shown_group: Cell::default(),
            model: RefCell::new(model),
            terminals: RefCell::default(),
            find,
            toast,
            closing: Cell::new(false),
            emptied: Cell::new(false),
            asking: Cell::new(false),
            #[cfg(test)]
            pretends_active: Cell::default(),
        });
        for terminal in terminals {
            ui.adopt(terminal);
        }
        ui.wire();
        ui.wire_find(&over);
        header.wire(&ui);
        ui.show();
        ui.focus_terminal();
        ui
    }

    fn wire(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(ui) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let may_go = ui.closing.get() || ui.state.session_ending();
            let running = ui.running();
            if !may_go && !running.is_empty() {
                let weak = Rc::downgrade(&ui);
                ui.ask_to_end("Close the window?", "Close", &running, move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.close_at_once();
                    }
                });
                return glib::Propagation::Stop;
            }
            if !ui.emptied.get() {
                ui.state.window_closes(&ui);
            }
            ui.gone();
            glib::Propagation::Proceed
        });
        let weak = Rc::downgrade(self);
        self.window.connect_destroy(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.gone();
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |window| {
            if let Some(ui) = weak.upgrade().filter(|_| window.is_active()) {
                ui.state.note_focused(&ui);
                ui.look();
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_realize(move |_| {
            if let Some(ui) = weak.upgrade().filter(|ui| ui.title_bar_fell_back()) {
                crate::log!(
                    "title-bar",
                    "the desktop was asked for the title bar, but GTK draws this window's \
                     decorations; keeping the app's own buttons ({:?})",
                    ui.title_bar
                );
            }
        });

        // GTK runs a widget's controllers from the newest to the oldest
        // (gtk-4.22.4/gtk/gtkwidget.c:11974). The application's shortcuts are
        // one that the window gets when it is built (gtkwindow.c:2987-2991),
        // so this one sees a key before they do.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |controller, key, _, state| {
            let used = weak.upgrade().is_some_and(|ui| {
                ui.held(key, true, state);
                ui.program_key(controller, true)
            });
            if used {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        let weak = Rc::downgrade(self);
        keys.connect_key_released(move |controller, key, _, state| {
            if let Some(ui) = weak.upgrade() {
                ui.held(key, false, state);
                ui.program_key(controller, false);
            }
        });
        self.window.add_controller(keys);
    }

    /// If that key is one like Ctrl, the terminal under the pointer has to know.
    fn held(&self, key: gdk::Key, pressed: bool, before: gdk::ModifierType) {
        let now = held_after(key, pressed, before);
        if now != before {
            for terminal in self.terminals.borrow().iter() {
                terminal.modifiers_changed(now);
            }
        }
    }

    /// Give a running program its keys: all but the app's own shortcuts.
    fn program_key(&self, controller: &gtk::EventControllerKey, pressed: bool) -> bool {
        if self.is_gone() {
            return false;
        }
        let terminal = self.focused_terminal();
        let Some(event) = controller
            .current_event()
            .filter(|_| terminal.takes_keys())
            .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
        else {
            return false;
        };
        if pressed && self.state.is_shortcut(&event, terminal.is_full_screen()) {
            return false;
        }
        terminal.key_event(&event, pressed)
    }

    /// The window is going away, and its shells with it.
    fn gone(&self) {
        for terminal in self.terminals.take() {
            self.state.withdraw_notification(terminal.id());
        }
        self.state.unregister_window(&self.window);
    }

    /// Something may still be on its way to a window that has closed.
    pub fn is_gone(&self) -> bool {
        self.terminals.borrow().is_empty()
    }

    pub fn gtk_window(&self) -> &gtk::ApplicationWindow {
        &self.window
    }

    pub fn state(&self) -> &Rc<State> {
        &self.state
    }

    pub fn present(&self) {
        self.window.present();
    }

    fn toast(&self, text: &str) {
        self.toast.add_toast(adw::Toast::new(text));
    }

    fn decoration(&self) -> WindowDecoration {
        window_decoration(
            self.title_bar,
            self.compositor_can_draw,
            gtk_client_decorated(self.window.upcast_ref::<gtk::Window>()),
        )
    }

    /// Whether the header has Minimize, Maximize and Close.
    pub fn shows_gimbal_window_buttons(&self) -> bool {
        matches!(
            self.decoration(),
            WindowDecoration::GimbalButtons | WindowDecoration::FallbackButtons
        )
    }

    fn title_bar_fell_back(&self) -> bool {
        self.decoration() == WindowDecoration::FallbackButtons
    }

    // ----- the terminals --------------------------------------------------

    /// Hear what a new terminal has to say. The model has it already.
    fn adopt(self: &Rc<Self>, terminal: Rc<TerminalTile>) {
        let id = id_of(&terminal);
        let weak = Rc::downgrade(self);
        terminal.connect_notice(move |notice| {
            if let Some(ui) = weak.upgrade() {
                ui.heard(id, notice);
            }
        });
        self.terminals.borrow_mut().push(terminal);
    }

    fn heard(self: &Rc<Self>, id: TabId, notice: Notice) {
        match notice {
            Notice::Titled => self.renamed(id),
            Notice::Focused => {
                if self.focused_id() != id && self.terminal(id).is_some() {
                    let _ = self.edit(|model| model.focus_tab(id));
                }
            }
            Notice::Menu(x, y) => self.terminal_menu(id, x, y),
            Notice::Waits => self.state.tabs_changed(),
            Notice::Ended => self.run_is_over(id),
            Notice::Called => self.called(id),
            Notice::Command(name) => {
                self.focus_view(id);
                self.state.dispatch(Caller::Ui, Invocation::new(name));
            }
            Notice::Over => {
                // The terminal is telling us this itself, so it can't go yet.
                let weak = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.close_now(&[id]);
                    }
                });
            }
        }
    }

    /// A program or a folder changed a terminal's name. That can happen at any
    /// time, so nothing is rebuilt: a menu stays open, and a drag goes on.
    fn renamed(&self, id: TabId) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        self.state.tabs_changed();
        self.header.set_titles(&self.group_views());
        if let Some(view) = self.split_view.borrow().as_ref() {
            let tooltip = told(terminal.tooltip(), terminal.mark());
            view.set_title(id, &terminal.title(), &tooltip, terminal.mark());
        }
        self.update_title();
    }

    fn terminal(&self, id: TabId) -> Option<Rc<TerminalTile>> {
        self.terminals
            .borrow()
            .iter()
            .find(|terminal| id_of(terminal) == id)
            .cloned()
    }

    pub fn has_terminal(&self, id: TabId) -> bool {
        self.terminal(id).is_some()
    }

    pub fn focused_id(&self) -> TabId {
        self.model.borrow().focused_tab
    }

    /// The terminal the commands act on.
    pub fn focused_terminal(&self) -> Rc<TerminalTile> {
        self.terminal(self.focused_id())
            .expect("the model only names open terminals")
    }

    /// Where a new terminal starts: where the focused one is.
    pub fn current_folder(&self) -> PathBuf {
        self.focused_terminal().current_folder()
    }

    fn tab_ids(&self) -> Vec<TabId> {
        self.model.borrow().order()
    }

    pub fn tab_count(&self) -> usize {
        self.model.borrow().tab_count()
    }

    // ----- changing the model, and showing it -----------------------------

    /// Change the model, and show the result.
    fn edit<T>(
        self: &Rc<Self>,
        change: impl FnOnce(&mut workspace::Window) -> Result<T, WorkspaceError>,
    ) -> Result<T, WorkspaceError> {
        let changed = change(&mut self.model.borrow_mut());
        match &changed {
            Ok(_) => self.show(),
            Err(error) => crate::log_verbose!("window", "refused: {error}"),
        }
        changed
    }

    /// The same, with the keyboard on the focused terminal after it.
    fn edit_and_focus<T>(
        self: &Rc<Self>,
        change: impl FnOnce(&mut workspace::Window) -> Result<T, WorkspaceError>,
    ) -> Result<T, WorkspaceError> {
        let changed = self.edit(change);
        if changed.is_ok() {
            self.focus_terminal();
        }
        changed
    }

    /// The same for a command that says why it can't.
    fn edit_or_say(
        self: &Rc<Self>,
        change: impl FnOnce(&mut workspace::Window) -> Result<(), WorkspaceError>,
    ) {
        if let Err(error) = self.edit_and_focus(change) {
            self.toast(&sentence(&error));
        }
    }

    fn focus_terminal(&self) {
        // A question or the settings keep the keyboard.
        let dialog = self
            .window
            .downcast_ref::<adw::ApplicationWindow>()
            .is_some_and(|window| window.visible_dialog().is_some());
        if dialog || self.asking.get() {
            return;
        }
        if self.find.is_open() {
            self.find.entry.grab_focus_without_selecting();
        } else {
            self.focused_terminal().focus();
        }
    }

    /// Open a menu that is made for one use, at `anchor`. When it closes, the
    /// keyboard goes back to the terminal, and only then is it taken apart: GTK
    /// shows what a menu hangs on as focused too, and that would stay. What the
    /// menu runs comes later, and may take the keyboard elsewhere.
    pub fn pop_up(self: &Rc<Self>, popover: &gtk::Popover, anchor: &impl IsA<gtk::Widget>) {
        popover.set_parent(anchor);
        popover.set_has_arrow(false);
        let weak = Rc::downgrade(self);
        // Held until then, as a new header drops its old pills.
        let anchor = anchor.clone().upcast::<gtk::Widget>();
        popover.connect_closed(move |popover| {
            let (weak, popover, anchor) = (weak.clone(), popover.clone(), anchor.clone());
            glib::idle_add_local_once(move || {
                if let Some(ui) = weak.upgrade().filter(|ui| !ui.is_gone()) {
                    ui.focus_terminal();
                }
                if popover.parent().as_ref() == Some(&anchor) {
                    popover.unparent();
                }
            });
        });
        popover.popup();
    }

    pub fn focus_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(ui) = weak.upgrade().filter(|ui| !ui.is_gone()) {
                ui.focus_terminal();
            }
        });
    }

    /// The settings, over this window.
    pub fn show_settings(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        crate::settings::show(self).connect_closed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.focus_soon();
            }
        });
    }

    /// GTK takes the keyboard from a widget that moves, but only after the next
    /// frame (gtk-4.22.4/gtk/gtkwindow.c:5372, 4899). Ask for it again at once,
    /// which cancels that.
    fn keeping_keyboard(&self, change: impl FnOnce()) {
        let terminal = self.focused_terminal();
        let had = terminal.has_keyboard();
        change();
        if had {
            terminal.focus();
        }
    }

    fn show(self: &Rc<Self>) {
        self.state.tabs_changed();
        self.keeping_keyboard(|| self.show_body());
        self.look();
        self.header.refresh(self);
        self.update_title();
    }

    fn update_title(&self) {
        let title = self.focused_terminal().title();
        self.window
            .set_title(Some(&format!("{title} — {APP_NAME}")));
    }

    /// Put the focused group in the window: its terminal, or its split.
    fn show_body(self: &Rc<Self>) {
        let model = self.model.borrow().clone();
        let Some(group) = model.focused_group() else {
            return;
        };
        let focused = model.focused_tab;
        let was_shown = self.shown_group.replace(Some(group.id)) == Some(group.id);
        let existing = self.split_view.borrow().clone();

        if !group.is_split() {
            if was_shown && self.dissolving.borrow().is_some() {
                return; // on its way
            }
            if let Some(old) = self.split_view.take() {
                let weak = Rc::downgrade(self);
                let single = move |view: &Rc<SplitView>| {
                    if let Some(ui) = weak.upgrade() {
                        ui.dissolved(view, focused);
                    }
                };
                if old.group() == group.id && old.dissolve(focused, single) {
                    *self.dissolving.borrow_mut() = Some(old);
                    return;
                }
                old.release();
            }
            self.show_single(focused);
            return;
        }

        let tiles: Vec<TileInfo> = group
            .tabs
            .iter()
            .filter_map(|id| {
                let terminal = self.terminal(*id)?;
                Some(TileInfo {
                    id: *id,
                    title: terminal.title(),
                    tooltip: told(terminal.tooltip(), terminal.mark()),
                    mark: terminal.mark(),
                    body: terminal.widget(),
                })
            })
            .collect();
        if let Some(view) = existing.filter(|view| view.group() == group.id) {
            view.sync(tiles, &group.layout);
            view.set_focused(focused);
            return;
        }

        // A split that forms from the terminal that shows grows out of it.
        let formation = self.area.first_child().and_then(|child| {
            tiles
                .iter()
                .find(|tile| child == tile.body)
                .filter(|_| child.is_mapped() && child.width() > 1 && child.height() > 1)
                .map(|tile| (tile.id, child.width(), child.height()))
        });
        for old in [self.split_view.take(), self.dissolving.take()]
            .into_iter()
            .flatten()
        {
            old.release();
        }
        while let Some(child) = self.area.first_child() {
            self.area.remove(&child);
        }
        let gap = self.state.split_gap();
        let view = SplitView::new(self, group.id, tiles, &group.layout, formation, gap);
        view.set_focused(focused);
        self.area.append(view.widget());
        *self.split_view.borrow_mut() = Some(view);
    }

    fn dissolved(self: &Rc<Self>, view: &Rc<SplitView>, id: TabId) {
        let current = self
            .dissolving
            .borrow()
            .as_ref()
            .is_some_and(|shown| Rc::ptr_eq(shown, view));
        if current {
            self.keeping_keyboard(|| self.show_single(id));
        }
    }

    fn show_single(&self, id: TabId) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        if let Some(old) = self.dissolving.take() {
            old.release();
        }
        let body = terminal.widget();
        if self.area.first_child().is_some_and(|child| child == body) {
            return;
        }
        while let Some(child) = self.area.first_child() {
            self.area.remove(&child);
        }
        self.area.append(&body);
    }

    /// The pills, in order.
    pub fn group_views(&self) -> Vec<GroupView> {
        let model = self.model.borrow();
        model
            .pills
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let group = model.groups.get(id)?;
                let terminals: Vec<Rc<TerminalTile>> = group
                    .tabs
                    .iter()
                    .filter_map(|id| self.terminal(*id))
                    .collect();
                let (title, tooltip) = if group.is_split() {
                    let mut tooltip = format!("{} ({} panes)", group.title(), terminals.len());
                    for terminal in &terminals {
                        tooltip.push_str("\n• ");
                        tooltip.push_str(&terminal.title());
                    }
                    (group.title(), tooltip)
                } else {
                    let terminal = terminals.first()?;
                    (terminal.title(), terminal.tooltip())
                };
                let mark = terminals.iter().filter_map(|it| it.mark()).max();
                Some(GroupView {
                    id: *id,
                    title,
                    tooltip: told(tooltip, mark),
                    mark,
                    active: group.tabs.contains(&model.focused_tab),
                    selected: model.selection.selected.get(index) == Some(&true),
                    split: group.is_split(),
                })
            })
            .collect()
    }

    // ----- tabs and panes -------------------------------------------------

    /// Open a terminal where the focused one is. `place` puts it in the model.
    fn open(
        self: &Rc<Self>,
        place: impl FnOnce(&mut workspace::Window, TabId) -> Result<(), WorkspaceError>,
    ) {
        let terminal = TerminalTile::new(
            self.state.next_tab_id(),
            Start::shell(&self.current_folder()),
            &self.state.shared,
        );
        let id = id_of(&terminal);
        if let Err(error) = place(&mut self.model.borrow_mut(), id) {
            crate::log!("window", "no place for a new terminal: {error}");
            return;
        }
        self.adopt(terminal);
        self.show();
        self.focus_terminal();
    }

    /// A tab of its own, next to the one that shows. Also while a split shows.
    pub fn new_tab(self: &Rc<Self>) {
        self.open(|model, id| {
            let shown = model.focused_pill_index();
            model.add_standalone(id, shown);
            Ok(())
        });
    }

    /// A pane in the tab that shows: beside its terminal, and from then on in
    /// the shortest column.
    pub fn new_pane(self: &Rc<Self>) {
        self.open(workspace::Window::show_in_new_tile);
    }

    /// One more column. It takes the last pane of the tallest one, or a new
    /// terminal if every column has just one.
    pub fn add_column(self: &Rc<Self>) {
        let plan = self
            .model
            .borrow()
            .focused_group()
            .map(|group| add_column_plan(&group.layout.columns));
        match plan {
            Some(AddColumn::NewTab) => self.open(|model, id| model.add_column(Some(id))),
            Some(AddColumn::Take(_)) => self.edit_or_say(|model| model.add_column(None)),
            None => {}
        }
    }

    pub fn move_to_own_tab(self: &Rc<Self>) {
        self.edit_or_say(|model| model.move_to_own_tab(model.focused_tab));
    }

    /// The next or the previous terminal, through every tab and pane.
    pub fn next_tab(self: &Rc<Self>, forward: bool) {
        let order = self.tab_ids();
        let focused = self.focused_id();
        let at = order.iter().position(|id| *id == focused).unwrap_or(0);
        let step = if forward { 1 } else { order.len() - 1 };
        self.focus_view(order[(at + step) % order.len()]);
    }

    pub fn focus_view(self: &Rc<Self>, id: TabId) {
        let _ = self.edit_and_focus(|model| model.focus_tab(id));
    }

    pub fn focus_tile(self: &Rc<Self>, direction: FocusDir) {
        let _ = self.edit_and_focus(|model| model.focus_dir(direction));
    }

    pub fn focus_reading(self: &Rc<Self>, forward: bool) {
        let _ = self.edit_and_focus(|model| model.focus_reading(forward));
    }

    pub fn move_tile(self: &Rc<Self>, direction: FocusDir) {
        let _ = self.edit_and_focus(|model| model.move_tile(direction));
    }

    pub fn move_tab(self: &Rc<Self>, from: usize, to: usize) {
        let _ = self.edit_and_focus(|model| model.pill_move(from, to));
    }

    pub fn group_split(self: &Rc<Self>) {
        self.edit_or_say(|model| model.group_split().map(|_| ()));
    }

    /// Move the focused terminal into the pill at `target`.
    pub fn group_add_tab(self: &Rc<Self>, target: usize) {
        self.edit_or_say(|model| model.group_add_tab(target));
    }

    pub fn group_rename(self: &Rc<Self>, name: &str) {
        self.edit_or_say(|model| model.group_rename(name));
    }

    /// A click on a pill, with Ctrl or Shift held to select several.
    pub fn pill_clicked(self: &Rc<Self>, id: GroupId, ctrl: bool, shift: bool) {
        let _ = self.edit_and_focus(|model| {
            let index = model
                .pill_index(id)
                .ok_or(WorkspaceError::NoSuchGroup(id))?;
            if ctrl {
                model.pill_ctrl_click(index)
            } else if shift {
                model.pill_shift_click(index)
            } else {
                model.pill_click(index)
            }
        });
    }

    /// A pane was dropped somewhere else in its split.
    pub fn split_drop(self: &Rc<Self>, group: GroupId, from: TabId, drop: Drop) -> bool {
        self.edit_and_focus(|model| {
            let shown = model.focused_group().map(|group| group.id);
            if shown != Some(group) || model.group_of(from).map(|group| group.id) != shown {
                return Err(WorkspaceError::NoSuchTab(from));
            }
            model.apply_tile_drop(from, drop)
        })
        .is_ok()
    }

    /// Borders were pushed: the columns have new widths and heights.
    pub fn split_sizes(self: &Rc<Self>, group: GroupId, layout: SplitLayout) {
        let _ = self.edit(|model| {
            let current = model
                .groups
                .get_mut(&group)
                .filter(|current| current.layout.columns == layout.columns)
                .ok_or(WorkspaceError::NoSuchGroup(group))?;
            current.layout = layout;
            Ok(())
        });
    }

    // ----- closing --------------------------------------------------------

    /// The commands that run in these terminals now.
    fn running_in(&self, ids: &[TabId]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| self.terminal(*id)?.running_command())
            .collect()
    }

    /// The commands that run in this window now.
    pub fn running(&self) -> Vec<String> {
        self.running_in(&self.tab_ids())
    }

    pub fn close_focused(self: &Rc<Self>) {
        self.close_view(self.focused_id());
    }

    /// Close one terminal, after a question if something still runs in it.
    pub fn close_view(self: &Rc<Self>, id: TabId) {
        let running = self.running_in(&[id]);
        let weak = Rc::downgrade(self);
        self.ask_to_end("Close the terminal?", "Close", &running, move || {
            if let Some(ui) = weak.upgrade() {
                ui.close_now(&[id]);
            }
        });
    }

    /// The ✕ on a pill. It needn't be the pill that shows.
    pub fn close_pill(self: &Rc<Self>, id: GroupId) {
        let Some(group) = self.model.borrow().group(id).cloned() else {
            return;
        };
        if let [only] = group.tabs[..] {
            self.close_view(only);
            return;
        }
        let count = group.tabs.len();
        let mut body = if count == self.tab_count() {
            format!("This closes the window and its {count} panes.")
        } else {
            format!("This closes its {count} panes.")
        };
        let running = self.running_in(&group.tabs);
        if !running.is_empty() {
            body = format!("{body}\n\n{}", running_body(&running));
        }
        let weak = Rc::downgrade(self);
        self.ask(
            &format!("Close {}?", group.title()),
            &body,
            "Close Group",
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.close_now(&group.tabs);
                }
            },
        );
    }

    pub fn close_focused_group(self: &Rc<Self>) {
        let shown = self.model.borrow().focused_group().map(|group| group.id);
        if let Some(id) = shown {
            self.close_pill(id);
        }
    }

    /// Close terminals without a question. The keyboard stays where it is,
    /// unless one of them had it. The last one takes the window with it.
    fn close_now(self: &Rc<Self>, ids: &[TabId]) {
        let open: Vec<TabId> = ids
            .iter()
            .copied()
            .filter(|id| self.terminal(*id).is_some())
            .collect();
        if open.is_empty() {
            return;
        }
        if open.len() == self.tab_count() {
            self.emptied.set(true);
            self.close_at_once();
            return;
        }
        let focused = self.focused_id();
        for id in &open {
            if let Err(error) = remove_tile(&mut self.model.borrow_mut(), *id) {
                crate::log!("window", "cannot close {id}: {error}");
            }
        }
        for id in &open {
            self.state.withdraw_notification(id.raw());
        }
        // Shown first, so that a closing pane's widget has left the window.
        self.show();
        self.terminals
            .borrow_mut()
            .retain(|terminal| !open.contains(&id_of(terminal)));
        if self.focused_id() != focused {
            self.focus_terminal();
        }
    }

    /// Close the window without a question.
    pub fn close_at_once(&self) {
        self.closing.set(true);
        if self.window.is_realized() {
            self.window.close();
        } else {
            self.window.destroy(); // it was about to be shown
        }
    }

    /// Go on with what ends these commands, if the person says so. With nothing
    /// to end, there is no question.
    pub fn ask_to_end(
        self: &Rc<Self>,
        title: &str,
        yes: &str,
        running: &[String],
        then: impl FnOnce() + 'static,
    ) {
        if running.is_empty() {
            then();
        } else {
            self.present();
            self.ask(title, &running_body(running), yes, then);
        }
    }

    pub fn ask(self: &Rc<Self>, title: &str, body: &str, yes: &str, then: impl FnOnce() + 'static) {
        if self.asking.replace(true) {
            return; // one question at a time
        }
        let dialog = adw::AlertDialog::new(Some(title), Some(body));
        dialog.add_responses(&[("cancel", "Cancel"), ("close", yes)]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |response| {
                if let Some(ui) = weak.upgrade() {
                    ui.asking.set(false);
                    ui.focus_soon();
                }
                if response == "close" {
                    then();
                }
            },
        );
    }

    // ----- the look -------------------------------------------------------

    pub fn set_scale(self: &Rc<Self>, scale: f64) {
        for terminal in self.terminals.borrow().iter() {
            terminal.set_scale(scale);
        }
        self.blur.borrow_mut().set_scale(scale);
        self.ui_text_changed();
    }

    pub fn ui_text_changed(self: &Rc<Self>) {
        if let Some(view) = self.split_view.borrow().as_ref() {
            view.update_metrics();
        }
        self.header.refresh(self);
    }

    pub fn split_gap_changed(&self) {
        if let Some(view) = self.split_view.borrow().as_ref() {
            view.set_gap(self.state.split_gap());
        }
    }

    pub fn set_opacity(&self, opacity: f64) {
        self.blur.borrow_mut().set_opacity(opacity);
    }

    /// One of the settings all terminals go by has changed.
    pub fn settings_changed(&self) {
        for terminal in self.terminals.borrow().iter() {
            terminal.settings_changed();
        }
    }

    pub fn restyle(&self) {
        for terminal in self.terminals.borrow().iter() {
            terminal.restyle();
        }
    }
}

/// The modifiers that are held after this key. Its event only has those from before it.
fn held_after(key: gdk::Key, pressed: bool, before: gdk::ModifierType) -> gdk::ModifierType {
    use gdk::Key;
    let this = match key {
        Key::Control_L | Key::Control_R => gdk::ModifierType::CONTROL_MASK,
        Key::Shift_L | Key::Shift_R => gdk::ModifierType::SHIFT_MASK,
        _ => return before,
    };
    if pressed {
        before | this
    } else {
        before - this
    }
}

/// A tooltip, with what happened in there.
fn told(mut tooltip: String, mark: Option<Mark>) -> String {
    if let Some(mark) = mark {
        tooltip = format!("{}\n{tooltip}", mark.says());
    }
    tooltip
}

/// Take a terminal out of the model. The focus stays where it is, unless it was
/// on that one.
fn remove_tile(model: &mut workspace::Window, id: TabId) -> Result<(), WorkspaceError> {
    let focused = model.focused_tab;
    let alone = model
        .group_of(id)
        .is_some_and(|group| group.tabs.len() == 1);
    if alone {
        model.focus_tab(id)?;
        model.group_close()?;
    } else {
        model.tab_close(id)?;
    }
    if focused != id {
        model.focus_tab(focused)?;
    }
    Ok(())
}

/// What the model refused, for a person.
fn sentence(error: &WorkspaceError) -> String {
    match error {
        WorkspaceError::NotEnoughTabs { .. } => {
            "Select two or more tabs first: hold Ctrl and click them".to_string()
        }
        WorkspaceError::GroupNotSplit => "This tab has only one pane".to_string(),
        other => {
            let text = other.to_string();
            let mut letters = text.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
                .unwrap_or_default()
        }
    }
}

/// What still runs, for a dialog that is about to end it.
fn running_body(running: &[String]) -> String {
    match running {
        [one] => format!("“{one}” is still running. Closing ends it."),
        many => {
            let mut body = format!(
                "{} programs are still running. Closing ends them:",
                many.len()
            );
            for one in many {
                body.push_str("\n• ");
                body.push_str(one);
            }
            body
        }
    }
}
