// SPDX-License-Identifier: GPL-3.0-or-later
//! What the command box shows while someone types in it: how the command went the
//! last time, and what it does.

use std::time::Duration;

use sourceview5::prelude::*;

use gterm_core::shell_text::here;

use super::*;

/// How long the hands rest before a command is explained.
const PAUSE: Duration = Duration::from_millis(150);

/// The least room an explanation needs, in characters.
const LEAST: f64 = 14.0;

/// What a command does, at the right end of its line.
pub struct Explanation {
    pub label: gtk::Label,
    /// The words it is about, so that the same isn't looked up again.
    about: RefCell<Vec<String>>,
    timer: RefCell<Option<glib::SourceId>>,
    asking: RefCell<Option<glib::JoinHandle<()>>>,
}

impl Explanation {
    pub fn new() -> Self {
        let label = gtk::Label::new(None);
        label.add_css_class("gl-explains");
        label.set_halign(gtk::Align::End);
        label.set_valign(gtk::Align::Start);
        label.set_xalign(1.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_single_line_mode(true);
        label.set_can_target(false);
        label.set_visible(false);
        Self {
            label,
            about: RefCell::default(),
            timer: RefCell::default(),
            asking: RefCell::default(),
        }
    }

    fn stop(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(asking) = self.asking.take() {
            asking.abort();
        }
    }

    fn clear(&self) {
        self.stop();
        self.about.borrow_mut().clear();
        self.label.set_text("");
        self.label.set_visible(false);
    }
}

impl TerminalTile {
    /// The text in the box or the cursor has changed.
    pub(super) fn typing_changed(self: &Rc<Self>) {
        if self.filling.get() || self.start.program.is_some() {
            return;
        }
        // A letter typed changes the text and then moves the cursor.
        let now = (self.changes.get(), self.view.buffer().cursor_position());
        if self.typed_at.replace(now) == now {
            return;
        }
        let started = Instant::now();
        self.follow_typing();
        self.suggest();
        self.explain_later();
        crate::log_verbose!(
            "terminal",
            "tile {}: looked at what is typed in {:.2} ms",
            self.id,
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    // ----- how it went on the last time -----------------------------------

    fn suggest(self: &Rc<Self>) {
        let rest = if self.shared.suggests.get() && !self.completion.is_open() {
            self.find_rest()
        } else {
            None
        };
        self.view.set_rest(&rest.unwrap_or_default());
    }

    fn find_rest(self: &Rc<Self>) -> Option<String> {
        let buffer = self.view.buffer();
        let is_at_end = buffer.iter_at_mark(&buffer.get_insert()).is_end();
        if !is_at_end || buffer.has_selection() || self.first_blank().is_some() {
            return None;
        }
        let text = self.box_text();
        let folder = self.current_folder();
        let mut folders = self.folders.borrow_mut();
        if text.trim().is_empty() {
            folders.clear();
        }
        let mut unknown = Vec::new();
        let is_folder = |place: &str| {
            let place = match place.strip_prefix("~/") {
                Some(rest) => glib::home_dir().join(rest),
                None => folder.join(place),
            };
            *folders.entry(place).or_insert_with_key(|place| {
                unknown.push(place.clone());
                false
            })
        };
        let mut history = self.shared.history.borrow_mut();
        let found = history.suggest(&text, &folder.to_string_lossy(), is_folder);
        drop(folders);
        self.look_for_folders(unknown);
        Some(found?[text.len()..].to_string())
    }

    /// See which of these are folders, and suggest again if one is. That isn't done
    /// here: on a server that is gone it can take a minute.
    fn look_for_folders(self: &Rc<Self>, places: Vec<PathBuf>) {
        if places.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        let looked = gio::spawn_blocking(move || {
            let there = places.into_iter().filter(|place| place.is_dir());
            there.collect::<Vec<_>>()
        });
        glib::spawn_future_local(async move {
            let there = looked.await.unwrap_or_default();
            if let Some(tile) = weak.upgrade().filter(|_| !there.is_empty()) {
                let there = there.into_iter().map(|place| (place, true));
                tile.folders.borrow_mut().extend(there);
                tile.suggest();
            }
        });
    }

    pub(super) fn drop_suggestion(&self) {
        self.view.set_rest("");
    }

    /// Write out what is shown in grey. False if nothing is.
    pub(super) fn take_suggestion(&self) -> bool {
        let rest = self.view.rest();
        if rest.is_empty() {
            return false;
        }
        self.drop_suggestion();
        let buffer = self.view.buffer();
        buffer.begin_user_action();
        buffer.insert(&mut buffer.end_iter(), &rest);
        buffer.end_user_action();
        buffer.place_cursor(&buffer.end_iter());
        true
    }

    // ----- what it does ---------------------------------------------------

    /// Say something at the end of the line, until the text changes.
    pub(super) fn explain_with(&self, words: &str) {
        self.explanation.clear();
        self.explanation.label.set_text(words);
        self.place_explanation();
    }

    fn explain_later(self: &Rc<Self>) {
        self.explanation.stop();
        let (text, cursor) = (self.box_text(), self.cursor());
        let words = here(&text, cursor)
            .filter(|_| self.shared.explains.get())
            .map(|here| {
                let words = here.subject().iter().map(|word| word.plain.clone());
                words.collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if words.first().is_none_or(String::is_empty) {
            self.explanation.clear();
            return;
        }
        // What it says is still true while a file's name is written behind it.
        let said = self.explanation.about.borrow().clone();
        if is_about_the_same(&said, &words) {
            self.place_explanation();
            return;
        }
        if said.first() != words.first() {
            self.explanation.label.set_text("");
        }
        self.place_explanation();
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(PAUSE, move || {
            if let Some(tile) = weak.upgrade() {
                tile.explanation.timer.take();
                tile.explain(words);
            }
        });
        *self.explanation.timer.borrow_mut() = Some(timer);
    }

    fn explain(self: &Rc<Self>, words: Vec<String>) {
        let weak = Rc::downgrade(self);
        let shared = self.shared.clone();
        let asking = glib::spawn_future_local(async move {
            let explained = shared.help.explain(&words).await;
            let Some(tile) = weak.upgrade() else {
                return;
            };
            tile.explanation.asking.take();
            let markup = explained.map_or_else(String::new, |it| {
                let about = glib::markup_escape_text(&it.about);
                if it.what.is_empty() {
                    about.to_string()
                } else {
                    let what = glib::markup_escape_text(&it.what);
                    format!("<b>{what}</b>  {about}")
                }
            });
            tile.explanation.label.set_markup(&markup);
            *tile.explanation.about.borrow_mut() = words;
            tile.place_explanation();
        });
        *self.explanation.asking.borrow_mut() = Some(asking);
    }

    /// Beside the line with the cursor, if there is room. The text comes first.
    pub(super) fn place_explanation(&self) {
        let label = &self.explanation.label;
        if label.text().is_empty() || self.completion.is_open() {
            label.set_visible(false);
            return;
        }
        let buffer = self.view.buffer();
        let mut end = buffer.iter_at_mark(&buffer.get_insert());
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        let place = self.view.iter_location(&end);
        let (x, y) =
            self.view
                .buffer_to_window_coords(gtk::TextWindowType::Widget, place.x(), place.y());
        let rest = self.view.create_pango_layout(Some(&self.view.shown_rest()));
        let cell = self.output.sizes().cell_width;
        let taken = f64::from(x + rest.pixel_size().0) + 3.0 * cell;
        let room = f64::from(self.view.width()) - taken;
        let shows = room >= LEAST * cell && y >= 0;
        label.set_visible(shows);
        if shows {
            let above = (place.height() - label.measure(gtk::Orientation::Vertical, -1).1
                + label.margin_top())
                / 2;
            label.set_margin_start(taken as i32);
            label.set_margin_top((y + above).max(0));
        }
    }
}

/// Whether what was said about these words holds for those, too: nothing but
/// arguments came after them.
fn is_about_the_same(said: &[String], now: &[String]) -> bool {
    let is_option = |word: &String| word.starts_with('-');
    // The first words can be a subcommand, and the last one an option.
    let counts = |words: &[String]| -> Option<(usize, Vec<String>, Option<String>)> {
        let last = words.last()?;
        let before = &words[..words.len() - 1];
        let named: Vec<String> = before
            .iter()
            .filter(|word| !is_option(word))
            .take(4)
            .cloned()
            .collect();
        Some((
            usize::from(before.is_empty()),
            named,
            is_option(last).then(|| last.clone()),
        ))
    };
    if said.len() == 1 && now.len() == 1 {
        return said == now;
    }
    counts(said).is_some() && counts(said) == counts(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_looked_up_again_only_if_it_can_be_something_else() {
        let words = |text: &str| -> Vec<String> { text.split(' ').map(String::from).collect() };
        let same = |said: &str, now: &str| is_about_the_same(&words(said), &words(now));
        assert!(same("tar", "tar") && !same("ta", "tar"));
        assert!(
            !same("tar", "tar "),
            "what is behind it may be a part of it"
        );
        assert!(same("git commit x", "git commit xyz"));
        assert!(!same("git com", "git commit "));
        assert!(!same("tar -x", "tar -xf") && !same("tar -x", "tar -x a"));
        assert!(same("cp a b c d", "cp a b c d e"));
        assert!(same("cp a b c d e", "cp a b c d efg h"));
        assert!(!same("cp a b c d -", "cp a b c d"));
        assert!(!is_about_the_same(&[], &words("ls")));
    }
}
