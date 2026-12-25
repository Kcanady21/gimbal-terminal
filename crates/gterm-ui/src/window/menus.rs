// SPDX-License-Identifier: GPL-3.0-or-later
// After gimbal-text bdf9adb crates/gt-ui/src/window.rs
//! The right-click menus of a pill, of a pane's bar and of a terminal.

use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::TerminalWindow;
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
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("gl-menu");
        popover.set_child(Some(&list));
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

    /// The menu of a terminal's output.
    pub fn terminal_menu(self: &Rc<Self>, id: TabId, x: i32, y: i32) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let menu = Menu::new(self, &terminal.output_widget(), x.into(), y.into());
        for (label, command, enabled) in [
            ("Copy", "terminal.copy", terminal.has_selection()),
            ("Paste", "terminal.paste", true),
        ] {
            menu.entry(label, enabled, move |ui| {
                ui.focus_view(id);
                run(ui, command);
            });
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
