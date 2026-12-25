// SPDX-License-Identifier: GPL-3.0-or-later
//! Tab in the command box: the shell is asked what could come next, and one answer
//! is written out, or several are shown in a list under the word.

use std::time::Duration;

use sourceview5::prelude::*;

use gterm_core::shell_text::{Here, Place, here};
use gterm_engine::words::{self, Answer, Asking, Question};

use super::choices::{Choice, Edit, Kind, choices, common, fitting, typed};
use super::rows::{Row, Rows, Shape};
use super::*;

/// After this long, say that the answer is still coming.
const SLOW: Duration = Duration::from_millis(400);

/// The rows the list shows before it scrolls.
pub const ROWS: i32 = 10;

/// The list under the word, and the question that is on its way.
pub struct Completion {
    pub frame: gtk::Box,
    pub rows: Rows,
    asking: RefCell<Option<glib::JoinHandle<()>>>,
    open: RefCell<Option<Open>>,
}

/// What the open list has.
struct Open {
    all: Vec<Choice>,
    /// Which of them it shows, by their place in `all`.
    shown: Vec<usize>,
    /// Where the word starts that they are for, and its last part.
    word: usize,
    piece: usize,
    /// What was typed of it when the shell was asked. With less, others fit, too.
    typed: String,
    /// The folder that was looked in, for files.
    folder: String,
    /// The shell knows more than it said.
    more: bool,
}

impl Completion {
    pub fn new() -> Self {
        let rows = Rows::new(Shape::Beside);
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("gl-choices");
        frame.set_halign(gtk::Align::Start);
        frame.set_valign(gtk::Align::Start);
        frame.append(&rows.scroller);
        frame.set_visible(false);
        Self {
            frame,
            rows,
            asking: RefCell::default(),
            open: RefCell::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    /// Nobody waits for an answer any more, and the list goes.
    pub fn close(&self) {
        if let Some(asking) = self.asking.take() {
            asking.abort();
        }
        if self.open.take().is_some() {
            self.frame.set_visible(false);
        }
    }
}

impl TerminalTile {
    pub(super) fn wire_completion(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.completion.rows.connect_picked(move |at| {
            if let Some(tile) = weak.upgrade() {
                tile.take_choice(at);
            }
        });
        // The list is for whoever types here. But a popup of the desktop can have the
        // keyboard for a moment. If the list went then, the next Enter would run what
        // is only half written.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(tile) = weak.upgrade().filter(|tile| !tile.view.is_focus()) {
                    tile.completion.close();
                }
            });
        });
        self.view.add_controller(focus);
        // An input method shows what it makes where the rest would be.
        let weak = Rc::downgrade(self);
        self.view.connect_preedit_changed(move |_, preedit| {
            if let Some(tile) = weak.upgrade().filter(|_| !preedit.is_empty()) {
                tile.drop_suggestion();
            }
        });
    }

    /// A click anywhere else puts away the list, or the panel. It does there what it
    /// always does.
    pub(super) fn wire_clicks_beside(self: &Rc<Self>) {
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, x, y| {
            if let Some(tile) = weak.upgrade() {
                tile.clicked_at(x, y);
            }
        });
        self.frame.add_controller(click);
    }

    pub(super) fn clicked_at(&self, x: f64, y: f64) {
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let is_beside = |widget: &gtk::Box| {
            let bounds = widget.compute_bounds(&self.frame);
            !bounds.is_some_and(|bounds| bounds.contains_point(&point))
        };
        if self.completion.is_open() && is_beside(&self.completion.frame) {
            self.close_list();
        }
        if self.finder.is_open() && is_beside(&self.finder.panel) {
            self.close_finder();
        }
    }

    /// The list goes, and what it was in the way of shows again.
    pub(super) fn close_list(&self) {
        self.completion.close();
        self.place_explanation();
    }

    /// The text up to the cursor is what counts, in bytes.
    pub(super) fn cursor(&self) -> usize {
        let buffer = self.view.buffer();
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        buffer.text(&buffer.start_iter(), &cursor, false).len()
    }

    /// Tab. False if the box should do with it what an editor does.
    pub(super) fn tab(self: &Rc<Self>, back: bool) -> bool {
        if self.completion.is_open() {
            if back {
                self.completion.rows.go(-1);
            } else {
                self.take_chosen();
            }
            return true;
        }
        let (text, cursor) = (self.box_text(), self.cursor());
        let before = text[..cursor].chars().last();
        let is_after_word = before.is_some_and(|before| !before.is_whitespace());
        let has_blank = self.first_blank().is_some();
        if has_blank && (back || self.is_on_blank() || !is_after_word) {
            return self.go_to_blank(back);
        }
        if back || self.view.buffer().has_selection() {
            return false;
        }
        // At the start of a line of several it's for making room.
        let line = text[..cursor].rsplit('\n').next().unwrap_or_default();
        if line.trim().is_empty() {
            return !text.contains('\n');
        }
        self.complete();
        true
    }

    /// Ask what could come next, and act on the answer.
    pub fn complete(self: &Rc<Self>) {
        self.completion.close();
        self.ask(true);
    }

    /// `by_hand`: someone has pressed Tab for it, so the only one there is can be
    /// written. Otherwise they are typing, and only the list changes.
    fn ask(self: &Rc<Self>, by_hand: bool) {
        if let Some(asking) = self.completion.asking.take() {
            asking.abort();
        }
        self.drop_suggestion();
        let (text, cursor) = (self.box_text(), self.cursor());
        let Some(here) = here(&text, cursor) else {
            return;
        };
        let Some(asking) = self.ask_shell(&text, &here) else {
            return;
        };
        let started = Instant::now();
        let weak = Rc::downgrade(self);
        let slow = glib::timeout_add_local_once(SLOW, move || {
            if let Some(tile) = weak.upgrade() {
                tile.explain_with("Looking…");
            }
        });
        let slow = Slow(Some(slow));
        let weak = Rc::downgrade(self);
        let answered = glib::spawn_future_local(async move {
            let answer = asking.answer().await;
            slow.over();
            if let Some(tile) = weak.upgrade() {
                // It is done, so there is nothing to stop.
                tile.completion.asking.take();
                crate::log_verbose!(
                    "terminal",
                    "tile {}: {} possibilities after {:.1} ms",
                    tile.id,
                    answer.as_ref().map_or(0, |answer| answer.found.len()),
                    started.elapsed().as_secs_f64() * 1000.0
                );
                tile.answered(&here, answer.unwrap_or_default(), by_hand);
            }
        });
        *self.completion.asking.borrow_mut() = Some(answered);
    }

    /// Bash knows best. While it is busy, files can still be looked up.
    fn ask_shell(&self, text: &str, here: &Here) -> Option<Asking> {
        let question = Question::about(text, here);
        let from_shell = self
            .session()
            .and_then(|session| session.borrow_mut().ask(&question));
        if from_shell.is_some() {
            return from_shell;
        }
        let is_file = match here.place {
            Place::File | Place::Argument => true,
            Place::Command => here.piece.plain.contains('/'),
            Place::Variable { .. } => false,
        };
        if !is_file {
            self.explain_with("Bash is busy. Only files can be completed now.");
            return None;
        }
        words::files(&self.current_folder(), &here.piece.plain).ok()
    }

    fn answered(self: &Rc<Self>, asked: &Here, answer: Answer, by_hand: bool) {
        // The one that is there was only kept until now.
        if by_hand {
            self.completion.close();
        }
        let (text, cursor) = (self.box_text(), self.cursor());
        // Something can have been typed in the meantime. If it's still the same
        // word, the answer is still good.
        let Some(here) = here(&text, cursor).filter(|here| same_word(here, asked)) else {
            return;
        };
        let more = answer.more;
        let saved = self.shared.snippets.borrow();
        let all = choices(&here, answer, &saved);
        drop(saved);
        let was_typed = typed(asked, &all);
        let now = typed(&here, &all);
        let mut fits = fitting(&all, &now);
        // A completion may know better what is meant than by the first letters.
        if fits.is_empty() && now == was_typed {
            fits = (0..all.len()).collect();
        }
        match fits[..] {
            [] => {
                self.completion.close();
                if by_hand && !self.go_to_blank(false) {
                    self.explain_with("Nothing fits here.");
                }
            }
            _ if !by_hand => self.open_list(all, asked, more),
            [only] => self.take(&all[only], &here),
            _ => {
                if let Some(edit) = common(&here, &all, &fits, &now) {
                    self.write(&edit);
                }
                self.open_list(all, asked, more);
            }
        }
    }

    fn open_list(self: &Rc<Self>, all: Vec<Choice>, asked: &Here, more: bool) {
        let typed = typed(asked, &all);
        let word = asked.words.last().map_or(0, |word| word.start);
        let folder = folder(asked, &typed);
        *self.completion.open.borrow_mut() = Some(Open {
            folder,
            all,
            shown: Vec::new(),
            word,
            piece: asked.piece.start,
            typed,
            more,
        });
        self.follow_typing();
        self.describe_choices(asked);
    }

    /// The text or the cursor has changed: show what still fits, or nothing.
    pub(super) fn follow_typing(self: &Rc<Self>) {
        if !self.completion.is_open() || self.filling.get() {
            return;
        }
        let (text, cursor) = (self.box_text(), self.cursor());
        let now = here(&text, cursor);
        let mut open = self.completion.open.borrow_mut();
        let Some(list) = open.as_mut() else {
            return;
        };
        let is_same = now.as_ref().filter(|now| {
            now.words.last().map(|word| word.start) == Some(list.word)
                && now.piece.start == list.piece
        });
        let Some(now) = is_same else {
            drop(open);
            self.completion.close();
            return;
        };
        let written = typed(now, &list.all);
        let small = written.to_lowercase();
        let goes_on = small.starts_with(&list.typed.to_lowercase());
        // In another folder, with letters taken back, or with more to come, the
        // answer that is there isn't enough.
        if !goes_on || folder(now, &written) != list.folder || list.more {
            // It stays until there is a new one.
            drop(open);
            self.ask(false);
            return;
        }
        let shown = fitting(&list.all, &written);
        if shown.is_empty() {
            drop(open);
            self.completion.close();
            return;
        }
        if shown != list.shown {
            let rows = shown.iter().map(|at| row(&list.all[*at])).collect();
            list.shown = shown;
            self.completion.rows.set(rows, 0);
        }
        let start = now.piece.start;
        drop(open);
        self.place_list(start);
        self.completion.frame.set_visible(true);
    }

    /// Under the word, and inside the pane.
    fn place_list(&self, start: usize) {
        let frame = &self.completion.frame;
        let Some((x, y)) = self.below_text(start) else {
            return;
        };
        let line = self.output.sizes().cell_height;
        let gap = (line / 4.0).round();
        let left_over = f64::from(self.frame.height()) - y - 2.0 * gap;
        let most = f64::from(ROWS) * 1.5 * line;
        self.completion
            .rows
            .scroller
            .set_max_content_height(left_over.min(most).max(3.0 * line) as i32);
        let width = frame.measure(gtk::Orientation::Horizontal, -1).1 - frame.margin_start();
        let room = f64::from(self.frame.width() - width) - gap;
        frame.set_margin_start(x.min(room).max(gap) as i32);
        frame.set_margin_top((y + gap) as i32);
    }

    /// The point under a character of the text, in the tile.
    fn below_text(&self, at: usize) -> Option<(f64, f64)> {
        let text = self.box_text();
        let buffer = self.view.buffer();
        let iter = buffer.iter_at_offset(text.get(..at)?.chars().count() as i32);
        let place = self.view.iter_location(&iter);
        let (x, y) = self.view.buffer_to_window_coords(
            gtk::TextWindowType::Widget,
            place.x(),
            place.y() + place.height(),
        );
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let point = self.view.compute_point(&self.frame, &point)?;
        Some((point.x().into(), point.y().into()))
    }

    /// Take the one that is chosen in the list.
    pub(super) fn take_chosen(self: &Rc<Self>) {
        if let Some(at) = self.completion.rows.chosen() {
            self.take_choice(at);
        }
    }

    fn take_choice(self: &Rc<Self>, at: u32) {
        let choice = self.completion.open.borrow().as_ref().and_then(|open| {
            let at = open.shown.get(at as usize)?;
            Some(open.all[*at].clone())
        });
        let (text, cursor) = (self.box_text(), self.cursor());
        self.completion.close();
        if let (Some(choice), Some(here)) = (choice, here(&text, cursor)) {
            self.take(&choice, &here);
        }
        self.view.grab_focus();
    }

    fn take(self: &Rc<Self>, choice: &Choice, here: &Here) {
        self.completion.close();
        if let Kind::Snippet(command) = &choice.kind {
            let end = here.words.last().map_or(0, |word| word.end);
            self.put_parts(here.piece.start, end, &snippets::parts(command));
        } else if let Some(edit) = choice.edit(here) {
            self.write(&edit);
        }
    }

    /// Write this in place of what is between there and the cursor.
    fn write(self: &Rc<Self>, edit: &Edit) {
        let (text, cursor) = (self.box_text(), self.cursor());
        let buffer = self.view.buffer();
        // What comes behind it may be there already.
        let is_there = !edit.after.is_empty() && text[cursor..].starts_with(edit.after);
        let from = text[..edit.from.min(cursor)].chars().count() as i32;
        self.filling.set(true);
        buffer.begin_user_action();
        let mut start = buffer.iter_at_offset(from);
        let mut end = buffer.iter_at_mark(&buffer.get_insert());
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &edit.text);
        if !is_there {
            buffer.insert(&mut start, edit.after);
        }
        buffer.end_user_action();
        self.filling.set(false);
        if is_there {
            start.forward_char();
        }
        buffer.place_cursor(&start);
        self.typing_changed();
    }

    /// Say beside commands, subcommands and options what they do, once that is known.
    fn describe_choices(self: &Rc<Self>, asked: &Here) {
        if !matches!(asked.place, Place::Command | Place::Argument) {
            return;
        }
        let words: Vec<String> = asked
            .subject()
            .iter()
            .map(|word| word.plain.clone())
            .collect();
        let weak = Rc::downgrade(self);
        let shared = self.shared.clone();
        glib::spawn_future_local(async move {
            let Some(about) = shared.help.about_words(&words).await else {
                return;
            };
            let Some(tile) = weak.upgrade() else {
                return;
            };
            let mut open = tile.completion.open.borrow_mut();
            let Some(list) = open.as_mut() else {
                return;
            };
            let mut is_new = false;
            for choice in &mut list.all {
                if choice.about.is_empty()
                    && matches!(choice.kind, Kind::Command | Kind::Word { .. })
                    && let Some(says) = about.word(&choice.name)
                {
                    choice.about = says;
                    is_new = true;
                }
            }
            if is_new {
                let rows = &tile.completion.rows;
                let shown = list.shown.iter().map(|at| row(&list.all[*at]));
                rows.set(shown.collect(), rows.chosen().unwrap_or(0));
                let piece = list.piece;
                drop(open);
                // It's wider now.
                tile.place_list(piece);
            }
        });
    }
}

fn same_word(here: &Here, asked: &Here) -> bool {
    let start = |here: &Here| here.words.last().map(|word| word.start);
    let same_folder = here.piece.plain.starts_with(&asked.piece.plain);
    start(here) == start(asked) && here.piece.start == asked.piece.start && same_folder
}

/// What comes before the last name in the path that is being written.
fn folder(here: &Here, name: &str) -> String {
    let plain = &here.piece.plain;
    plain.strip_suffix(name).unwrap_or(plain).to_string()
}

fn row(choice: &Choice) -> Row {
    let name = match choice.kind {
        Kind::Folder => format!("{}/", choice.name),
        _ => choice.name.clone(),
    };
    Row {
        text: name,
        is_code: !matches!(choice.kind, Kind::Snippet(_)),
        about: choice.about.clone(),
        ..Row::default()
    }
}

/// A timer that goes with the question.
struct Slow(Option<glib::SourceId>);

impl Slow {
    fn over(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(timer) = self.0.take()
            && glib::MainContext::default()
                .find_source_by_id(&timer)
                .is_some()
        {
            timer.remove();
        }
    }
}

impl Drop for Slow {
    fn drop(&mut self) {
        self.stop();
    }
}
