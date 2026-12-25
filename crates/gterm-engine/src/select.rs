// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(unsafe_code)]
//! Selecting what is in a terminal, and copying it.
//!
//! The library keeps the selection. It stays on its text while output scrolls,
//! old rows go and lines rewrap, and each row of the picture says which of its
//! cells are in it ([`crate::vt::Row::selected`]). It goes when a program takes the
//! whole screen, or gives it back.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};

use crate::sys;
use crate::vt::Terminal;

/// A cell. Rows count from the first one that is kept, scrollback included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cell {
    pub row: usize,
    pub column: u16,
}

/// `GHOSTTY_POINT_TAG_SCREEN`, point.h:72: rows counted as above.
const SCREEN: i32 = 2;

impl Cell {
    fn point(self) -> sys::Point {
        sys::Point {
            tag: SCREEN,
            value: sys::PointValue {
                coordinate: sys::Coordinate {
                    x: self.column,
                    y: u32::try_from(self.row).unwrap_or(u32::MAX),
                },
            },
        }
    }

    fn read(at: sys::Coordinate) -> Self {
        Self {
            row: at.y as usize,
            column: at.x,
        }
    }
}

/// Follows one cell while the terminal changes.
pub struct Mark(NonNull<c_void>);

impl Mark {
    /// Where it is now. None once its row has gone.
    pub fn cell(&self) -> Option<Cell> {
        let mut at = sys::Coordinate { x: 0, y: 0 };
        // SAFETY: a live handle. It may outlive its terminal, and then has no
        // value (grid_ref_tracked.h:79).
        let result =
            unsafe { sys::ghostty_tracked_grid_ref_point(self.0.as_ptr(), SCREEN, &mut at) };
        (result == sys::SUCCESS).then(|| Cell::read(at))
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        // SAFETY: freed once, before or after its terminal.
        unsafe { sys::ghostty_tracked_grid_ref_free(self.0.as_ptr()) };
    }
}

impl Terminal {
    /// Follow `cell` from now on.
    pub fn mark(&self, cell: Cell) -> Option<Mark> {
        let mut raw = null_mut();
        // SAFETY: a live terminal; `raw` receives the handle, or null.
        unsafe { sys::ghostty_terminal_grid_ref_track(self.handle(), cell.point(), &mut raw) };
        NonNull::new(raw).map(Mark)
    }

    pub(crate) fn at(&self, cell: Cell) -> Option<sys::GridRef> {
        let mut at = NOWHERE;
        // SAFETY: a live terminal.
        let result =
            unsafe { sys::ghostty_terminal_grid_ref(self.handle(), cell.point(), &mut at) };
        (result == sys::SUCCESS).then_some(at)
    }

    /// Its first and last cell.
    pub(crate) fn ends(&self, selection: &sys::Selection) -> Option<(Cell, Cell)> {
        let cell = |at: &sys::GridRef| {
            let mut out = sys::Coordinate { x: 0, y: 0 };
            // SAFETY: a live terminal that has not changed since it gave `at`.
            let result = unsafe {
                sys::ghostty_terminal_point_from_grid_ref(self.handle(), at, SCREEN, &mut out)
            };
            (result == sys::SUCCESS).then(|| Cell::read(out))
        };
        let (start, end) = (cell(&selection.start)?, cell(&selection.end)?);
        Some((start.min(end), start.max(end)))
    }

    /// The first and last cell of the word there. A path is one word, and
    /// brackets, quotes and colons end one. None on a blank.
    pub fn word_at(&self, cell: Cell) -> Option<(Cell, Cell)> {
        let options = sys::SelectWord {
            size: size_of::<sys::SelectWord>(),
            at: self.at(cell)?,
            boundaries: null(),
            boundaries_len: 0,
        };
        let mut found = NOTHING;
        // SAFETY: a live terminal, unchanged since `at`, and a sized struct.
        let result =
            unsafe { sys::ghostty_terminal_select_word(self.handle(), &options, &mut found) };
        (result == sys::SUCCESS)
            .then(|| self.ends(&found))
            .flatten()
    }

    /// The first and last cell of the line there, over all the rows it wrapped
    /// to, without the blanks around it. None if it's blank.
    pub fn line_at(&self, cell: Cell) -> Option<(Cell, Cell)> {
        let options = sys::SelectLine {
            size: size_of::<sys::SelectLine>(),
            at: self.at(cell)?,
            whitespace: null(),
            whitespace_len: 0,
            prompt_boundary: false,
        };
        let mut found = NOTHING;
        // SAFETY: as in `word_at`.
        let result =
            unsafe { sys::ghostty_terminal_select_line(self.handle(), &options, &mut found) };
        (result == sys::SUCCESS)
            .then(|| self.ends(&found))
            .flatten()
    }

    /// Select from one cell to another, both included, or nothing.
    pub fn select(&mut self, ends: Option<(Cell, Cell)>) {
        let selection = ends.and_then(|(from, to)| {
            Some(sys::Selection {
                start: self.at(self.whole(from).0)?,
                end: self.at(self.whole(to).1)?,
                rectangle: false,
            })
        });
        let value = selection
            .as_ref()
            .map_or(null(), |selection| (&raw const *selection).cast());
        // SAFETY: a live terminal, unchanged since `at`. It copies the
        // selection, and null clears it (terminal.h:2244).
        unsafe {
            sys::ghostty_terminal_set(self.handle(), sys::option::SELECTION, value);
        }
    }

    /// The text from one cell to another, both included. None if one of them is gone.
    pub fn text_between(&self, from: Cell, to: Cell) -> Option<String> {
        let selection = sys::Selection {
            start: self.at(self.whole(from).0)?,
            end: self.at(self.whole(to).1)?,
            rectangle: false,
        };
        Some(self.format(false, true, Some(&selection)))
    }

    /// Both cells of a wide character, if one is there.
    fn whole(&self, cell: Cell) -> (Cell, Cell) {
        let mut wide = 0i32;
        if let Some(at) = self.at(cell) {
            let mut raw = 0;
            // SAFETY: a live terminal, unchanged since `at`; WIDE is an enum.
            unsafe {
                sys::ghostty_grid_ref_cell(&at, &mut raw);
                sys::ghostty_cell_get(raw, sys::cell::WIDE, (&raw mut wide).cast());
            }
        }
        let beside = |by: i16| Cell {
            column: cell.column.saturating_add_signed(by),
            ..cell
        };
        match wide {
            1 => (cell, beside(1)),
            2 => (beside(-1), cell),
            _ => (cell, cell),
        }
    }

    fn selection(&self) -> Option<sys::Selection> {
        let mut selection = NOTHING;
        // SAFETY: a live terminal; SELECTION fills this struct.
        let result = unsafe {
            sys::ghostty_terminal_get(
                self.handle(),
                sys::data::SELECTION,
                (&raw mut selection).cast(),
            )
        };
        (result == sys::SUCCESS).then_some(selection)
    }

    /// The first and the last cell that is selected.
    pub fn selected_cells(&self) -> Option<(Cell, Cell)> {
        self.selection().and_then(|selection| self.ends(&selection))
    }

    /// What is selected, as text: wrapped lines rejoined, and no blanks at the
    /// ends of lines. None when nothing is.
    pub fn selected_text(&self) -> Option<String> {
        self.selection()
            .map(|selection| self.format(false, true, Some(&selection)))
    }
}

const NOWHERE: sys::GridRef = sys::GridRef {
    node: null_mut(),
    x: 0,
    y: 0,
};
pub(crate) const NOTHING: sys::Selection = sys::Selection {
    start: NOWHERE,
    end: NOWHERE,
    rectangle: false,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::tests::{size, terminal};

    fn cell(row: usize, column: u16) -> Cell {
        Cell { row, column }
    }

    fn copied(terminal: &mut Terminal, from: Cell, to: Cell) -> String {
        terminal.select(Some((from, to)));
        terminal.selected_text().expect("a selection")
    }

    /// The cells each row on screen shows as selected.
    fn shown(terminal: &mut Terminal, top: usize) -> Vec<(i32, (u16, u16))> {
        terminal.show();
        terminal.refresh(top);
        let mut rows = Vec::new();
        let picture = terminal.picture().expect("a picture");
        picture.each_row(|row| rows.extend(row.selected().map(|cells| (row.y, cells))));
        picture.drawn();
        rows
    }

    #[test]
    fn both_ends_are_copied_and_shown() {
        let mut t = terminal(20, 4, "first line\r\nsecond\r\nthird");
        assert_eq!(t.selected_text(), None);
        assert_eq!(copied(&mut t, cell(0, 6), cell(0, 9)), "line");
        assert_eq!(shown(&mut t, 0), [(0, (6, 9))]);
        // Backwards is the same, and blanks at the ends of lines stay behind.
        let text = "line\nsecond\nthi";
        assert_eq!(copied(&mut t, cell(0, 6), cell(2, 2)), text);
        assert_eq!(copied(&mut t, cell(2, 2), cell(0, 6)), text);
        assert_eq!(shown(&mut t, 0), [(0, (6, 19)), (1, (0, 19)), (2, (0, 2))]);
        t.select(None);
        assert_eq!(t.selected_text(), None);
        assert_eq!(shown(&mut t, 0), []);
    }

    #[test]
    fn a_line_that_wrapped_is_copied_as_one() {
        let mut t = terminal(10, 4, "0123456789abcdef\r\nnext");
        assert_eq!(copied(&mut t, cell(0, 8), cell(2, 3)), "89abcdef\nnext");
    }

    #[test]
    fn a_word_is_a_path_but_not_the_brackets_around_it() {
        let t = terminal(40, 4, "see (/usr/share/x-1.txt) twice");
        let word = t.word_at(cell(0, 9)).expect("a word");
        assert_eq!(word, (cell(0, 5), cell(0, 22)));
        assert_eq!(t.word_at(cell(0, 26)).expect("a word").0, cell(0, 25));
        assert_eq!(t.word_at(cell(2, 0)), None, "nothing is there");
    }

    #[test]
    fn a_line_is_all_of_it_however_often_it_wrapped() {
        let t = terminal(10, 5, "one\r\n  0123456789abcdef\r\ntwo");
        let line = t.line_at(cell(2, 3)).expect("a line");
        assert_eq!(line, (cell(1, 2), cell(2, 7)));
        assert_eq!(t.line_at(cell(4, 0)), None, "a blank one");
    }

    #[test]
    fn half_a_wide_character_is_the_whole_of_it() {
        let mut t = terminal(20, 4, "a日本b");
        assert_eq!(copied(&mut t, cell(0, 0), cell(0, 1)), "a日");
        assert_eq!(shown(&mut t, 0), [(0, (0, 2))]);
        assert_eq!(copied(&mut t, cell(0, 2), cell(0, 3)), "日本");
        assert_eq!(shown(&mut t, 0), [(0, (1, 4))]);
    }

    #[test]
    fn a_selection_stays_on_its_text_when_output_scrolls_and_lines_rewrap() {
        let mut t = terminal(20, 3, "alpha beta gamma\r\n");
        t.select(Some((cell(0, 6), cell(0, 9))));
        let mark = t.mark(cell(0, 6)).expect("a mark");
        for line in 0..10 {
            t.write(format!("line {line}\r\n").as_bytes());
        }
        assert_eq!(t.selected_text().as_deref(), Some("beta"));
        assert_eq!(mark.cell(), Some(cell(0, 6)));
        t.resize(size(8, 3));
        assert_eq!(t.selected_text().as_deref(), Some("beta"));
        assert_eq!(t.word_at(mark.cell().expect("still there")).map(|w| w.1), {
            // Eight columns: "alpha be", "ta gamma".
            Some(cell(1, 1))
        });
    }

    #[test]
    fn a_mark_outlives_its_text_and_its_terminal() {
        let mut t = terminal(20, 3, "gone soon\r\n");
        let mark = t.mark(cell(0, 0)).expect("a mark");
        t.wipe();
        t.write(b"\x1b[3J");
        let after = mark.cell();
        assert!(after.is_none() || after == Some(cell(0, 0)), "{after:?}");
        drop(t);
        assert_eq!(mark.cell(), None);
    }

    #[test]
    fn a_program_that_takes_the_screen_or_gives_it_back_clears_the_selection() {
        let mut t = terminal(20, 3, "shell\r\n");
        t.select(Some((cell(0, 0), cell(0, 4))));
        t.write(b"\x1b[?1049h\x1b[Hfull screen");
        assert_eq!(t.selected_text(), None);
        assert_eq!(copied(&mut t, cell(0, 0), cell(0, 3)), "full");
        t.write(b"\x1b[?1049l");
        assert_eq!(t.selected_text(), None);
    }

    #[test]
    fn a_place_outside_the_terminal_selects_nothing() {
        let mut t = terminal(20, 3, "x");
        t.select(Some((cell(0, 0), cell(500, 0))));
        assert_eq!(t.selected_text(), None);
        assert!(t.mark(cell(500, 0)).is_none());
        assert_eq!(t.word_at(cell(500, 0)), None);
    }
}
