// SPDX-License-Identifier: GPL-3.0-or-later
//! What there is to tell about a terminal: that its commands have ended, or that a
//! program asks for the person. Whether anybody looks is the window's to know.

use gterm_core::news::Mark;
use gterm_core::shell_text::main_command;
use gterm_engine::vt::Call;

use super::*;

/// A program that rings all the time is heard once in so long.
const BETWEEN: Duration = Duration::from_secs(1);

/// Commands that were sent at once, and are over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Over {
    /// The words of what the last one was about. None if it was to be kept private.
    pub words: Vec<String>,
    pub commands: usize,
    pub failed: bool,
    pub exit: Option<i32>,
    /// So many didn't run any more.
    pub left: usize,
    pub took: Duration,
    pub folder: PathBuf,
}

/// The words of a command that can be looked up for its name.
fn words(command: &str) -> Vec<String> {
    // A space in front keeps it out of the history, and out of here.
    if command.starts_with(char::is_whitespace) {
        return Vec::new();
    }
    main_command(command)
}

impl TerminalTile {
    /// A command has been sent. With others, if there are some already.
    pub(super) fn count_command(&self) {
        let (since, commands) = self.run.get().unwrap_or((Instant::now(), 0));
        self.run.set(Some((since, commands + 1)));
    }

    /// The last of the commands that were sent at once is over. If it failed, so many
    /// more didn't run.
    pub(super) fn run_is_over(&self, how: Ended, left: usize) {
        let Some((since, commands)) = self.run.take() else {
            return;
        };
        // Whoever stopped it knows.
        if how == Ended::Stopped {
            return;
        }
        let last = self.session().and_then(|session| {
            let session = session.borrow();
            let mut newest = session.blocks().iter().rev();
            let block = newest.find(|block| block.kind != Kind::Note)?;
            Some((words(&block.command), block.exit, block.folder.clone()))
        });
        let Some((words, exit, folder)) = last else {
            return;
        };
        *self.over_now.borrow_mut() = Some(Over {
            words,
            commands,
            failed: how == Ended::Badly,
            exit,
            left,
            took: since.elapsed(),
            folder,
        });
        self.notify(Notice::Ended);
    }

    /// What has just ended.
    pub fn take_over(&self) -> Option<Over> {
        self.over_now.take()
    }

    /// The running program asks for the person.
    pub(super) fn called(self: &Rc<Self>, call: Call) {
        *self.call.borrow_mut() = Some(call);
        if self.heard_call.replace(true) {
            return; // the timer looks for it
        }
        self.notify(Notice::Called);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(BETWEEN, move || {
            if let Some(tile) = weak.upgrade() {
                tile.heard_call.set(false);
                let more = tile.call.take();
                if let Some(call) = more {
                    tile.called(call);
                }
            }
        });
    }

    /// What it asked for, with the words of its command.
    pub fn take_call(&self) -> Option<(Call, Vec<String>)> {
        let call = self.call.take()?;
        let session = self.session()?;
        let session = session.borrow();
        let words = session.running().map(|block| words(&block.command));
        Some((call, words.unwrap_or_default()))
    }

    /// What its tab shows until somebody looks.
    pub fn mark(&self) -> Option<Mark> {
        self.news.get()
    }

    /// Give it this mark, unless it has one that matters more.
    pub fn set_mark(&self, mark: Mark) {
        self.news.set(self.news.get().max(Some(mark)));
    }

    /// Somebody has looked. True if there was something to see.
    pub fn was_seen(&self) -> bool {
        self.news.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_command_has_no_words() {
        assert_eq!(words("cd x && make -j8"), ["make", "-j8"]);
        assert_eq!(words(" mysql -psecret"), [""; 0]);
    }
}
