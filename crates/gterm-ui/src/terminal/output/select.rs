// SPDX-License-Identifier: GPL-3.0-or-later
//! Selecting output with the mouse, over as many blocks as it takes.
//!
//! A selection lies between two edges. An [`Edge`] is a place between two
//! characters of a block, whose heading counts as one character in a row above
//! the others. Each block's terminal keeps its own part of the selection, so
//! that stays on its text whatever the list does. Here is only where it began,
//! as a mark that follows its character, and which blocks have a part.

use super::*;
use crate::terminal::stack::Spot;
use gterm_engine::select::{Cell as At, Mark};

/// The heading's row.
const HEADING: i64 = -1;

/// How fast the view moves when the pointer is at its edge, in rows a second,
/// and how much faster for each pixel further out.
const ROWS_A_SECOND: f64 = 6.0;
const FASTER: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Edge {
    /// The block's place in the list, from the top. A selection goes by what is
    /// on the screen, whatever the order of the blocks is.
    place: usize,
    row: i64,
    column: u16,
}

/// What a drag goes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Unit {
    #[default]
    Character,
    Word,
    Line,
}

impl Unit {
    /// For one click, two, or three, and then from the start again.
    fn of(clicks: i32) -> Self {
        match (clicks.max(1) - 1) % 3 {
            0 => Self::Character,
            1 => Self::Word,
            _ => Self::Line,
        }
    }
}

/// Where the selection began.
struct Anchor {
    block: u64,
    /// None on the heading.
    cell: Option<Mark>,
    after: bool,
}

/// A block's part in the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    block: u64,
    heading: bool,
    /// All of the block, as one between two others is.
    whole: bool,
}

/// While the button is down.
#[derive(Clone, Copy, Debug)]
struct Drag {
    from: (f64, f64),
    to: (f64, f64),
    /// Far enough from where it began to mean something.
    moved: bool,
    /// The view was at the end, following the output.
    followed: bool,
}

#[derive(Default)]
pub struct Selection {
    anchor: RefCell<Option<Anchor>>,
    unit: Cell<Unit>,
    parts: RefCell<Vec<Part>>,
    drag: Cell<Option<Drag>>,
    /// The view is watched, to move it when the pointer leaves it.
    watched: Cell<bool>,
}

impl Selection {
    pub fn is_dragging(&self) -> bool {
        self.drag.get().is_some()
    }

    pub fn has_heading(&self, block: u64) -> bool {
        let parts = self.parts.borrow();
        parts.iter().any(|part| part.block == block && part.heading)
    }
}

/// The two edges of what is under the pointer. The block has this place.
fn edges(spot: Spot, place: usize, unit: Unit, screen: &Terminal) -> (Edge, Edge) {
    let edge = |row: i64, column: u16| Edge { place, row, column };
    let after = u16::from(spot.after);
    let Some(cell) = spot.cell else {
        return match unit {
            Unit::Character => (edge(HEADING, after), edge(HEADING, after)),
            _ => (edge(HEADING, 0), edge(HEADING, 1)),
        };
    };
    let found = match unit {
        Unit::Character => None,
        Unit::Word => screen.word_at(cell),
        Unit::Line => screen.line_at(cell),
    };
    match found {
        Some((first, last)) => (
            edge(first.row as i64, first.column),
            edge(last.row as i64, last.column + 1),
        ),
        // Where there is no word, there is nothing to take.
        None => {
            let here = edge(cell.row as i64, cell.column + after);
            (here, here)
        }
    }
}

/// What lies between two edges in the block at one place: whether its heading
/// does, and from which cell to which. It has `rows` rows of `columns` cells.
fn between(
    place: usize,
    (from, to): (Edge, Edge),
    rows: usize,
    columns: u16,
) -> (bool, Option<(At, At)>) {
    let edge = |row: i64, column: u16| Edge { place, row, column };
    let heading = from < edge(HEADING, 1) && to > edge(HEADING, 0);
    let last_column = columns.saturating_sub(1);
    let first = if from <= edge(0, 0) {
        At::default()
    } else if from.column >= columns {
        At {
            row: from.row as usize + 1,
            column: 0,
        }
    } else {
        At {
            row: from.row as usize,
            column: from.column,
        }
    };
    let end_of = |row: usize| At {
        row,
        column: last_column,
    };
    let last = if to.place > place {
        rows.checked_sub(1).map(end_of)
    } else if to.column > 0 && to.row >= 0 {
        Some(At {
            row: to.row as usize,
            column: to.column - 1,
        })
    } else {
        // Before the first character of a row: the row above has the last one.
        usize::try_from(to.row - 1).ok().map(end_of)
    };
    let cells = last
        .filter(|last| rows > 0 && first <= *last)
        .map(|last| (first, last));
    (heading, cells)
}

/// How far the view should move in `seconds`, for a pointer at `y` of a view
/// `height` tall. It starts `edge` before the end: there is nothing below a
/// window at the bottom of the screen to point at.
fn scroll_by(y: f64, height: f64, edge: f64, cell_height: f64, seconds: f64) -> f64 {
    let past = if y < edge {
        y - edge
    } else {
        (y - (height - edge)).max(0.0)
    };
    if past == 0.0 {
        return 0.0;
    }
    (past.signum() * ROWS_A_SECOND * cell_height + past * FASTER) * seconds
}

impl Output {
    fn selection(&self) -> &Selection {
        &self.imp().selection
    }

    /// The button went down, for the `clicks`th time in a row. With `extend`,
    /// what is selected already gets longer or shorter.
    pub fn begin_selecting(&self, x: f64, y: f64, clicks: i32, extend: bool) {
        let selection = self.selection();
        let extend = extend && selection.anchor.borrow().is_some();
        if !extend {
            self.deselect();
            selection.unit.set(Unit::of(clicks));
            *selection.anchor.borrow_mut() = self.session().and_then(|session| {
                let session = session.borrow();
                let spot = self.spot(&session, x, y)?;
                let block = session.blocks().get(spot.block)?;
                Some(Anchor {
                    block: block.id,
                    cell: spot.cell.and_then(|cell| block.screen.mark(cell)),
                    after: spot.after,
                })
            });
        }
        selection.drag.set(Some(Drag {
            from: (x, y),
            to: (x, y),
            moved: extend || selection.unit.get() != Unit::Character,
            // The view stands still under the pointer.
            followed: self.imp().following.replace(false),
        }));
        self.select_to_pointer();
        self.scroll_while_dragging();
    }

    /// The pointer moved with the button down.
    pub fn drag_selection(&self, x: f64, y: f64) {
        let selection = self.selection();
        let Some(mut drag) = selection.drag.get() else {
            return;
        };
        drag.to = (x, y);
        // A hand is never quite still. Half a character is meant.
        let least = self.sizes().cell_width / 2.0;
        drag.moved |= (x - drag.from.0).abs() >= least || (y - drag.from.1).abs() >= least;
        selection.drag.set(Some(drag));
        self.select_to_pointer();
    }

    /// The button is up again.
    pub fn end_selecting(&self) {
        let Some(drag) = self.selection().drag.take() else {
            return;
        };
        if self.has_selection() {
            self.imp().following.set(self.is_at_newest());
        } else if drag.followed {
            self.follow();
        }
    }

    pub fn has_selection(&self) -> bool {
        !self.selection().parts.borrow().is_empty()
    }

    pub fn deselect(&self) {
        let selection = self.selection();
        selection.anchor.take();
        let parts = selection.parts.take();
        if parts.is_empty() {
            return;
        }
        if let Some(session) = self.session() {
            let mut session = session.borrow_mut();
            for part in parts {
                if let Some(block) = block_mut(&mut session, part.block) {
                    block.screen.select(None);
                }
            }
        }
        self.queue_draw();
    }

    /// Select these cells of a block, or its command.
    pub(super) fn select_in(&self, id: u64, cells: Option<(At, At)>) {
        self.mark(None);
        self.deselect();
        let Some(session) = self.session() else {
            return;
        };
        if let Some(block) = block_mut(&mut session.borrow_mut(), id) {
            block.screen.select(cells);
            *self.selection().parts.borrow_mut() = vec![Part {
                block: id,
                heading: cells.is_none(),
                whole: false,
            }];
        }
        self.queue_draw();
    }

    /// The selected text, with the commands between it.
    pub fn selected_text(&self) -> Option<String> {
        let session = self.session()?;
        let mut session = session.borrow_mut();
        let mut texts = Vec::new();
        for part in self.selection().parts.borrow().iter() {
            let Some(block) = block_mut(&mut session, part.block) else {
                continue;
            };
            if part.heading && !block.command.is_empty() {
                texts.push(block.command.trim_end().to_string());
            }
            texts.extend(block.screen.selected_text());
            if !block.running && !self.imp().shown.borrow().contains_key(&part.block) {
                // Reading it has made it big again.
                self.compress_later(part.block);
            }
        }
        let text = texts.join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// The first selected cell, and its block.
    pub fn first_selected(&self) -> Option<(u64, At)> {
        let block = self.selection().parts.borrow().first()?.block;
        let session = self.session()?;
        let session = session.borrow();
        let blocks = session.blocks();
        let index = blocks.binary_search_by_key(&block, |it| it.id).ok()?;
        Some((block, blocks[index].screen.selected_cells()?.0))
    }

    /// The top and the bottom of the first selected row, in this widget.
    #[cfg(test)]
    pub fn where_selected(&self) -> Option<(f64, f64)> {
        let (block, cell) = self.first_selected()?;
        let session = self.session()?;
        let session = session.borrow();
        let blocks = session.blocks();
        let index = blocks.binary_search_by_key(&block, |it| it.id).ok()?;
        let place = *self.imp().stack.borrow().place(index)?;
        let row = cell.row as f64;
        let height = self.sizes().cell_height;
        let top = place.rows_top + row * height - self.value();
        Some((top, top + height))
    }

    /// Underline this, because it can be opened.
    pub fn set_link(&self, link: Option<(u64, At, At)>) {
        if self.imp().link.replace(link) != link {
            self.queue_draw();
        }
    }

    /// The cell at a point of this widget, with its block, if there is one.
    pub fn cell_at(&self, x: f64, y: f64) -> Option<(u64, At)> {
        let session = self.session()?;
        let session = session.borrow();
        let sizes = self.sizes();
        let blocks = session.blocks();
        let (index, top, rows) = if session.is_full_screen() {
            let rows = usize::from(session.size().rows);
            (blocks.len().checked_sub(1)?, sizes.pad, rows)
        } else {
            let stack = self.imp().stack.borrow();
            let index = stack.block_at(y + self.value())?;
            let place = stack.place(index)?;
            (index, place.rows_top - self.value(), place.rows)
        };
        let block = blocks.get(index)?;
        let column = (x - sizes.pad) / sizes.cell_width;
        let row = (y - top) / sizes.cell_height;
        let is_in = row >= 0.0
            && column >= 0.0
            && row < rows as f64
            && column < f64::from(block.screen.size().cols);
        is_in.then(|| {
            let cell = At {
                row: row as usize,
                column: column as u16,
            };
            (block.id, cell)
        })
    }

    /// What is under a point of this widget.
    fn spot(&self, session: &Session, x: f64, y: f64) -> Option<Spot> {
        let sizes = self.sizes();
        if session.is_full_screen() {
            let size = session.size();
            return Some(Spot {
                block: session.blocks().len().checked_sub(1)?,
                ..stack::spot_in(
                    x - sizes.pad,
                    y - sizes.pad,
                    usize::from(size.rows),
                    size.cols,
                    &sizes,
                )
            });
        }
        // Only what shows can be under the pointer, also when that has left.
        let y = y.clamp(0.0, f64::from(self.height())) + self.value();
        let blocks = session.blocks();
        let shown = self.imp().shown.borrow();
        self.imp().stack.borrow().spot(x, y, &sizes, |index| {
            blocks.get(index).map_or((1, 0.0), |block| {
                let width = shown.get(&block.id).map_or(0.0, |it| it.heading_width);
                (block.screen.size().cols, width)
            })
        })
    }

    /// Select from where it began to the pointer.
    pub(super) fn select_to_pointer(&self) {
        let selection = self.selection();
        let Some(drag) = selection.drag.get().filter(|drag| drag.moved) else {
            return;
        };
        let Some(session) = self.session() else {
            return;
        };
        let mut session = session.borrow_mut();
        let Some(range) = self.range_to(&session, drag.to) else {
            return;
        };
        let full_screen = session.is_full_screen();
        let mut before = selection.parts.take();
        let mut parts = Vec::new();
        for place in range.0.place..=range.1.place {
            let (index, rows) = {
                let stack = self.imp().stack.borrow();
                let index = if full_screen {
                    place
                } else {
                    stack.swap(place)
                };
                (index, stack.place(index).map(|it| it.rows))
            };
            let Some(block) = session.blocks_mut().get_mut(index) else {
                break;
            };
            let size = block.screen.size();
            let rows = if full_screen {
                usize::from(size.rows)
            } else {
                rows.unwrap_or(0)
            };
            let whole = range.0.place < place && place < range.1.place;
            let (heading, cells) = between(place, range, rows, size.cols);
            let was = before.iter().position(|part| part.block == block.id);
            let was_whole = was.is_some_and(|at| before.swap_remove(at).whole);
            if !(whole && was_whole) {
                block.screen.select(cells);
            }
            if heading || cells.is_some() {
                parts.push(Part {
                    block: block.id,
                    heading,
                    whole,
                });
            }
        }
        // What the pointer has come back from.
        for part in before {
            if let Some(block) = block_mut(&mut session, part.block) {
                block.screen.select(None);
            }
        }
        if !parts.is_empty() {
            self.imp().marked.set(None);
        }
        *selection.parts.borrow_mut() = parts;
        drop(session);
        self.queue_draw();
    }

    /// The edges of a selection from where it began to this point.
    fn range_to(&self, session: &Session, (x, y): (f64, f64)) -> Option<(Edge, Edge)> {
        let selection = self.selection();
        let blocks = session.blocks();
        let start = {
            let anchor = selection.anchor.borrow();
            let anchor = anchor.as_ref()?;
            let block = blocks
                .binary_search_by_key(&anchor.block, |block| block.id)
                .ok()?;
            match &anchor.cell {
                None => Spot {
                    block,
                    cell: None,
                    after: anchor.after,
                },
                // If its row is gone, the selection starts at the first there is.
                Some(mark) => Spot {
                    block,
                    cell: Some(mark.cell().unwrap_or_default()),
                    after: anchor.after && mark.cell().is_some(),
                },
            }
        };
        let end = self.spot(session, x, y)?;
        let unit = selection.unit.get();
        let stack = self.imp().stack.borrow();
        let ends = |spot: Spot| {
            let place = if session.is_full_screen() {
                spot.block
            } else {
                stack.swap(spot.block)
            };
            Some(edges(spot, place, unit, &blocks.get(spot.block)?.screen))
        };
        let (start, end) = (ends(start)?, ends(end)?);
        Some((start.0.min(end.0), start.1.max(end.1)))
    }

    /// Move the view while the pointer is above or below it.
    fn scroll_while_dragging(&self) {
        if self.selection().watched.replace(true) {
            return;
        }
        let last = Cell::new(None);
        self.add_tick_callback(move |output, clock| {
            let Some(drag) = output.selection().drag.get() else {
                output.selection().watched.set(false);
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            let seconds = last
                .replace(Some(now))
                .map_or(0.0, |last: i64| (now - last) as f64 / 1e6);
            let height = f64::from(output.height());
            let sizes = output.sizes();
            let by = scroll_by(drag.to.1, height, sizes.pad, sizes.cell_height, seconds);
            let adjustment = output.imp().vadjustment.borrow().clone();
            if by != 0.0
                // Two clicks near the edge are not a drag.
                && drag.moved
                && drag.to != drag.from
                && let Some(adjustment) = adjustment
            {
                adjustment.set_value(adjustment.value() + by);
            }
            glib::ControlFlow::Continue
        });
    }
}

fn block_mut(session: &mut Session, id: u64) -> Option<&mut Block<Terminal>> {
    let blocks = session.blocks_mut();
    let index = blocks.binary_search_by_key(&id, |block| block.id).ok()?;
    blocks.get_mut(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(place: usize, row: i64, column: u16) -> Edge {
        Edge { place, row, column }
    }

    fn at(row: usize, column: u16) -> At {
        At { row, column }
    }

    #[test]
    fn a_selection_in_one_block_goes_from_character_to_character() {
        let in_block = |from, to| between(1, (from, to), 5, 10);
        assert_eq!(
            in_block(edge(1, 0, 2), edge(1, 0, 4)),
            (false, Some((at(0, 2), at(0, 3))))
        );
        assert_eq!(
            in_block(edge(1, 0, 2), edge(1, 3, 1)),
            (false, Some((at(0, 2), at(3, 0))))
        );
        // From the end of a row, and to the start of one.
        assert_eq!(
            in_block(edge(1, 0, 10), edge(1, 2, 0)),
            (false, Some((at(1, 0), at(1, 9))))
        );
        assert_eq!(in_block(edge(1, 0, 10), edge(1, 1, 0)), (false, None));
        assert_eq!(in_block(edge(1, 2, 4), edge(1, 2, 4)), (false, None));
    }

    #[test]
    fn a_heading_counts_as_one_character() {
        let in_block = |from, to| between(1, (from, to), 5, 10);
        let (before, behind) = (edge(1, HEADING, 0), edge(1, HEADING, 1));
        assert_eq!(in_block(before, behind), (true, None));
        assert_eq!(in_block(before, before), (false, None));
        assert_eq!(in_block(behind, behind), (false, None));
        assert_eq!(
            in_block(before, edge(1, 0, 3)),
            (true, Some((at(0, 0), at(0, 2))))
        );
        assert_eq!(
            in_block(behind, edge(1, 0, 3)),
            (false, Some((at(0, 0), at(0, 2))))
        );
        assert_eq!(in_block(before, edge(1, 0, 0)), (true, None));
    }

    #[test]
    fn a_selection_over_three_blocks_takes_the_middle_one_whole() {
        let range = (edge(1, 2, 3), edge(3, 0, 5));
        let part = |block, rows| between(block, range, rows, 10);
        assert_eq!(part(1, 4), (false, Some((at(2, 3), at(3, 9)))));
        assert_eq!(part(2, 6), (true, Some((at(0, 0), at(5, 9)))));
        assert_eq!(part(2, 0), (true, None), "it printed nothing");
        assert_eq!(part(3, 4), (true, Some((at(0, 0), at(0, 4)))));
        // As far as the last one's heading.
        let range = (edge(1, 2, 3), edge(2, HEADING, 1));
        assert_eq!(between(2, range, 6, 10), (true, None));
        let range = (edge(1, 2, 3), edge(2, HEADING, 0));
        assert_eq!(between(2, range, 6, 10), (false, None));
    }

    #[test]
    fn clicks_go_round_from_characters_to_words_to_lines() {
        let units: Vec<Unit> = (1..=5).map(Unit::of).collect();
        use Unit::{Character, Line, Word};
        assert_eq!(units, [Character, Word, Line, Character, Word]);
    }

    #[test]
    fn the_view_moves_faster_the_further_the_pointer_is_out() {
        let by = |y| scroll_by(y, 100.0, 8.0, 20.0, 0.01);
        assert_eq!((by(8.0), by(50.0), by(92.0)), (0.0, 0.0, 0.0));
        assert!(by(7.0) < 0.0 && by(-50.0) < by(7.0));
        assert!(by(93.0) > 0.0 && by(150.0) > by(93.0));
        // Pixels: 6 rows of 20 a second, and 8 more for each past the edge.
        assert!((by(102.0) - 2.0).abs() < 1e-9);
    }
}
