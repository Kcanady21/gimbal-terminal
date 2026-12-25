// SPDX-License-Identifier: GPL-3.0-or-later
// After gimbal-text bdf9adb crates/gt-ui/src/window.rs
//! The right-click menus of a pill, of a pane's bar and of a terminal.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::TerminalWindow;
use crate::look::css::menu_panel_height;
use crate::terminal::links::Leads;
use gterm_core::command::{Caller, Invocation};
use gterm_core::workspace::{GroupId, TabId};

/// A menu at a point of `anchor`.
struct Menu {
    ui: std::rc::Weak<TerminalWindow>,
    popover: gtk::Popover,
    anchor: gtk::Widget,
    list: gtk::Box,
}

impl Menu {
    fn new(ui: &Rc<TerminalWindow>, anchor: &gtk::Widget, x: f64, y: f64) -> Self {
        let popover = gtk::Popover::new();
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        // Beside the point, GTK moves it up when there isn't enough room below.
        // Under the point it would run past the edge of the screen
        // (gtk-4.22.4/gtk/gtkpopover.c, create_popup_layout).
        popover.set_position(gtk::PositionType::Right);
        popover.set_valign(gtk::Align::Start);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("gl-menu");
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-menu-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller
            .set_max_content_height(menu_panel_height(screen_height(anchor), ui.state().scale()));
        scroller.set_child(Some(&list));
        popover.set_child(Some(&scroller));
        Self {
            ui: Rc::downgrade(ui),
            popover,
            anchor: anchor.clone(),
            list,
        }
    }

    fn open(self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.pop_up(&self.popover, &self.anchor);
        }
    }

    /// One entry. It runs after the menu has closed: what it does may take away
    /// the widget the menu hangs on.
    fn entry(&self, label: &str, enabled: bool, run: impl Fn(&Rc<TerminalWindow>) + 'static) {
        let text = gtk::Label::new(Some(label));
        text.set_xalign(0.0);
        let button = gtk::Button::new();
        button.add_css_class("gl-menu-item");
        button.set_hexpand(true);
        button.set_sensitive(enabled);
        button.set_child(Some(&text));
        let popover = self.popover.clone();
        let weak = self.ui.clone();
        let run = Rc::new(run);
        button.connect_clicked(move |_| {
            popover.popdown();
            let (weak, run) = (weak.clone(), run.clone());
            glib::idle_add_local_once(move || {
                if let Some(ui) = weak.upgrade() {
                    run(&ui);
                }
            });
        });
        self.list.append(&button);
    }

    fn note(&self, text: &str) {
        let label = gtk::Label::new(Some(text));
        label.add_css_class("gl-menu-note");
        label.set_xalign(0.0);
        self.list.append(&label);
    }

    fn rule(&self) {
        let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
        line.add_css_class("gl-rule");
        self.list.append(&line);
    }
}

/// An address or a path that fits in a menu. Its end says more than its middle.
fn short_note(text: &str) -> String {
    const LONGEST: usize = 48;
    let count = text.chars().count();
    if count <= LONGEST {
        return text.to_string();
    }
    let start: String = text.chars().take(LONGEST / 2).collect();
    let end: String = text.chars().skip(count - LONGEST / 2).collect();
    format!("{start}…{end}")
}

/// How high the screen is that this widget is on.
fn screen_height(widget: &gtk::Widget) -> i32 {
    widget
        .native()
        .and_then(|native| native.surface())
        .and_then(|surface| widget.display().monitor_at_surface(&surface))
        .map_or(0, |monitor| monitor.geometry().height())
}

fn run(ui: &Rc<TerminalWindow>, command: &str) {
    ui.state().dispatch(Caller::Ui, Invocation::new(command));
}

impl TerminalWindow {
    /// The menu of a pane's bar.
    pub fn tile_menu(self: &Rc<Self>, id: TabId, anchor: &gtk::Widget, x: f64, y: f64) {
        let menu = Menu::new(self, anchor, x, y);
        for (label, command) in [
            ("Close", "tab.close"),
            ("Move to Own Tab", "split.move-to-own-tab"),
            ("Move Left", "split.move-tile-left"),
            ("Move Right", "split.move-tile-right"),
            ("Move Up", "split.move-tile-up"),
            ("Move Down", "split.move-tile-down"),
            ("New Pane", "split.new-tile"),
            ("Add Column", "split.add-column"),
        ] {
            menu.entry(label, true, move |ui| {
                ui.focus_view(id);
                run(ui, command);
            });
        }
        menu.open();
    }

    /// The menu of a terminal's output. Whether something there can be opened is known
    /// a moment later.
    pub fn terminal_menu(self: &Rc<Self>, id: TabId, x: i32, y: i32) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let terminal = weak.upgrade().and_then(|ui| ui.terminal(id));
            let link = match &terminal {
                Some(terminal) => terminal.link_at(x.into(), y.into()).await,
                None => return,
            };
            if let Some(ui) = weak.upgrade().filter(|ui| !ui.is_gone()) {
                ui.open_terminal_menu(id, x, y, link.map(|link| link.leads));
            }
        });
    }

    fn open_terminal_menu(self: &Rc<Self>, id: TabId, x: i32, y: i32, link: Option<Leads>) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let menu = Menu::new(self, &terminal.output_widget(), x.into(), y.into());
        if let Some(leads) = link {
            let (open, copy) = match &leads {
                Leads::Address(_) => ("Open Link", "Copy Link"),
                Leads::Folder(_) => ("Open Folder", "Copy Path"),
                Leads::File { .. } => ("Open File", "Copy Path"),
            };
            menu.note(&short_note(&leads.written()));
            for (label, command) in [(open, "link.open"), (copy, "link.copy")] {
                let leads = leads.clone();
                menu.entry(label, true, move |ui| {
                    ui.focus_view(id);
                    if let Some(terminal) = ui.terminal(id) {
                        terminal.mean_link(&leads);
                        run(ui, command);
                    }
                });
            }
            menu.rule();
        }
        let on_block = |label: &str, enabled: bool, block: u64, command: &'static str| {
            let terminal = Rc::downgrade(&terminal);
            menu.entry(label, enabled, move |ui| {
                ui.focus_view(id);
                if let Some(terminal) = terminal.upgrade() {
                    terminal.act_on(block, || run(ui, command));
                }
            });
        };
        for (label, command, enabled) in [
            ("Copy", "terminal.copy", terminal.has_selection()),
            ("Paste", "terminal.paste", true),
        ] {
            menu.entry(label, enabled, move |ui| {
                ui.focus_view(id);
                run(ui, command);
            });
        }
        if let Some(block) = terminal.under(y.into()).filter(|it| it.is_command) {
            menu.rule();
            menu.note(&terminal.command_name(block.id));
            let done = !block.running;
            let fold = if block.folded {
                "Unfold Output"
            } else {
                "Fold Output"
            };
            for (label, enabled, command) in [
                ("Copy Command and Output", true, "block.copy"),
                ("Copy Command", true, "block.copy-command"),
                ("Copy Output", block.has_output, "block.copy-output"),
                ("Save as Snippet…", true, "snippet.save"),
                (
                    "Run Again",
                    done && !terminal.is_one_program(),
                    "block.run-again",
                ),
                (fold, done && block.has_output, "block.fold"),
            ] {
                on_block(label, enabled, block.id, command);
            }
            menu.rule();
            for (label, command) in [
                ("Fold All", "block.fold-all"),
                ("Unfold All", "block.unfold-all"),
            ] {
                on_block(label, true, block.id, command);
            }
        }
        menu.open();
    }

    /// The menu of a pill in the header.
    pub fn pill_menu(self: &Rc<Self>, id: GroupId, anchor: &gtk::Widget, x: f64, y: f64) {
        let views = self.group_views();
        let Some(pill) = views.iter().find(|view| view.id == id) else {
            return;
        };
        let menu = Menu::new(self, anchor, x, y);
        // These are about the pill that was clicked, so it comes to the front.
        let on_pill = move |command: &'static str| {
            move |ui: &Rc<TerminalWindow>| {
                ui.pill_clicked(id, false, false);
                run(ui, command);
            }
        };

        let selected = views.iter().filter(|view| view.selected).count();
        menu.entry("Split View", selected >= 2, |ui| run(ui, "group.split"));
        menu.entry("New Pane", true, on_pill("split.new-tile"));
        menu.note("Add to Group");
        for other in views.iter().filter(|view| view.id != id) {
            let target = other.id;
            menu.entry(&other.title, true, move |ui| {
                ui.pill_clicked(id, false, false);
                let index = ui.model.borrow().pill_index(target);
                if let Some(index) = index {
                    ui.state().dispatch(
                        Caller::Ui,
                        Invocation::new("group.add-tab").arg("index", index as i64),
                    );
                }
            });
        }
        if views.len() == 1 {
            menu.note("No other group");
        }
        if pill.split {
            menu.rule();
            menu.entry("Add Column", true, on_pill("split.add-column"));
            let weak = anchor.downgrade();
            menu.entry("Rename…", true, move |ui| {
                if let Some(anchor) = weak.upgrade() {
                    ui.rename_pill(id, &anchor);
                }
            });
        }
        let close = if pill.split { "Close Group" } else { "Close" };
        menu.entry(close, true, move |ui| ui.close_pill(id));
        menu.open();
    }

    /// A small field for the group's new name, at its pill.
    fn rename_pill(self: &Rc<Self>, id: GroupId, anchor: &gtk::Widget) {
        let Some(title) = self.model.borrow().group(id).map(|group| group.title()) else {
            return;
        };
        let popover = gtk::Popover::new();
        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        let entry = gtk::Entry::new();
        entry.set_text(&title);
        entry.set_placeholder_text(Some("Group name"));
        entry.set_width_chars(18);
        field.append(&entry);
        popover.set_child(Some(&field));
        let weak = Rc::downgrade(self);
        let weak_popover = popover.downgrade();
        entry.connect_activate(move |entry| {
            let name = entry.text().to_string();
            if let Some(popover) = weak_popover.upgrade() {
                popover.popdown();
            }
            if let Some(ui) = weak.upgrade() {
                ui.pill_clicked(id, false, false);
                ui.state().dispatch(
                    Caller::Ui,
                    Invocation::new("group.rename").arg("name", name),
                );
            }
        });
        self.pop_up(&popover, anchor);
        entry.grab_focus();
        entry.select_region(0, -1);
    }
}
