// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(unsafe_code)]
//! What is written at a place in a terminal: the line with the cell of each of its
//! letters, and the links that programs make themselves (OSC 8).

use std::ptr::null_mut;

use crate::select::Cell;
use crate::sys;
use crate::vt::Terminal;

/// So many rows of a wrapped line are read above and below. Some addresses are longer
/// than one would think.
const ROWS_AROUND: usize = 24;

/// A line, over all the rows it wrapped to, and where each of its letters is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    /// The byte each letter starts at, and its cell.
    places: Vec<(usize, Cell)>,
}

impl Written {
    /// The letter in this cell, as the byte it starts at.
    pub fn at(&self, cell: Cell) -> Option<usize> {
        let index = self.places.partition_point(|(_, place)| *place <= cell);
        let (byte, place) = *self.places.get(index.checked_sub(1)?)?;
        (place.row == cell.row).then_some(byte)
    }

    /// The first and the last cell of these bytes.
    pub fn cells(&self, bytes: std::ops::Range<usize>) -> Option<(Cell, Cell)> {
        let cell = |byte: usize| {
            let index = self.places.partition_point(|(start, _)| *start <= byte);
            Some(self.places.get(index.checked_sub(1)?)?.1)
        };
        Some((cell(bytes.start)?, cell(bytes.end.checked_sub(1)?)?))
    }
}

/// A link a program made: where it leads, and the first and last cell of its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub address: String,
    pub from: Cell,
    pub to: Cell,
}

impl Terminal {
    /// The line at a cell. None if there is nothing in it.
    pub fn written_at(&self, cell: Cell) -> Option<Written> {
        let (first, last) = self.line_at(cell)?;
        let rows = first.row.max(cell.row.saturating_sub(ROWS_AROUND))
            ..=last.row.min(cell.row + ROWS_AROUND);
        let mut written = Written::default();
        for row in rows {
            let last = if row == last.row {
                last.column
            } else {
                u16::MAX
            };
            self.each_cell(row, |column, letters| {
                if column <= last {
                    written
                        .places
                        .push((written.text.len(), Cell { row, column }));
                    written.text.push_str(letters);
                }
                true
            });
        }
        Some(written)
    }

    /// Visit the letters of a row, each with its column, for as long as `visit` wants.
    /// An empty cell is a blank.
    fn each_cell(&self, row: usize, mut visit: impl FnMut(u16, &str) -> bool) {
        /// screen.h: the second half of a wide letter, and the cell at the end of a row
        /// that was too narrow for one.
        const NOT_A_LETTER: [i32; 2] = [2, 3];
        const CLUSTER: i32 = 1;
        let Some(first) = self.at(Cell { row, column: 0 }) else {
            return;
        };
        let mut letters = String::new();
        for column in 0..self.size().cols.max(1) {
            let at = sys::GridRef {
                x: first.x + column,
                ..first
            };
            let (mut cell, mut codepoint, mut wide, mut tag) = (0u64, 0u32, 0i32, 0i32);
            letters.clear();
            // SAFETY: a live terminal, unchanged since `at`. The cells of a row sit next
            // to each other in its page. Each value has the type screen.h gives.
            unsafe {
                sys::ghostty_grid_ref_cell(&at, &mut cell);
                sys::ghostty_cell_get(cell, sys::cell::WIDE, (&raw mut wide).cast());
                sys::ghostty_cell_get(cell, sys::cell::CONTENT_TAG, (&raw mut tag).cast());
                sys::ghostty_cell_get(cell, sys::cell::CODEPOINT, (&raw mut codepoint).cast());
            }
            if NOT_A_LETTER.contains(&wide) {
                continue;
            }
            if tag == CLUSTER {
                let (mut all, mut count) = ([0u32; 16], 0usize);
                // SAFETY: as above, and the buffer has room for as many as it says.
                let result = unsafe {
                    sys::ghostty_grid_ref_graphemes(&at, all.as_mut_ptr(), all.len(), &mut count)
                };
                if result == sys::SUCCESS {
                    letters.extend(all[..count].iter().filter_map(|it| char::from_u32(*it)));
                }
            }
            if letters.is_empty() {
                let letter = char::from_u32(codepoint).filter(|letter| *letter != '\0');
                letters.push(letter.unwrap_or(' '));
            }
            if !visit(column, &letters) {
                return;
            }
        }
    }

    /// Where the link leads that a program put on this cell, if it did.
    fn address_at(&self, cell: Cell) -> Option<String> {
        let at = self.at(cell)?;
        let mut len = 0usize;
        // SAFETY: a live terminal, unchanged since `at`. Without a buffer it only says
        // how long the address is (grid_ref.h:190).
        unsafe { sys::ghostty_grid_ref_hyperlink_uri(&at, null_mut(), 0, &mut len) };
        if len == 0 {
            return None;
        }
        let mut bytes = vec![0u8; len];
        // SAFETY: as above, with a buffer of that length.
        let result = unsafe {
            sys::ghostty_grid_ref_hyperlink_uri(&at, bytes.as_mut_ptr(), bytes.len(), &mut len)
        };
        (result == sys::SUCCESS)
            .then(|| String::from_utf8(bytes).ok())
            .flatten()
    }

    /// The link a program put on this cell, as far as it goes on in its row and in the
    /// rows around it.
    pub fn made_link_at(&self, cell: Cell) -> Option<Made> {
        let address = self.address_at(cell)?;
        let same = |cell: &Cell| self.address_at(*cell).as_deref() == Some(address.as_str());
        let last = self.size().cols.saturating_sub(1);
        let before = |cell: Cell| match cell {
            Cell { row: 0, column: 0 } => None,
            Cell { row, column: 0 } => Some(Cell {
                row: row - 1,
                column: last,
            }),
            Cell { row, column } => Some(Cell {
                row,
                column: column - 1,
            }),
        };
        let after = |cell: Cell| {
            Some(if cell.column < last {
                Cell {
                    column: cell.column + 1,
                    ..cell
                }
            } else {
                Cell {
                    row: cell.row + 1,
                    column: 0,
                }
            })
        };
        // Nobody writes a longer text for one.
        const LONGEST: usize = 2000;
        let go = |step: &dyn Fn(Cell) -> Option<Cell>| {
            std::iter::successors(Some(cell), |at| step(*at).filter(same))
                .take(LONGEST)
                .last()
                .unwrap_or(cell)
        };
        let (from, to) = (go(&before), go(&after));
        Some(Made { address, from, to })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::tests::terminal;

    fn cell(row: usize, column: u16) -> Cell {
        Cell { row, column }
    }

    #[test]
    fn each_letter_of_a_wrapped_line_has_its_cell() {
        let t = terminal(10, 4, "first\r\nsee src/main.rs:12 日本 é\r\nlast");
        let line = t.written_at(cell(2, 3)).expect("a line");
        assert_eq!(line.text, "see src/main.rs:12 日本 é");
        assert_eq!(line.at(cell(1, 0)), Some(0));
        assert_eq!(line.at(cell(2, 3)), Some(13));
        assert_eq!(&line.text[13..15], "rs");
        // A wide letter that doesn't fit is in the next row. Its second half is that
        // letter.
        let wide = line.text.find('日').expect("it");
        assert_eq!(line.at(cell(2, 9)), Some(wide - 1));
        assert_eq!(line.at(cell(3, 1)), Some(wide));
        assert_eq!(line.cells(4..18), Some((cell(1, 4), cell(2, 7))));
        let cells = line.cells(wide..wide + 6);
        assert_eq!(cells, Some((cell(3, 0), cell(3, 2))));
        assert_eq!(line.at(cell(0, 0)), None);
        assert_eq!(line.at(cell(3, 9)), Some(line.text.len() - 2));
        assert_eq!(t.written_at(cell(4, 0)).expect("a line").text, "last");
        assert_eq!(terminal(10, 4, "a\r\n\r\nb").written_at(cell(1, 0)), None);
        let joined = terminal(10, 4, "e\u{301}x").written_at(cell(0, 0));
        assert_eq!(joined.expect("a line").text, "e\u{301}x");
    }

    #[test]
    fn a_link_that_a_program_made_is_found_with_all_its_text() {
        let link = |to: &str, text: &str| format!("\x1b]8;;{to}\x1b\\{text}\x1b]8;;\x1b\\");
        let text = format!(
            "a {} b\r\n{}{}",
            link("https://example.org/x", "over two rows"),
            link("file:///tmp/one", "one"),
            link("file:///tmp/two", "two")
        );
        let t = terminal(10, 4, &text);
        let made = |address: &str, from, to| {
            Some(Made {
                address: address.into(),
                from,
                to,
            })
        };
        let over_two = made("https://example.org/x", cell(0, 2), cell(1, 4));
        assert_eq!(t.made_link_at(cell(0, 2)), over_two);
        assert_eq!(t.made_link_at(cell(1, 4)), over_two);
        assert_eq!(t.made_link_at(cell(0, 0)), None);
        assert_eq!(t.made_link_at(cell(1, 6)), None);
        let two = made("file:///tmp/two", cell(2, 3), cell(2, 5));
        assert_eq!(t.made_link_at(cell(2, 4)), two);
        assert_eq!(t.made_link_at(cell(3, 0)), None);
    }
}
