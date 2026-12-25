// SPDX-License-Identifier: GPL-3.0-or-later
//! The window that asks for a snippet's name and command, and the page of the
//! settings with all of them.

use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;

use gterm_core::command::{Caller, Invocation};
use gterm_core::snippets::{Snippet, plain};

use crate::header::accelerator_label;
use crate::look::tokens::{GAP_M, GAP_S, scaled};
use crate::window::TerminalWindow;

const HINT: &str = "Put {{two brackets}} around what changes each time. When you use the snippet, \
                    Tab goes from one such place to the next.";

/// What the person fills in. The window looks after itself; tests look in here.
#[cfg_attr(not(test), allow(dead_code))]
pub struct Form {
    pub dialog: adw::AlertDialog,
    pub name: gtk::Entry,
    pub command: gtk::TextBuffer,
}

/// Ask for a new snippet, with this command to start from, or for the changes to an
/// old one.
pub fn ask(ui: &Rc<TerminalWindow>, old: Option<Snippet>, command: &str) -> Form {
    let scale = ui.state().scale();
    let title = if old.is_some() {
        "Change Snippet"
    } else {
        "Save as Snippet"
    };
    let dialog = adw::AlertDialog::new(Some(title), None);
    dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    dialog.set_prefer_wide_layout(true);

    let form = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    let name = gtk::Entry::new();
    name.set_placeholder_text(Some("Name"));
    name.set_activates_default(true);
    name.update_property(&[gtk::accessible::Property::Label("Name")]);
    form.append(&name);

    let view = gtk::TextView::new();
    view.add_css_class("gl-snippet-command");
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_accepts_tab(false);
    view.update_property(&[gtk::accessible::Property::Label("Command")]);
    let buffer = view.buffer();
    let scroller = gtk::ScrolledWindow::new();
    scroller.add_css_class("gl-snippet-frame");
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_min_content_height(scaled(4.0 * GAP_M, scale));
    scroller.set_max_content_height(scaled(16.0 * GAP_M, scale));
    scroller.set_child(Some(&view));
    form.append(&scroller);

    let note = |text: &str| {
        let note = gtk::Label::new(Some(text));
        note.add_css_class("gl-menu-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        note
    };
    form.append(&note(HINT));
    let taken = note("Another snippet has this name.");
    taken.set_visible(false);
    form.append(&taken);
    dialog.set_extra_child(Some(&form));

    if let Some(old) = &old {
        name.set_text(&old.name);
    }
    buffer.set_text(old.as_ref().map_or(command, |old| &old.command));

    let text = |buffer: &gtk::TextBuffer| {
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).trim().to_string()
    };
    // Only a whole one can be saved.
    let check = {
        let (dialog, name, buffer) = (dialog.downgrade(), name.clone(), buffer.clone());
        let own = old.as_ref().map(|old| old.name.clone());
        let state = ui.state().clone();
        move || {
            let new = name.text().trim().to_string();
            let is_taken = Some(&new) != own.as_ref()
                && state
                    .shared
                    .snippets
                    .borrow()
                    .iter()
                    .any(|it| it.name == new);
            taken.set_visible(is_taken);
            if let Some(dialog) = dialog.upgrade() {
                let is_whole = !new.is_empty() && !text(&buffer).is_empty();
                dialog.set_response_enabled("save", is_whole && !is_taken);
            }
        }
    };
    check();
    name.connect_changed({
        let check = check.clone();
        move |_| check()
    });
    buffer.connect_changed(move |_| check());

    let weak = Rc::downgrade(ui);
    let (from_name, from_buffer) = (name.clone(), buffer.clone());
    dialog.connect_response(None, move |_, response| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        if response == "save" {
            let new = Snippet {
                name: from_name.text().trim().to_string(),
                command: text(&from_buffer),
            };
            if let Err(error) = ui.state().save_snippet(old.as_ref(), &new) {
                tell(&ui, "The snippet couldn't be saved", &error.to_string());
            }
        }
        ui.focus_soon();
    });
    dialog.present(Some(ui.gtk_window()));
    name.grab_focus();
    Form {
        dialog,
        name,
        command: buffer,
    }
}

fn tell(ui: &Rc<TerminalWindow>, title: &str, body: &str) {
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_response("close", "Close");
    dialog.present(Some(ui.gtk_window()));
}

/// Delete the snippet with this name, after a question.
pub fn delete(ui: &Rc<TerminalWindow>, name: &str) {
    let snippet = {
        let all = ui.state().shared.snippets.borrow();
        all.iter().find(|it| it.name == name).cloned()
    };
    let Some(snippet) = snippet else {
        return;
    };
    let title = format!("Delete “{}”?", snippet.name);
    let weak = Rc::downgrade(ui);
    ui.ask(&title, &plain(&snippet.command), "Delete", move || {
        if let Some(ui) = weak.upgrade()
            && let Err(error) = ui.state().delete_snippet(&snippet)
        {
            tell(&ui, "The snippet couldn't be deleted", &error.to_string());
        }
    });
}

/// The settings' page: every snippet, to be changed or deleted, and a new one.
pub fn page(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let scale = ui.state().scale();
    let page = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_M, scale));
    let new = gtk::Button::with_label("New Snippet…");
    new.set_halign(gtk::Align::Start);
    let state = ui.state().clone();
    new.connect_clicked(move |_| state.dispatch(Caller::Ui, Invocation::new("snippet.new")));
    page.append(&new);
    let list = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    page.append(&list);

    let problem = ui.state().shared.read_snippets();
    let (weak, shown) = (Rc::downgrade(ui), list.downgrade());
    let fill = move || {
        let (Some(ui), Some(list)) = (weak.upgrade(), shown.upgrade()) else {
            return false;
        };
        while let Some(row) = list.first_child() {
            list.remove(&row);
        }
        let all = ui.state().shared.snippets.borrow().clone();
        if all.is_empty() {
            let text = problem.as_ref().map_or_else(
                || how_to_start(&ui),
                |why| format!("The snippets can't be read. {why}"),
            );
            let note = gtk::Label::new(Some(&text));
            note.add_css_class("gl-menu-note");
            note.set_xalign(0.0);
            note.set_wrap(true);
            list.append(&note);
        }
        for snippet in &all {
            list.append(&row(&ui, snippet));
        }
        true
    };
    fill();
    ui.state().shared.connect_snippets(fill);
    page
}

fn how_to_start(ui: &Rc<TerminalWindow>) -> String {
    let key = ui.state().config().accelerator("terminal.find-command");
    let key = key.map_or("Find a Command in the menu".to_string(), |key| {
        accelerator_label(&key)
    });
    format!(
        "There are no snippets yet. Save a command you use often, and find it again in the \
         command box with {key}, or with Tab after the start of its name."
    )
}

fn row(ui: &Rc<TerminalWindow>, snippet: &Snippet) -> gtk::Box {
    let label = |text: &str, class: &str| {
        let label = gtk::Label::new(Some(text));
        label.add_css_class(class);
        label.set_xalign(0.0);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label
    };
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
    texts.set_hexpand(true);
    texts.append(&label(&snippet.name, "gl-choice-text"));
    let command = plain(&snippet.command).replace('\n', " ⏎ ");
    let command = label(&command, "gl-choice-about");
    command.add_css_class("code");
    texts.append(&command);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("gl-snippet");
    row.append(&texts);
    for (icon, what, command) in [
        ("document-edit-symbolic", "Change", "snippet.edit"),
        ("user-trash-symbolic", "Delete", "snippet.delete"),
    ] {
        let button = gtk::Button::from_icon_name(icon);
        button.add_css_class("flat");
        button.set_valign(gtk::Align::Center);
        let says = format!("{what} “{}”", snippet.name);
        button.set_tooltip_text(Some(&says));
        button.update_property(&[gtk::accessible::Property::Label(&says)]);
        let state = ui.state().clone();
        let invocation = Invocation::new(command).arg("name", snippet.name.clone());
        button.connect_clicked(move |_| state.dispatch(Caller::Ui, invocation.clone()));
        row.append(&button);
    }
    row
}
