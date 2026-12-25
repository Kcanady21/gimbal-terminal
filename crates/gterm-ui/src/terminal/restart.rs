// SPDX-License-Identifier: GPL-3.0-or-later
//! From one start of the app to the next: what is kept of a terminal, and how it comes
//! back.

use gterm_core::history::rest_of;
use gterm_core::tabs::OpenTab;

use super::*;
use crate::ask::{Answer, ask};

/// How long the start of a terminal waits to hear whether its folder is there. On a
/// disk, that takes less than a tenth of a millisecond.
const AT_ONCE: Duration = Duration::from_millis(10);

/// After so long a folder counts as one that doesn't answer. On a server that is gone,
/// it could be minutes.
const PATIENCE: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(2)
};

/// How a terminal comes to its folder.
#[derive(Default)]
pub struct Restart {
    /// Where the shell starts, once that's known.
    folder: RefCell<Option<PathBuf>>,
    /// Somebody is finding out.
    pub(super) asking: Cell<bool>,
    /// What was put into the box, because it hadn't ended the last time.
    brought_back: RefCell<Option<String>>,
}

/// Where a terminal starts if its own folder is no good.
fn home() -> PathBuf {
    if cfg!(test) {
        std::env::temp_dir()
    } else {
        glib::home_dir()
    }
}

/// Whether there is such a folder. A test can have one that never says.
fn is_there(folder: &Path) -> bool {
    if cfg!(test) && folder.ends_with("silent") {
        std::thread::sleep(PATIENCE * 2);
    }
    folder.is_dir()
}

impl TerminalTile {
    /// Where the shell is to start. While nobody knows yet, it's None, and
    /// [`Self::sized`] is called again as soon as somebody does.
    pub(super) fn start_folder(self: &Rc<Self>) -> Option<PathBuf> {
        let known = self.restart.folder.borrow().clone();
        if known.is_some() || self.restart.asking.replace(true) {
            return known;
        }
        let folder = self.start.tab.folder.clone();
        match ask("terminal-folder", AT_ONCE, move || is_there(&folder)) {
            Ok(Answer::Now(is_there)) => self.folder_answered(Some(is_there)),
            Ok(Answer::Later(answer)) => {
                let weak = Rc::downgrade(self);
                glib::spawn_future_local(async move {
                    let answer = glib::future_with_timeout(PATIENCE, answer.recv()).await;
                    if let Some(tile) = weak.upgrade() {
                        tile.folder_answered(answer.ok().and_then(Result::ok));
                        tile.sized();
                    }
                });
            }
            // The shell will find out.
            Err(_) => self.folder_answered(Some(true)),
        }
        self.restart.folder.borrow().clone()
    }

    /// The folder is there, or not, or it didn't answer.
    fn folder_answered(self: &Rc<Self>, is_there: Option<bool>) {
        let folder = self.start.tab.folder.clone();
        let wrong = match is_there {
            Some(true) => None,
            Some(false) => Some("isn't there any more"),
            None => Some("doesn't answer"),
        };
        *self.restart.folder.borrow_mut() = Some(match wrong {
            None => folder.clone(),
            Some(_) => home(),
        });
        if wrong.is_none() && self.start.tab.running.is_empty() {
            return;
        }
        // This can come in the middle of a layout, which it would change.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(tile) = weak.upgrade() else {
                return;
            };
            let Some(wrong) = wrong else {
                tile.bring_back();
                return;
            };
            // Whatever ran there could do harm here, so it isn't mentioned.
            crate::log!("terminal", "tile {}: its folder {wrong}", tile.id);
            tile.rename();
            tile.below.say(&format!(
                "“{}” {wrong}. This is your home folder.",
                short(&folder)
            ));
        });
    }

    /// Put what hadn't ended the last time into the box. It's selected, so that Enter
    /// runs it, and anything else that's typed takes its place.
    fn bring_back(&self) {
        let tab = &self.start.tab;
        let mut history = self.shared.history.borrow_mut();
        let texts = tab.running.iter().enumerate().filter_map(|(index, time)| {
            let text = history.at(*time)?;
            let from = if index == 0 { tab.from } else { 0 };
            Some(text.get(from..).unwrap_or(&text).trim().to_string())
        });
        let text = texts.collect::<Vec<_>>().join("\n");
        drop(history);
        if text.is_empty() || !self.box_text().is_empty() {
            return;
        }
        *self.restart.brought_back.borrow_mut() = Some(text.clone());
        self.bring_into_box(&text, text.chars().count());
        // The person hasn't selected it, so it's nothing for the middle button. With that
        // clipboard, GTK would also take the selection from every other box
        // (gtk-4.22.4/gtk/gtktextbuffer.c:272).
        let buffer = self.view.buffer();
        let clipboard = self.view.primary_clipboard();
        let has_it = self.view.is_realized();
        if has_it {
            buffer.remove_selection_clipboard(&clipboard);
        }
        buffer.select_range(&buffer.end_iter(), &buffer.start_iter());
        if has_it {
            buffer.add_selection_clipboard(&clipboard);
        }
        self.below
            .say("This was still running the last time. Enter runs it again.");
    }

    /// What the next start needs to know of this terminal.
    pub fn to_keep(&self) -> OpenTab {
        if self.session().is_none() {
            return self.start.tab.clone(); // nobody has looked at it yet
        }
        let lists = self.lists.borrow();
        let left = lists.left();
        let mut texts = self.texts.borrow_mut();
        texts.retain(|(list, _)| left.iter().any(|(it, _)| it == list));
        let mut from = None;
        let mut running = Vec::new();
        for (list, commands) in &left {
            let kept = texts.iter().find(|(it, _)| it == list);
            if let Some((_, kept)) = kept
                && let Some(start) = rest_of(&kept.command, commands)
            {
                from.get_or_insert(start);
                running.push(kept.time);
            }
        }
        let mut from = from.unwrap_or(0);
        // It still waits there.
        let waits = self.restart.brought_back.borrow();
        if left.is_empty() && waits.as_ref().is_some_and(|text| *text == self.box_text()) {
            running.clone_from(&self.start.tab.running);
            from = self.start.tab.from;
        }
        OpenTab {
            folder: self.current_folder(),
            running,
            from,
        }
    }
}
