// SPDX-License-Identifier: GPL-3.0-or-later
//! The command box: a small editor. Enter runs what is in it, one whole command
//! after the other.
//!
//! Bash itself splits the text (`gterm_engine::split`). Until it has, nothing is
//! run and the text stays where it is.
//!
//! When a list stops, the box stays as it is. Someone may be writing there, or
//! types the next command right after Ctrl+C, as in any terminal. A line below
//! it says what hasn't run, and brings that back.

use std::time::{Duration, Instant, SystemTime};

use sourceview5::prelude::*;

use super::input::is_ctrl_c;
use super::*;
use crate::ask::{Answer, ask};
use gterm_core::history::to_keep;
use gterm_engine::shell;
use gterm_engine::split::{Written, split};

/// Frames without a change after which the box has settled.
const SETTLED: u32 = 6;

/// Lines the box grows to before it scrolls.
pub(super) const BOX_LINES: i32 = 8;

/// How long Enter waits for bash to read the text. It needs a millisecond for
/// most, and the text goes from the box before the next frame. A long list is
/// read on, and the window doesn't wait for that.
const READ_NOW: Duration = Duration::from_millis(10);

/// How long bash may take to show what is on its line, after its prompt.
const ECHO: Duration = Duration::from_millis(50);

/// How long until what waits is looked at again. By then a session has stopped
/// waiting for a prompt that never says that it's there.
const LOOK_AGAIN: Duration = Duration::from_millis(500);

/// A command's name in a sentence isn't longer than this.
const NAME: usize = 40;

/// Under the text: what there is to say about it, and the switch for a list.
pub struct Below {
    pub row: gtk::Box,
    pub said: gtk::Label,
    /// Shows with what is said of a list that has stopped.
    pub back: gtk::Button,
    pub stop: gtk::CheckButton,
    /// Bash is reading what Enter was pressed on, since then.
    reading: Cell<Option<Instant>>,
    /// Enter was pressed once more in the meantime.
    again: Cell<bool>,
    /// What bash can't read. Enter runs it anyway if it's still the same.
    refused: RefCell<Option<String>>,
}

impl Below {
    pub fn new() -> Self {
        let said = gtk::Label::new(None);
        said.add_css_class("gl-terminal-said");
        said.set_xalign(0.0);
        said.set_wrap(true);
        said.set_visible(false);
        let back = gtk::Button::with_label("Bring Back");
        back.add_css_class("gl-terminal-back");
        back.set_focus_on_click(false);
        back.set_valign(gtk::Align::Center);
        back.set_tooltip_text(Some("Put what didn't run into the box again"));
        back.set_visible(false);
        let stop = gtk::CheckButton::with_label("Stop if one fails");
        stop.add_css_class("gl-terminal-stop");
        stop.set_focus_on_click(false);
        stop.set_halign(gtk::Align::End);
        stop.set_hexpand(true);
        stop.set_tooltip_text(Some(
            "When a command fails, the ones after it don't run and come back here",
        ));
        stop.set_visible(false);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-terminal-below");
        row.append(&said);
        row.append(&back);
        row.append(&stop);
        row.set_visible(false);
        Self {
            row,
            said,
            back,
            stop,
            reading: Cell::default(),
            again: Cell::default(),
            refused: RefCell::default(),
        }
    }

    fn show(&self) {
        self.row
            .set_visible(self.said.get_visible() || self.stop.get_visible());
    }

    /// Say something about the text, until it changes.
    pub fn say(&self, words: &str) {
        self.said.set_text(words);
        self.said.set_visible(true);
        self.back.set_visible(false);
        self.show();
    }

    /// Say what hasn't run, until something else does or it's back in the box.
    fn say_what_is_left(&self, words: &str) {
        self.say(words);
        self.back.set_visible(true);
    }

    fn say_nothing(&self) {
        self.said.set_visible(false);
        self.back.set_visible(false);
        self.show();
    }
}

impl TerminalTile {
    pub(super) fn wire_box(self: &Rc<Self>) {
        // The text view scrolls to the cursor before the box has grown around new
        // lines, in small steps that end too far down. Stop it where the last
        // line is at the bottom of the box.
        let weak = self.command_scroller.downgrade();
        self.command_scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                let Some(scroller) = weak.upgrade() else {
                    return;
                };
                let all = adjustment.upper();
                let box_height = all.min(f64::from(scroller.max_content_height()));
                if adjustment.value() > all - box_height {
                    adjustment.set_value(all - box_height);
                }
            });

        // Enter runs what is in the box. Shift+Enter is left to the editor,
        // which starts a new line.
        let enter = gtk::EventControllerKey::new();
        enter.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        enter.connect_key_pressed(move |controller, key, _, state| {
            let Some(tile) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            // Ctrl+C copies what is selected or marked. If nothing is, it can only
            // mean what runs. The box itself copies what is selected in it.
            let event = controller.current_event();
            let event = event.and_then(|event| event.downcast::<gdk::KeyEvent>().ok());
            if event.is_some_and(|event| is_ctrl_c(&event)) {
                if tile.output.has_selection() || tile.output.marked().is_some() {
                    tile.copy();
                } else if tile.is_busy() && !tile.view.buffer().has_selection() {
                    tile.interrupt();
                } else {
                    return glib::Propagation::Proceed;
                }
                return glib::Propagation::Stop;
            }
            let held = state & gtk::accelerator_get_default_mod_mask();
            let plain = held.is_empty();
            if tile.typing_key(key, held) {
                return glib::Propagation::Stop;
            }
            // Back from wherever the person was looking.
            if plain && key == gdk::Key::Escape && tile.output.back_to_newest() {
                return glib::Propagation::Stop;
            }
            if !plain || !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                return glib::Propagation::Proceed;
            }
            // An input method uses Enter to finish a word.
            let taken = controller
                .current_event()
                .is_some_and(|event| tile.view.im_context_filter_keypress(&event));
            if !taken {
                tile.run_box();
            }
            glib::Propagation::Stop
        });
        self.view.add_controller(enter);

        let buffer = self.view.buffer();
        let weak = Rc::downgrade(self);
        buffer.connect_changed(move |buffer| {
            if let Some(tile) = weak.upgrade() {
                tile.keep_cursor_in_box();
                tile.changes.set(tile.changes.get() + 1);
                tile.typing_changed();
                tile.below.refused.take();
                tile.below.stop.set_visible(buffer.line_count() > 1);
                if tile.below.back.get_visible() {
                    tile.below.show();
                } else {
                    tile.below.say_nothing();
                }
            }
        });
        let weak = Rc::downgrade(self);
        buffer.connect_cursor_position_notify(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.typing_changed();
            }
        });
        let weak = Rc::downgrade(self);
        buffer.connect_has_selection_notify(move |buffer| {
            if let Some(tile) = weak.upgrade().filter(|_| buffer.has_selection()) {
                tile.output.deselect();
                tile.output.mark(None);
            }
        });

        self.settings_changed();
        let weak = Rc::downgrade(self);
        self.below.stop.connect_toggled(move |stop| {
            // It follows the setting, too.
            if let Some(tile) = weak.upgrade()
                && stop.is_active() != tile.shared.stop_if_one_fails.get()
            {
                tile.notify(Notice::Command("terminal.when-one-fails-next"));
            }
        });
        // What is left of a list is the newest text to come back to.
        let weak = Rc::downgrade(self);
        self.below.back.connect_clicked(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.notify(Notice::Command("terminal.previous-command"));
            }
        });
    }

    /// The keys that are about what is shown while someone types. True if it was
    /// one of them.
    pub(super) fn typing_key(self: &Rc<Self>, key: gdk::Key, held: gdk::ModifierType) -> bool {
        use gdk::Key;
        let is_back = matches!(key, Key::Tab | Key::ISO_Left_Tab | Key::KP_Tab)
            && held == gdk::ModifierType::SHIFT_MASK;
        if is_back {
            return self.tab(true);
        }
        if !held.is_empty() {
            return false;
        }
        if matches!(key, Key::Tab | Key::KP_Tab) {
            return self.tab(false);
        }
        if self.completion.is_open() {
            let rows = &self.completion.rows;
            match key {
                Key::Down | Key::KP_Down => rows.go(1),
                Key::Up | Key::KP_Up => rows.go(-1),
                Key::Page_Down | Key::KP_Page_Down => rows.go(completion::ROWS),
                Key::Page_Up | Key::KP_Page_Up => rows.go(-completion::ROWS),
                Key::Return | Key::KP_Enter => self.take_chosen(),
                Key::Escape => self.close_list(),
                _ => return false,
            }
            return true;
        }
        match key {
            Key::Right | Key::KP_Right | Key::End | Key::KP_End => self.take_suggestion(),
            _ => false,
        }
    }

    pub(super) fn box_text(&self) -> String {
        let buffer = self.view.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).to_string()
    }

    /// Keep the line with the cursor in the box after its text has changed. GTK
    /// scrolls there only once, by the height the box had before and by as much
    /// of a paste as it had measured (gtk-4.22.4/gtk/gtktextview.c:4899).
    fn keep_cursor_in_box(self: &Rc<Self>) {
        if self.box_frames.replace(SETTLED) > 0 {
            return; // it is at it
        }
        let weak = Rc::downgrade(self);
        let before = Cell::new(0.0);
        self.view.add_tick_callback(move |view, _| {
            let Some(tile) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let adjustment = tile.command_scroller.vadjustment();
            let all = adjustment.upper();
            if before.replace(all) != all {
                tile.box_frames.set(SETTLED);
            }
            let height = f64::from(tile.command_scroller.height());
            let buffer = view.buffer();
            let cursor = view.iter_location(&buffer.iter_at_mark(&buffer.get_insert()));
            let (top, bottom) = (cursor.y(), cursor.y() + cursor.height());
            let value = adjustment.value();
            let shows = value
                .max(f64::from(bottom) - height)
                .min(f64::from(top))
                .min(all - height)
                .max(0.0);
            if shows != value {
                adjustment.set_value(shows);
            }
            let left = tile.box_frames.get() - 1;
            tile.box_frames.set(left);
            if left > 0 {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// The text has another size. A text view that needs more room asks for it,
    /// but one that needs less doesn't say so, and it knows only after a few
    /// frames.
    pub(super) fn fit_box(&self) {
        let frames = Cell::new(0);
        self.view.add_tick_callback(move |view, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 4 {
                return glib::ControlFlow::Continue;
            }
            view.queue_resize();
            glib::ControlFlow::Break
        });
    }

    // ----- running what is in it ------------------------------------------

    /// Enter: run what is in the box, and empty it. Undo brings it back.
    pub fn run_box(self: &Rc<Self>) {
        if self.below.reading.get().is_some() {
            self.below.again.set(true);
            return;
        }
        let text = self.box_text();
        if text.trim().is_empty() {
            return;
        }
        let is_sure = self.below.refused.borrow().as_deref() == Some(&text);
        if let Some(blank) = self.first_blank().filter(|_| !is_sure) {
            self.go_to_first_blank();
            self.below.say(&format!(
                "“{}” stands for something else. Fill it in, or press Enter again to run it as it is.",
                name_of(&blank)
            ));
            *self.below.refused.borrow_mut() = Some(text);
            return;
        }
        if is_sure && self.first_blank().is_none() {
            // The person knows what we think of it. Bash has the last word.
            self.run_text(&text, vec![text.clone()]);
            return;
        }
        self.below.reading.set(Some(Instant::now()));
        let asked = text.clone();
        let answer = ask("terminal-split", READ_NOW, move || {
            let bash = shell::program(std::env::var_os("SHELL"));
            split(&bash, &asked)
        });
        let from_bash = match answer {
            Ok(Answer::Later(from_bash)) => from_bash,
            Ok(Answer::Now(written)) => {
                self.text_was_read(&text, written);
                return;
            }
            Err(_) => {
                self.text_was_read(&text, Written::Commands(vec![text.clone()]));
                return;
            }
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let written = from_bash.recv().await;
            if let Some(tile) = weak.upgrade() {
                // Without an answer it's one command, as if there was no bash.
                let written = written.unwrap_or(Written::Commands(vec![text.clone()]));
                tile.text_was_read(&text, written);
            }
        });
    }

    fn text_was_read(self: &Rc<Self>, text: &str, written: Written) {
        if let Some(since) = self.below.reading.take() {
            crate::log_verbose!(
                "terminal",
                "tile {}: bash read the box in {:.1} ms",
                self.id,
                since.elapsed().as_secs_f64() * 1000.0
            );
        }
        let again = self.below.again.take();
        if !matches!(written, Written::Commands(_)) && self.box_text() != text {
            // Someone is still writing it.
            if again {
                self.run_box();
            }
            return;
        }
        match written {
            Written::Commands(commands) => {
                self.run_text(text, commands);
                if again {
                    self.run_box(); // what was typed after it
                }
            }
            Written::Unfinished(open) => {
                // As Shift+Enter would.
                self.view.emit_by_name::<()>("insert-at-cursor", &[&"\n"]);
                let what = match open {
                    Some('\'') => "A single quote (') is",
                    Some('"') => "A double quote (\") is",
                    Some('`') => "A backtick (`) is",
                    Some('(') => "A round bracket is",
                    Some('{') => "A curly bracket is",
                    Some(_) => "A bracket is",
                    // A loop, say. That is no surprise to anyone.
                    None => return,
                };
                self.below.say(&format!("{what} still open."));
            }
            Written::Wrong { line, near } => {
                let place = if text.trim().contains('\n') {
                    format!("line {line}")
                } else {
                    "this".to_string()
                };
                let near = near.map_or_else(String::new, |word| format!(", near “{word}”"));
                self.below.say(&format!(
                    "Bash can't read {place}{near}. Nothing was run. Enter again runs it anyway."
                ));
                *self.below.refused.borrow_mut() = Some(text.to_string());
            }
        }
    }

    /// Run these commands, which `text` is made of.
    fn run_text(self: &Rc<Self>, text: &str, commands: Vec<String>) {
        // Something can have been typed after it in the meantime.
        if self.box_text().starts_with(text) {
            let buffer = self.view.buffer();
            let mut start = buffer.start_iter();
            let mut end = buffer.iter_at_offset(text.chars().count() as i32);
            buffer.begin_user_action();
            buffer.delete(&mut start, &mut end);
            buffer.end_user_action();
        }
        self.completion.close();
        let kept = self.remember(&to_keep(text, &commands));
        self.output.mark(None);
        self.output.follow();
        self.run_list(commands, kept);
    }

    /// Run these one after the other, behind what waits already. The history has them
    /// as this text.
    pub(super) fn run_list(self: &Rc<Self>, commands: Vec<String>, kept: Option<Earlier>) {
        self.below.say_nothing();
        self.given_away.set(false);
        let list = self.lists.borrow_mut().add(commands);
        self.texts
            .borrow_mut()
            .extend(kept.map(|text| (list, text)));
        if self.lists.borrow().is_sent() {
            self.notify(Notice::Waits);
        }
        self.show_waiting();
        self.run_next();
    }

    fn show_waiting(&self) {
        self.output.set_waiting(self.lists.borrow().waiting());
    }

    /// Run the next command, if bash waits for one.
    pub(super) fn run_next(self: &Rc<Self>) {
        let Some(session) = self.session() else {
            return; // the first prompt starts it
        };
        if session.borrow().is_over() || session.borrow().running().is_some() {
            return;
        }
        if session.borrow().is_waiting() {
            if self.lists.borrow().is_sent() {
                self.command_ended(); // it changed the prompt, which didn't say so
            }
            let next = self.lists.borrow_mut().send();
            if let Some(text) = next {
                self.count_command();
                session.borrow_mut().run(&text);
            }
            self.show_waiting();
        }
        self.look_again();
    }

    /// See to it that what waits doesn't wait forever.
    pub(super) fn look_again(self: &Rc<Self>) {
        if self.lists.borrow().now().is_none() || self.looking_again.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(LOOK_AGAIN, move || {
            if let Some(tile) = weak.upgrade() {
                tile.looking_again.set(false);
                tile.run_next();
            }
        });
    }

    /// Bash is back at its prompt.
    pub(super) fn prompt_shows(self: &Rc<Self>) {
        self.command_ended();
        let typed = self
            .session()
            .is_some_and(|session| session.borrow().has_typed_ahead());
        if !typed || self.lists.borrow().waiting() == 0 {
            self.run_next();
            return;
        }
        // If the last program didn't read it, it's on bash's line now, and comes
        // into the box as soon as that shows. The next command would wipe it out.
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(ECHO, move || {
            if let Some(tile) = weak.upgrade() {
                tile.run_next();
            }
        });
    }

    /// The command that was sent has ended, and perhaps its list with it.
    fn command_ended(&self) {
        let how = self.ended.take().unwrap_or(Ended::Well);
        let stop = self.shared.stop_if_one_fails.get();
        let list = self.lists.borrow().sent_list();
        let left = self.lists.borrow_mut().ended(how, stop);
        if list.is_some() && self.lists.borrow().next_list() != list {
            self.run_is_over(how, left.len().saturating_sub(1));
        }
        self.show_waiting();
        if self.lists.borrow().waiting() == 0 {
            self.keyboard_to_box();
            self.rename();
        }
        let [first, rest @ ..] = &left[..] else {
            return;
        };
        let what = if how == Ended::Stopped {
            "was stopped"
        } else {
            "failed"
        };
        let after = match rest.len() {
            1 => "The command after it".to_string(),
            count => format!("The {count} commands after it"),
        };
        let first = name_of(first);
        self.keep_what_is_left(&left, &format!("“{first}” {what}. {after} didn't run."));
    }

    /// Ctrl+C between two commands.
    pub(super) fn stop_list(&self) {
        let left = self.lists.borrow_mut().stop();
        self.show_waiting();
        if self.lists.borrow().waiting() == 0 {
            self.keyboard_to_box();
        }
        let which = match left.len() {
            0 => return,
            1 => "The last command".to_string(),
            count => format!("The last {count} commands"),
        };
        self.keep_what_is_left(&left, &format!("Stopped. {which} didn't run."));
    }

    /// Keep these to come back to, and say why they haven't run. They aren't in
    /// the history file, which has the whole list.
    fn keep_what_is_left(&self, commands: &[String], why: &str) {
        self.walk.take();
        self.own_commands
            .borrow_mut()
            .push(commands.join("\n").into());
        self.below.say_what_is_left(why);
        crate::log!(
            "terminal",
            "tile {}: a list stopped, with {} commands left",
            self.id,
            commands.len()
        );
    }

    // ----- earlier commands -----------------------------------------------

    /// Keep a text to come back to. Gives it as the history has it, if it does.
    pub(super) fn remember(&self, text: &str) -> Option<Earlier> {
        self.walk.take();
        let kept =
            self.shared
                .history
                .borrow_mut()
                .add(text, &self.current_folder(), SystemTime::now());
        let kept = kept.unwrap_or_else(|error| {
            crate::log!("history", "cannot write it: {error}");
            None
        });
        let text = kept.iter().map(|kept| kept.command.clone());
        self.own_commands.borrow_mut().extend(text);
        kept
    }

    /// Put the command before this one in the box, or, not `back`, the one
    /// after. Undo works on that as on anything else.
    pub fn walk_history(&self, back: bool) {
        if self.start.program.is_some() {
            return;
        }
        let text = self.box_text();
        let mut walk = self.walk.borrow_mut();
        if walk.is_none() {
            if !back {
                return;
            }
            let mut history = self.shared.history.borrow_mut();
            let all = match history.commands() {
                Ok(commands) => commands.as_slice(),
                Err(error) => {
                    crate::log!("history", "cannot read it: {error}");
                    &[]
                }
            };
            *walk = Some(Walk::new(&self.own_commands.borrow(), all, &text));
        }
        let Some(command) = walk.as_mut().and_then(|walk| walk.step(back, &text)) else {
            return;
        };
        drop(walk);
        self.below.say_nothing();
        self.put_in_box(&command);
        if !self.takes_keys() {
            self.view.grab_focus();
        }
    }

    /// Put this in the box, above what is being written there, with the cursor
    /// so many characters into it.
    pub(super) fn bring_into_box(&self, text: &str, cursor: usize) {
        let buffer = self.view.buffer();
        let mut text = text.to_string();
        if !self.box_text().trim().is_empty() {
            text.push('\n');
        }
        buffer.begin_user_action();
        buffer.insert(&mut buffer.start_iter(), &text);
        buffer.end_user_action();
        buffer.place_cursor(&buffer.iter_at_offset(cursor as i32));
    }

    /// Put this in the box, in place of what is there.
    fn put_in_box(&self, text: &str) {
        let buffer = self.view.buffer();
        let (mut start, mut end) = buffer.bounds();
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, text);
        buffer.end_user_action();
    }
}

/// A command as a name in a sentence: its first line, cut short.
pub(super) fn name_of(command: &str) -> String {
    let line = command.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= NAME {
        return line.to_string();
    }
    let cut: String = line.chars().take(NAME - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(name_of("make test"), "make test");
        assert_eq!(
            name_of("for i in 1 2; do\n  echo $i\ndone"),
            "for i in 1 2; do"
        );
        let long = name_of(&"word ".repeat(20));
        assert!(
            long.ends_with("word…") && long.chars().count() <= NAME,
            "{long}"
        );
    }
}
