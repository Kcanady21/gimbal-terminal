// SPDX-License-Identifier: GPL-3.0-or-later
//! What finding text in all tabs needs of one terminal.

use std::ops::Range;
use std::path::PathBuf;
use std::time::SystemTime;

use gterm_engine::find::{Line, Search};
use gterm_engine::select::{Cell as At, Mark};

pub use super::output::place::View;
use super::*;

/// When something was, as a person would say it.
pub fn said_when(time: SystemTime, now: SystemTime) -> Option<String> {
    let time = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    super::finder::when(time.as_secs(), now)
}

/// What was found in one block.
pub struct InBlock {
    /// The first line of its command. Empty for what no command here has printed.
    pub command: String,
    /// Where it ran.
    pub folder: PathBuf,
    pub started: SystemTime,
    pub running: bool,
    /// How often, also those that aren't in `places`.
    pub count: usize,
    pub places: Vec<Place>,
}

/// One place where it is.
pub struct Place {
    pub line: Line,
    /// Its first and last cell, which go along when the output changes. None in the
    /// command itself.
    ends: Option<(Mark, Mark)>,
}

/// Where a text is in another, whatever the capitals of A to Z.
fn positions(text: &str, wanted: &str) -> Vec<Range<usize>> {
    let (text, wanted) = (text.to_ascii_lowercase(), wanted.to_ascii_lowercase());
    let found = text.match_indices(&wanted);
    found.map(|(at, it)| at..at + it.len()).collect()
}

impl Place {
    /// It's in the output, and starts at this cell.
    pub fn starts_at(&self, cell: At) -> bool {
        self.ends
            .as_ref()
            .is_some_and(|(from, _)| from.cell() == Some(cell))
    }
}

impl TerminalTile {
    /// The first cell that is selected in the output, and its block.
    pub fn first_selected(&self) -> Option<(u64, At)> {
        self.output.first_selected()
    }

    /// Its blocks, the newest first.
    pub fn block_ids(&self) -> Vec<u64> {
        let session = self.session();
        session.map_or_else(Vec::new, |session| {
            let session = session.borrow();
            session.blocks().iter().rev().map(|it| it.id).collect()
        })
    }

    pub(super) fn with_block<T>(
        &self,
        id: u64,
        read: impl FnOnce(&gterm_engine::blocks::Block<gterm_engine::vt::Terminal>) -> T,
    ) -> Option<T> {
        let session = self.session()?;
        let session = session.borrow();
        let blocks = session.blocks();
        let index = blocks.binary_search_by_key(&id, |it| it.id).ok()?;
        Some(read(&blocks[index]))
    }

    /// Look for this text in what a block has printed.
    pub fn search_block(&self, id: u64, text: &str) -> Option<Search> {
        self.with_block(id, |block| block.screen.search(text))?
    }

    /// What that has found, with the command. Of more places than `most`, the last
    /// ones. None if it is nowhere in there.
    pub fn found_in(&self, id: u64, search: &Search, text: &str, most: usize) -> Option<InBlock> {
        let found = self.with_block(id, |block| {
            let mut places = Vec::new();
            for line in block.command.lines() {
                for at in positions(line, text) {
                    let text = line.to_string();
                    places.push(Place {
                        line: Line { text, at },
                        ends: None,
                    });
                }
            }
            let count = places.len() + search.count();
            if count == 0 {
                return None;
            }
            places.truncate(most);
            for ends in block.screen.found(search, most - places.len()) {
                if let Some(line) = block.screen.line_with(ends, text.len())
                    && let Some(from) = block.screen.mark(ends.0)
                    && let Some(to) = block.screen.mark(ends.1)
                {
                    places.push(Place {
                        line,
                        ends: Some((from, to)),
                    });
                }
            }
            Some(InBlock {
                command: command_box::name_of(&block.command),
                folder: block.folder.clone(),
                started: block.started,
                running: block.running,
                count,
                places,
            })
        })?;
        if found.as_ref().is_some_and(|found| !found.running) {
            // Reading it has made it big again.
            self.output.compress_later(id);
        }
        found
    }

    /// What it shows now, to come back to.
    pub fn view_now(&self) -> View {
        self.output.view()
    }

    /// Show what it showed then.
    pub fn go_back(&self, view: &View) {
        self.showing.set(self.showing.get() + 1);
        for id in self.opened_for.take() {
            if !self.output.is_folded(id) {
                self.output.fold(id);
            }
        }
        self.output.go_back(view);
    }

    /// Whoever was looking stays here. What was opened for that stays open.
    pub fn stay_here(&self) {
        self.opened_for.take();
    }

    /// Select a place that was found and bring it into sight, beside what is over
    /// this terminal.
    pub fn show_place(self: &Rc<Self>, block: u64, place: &Rc<Place>, over: Option<&gtk::Widget>) {
        self.showing.set(self.showing.get() + 1);
        if place.ends.is_some() && self.output.open_block(block) {
            self.opened_for.borrow_mut().push(block);
        }
        if self.output.is_laid_out() {
            self.show_place_now(block, place, over);
            return;
        }
        // Its tab has just come to the front, and gets its size with the next frame.
        let (weak, showing) = (Rc::downgrade(self), self.showing.get());
        let (place, over) = (place.clone(), over.cloned());
        self.output.add_tick_callback(move |output, _| {
            let tile = weak.upgrade().filter(|tile| tile.showing.get() == showing);
            let Some(tile) = tile else {
                return glib::ControlFlow::Break;
            };
            if !output.is_laid_out() {
                return glib::ControlFlow::Continue;
            }
            // Not in the middle of a frame.
            let (place, over) = (place.clone(), over.clone());
            glib::idle_add_local_once(move || {
                if tile.showing.get() == showing {
                    tile.show_place_now(block, &place, over.as_ref());
                }
            });
            glib::ControlFlow::Break
        });
    }

    fn show_place_now(&self, block: u64, place: &Place, over: Option<&gtk::Widget>) {
        let covered = over.and_then(|over| over.compute_bounds(&self.output));
        let ends = place.ends.as_ref().map(|(from, to)| (from, to));
        self.output.show_place(block, ends, covered);
        self.only_the_output_is_selected();
    }
}

/// What the window's tests ask.
#[cfg(test)]
impl TerminalTile {
    pub fn follows(&self) -> bool {
        self.output.is_following()
    }

    pub fn is_folded(&self, block: u64) -> bool {
        self.output.is_folded(block)
    }

    pub fn shows(&self, block: u64) -> bool {
        self.output.shows(block)
    }

    pub fn where_selected(&self) -> Option<(f64, f64)> {
        self.output.where_selected()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitals_do_not_matter_and_letters_keep_their_place() {
        assert_eq!(positions("Make make MAKE", "make"), [0..4, 5..9, 10..14]);
        assert_eq!(positions("é Error", "ERROR").first(), Some(&(3..8)));
        assert_eq!(positions("ls", "lsblk"), []);
    }
}
