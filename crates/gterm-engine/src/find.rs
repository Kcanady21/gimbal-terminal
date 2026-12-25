// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(unsafe_code)]
//! Looking for text in a terminal, its scrollback included.
//!
//! The library goes through it a little at a time, so that a long output doesn't
//! hold up the window. Capitals don't matter for the letters A to Z, and a line that
//! wraps is one line. What was compressed stays so.

use std::ffi::c_void;
use std::ops::Range;
use std::ptr::{NonNull, null, null_mut};

use crate::select::{Cell, NOTHING};
use crate::sys;
use crate::vt::Terminal;

/// One search in one terminal. It may outlive that, and then finds nothing more.
pub struct Search(NonNull<c_void>);

/// A line with something that was found in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Where it is in `text`.
    pub at: Range<usize>,
}

/// So many rows of a wrapped line are looked at above and below. A file without line
/// breaks can be one line of a million letters.
const ROWS_AROUND: usize = 3;

impl Terminal {
    /// Look for this text. Nothing is read before [`Search::go_on`].
    pub fn search(&self, text: &str) -> Option<Search> {
        if text.is_empty() {
            return None;
        }
        let mut raw = null_mut();
        let needle = sys::Str {
            ptr: text.as_ptr(),
            len: text.len(),
        };
        // SAFETY: a live terminal; `raw` receives the handle. The needle is copied.
        unsafe {
            sys::ghostty_search_new(null(), &mut raw, self.handle());
            let search = Search(NonNull::new(raw)?);
            let result =
                sys::ghostty_search_set(raw, sys::search::NEEDLE, (&raw const needle).cast());
            (result == sys::SUCCESS).then_some(search)
        }
    }

    /// Where this search has found something, from the top down: the first and the
    /// last cell of each. Of more than `most`, the last ones.
    pub fn found(&self, search: &Search, most: usize) -> Vec<(Cell, Cell)> {
        // The library gives all of them or none.
        let count = search.count();
        let mut found = vec![NOTHING; count];
        let mut buffer = sys::Selections {
            ptr: found.as_mut_ptr(),
            cap: count,
            len: 0,
        };
        // SAFETY: the buffer has room for `cap` of them.
        let result = unsafe {
            sys::ghostty_search_get(
                search.0.as_ptr(),
                sys::search::MATCHES,
                (&raw mut buffer).cast(),
            )
        };
        if result != sys::SUCCESS {
            return Vec::new();
        }
        // It has the newest first.
        found.truncate(buffer.len.min(most));
        found.iter().rev().filter_map(|it| self.ends(it)).collect()
    }

    /// The line that this is in, over the rows it wrapped to. What was looked for is
    /// `len` bytes long.
    pub fn line_with(&self, (from, to): (Cell, Cell), len: usize) -> Option<Line> {
        let (first, last) = self.line_at(from)?;
        let first = first.max(Cell {
            row: from.row.saturating_sub(ROWS_AROUND),
            column: 0,
        });
        let last = last.min(Cell {
            row: to.row + ROWS_AROUND,
            column: self.size().cols.saturating_sub(1),
        });
        let text = self.text_between(first, last)?;
        // Blanks at the end of what comes before would be left out, so that is no
        // measure of where it starts.
        let rest = self.text_between(from.max(first), last)?;
        let start = text.len().checked_sub(rest.len())?;
        let end = text.floor_char_boundary((start + len).min(text.len()));
        text.is_char_boundary(start).then_some(Line {
            text,
            at: start..end.max(start),
        })
    }
}

impl Search {
    /// Search a little further, for a third of a millisecond at most. False when all
    /// of it has been searched.
    pub fn go_on(&mut self) -> bool {
        let mut status = 0i32;
        // SAFETY: a live handle. Its terminal is on this thread, like everything else
        // that uses it, and can be gone.
        unsafe {
            if sys::ghostty_search_tick(self.0.as_ptr(), &mut status) != sys::SUCCESS {
                return false;
            }
            if status == sys::search::FEED_REQUIRED {
                sys::ghostty_search_feed(self.0.as_ptr());
                sys::ghostty_search_get(
                    self.0.as_ptr(),
                    sys::search::STATUS,
                    (&raw mut status).cast(),
                );
            }
        }
        status != sys::search::COMPLETE
    }

    /// How often it has been found so far.
    pub fn count(&self) -> usize {
        let mut count = 0usize;
        // SAFETY: a live handle, and TOTAL_MATCHES is a size_t.
        unsafe {
            sys::ghostty_search_get(
                self.0.as_ptr(),
                sys::search::TOTAL_MATCHES,
                (&raw mut count).cast(),
            );
        }
        count
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: freed once, before or after its terminal.
        unsafe { sys::ghostty_search_free(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::tests::{size, terminal};

    fn cell(row: usize, column: u16) -> Cell {
        Cell { row, column }
    }

    fn search(terminal: &Terminal, text: &str) -> Search {
        let mut search = terminal.search(text).expect("a search");
        while search.go_on() {}
        search
    }

    fn found(terminal: &Terminal, text: &str) -> Vec<(Cell, Cell)> {
        terminal.found(&search(terminal, text), 100)
    }

    /// Each line with what was found in it between two bars.
    fn lines(terminal: &Terminal, text: &str) -> Vec<String> {
        let line = |cells| {
            let Line { text, at } = terminal.line_with(cells, text.len()).expect("a line");
            format!(
                "{}|{}|{}",
                &text[..at.start],
                &text[at.clone()],
                &text[at.end..]
            )
        };
        found(terminal, text).into_iter().map(line).collect()
    }

    #[test]
    fn it_is_found_from_the_top_down_whatever_its_capitals() {
        let t = terminal(20, 4, "Error one\r\nfine\r\nan ERROR, error");
        assert_eq!(
            found(&t, "error"),
            [
                (cell(0, 0), cell(0, 4)),
                (cell(2, 3), cell(2, 7)),
                (cell(2, 10), cell(2, 14))
            ]
        );
        assert_eq!(
            t.found(&search(&t, "error"), 1),
            [(cell(2, 10), cell(2, 14))]
        );
        assert_eq!(
            lines(&t, "error"),
            ["|Error| one", "an |ERROR|, error", "an ERROR, |error|"]
        );
        assert_eq!(found(&t, "errors"), []);
        assert!(t.search("").is_none());
    }

    #[test]
    fn a_wrapped_line_is_one_line() {
        let t = terminal(10, 4, "one two three four\r\nétè 日本語 end");
        assert_eq!(found(&t, "two three"), [(cell(0, 4), cell(1, 2))]);
        assert_eq!(lines(&t, "two three"), ["one |two three| four"]);
        assert_eq!(lines(&t, "four"), ["one two three |four|"]);
        assert_eq!(lines(&t, "本語"), ["étè 日|本語| end"]);
        assert_eq!(lines(&t, "è"), ["ét|è| 日本語 end"]);
        // A blank before it, or at its start.
        assert_eq!(lines(&t, " three"), ["one two| three| four"]);
    }

    #[test]
    fn a_line_without_an_end_is_cut_around_it() {
        let long = format!("{}here{}", "x".repeat(995), "y".repeat(995));
        let t = terminal(10, 4, &long);
        let line = &lines(&t, "here")[0];
        assert!(line.contains("x|here|y"), "{line}");
        assert!(line.len() < 90, "{line}");
    }

    #[test]
    fn what_has_scrolled_away_is_found_and_stays_small() {
        let mut t = terminal(80, 10, "");
        for number in 0..5000 {
            t.write(format!("line {number} of many\r\n").as_bytes());
        }
        while t.compress_step() {}
        let before = t.memory();
        assert_eq!(found(&t, "line 41 "), [(cell(41, 0), cell(41, 7))]);
        assert_eq!(search(&t, "of many").count(), 5000);
        assert!(t.memory() <= before + (64 << 10), "{before} {}", t.memory());
        // It keeps up with what comes while it goes on.
        let mut slow = t.search("late").expect("a search");
        slow.go_on();
        t.write(b"too late\r\n");
        while slow.go_on() {}
        assert_eq!(slow.count(), 1);
    }

    #[test]
    fn a_place_is_followed_and_a_search_can_outlive_its_terminal() {
        let mut t = terminal(20, 4, "one two three four");
        let (from, _) = found(&t, "three")[0];
        let mark = t.mark(from).expect("a mark");
        t.resize(size(10, 4));
        assert_eq!(mark.cell(), Some(cell(0, 8)));
        assert_eq!(found(&t, "three")[0].0, cell(0, 8));
        let mut search = t.search("four").expect("a search");
        drop(t);
        assert!(!search.go_on());
        assert_eq!(search.count(), 0);
    }

    #[test]
    fn a_program_that_has_the_screen_is_searched_as_far_as_it_shows() {
        let mut t = terminal(20, 4, "before\r\n");
        t.write(b"\x1b[?1049hinside");
        assert_eq!(found(&t, "before"), []);
        assert_eq!(found(&t, "inside").len(), 1);
        t.write(b"\x1b[?1049l");
        assert_eq!(found(&t, "before").len(), 1);
        assert_eq!(found(&t, "inside"), []);
    }
}
