// SPDX-License-Identifier: GPL-3.0-or-later
//! One block as a thing: copying it, folding it, and going from one to the next.
//!
//! One block can be marked. What the keyboard copies, folds or runs again is
//! that one, or the newest command if none is. There is one mark or one
//! selection in a terminal, never both, so it's clear what gets copied.

use super::*;

/// What to copy of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Both,
    Command,
    Output,
}

/// A block under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    pub id: u64,
    /// Where its heading and its end are, from the top of the view.
    pub top: f64,
    pub bottom: f64,
    /// How wide the words at the right of its heading are.
    pub words: f64,
    pub is_command: bool,
    pub running: bool,
    pub folded: bool,
    /// There is output to copy or to fold.
    pub has_output: bool,
}

impl Output {
    /// The block at `y` of this widget. None while a program has all of it.
    pub fn under(&self, y: f64) -> Option<Under> {
        let session = self.session()?;
        let session = session.borrow();
        if session.is_full_screen() || y < 0.0 || y >= f64::from(self.height()) {
            return None;
        }
        let imp = self.imp();
        let stack = imp.stack.borrow();
        let value = self.value();
        let index = stack.block_at(y + value)?;
        let place = stack.place(index)?;
        let block = session.blocks().get(index)?;
        let known = imp.known.borrow();
        let known = known.get(&block.id);
        let folded = known.is_some_and(|known| known.folded);
        let words = imp.shown.borrow().get(&block.id).map_or(0.0, |it| it.words);
        Some(Under {
            id: block.id,
            top: place.top - value,
            bottom: place.bottom - value,
            words,
            is_command: block.kind != Kind::Note && !block.command.trim().is_empty(),
            running: block.running,
            folded,
            has_output: folded || place.rows > 0,
        })
    }

    // ----- the mark -------------------------------------------------------

    pub fn marked(&self) -> Option<u64> {
        self.imp().marked.get()
    }

    pub fn mark(&self, block: Option<u64>) {
        if self.imp().marked.replace(block) != block {
            self.queue_draw();
        }
        if block.is_some() {
            self.deselect();
        }
    }

    /// The block that is meant when none is named: the marked one, or else the
    /// newest command.
    pub fn meant(&self) -> Option<u64> {
        self.marked().or_else(|| {
            let session = self.session()?;
            let session = session.borrow();
            let newest = session.blocks().iter().rev();
            newest
                .filter(|block| block.kind != Kind::Note)
                .map(|block| block.id)
                .next()
        })
    }

    /// Mark the command above or below the marked one, and show its heading.
    /// Without a mark, up is the newest command, if that shows, or else the
    /// nearest one from the top of the view. Past the newest there is only the
    /// newest output again.
    pub fn go(&self, up: bool) {
        let page = f64::from(self.height());
        let Some(session) = self.session() else {
            return;
        };
        let found = {
            let session = session.borrow();
            if session.is_full_screen() {
                return;
            }
            let blocks = session.blocks();
            let stack = self.imp().stack.borrow();
            let counts = |index: usize| blocks.get(index).is_some_and(|it| it.kind != Kind::Note);
            let marked = self
                .marked()
                .and_then(|id| blocks.binary_search_by_key(&id, |it| it.id).ok())
                .and_then(|index| stack.place(index));
            let newest = (0..blocks.len()).rev().find(|index| counts(*index));
            let index = match marked {
                Some(place) => stack.next(place.top, up, counts),
                None if stack.is_at_newest(self.value(), page) => newest,
                // The one the view begins in counts as above.
                None => stack.next(self.value() + 1.0, up, counts),
            };
            let found = index.and_then(|index| Some((blocks.get(index)?.id, *stack.place(index)?)));
            if found.is_none() && marked.is_some() {
                // Past the oldest one, the mark stays there.
                let from_newest =
                    newest.is_some_and(|index| Some(blocks[index].id) == self.marked());
                if !from_newest {
                    return;
                }
            }
            found
        };
        match found {
            Some((id, place)) => {
                self.mark(Some(id));
                self.scroll_to(place.top - self.sizes().pad);
            }
            None => {
                self.back_to_newest();
            }
        }
    }

    /// Scroll by a page. One row stays in view.
    pub fn go_by_page(&self, up: bool) {
        let page = f64::from(self.height()) - self.sizes().cell_height;
        self.scroll_to(self.value() + if up { -page } else { page });
    }

    pub(super) fn scroll_to(&self, value: f64) {
        let adjustment = self.imp().vadjustment.borrow().clone();
        if let Some(adjustment) = adjustment {
            adjustment.set_value(value);
        }
    }

    /// No mark, no selection, and the view at the newest output. False if that
    /// is how it was.
    pub fn back_to_newest(&self) -> bool {
        let was_there =
            self.marked().is_none() && !self.has_selection() && self.imp().following.get();
        self.mark(None);
        self.deselect();
        self.follow();
        !was_there
    }

    // ----- what is in one -------------------------------------------------

    pub fn text_of(&self, id: u64, what: What) -> Option<String> {
        let session = self.session()?;
        let session = session.borrow();
        let blocks = session.blocks();
        let index = blocks.binary_search_by_key(&id, |block| block.id).ok()?;
        let block = &blocks[index];
        let mut parts = Vec::new();
        if what != What::Output {
            parts.push(block.command.trim_end().to_string());
        }
        if what != What::Command {
            parts.push(block.screen.text());
            if !block.running && !self.imp().shown.borrow().contains_key(&id) {
                // Reading it has made it big again.
                self.compress_later(id);
            }
        }
        parts.retain(|part| !part.is_empty());
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    // ----- folding --------------------------------------------------------

    /// Fold a finished block, or open it, whichever it isn't.
    pub fn fold(&self, id: u64) {
        let folded = self.is_folded(id);
        let Some((top, heading)) = self.set_folded(&[id], !folded) else {
            return;
        };
        // Its heading stays in sight, also when it was above the view.
        if top + heading > 0.0 {
            return;
        }
        let place = self.session().and_then(|session| {
            let session = session.borrow();
            let index = session
                .blocks()
                .binary_search_by_key(&id, |it| it.id)
                .ok()?;
            self.imp().stack.borrow().place(index).copied()
        });
        if let Some(place) = place {
            self.scroll_to(place.top - self.sizes().pad);
        }
    }

    pub fn is_folded(&self, id: u64) -> bool {
        self.imp()
            .known
            .borrow()
            .get(&id)
            .is_some_and(|known| known.folded)
    }

    /// Fold every finished block, or open every one.
    pub fn fold_all(&self, folded: bool) {
        let ids: Vec<u64> = self.session().map_or_else(Vec::new, |session| {
            session.borrow().blocks().iter().map(|it| it.id).collect()
        });
        self.set_folded(&ids, folded);
    }

    /// Gives back where the first one's heading was, from the top of the view,
    /// and how high it is. None if nothing changed.
    pub(super) fn set_folded(&self, ids: &[u64], folded: bool) -> Option<(f64, f64)> {
        let imp = self.imp();
        let session = self.session()?;
        let was = {
            let session = session.borrow();
            let blocks = session.blocks();
            let stack = imp.stack.borrow();
            let mut known = imp.known.borrow_mut();
            let mut was = None;
            for id in ids {
                let Ok(index) = blocks.binary_search_by_key(id, |block| block.id) else {
                    continue;
                };
                let (block, place) = (&blocks[index], stack.place(index)?);
                let known = known.entry(*id).or_default();
                // A running program may be asking something, and where there is
                // nothing, nothing can be hidden.
                let can = !block.running && block.kind != Kind::Note && place.rows > 0;
                if known.folded == folded || (folded && !can) {
                    continue;
                }
                known.folded = folded;
                was.get_or_insert((place.top - self.value(), place.rows_top - place.top));
            }
            was?
        };
        // What was selected may be out of sight now.
        self.deselect();
        let followed = imp.following.replace(false);
        self.arrange();
        let stack = imp.stack.borrow();
        let page = f64::from(self.height());
        let at_newest = stack.is_at_newest(self.value(), page);
        drop(stack);
        imp.following.set(at_newest);
        if followed && !at_newest && ids.len() > 1 {
            self.follow();
        }
        Some(was)
    }

    // ----- the order ------------------------------------------------------

    /// The newest block at the top of the list, or at its end.
    pub fn set_newest_on_top(&self, on_top: bool) {
        if self.imp().newest_on_top.replace(on_top) == on_top {
            return;
        }
        self.deselect();
        self.imp().following.set(true);
        self.arrange();
    }
}
