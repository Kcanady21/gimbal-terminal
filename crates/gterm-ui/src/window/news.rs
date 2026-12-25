// SPDX-License-Identifier: GPL-3.0-or-later
//! Telling the person what happened in a terminal while they weren't looking: with a
//! mark on its tab, and with a notification.

use gterm_core::news::{self, Mark, Run, Told};
use gterm_engine::vt::Call;

use super::*;
use crate::terminal::short;

impl TerminalWindow {
    /// It's in front of the person, as far as anybody can know.
    fn is_in_front(&self) -> bool {
        #[cfg(test)]
        if self.pretends_active.get() {
            return true;
        }
        self.window.is_active()
    }

    /// Somebody looks at this terminal: its window is in front, and its tab shows.
    fn is_seen(&self, terminal: &TerminalTile) -> bool {
        self.is_in_front() && terminal.widget().is_mapped()
    }

    /// The commands of a terminal are over.
    pub(super) fn run_is_over(self: &Rc<Self>, id: TabId) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let Some(over) = terminal.take_over() else {
            return;
        };
        if self.is_seen(&terminal) {
            return;
        }
        terminal.set_mark(if over.failed {
            Mark::Failed
        } else {
            Mark::Done
        });
        self.renamed(id);
        let after = self.state.config().notifies_after();
        #[cfg(test)]
        let after = after.map(|after| self.state.tells_after.get().unwrap_or(after));
        if after.is_none_or(|after| over.took < after) {
            return;
        }
        let words = over.words;
        let mut run = Run {
            name: None,
            commands: over.commands,
            failed: over.failed,
            exit: over.exit,
            left: over.left,
            took: over.took,
            folder: short(&over.folder),
        };
        self.tell(id, words, move |name| {
            run.name = name;
            run.told()
        });
    }

    /// A program in a terminal asks for the person.
    pub(super) fn called(self: &Rc<Self>, id: TabId) {
        let Some(terminal) = self.terminal(id) else {
            return;
        };
        let Some((call, words)) = terminal.take_call() else {
            return;
        };
        let may = self.state.config().program_calls == gterm_core::config::ON;
        if !may || self.is_seen(&terminal) {
            return;
        }
        let folder = short(&terminal.current_folder());
        terminal.set_mark(Mark::Wants);
        self.renamed(id);
        self.tell(id, words, move |name| {
            let said = match &call {
                Call::Bell => None,
                Call::Message { title, body } => Some((title.as_str(), body.as_str())),
            };
            news::call(name.as_deref(), said, &folder)
        });
    }

    /// Send a notification about a terminal. Its command is looked up first, for a
    /// name that can be shown, and by then somebody may have looked.
    fn tell(
        self: &Rc<Self>,
        id: TabId,
        words: Vec<String>,
        told: impl FnOnce(Option<String>) -> Told + 'static,
    ) {
        let weak = Rc::downgrade(self);
        let state = self.state.clone();
        glib::spawn_future_local(async move {
            let name = state.shared.help.short_name(&words).await;
            let terminal = weak.upgrade().and_then(|ui| ui.terminal(id));
            if terminal.is_some_and(|terminal| terminal.mark().is_some()) {
                state.send_notification(id.raw(), &told(name));
            }
        });
    }

    /// Whatever shows now has been seen, if the window is in front.
    pub(super) fn look(&self) {
        if !self.is_in_front() {
            return;
        }
        let terminals = self.terminals.borrow().clone();
        for terminal in terminals {
            if self.is_seen(&terminal) && terminal.was_seen() {
                let id = id_of(&terminal);
                self.state.withdraw_notification(id.raw());
                self.renamed(id);
            }
        }
    }

    /// Bring a terminal to the person who clicked on its notification. The token is
    /// how the desktop knows that they did.
    pub fn answer(self: &Rc<Self>, id: TabId, token: Option<&str>) {
        if self.find.is_open() {
            self.close_find();
        }
        self.focus_view(id);
        if let Some(token) = token {
            self.window.set_startup_id(token);
        }
        self.window.present();
        self.look();
    }
}
