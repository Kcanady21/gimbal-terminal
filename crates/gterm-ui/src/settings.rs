// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/settings.rs
//! The Settings dialog.
//!
//! Every control dispatches a named command through `State`; the dialog never
//! writes `config.toml` itself.

use std::rc::Rc;

use adw::prelude::*;
use gtk::pango;

use crate::header::{SizeKind, gap_row, opacity_row, size_row};
use crate::look::tokens::{GAP_L, GAP_M, GAP_S, scaled};
use crate::shortcuts;
use crate::title_bar::compositor_draws_title_bars;
use crate::window::TerminalWindow;
use gterm_core::command::{Caller, Invocation};
use gterm_core::config::{
    FAILS_GO_ON, FAILS_STOP, NEWEST_BOTTOM, NEWEST_TOP, NOTIFY_1_MIN, NOTIFY_10_S, NOTIFY_NEVER,
    OFF, ON, READING_GRAY, READING_PAPER, READING_THEME,
};

/// The dialog's design width and height at scale 1.00. Both are clamped to the
/// window, so the dialog always fits and its own pages scroll.
const DESIGN_W: f64 = 820.0;
const DESIGN_H: f64 = 640.0;

/// The pages in order, by the stack's name and the switcher's label.
const PAGES: [(&str, &str); 4] = [
    ("appearance", "Appearance"),
    ("window", "Window"),
    ("snippets", "Snippets"),
    ("shortcuts", "Shortcuts"),
];

/// Open Settings for this window.
pub fn show(ui: &Rc<TerminalWindow>) -> adw::Dialog {
    let state = ui.state().clone();
    let scale = state.scale();
    let window = ui.gtk_window();
    let max_w = (f64::from(window.width()) - f64::from(scaled(GAP_M, scale)) * 2.0).max(320.0);
    let max_h = (f64::from(window.height()) - f64::from(scaled(GAP_M, scale)) * 2.0).max(240.0);

    let dialog = adw::Dialog::new();
    dialog.set_title("Settings");
    dialog.add_css_class("gl-settings-dialog");
    dialog.set_content_width((scaled(DESIGN_W, scale) as f64).min(max_w) as i32);
    dialog.set_content_height((scaled(DESIGN_H, scale) as f64).min(max_h) as i32);

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    let stack = adw::ViewStack::new();
    let (switcher_scroll, switcher_row) = settings_switcher(&stack);
    header.set_title_widget(Some(&switcher_scroll));
    toolbar.add_top_bar(&header);

    let appearance = page(scale);
    appearance.box_.append(&section_label("Sizes"));
    appearance.box_.append(&size_row(ui, SizeKind::Scale));
    appearance.box_.append(&size_row(ui, SizeKind::UiText));
    appearance.box_.append(&size_row(ui, SizeKind::Text));
    appearance.box_.append(&gap_row(ui));
    appearance.box_.append(&section_label("Window"));
    appearance.box_.append(&opacity_row(ui));
    appearance.box_.append(&section_label("Reading"));
    appearance.box_.append(&reading_row(ui));
    appearance.box_.append(&section_label("Commands"));
    appearance.box_.append(&newest_row(ui));
    appearance.box_.append(&fails_row(ui));
    appearance.box_.append(&on_off_row(
        ui,
        "Suggest from the History",
        "terminal.suggestions",
    ));
    appearance
        .box_
        .append(&on_off_row(ui, "Explain Commands", "terminal.explanations"));
    appearance.box_.append(&section_label("Notifications"));
    appearance.box_.append(&notify_row(ui));
    appearance.box_.append(&on_off_row(
        ui,
        "Programs May Ask for Me",
        "terminal.program-calls",
    ));
    appearance.box_.append(&section_label("Fonts"));
    appearance.box_.append(&font_row(ui, false));
    appearance.box_.append(&font_row(ui, true));

    let window_page = page(scale);
    window_page.box_.append(&windows_page(ui));

    let snippets_page = page(scale);
    snippets_page.box_.append(&crate::snippets::page(ui));

    let (shortcut_body, editor_shortcuts, keys) = shortcuts::page(ui);
    dialog.add_controller(keys);
    {
        let editor = editor_shortcuts.clone();
        dialog.connect_closed(move |_| editor.abandon_capture());
    }
    let shortcut_page = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_S, scale));
    let margin = scaled(GAP_L, scale);
    shortcut_page.set_margin_top(margin);
    shortcut_page.set_margin_bottom(margin);
    shortcut_page.set_margin_start(margin);
    shortcut_page.set_margin_end(margin);
    shortcut_page.append(&shortcuts::reset_all_button(&editor_shortcuts));
    shortcut_page.append(&shortcut_body);

    stack.add_titled(&appearance.scroller, Some("appearance"), "Appearance");
    stack.add_titled(&window_page.scroller, Some("window"), "Window");
    stack.add_titled(&snippets_page.scroller, Some("snippets"), "Snippets");
    stack.add_titled(&shortcut_page, Some("shortcuts"), "Shortcuts");
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    let parent: gtk::Widget = ui.gtk_window().clone().upcast();
    log_switcher(&dialog, &switcher_row, &switcher_scroll);
    dialog.present(Some(&parent));
    crate::log!(
        "settings",
        "opened (the desktop {} offer a title bar)",
        if compositor_draws_title_bars() {
            "can"
        } else {
            "cannot"
        }
    );
    dialog
}

/// The header's page switcher: Gimbal Terminal's own `gl-segment` row, with labels
/// only so no page gets libadwaita's stand-in icon. It scrolls sideways when
/// the dialog is too narrow for every label, so a label is never cut
/// off; the row keeps its natural width inside the scroller.
fn settings_switcher(stack: &adw::ViewStack) -> (gtk::ScrolledWindow, gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("gl-segments");
    row.add_css_class("gl-settings-switcher");
    let mut group: Option<gtk::ToggleButton> = None;
    for (name, label) in PAGES {
        let button = gtk::ToggleButton::with_label(label);
        button.add_css_class("gl-segment");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        match &group {
            Some(group) => button.set_group(Some(group)),
            None => {
                button.set_active(true);
                group = Some(button.clone());
            }
        }
        let stack = stack.clone();
        button.connect_clicked(move |_| {
            stack.set_visible_child_name(name);
        });
        row.append(&button);
    }

    let scroll = gtk::ScrolledWindow::new();
    scroll.add_css_class("gl-settings-switcher-scroll");
    scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    scroll.set_propagate_natural_width(true);
    scroll.set_child(Some(&row));
    scroll.set_valign(gtk::Align::Center);
    (scroll, row)
}

/// Log the switcher's minimum width against the dialog's width once the
/// dialog is allocated, so the four corners can be compared in a live run.
fn log_switcher(dialog: &adw::Dialog, switcher: &gtk::Box, scroll: &gtk::ScrolledWindow) {
    let dialog = dialog.clone();
    let switcher = switcher.clone();
    let scroll = scroll.clone();
    let tries = std::cell::Cell::new(0u32);
    gtk::glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        tries.set(tries.get() + 1);
        let width = dialog
            .child()
            .map(|child| child.width())
            .filter(|width| *width > 0)
            .unwrap_or_else(|| dialog.content_width());
        let header = scroll.width();
        if width > 0 && header > 0 {
            let (min, _, _, _) = switcher.measure(gtk::Orientation::Horizontal, -1);
            crate::log!("settings", "switcher min {min} (dialog {width})");
            if min > header {
                crate::log!("settings", "switcher scrolls (min {min} > header {header})");
            } else {
                crate::log!("settings", "switcher fits (min {min} <= header {header})");
            }
            return gtk::glib::ControlFlow::Break;
        }
        if tries.get() >= 100 {
            return gtk::glib::ControlFlow::Break;
        }
        gtk::glib::ControlFlow::Continue
    });
}

struct Page {
    scroller: gtk::ScrolledWindow,
    box_: gtk::Box,
}

fn page(scale: f64) -> Page {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_M, scale));
    let margin = scaled(GAP_L, scale);
    box_.set_margin_top(margin);
    box_.set_margin_bottom(margin);
    box_.set_margin_start(margin);
    box_.set_margin_end(margin);

    let scroller = gtk::ScrolledWindow::new();
    // A page may scroll sideways in a window too narrow for its rows, rather
    // than forcing the whole dialog past the window's edge.
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_width(false);
    scroller.set_child(Some(&box_));
    Page { scroller, box_ }
}

fn section_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("heading");
    label.set_xalign(0.0);
    label.set_margin_top(scaled(GAP_S, 1.0));
    label
}

fn note(text: &str) -> gtk::Label {
    let label = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .halign(gtk::Align::Start)
        .build();
    label.add_css_class("dim-label");
    label.add_css_class("gl-settings-note");
    label
}

fn row(label: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("gl-settings-row");
    let name = gtk::Label::new(Some(label));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.add_css_class("gl-settings-name");
    row.append(&name);
    row.append(control);
    row
}

/// The terminals' colours: the theme's, or one of the two reading schemes.
fn reading_row(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let segmented = segments(
        ui,
        &[
            (READING_THEME, "Theme"),
            (READING_GRAY, "Light on Gray"),
            (READING_PAPER, "Dark on White"),
        ],
        &ui.state().reading_colors(),
        |value| Invocation::new("view.reading-colors").arg("value", value),
    );
    row("Reading Colours", &segmented)
}

/// Where the newest command is in the list.
fn newest_row(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let current = ui.state().config().newest_block.clone();
    let segmented = segments(
        ui,
        &[(NEWEST_BOTTOM, "At the Bottom"), (NEWEST_TOP, "At the Top")],
        &current,
        |value| Invocation::new("terminal.newest-block").arg("value", value),
    );
    row("Newest Command", &segmented)
}

/// What a command that fails does to the ones after it.
fn fails_row(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let current = ui.state().config().when_one_fails.clone();
    let segmented = segments(
        ui,
        &[(FAILS_STOP, "Stop"), (FAILS_GO_ON, "Go On")],
        &current,
        |value| Invocation::new("terminal.when-one-fails").arg("value", value),
    );
    row("When One of Several Fails", &segmented)
}

/// How long a command runs before its end is told.
fn notify_row(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let current = ui.state().config().notify_after.clone();
    let segmented = segments(
        ui,
        &[
            (NOTIFY_10_S, "After 10 s"),
            (NOTIFY_1_MIN, "After 1 min"),
            (NOTIFY_NEVER, "Never"),
        ],
        &current,
        |value| Invocation::new("terminal.notify-after").arg("value", value),
    );
    row("Tell Me When a Command Ends", &segmented)
}

/// Something that is on or off.
fn on_off_row(ui: &Rc<TerminalWindow>, label: &str, command: &'static str) -> gtk::Box {
    let config = ui.state().config();
    let current = match command {
        "terminal.suggestions" => config.suggestions.clone(),
        "terminal.explanations" => config.explanations.clone(),
        "tab.bring-back" => config.bring_back_tabs.clone(),
        _ => config.program_calls.clone(),
    };
    drop(config);
    let segmented = segments(ui, &[(ON, "On"), (OFF, "Off")], &current, move |value| {
        Invocation::new(command).arg("value", value)
    });
    row(label, &segmented)
}

/// One font override as a font button plus **Desktop default**.
fn font_row(ui: &Rc<TerminalWindow>, terminal: bool) -> gtk::Box {
    let config = ui.state().config();
    let current = if terminal {
        config.text_font.clone()
    } else {
        config.font.clone()
    };
    drop(config);

    let label = if terminal {
        "Terminal Font"
    } else {
        "Interface Font"
    };
    let button = gtk::FontDialogButton::builder()
        .use_font(true)
        .use_size(false)
        .build();
    if let Some(family) = &current {
        button.set_font_desc(&pango::FontDescription::from_string(family));
    }
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(label));
    {
        let state = ui.state().clone();
        let command = if terminal {
            "view.text-font"
        } else {
            "view.interface-font"
        };
        button.connect_font_desc_notify(move |button| {
            let Some(desc) = button.font_desc() else {
                return;
            };
            let Some(family) = desc.family() else {
                return;
            };
            state.dispatch(
                Caller::Ui,
                Invocation::new(command).arg("font", family.to_string()),
            );
        });
    }

    let reset = gtk::Button::with_label("Desktop default");
    reset.add_css_class("flat");
    reset.set_valign(gtk::Align::Center);
    reset.set_tooltip_text(Some("Use the desktop's font"));
    {
        let state = ui.state().clone();
        let command = if terminal {
            "view.text-font-default"
        } else {
            "view.interface-font-default"
        };
        reset.connect_clicked(move |_| {
            state.dispatch(Caller::Ui, Invocation::new(command));
        });
    }

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, scaled(GAP_S, 1.0));
    controls.append(&button);
    controls.append(&reset);
    row(label, &controls)
}

fn windows_page(ui: &Rc<TerminalWindow>) -> gtk::Box {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, scaled(GAP_M, 1.0));
    box_.append(&on_off_row(ui, "Bring Back My Tabs", "tab.bring-back"));
    box_.append(&note(
        "What was open when Gimbal Terminal ended opens again the next time. A command that \
         was still running waits in its command box.",
    ));
    if !compositor_draws_title_bars() {
        box_.append(&note(
            "This desktop doesn't offer the title-bar protocol, so Gimbal Terminal always draws \
             its own bar and window buttons.",
        ));
        return box_;
    }
    let current = ui.state().config().title_bar.as_str();
    let segmented = segments(
        ui,
        &[("gimbal", "Gimbal's"), ("desktop", "Desktop's")],
        current,
        |value| Invocation::new("view.title-bar").arg("value", value.to_string()),
    );
    box_.append(&row("Title Bar", &segmented));
    box_.append(&note(
        "Applies to new windows. Open a new window to see the choice.",
    ));
    box_
}

/// A grouped row of toggle buttons that dispatch one command per value.
fn segments(
    ui: &Rc<TerminalWindow>,
    values: &[(&'static str, &'static str)],
    current: &str,
    invocation: impl Fn(&'static str) -> Invocation + 'static,
) -> gtk::Box {
    let segmented = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    segmented.add_css_class("gl-segments");
    let mut group: Option<gtk::ToggleButton> = None;
    for (value, label) in values {
        let button = gtk::ToggleButton::with_label(label);
        button.add_css_class("gl-segment");
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        button.set_active(current == *value);
        match &group {
            Some(group) => button.set_group(Some(group)),
            None => group = Some(button.clone()),
        }
        let state = ui.state().clone();
        let value = *value;
        let invocation = invocation(value);
        button.connect_clicked(move |_| {
            state.dispatch(Caller::Ui, invocation.clone());
        });
        segmented.append(&button);
    }
    segmented
}
