// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/stack.rs
//! Where each block goes: the arithmetic of the output list, with no widget in
//! it. Everything is in pixels from the top of the list, as `f64`: a day's
//! output is more pixels tall than an `f32` can count.

use std::ops::Range;

use gterm_engine::select::Cell;

/// The sizes the list is built from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub cell_width: f64,
    pub cell_height: f64,
    /// The line with the command and how it went.
    pub header: f64,
    /// Between two blocks.
    pub gap: f64,
    /// Around the list.
    pub pad: f64,
}

/// One block's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub top: f64,
    /// Where its first row starts, below the header if it has one.
    pub rows_top: f64,
    pub rows: usize,
    pub bottom: f64,
}

/// The character nearest to a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub block: usize,
    /// None on the block's heading.
    pub cell: Option<Cell>,
    /// The point is on the right half of it, or past it.
    pub after: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stack {
    places: Vec<Place>,
    pub height: f64,
}

impl Stack {
    /// Stack blocks from the top down, each as `(has a header, rows)`.
    pub fn new(blocks: impl IntoIterator<Item = (bool, usize)>, sizes: &Sizes) -> Self {
        let mut top = sizes.pad;
        let places: Vec<Place> = blocks
            .into_iter()
            .map(|(header, rows)| {
                let rows_top = top + if header { sizes.header } else { 0.0 };
                let bottom = rows_top + rows as f64 * sizes.cell_height;
                let place = Place {
                    top,
                    rows_top,
                    rows,
                    bottom,
                };
                top = bottom + sizes.gap;
                place
            })
            .collect();
        let height = places
            .last()
            .map_or(2.0 * sizes.pad, |last| last.bottom + sizes.pad);
        Self { places, height }
    }

    pub fn place(&self, index: usize) -> Option<&Place> {
        self.places.get(index)
    }

    /// The blocks that show in a view `page` tall, scrolled to `value`.
    pub fn visible(&self, value: f64, page: f64) -> Range<usize> {
        let first = self.places.partition_point(|place| place.bottom <= value);
        let last = self
            .places
            .partition_point(|place| place.top < value + page);
        first..last.max(first)
    }

    /// The block at the top of the view and how far it is scrolled, to come
    /// back to after heights have changed.
    pub fn anchor(&self, value: f64) -> Option<(usize, f64)> {
        let index = self.places.partition_point(|place| place.bottom <= value);
        self.places
            .get(index)
            .map(|place| (index, value - place.top))
    }

    /// What is at a point, `y` from the top of the list. Beside a row it's the
    /// row's first or last character, and between two blocks the last one
    /// above. `block` gives a block's columns, and how wide its heading is.
    pub fn spot(
        &self,
        x: f64,
        y: f64,
        sizes: &Sizes,
        block: impl Fn(usize) -> (u16, f64),
    ) -> Option<Spot> {
        let above = self.places.partition_point(|place| place.top <= y);
        let index = above.saturating_sub(1);
        let place = self.places.get(index)?;
        let (columns, heading) = block(index);
        let x = x - sizes.pad;
        let has_heading = place.rows_top > place.top;
        let on_heading = |after: bool| Spot {
            block: index,
            cell: None,
            after,
        };
        if has_heading && (y < place.rows_top || place.rows == 0) {
            let after = above > 0 && (y >= place.rows_top || x >= heading / 2.0);
            return Some(on_heading(after));
        }
        Some(Spot {
            block: index,
            ..spot_in(x, y - place.rows_top, place.rows, columns, sizes)
        })
    }

    /// The scroll position that brings an anchor back.
    pub fn at_anchor(&self, (index, offset): (usize, f64)) -> Option<f64> {
        self.places
            .get(index)
            .map(|place| place.top + offset.min(place.bottom - place.top))
    }
}

impl Place {
    /// The rows that show, from the first one that is at least partly in view.
    pub fn rows_in(&self, value: f64, page: f64, cell_height: f64) -> Range<usize> {
        let first = ((value - self.rows_top) / cell_height).floor().max(0.0) as usize;
        let last = ((value + page - self.rows_top) / cell_height)
            .ceil()
            .max(0.0) as usize;
        let first = first.min(self.rows);
        first..last.clamp(first, self.rows)
    }
}

/// What is at a point of `rows` rows of `columns` cells. Above them it's the
/// first character, and below them the last.
pub fn spot_in(x: f64, y: f64, rows: usize, columns: u16, sizes: &Sizes) -> Spot {
    let last = Cell {
        row: rows.saturating_sub(1),
        column: columns.saturating_sub(1),
    };
    let row = y / sizes.cell_height;
    let column = x / sizes.cell_width;
    let (cell, after) = if row < 0.0 || rows == 0 {
        (Cell::default(), false)
    } else if row >= rows as f64 {
        (last, true)
    } else {
        let row = row as usize;
        if column < 0.0 {
            (Cell { row, column: 0 }, false)
        } else if column >= f64::from(columns) {
            (Cell { row, ..last }, true)
        } else {
            let after = column.fract() >= 0.5;
            let column = column as u16;
            (Cell { row, column }, after)
        }
    };
    Spot {
        block: 0,
        cell: Some(cell),
        after,
    }
}

/// The furthest the list scrolls.
pub fn last_value(height: f64, page: f64) -> f64 {
    (height - page).max(0.0)
}

/// Whether the view is at the end, so that it should stay there as output
/// comes. A pixel of rounding still counts.
pub fn is_at_end(value: f64, height: f64, page: f64) -> bool {
    value >= last_value(height, page) - 1.0
}

/// How many cells fit, as `(columns, rows)`. `above` is what else has to fit in
/// the height: a header, so that a program's full page shows under it.
pub fn cells(width: f64, height: f64, above: f64, sizes: &Sizes) -> (u16, u16) {
    let fit =
        |space: f64, cell: f64, least: f64| (space / cell).floor().clamp(least, 5000.0) as u16;
    (
        fit(width - 2.0 * sizes.pad, sizes.cell_width, 2.0),
        fit(height - 2.0 * sizes.pad - above, sizes.cell_height, 1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: Sizes = Sizes {
        cell_width: 10.0,
        cell_height: 20.0,
        header: 30.0,
        gap: 12.0,
        pad: 8.0,
    };

    fn three() -> Stack {
        // Tops at 8, 90 and 512; 560 tall.
        Stack::new([(true, 2), (true, 19), (false, 2)], &SIZES)
    }

    #[test]
    fn blocks_stack_with_their_headers_and_gaps() {
        let stack = three();
        assert_eq!(
            stack.place(0),
            Some(&Place {
                top: 8.0,
                rows_top: 38.0,
                rows: 2,
                bottom: 78.0
            })
        );
        assert_eq!(
            stack.place(1).map(|p| (p.top, p.rows_top)),
            Some((90.0, 120.0))
        );
        let note = stack.place(2).expect("the third");
        assert_eq!((note.top, note.rows_top), (512.0, 512.0), "no header");
        assert_eq!(stack.height, note.bottom + 8.0);
        assert_eq!(Stack::new([], &SIZES).height, 16.0);
    }

    #[test]
    fn only_blocks_in_view_are_visible() {
        let stack = three();
        assert_eq!(stack.visible(0.0, 100.0), 0..2);
        assert_eq!(stack.visible(78.0, 10.0), 1..1, "the gap between two");
        assert_eq!(stack.visible(200.0, 100.0), 1..2);
        assert_eq!(stack.visible(495.0, 100.0), 1..3);
        assert_eq!(stack.visible(9000.0, 100.0), 3..3);
        assert_eq!(Stack::default().visible(0.0, 100.0), 0..0);
    }

    #[test]
    fn a_part_row_at_either_edge_counts() {
        let stack = three();
        let place = stack.place(1).expect("the second");
        assert_eq!(place.rows_in(0.0, 100.0, 20.0), 0..0, "still below");
        assert_eq!(place.rows_in(0.0, 130.0, 20.0), 0..1);
        assert_eq!(place.rows_in(130.0, 40.0, 20.0), 0..3);
        assert_eq!(place.rows_in(140.0, 40.0, 20.0), 1..3);
        assert_eq!(place.rows_in(480.0, 500.0, 20.0), 18..19);
        assert_eq!(place.rows_in(900.0, 500.0, 20.0), 19..19, "all above");
    }

    #[test]
    fn the_view_stays_at_the_end_or_on_what_is_being_read() {
        assert_eq!(last_value(50.0, 100.0), 0.0);
        assert!(is_at_end(0.0, 50.0, 100.0));
        assert!(is_at_end(399.5, 500.0, 100.0));
        assert!(!is_at_end(380.0, 500.0, 100.0));

        // Halfway down the second block when the first grows by ten rows.
        let before = three();
        let anchor = before.anchor(200.0).expect("an anchor");
        let after = Stack::new([(true, 12), (true, 19), (false, 2)], &SIZES);
        assert_eq!(after.at_anchor(anchor), Some(400.0));
        // The block itself got shorter than where the view was.
        let after = Stack::new([(true, 2), (true, 1), (false, 2)], &SIZES);
        assert_eq!(after.at_anchor(anchor), Some(140.0));
        assert_eq!(before.anchor(9000.0), None);
    }

    #[test]
    fn cells_leave_room_for_the_header_and_never_vanish() {
        assert_eq!(cells(816.0, 516.0, 0.0, &SIZES), (80, 25));
        assert_eq!(cells(816.0, 516.0, 30.0, &SIZES), (80, 23));
        assert_eq!(cells(5.0, 5.0, 30.0, &SIZES), (2, 1));
    }

    #[test]
    fn a_point_is_the_character_nearest_to_it() {
        let stack = three();
        // 40 columns, and headings 60 pixels wide.
        let spot = |x, y| {
            let spot = stack.spot(x, y, &SIZES, |_| (40, 60.0)).expect("a spot");
            let cell = spot.cell.map(|cell| (cell.row, cell.column));
            (spot.block, cell, spot.after)
        };
        assert_eq!(spot(8.0, 38.0), (0, Some((0, 0)), false));
        assert_eq!(spot(27.0, 59.0), (0, Some((1, 1)), true), "its right half");
        assert_eq!(spot(2.0, 59.0), (0, Some((1, 0)), false), "left of a row");
        assert_eq!(spot(900.0, 59.0), (0, Some((1, 39)), true), "right of it");
        assert_eq!(spot(8.0, 85.0), (0, Some((1, 39)), true), "between two");
        assert_eq!(spot(37.0, 100.0), (1, None, false));
        assert_eq!(spot(39.0, 100.0), (1, None, true));
        assert_eq!(spot(20.0, 2.0), (0, None, false), "above them all");
        assert_eq!(spot(8.0, 512.0), (2, Some((0, 0)), false), "no heading");
        assert_eq!(
            spot(8.0, 9000.0),
            (2, Some((1, 39)), true),
            "below them all"
        );

        let quiet = Stack::new([(true, 0), (true, 1)], &SIZES);
        let under = quiet.spot(8.0, 45.0, &SIZES, |_| (40, 60.0));
        assert_eq!(
            under.map(|spot| (spot.cell, spot.after)),
            Some((None, true))
        );
        assert_eq!(Stack::default().spot(1.0, 1.0, &SIZES, |_| (40, 0.0)), None);
    }

    #[test]
    fn a_very_long_list_still_places_its_last_row_exactly() {
        let stack = Stack::new((0..3000).map(|_| (true, 100_000)), &SIZES);
        let last = stack.place(2999).expect("the last");
        let value = last_value(stack.height, 100.0);
        assert_eq!(last.rows_in(value, 100.0, 20.0).end, 100_000);
        assert_eq!(last.bottom + 8.0 - value, 100.0);
    }
}
