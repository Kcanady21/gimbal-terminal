// SPDX-License-Identifier: GPL-3.0-or-later
//! Showing one place in the output, and coming back from there.

use std::ops::Range;

use gterm_engine::select::Mark;

use super::*;

/// What the view shows, to come back to.
#[derive(Clone, Debug)]
pub struct View {
    following: bool,
    /// The block at the top, and how far it is scrolled.
    top: Option<(u64, f64)>,
    marked: Option<u64>,
}

/// Rows that stay in sight above and below a place that is shown.
const AROUND: f64 = 2.0;

/// Where to scroll to, so that a row can be seen: nowhere if it can be already, and
/// otherwise to where it is in the middle. It's `top` from the start of the list and
/// `height` tall. `free` is the part of the view that nothing covers.
fn scroll_for(top: f64, height: f64, value: f64, free: &Range<f64>) -> f64 {
    let around = AROUND * height;
    let above = top - value;
    if above >= free.start + around && above + height + around <= free.end {
        return value;
    }
    top + (height - free.start - free.end) / 2.0
}

impl Output {
    pub fn view(&self) -> View {
        let imp = self.imp();
        let top = imp.stack.borrow().anchor(self.value());
        let top = top.and_then(|(index, by)| {
            let session = self.session()?;
            let id = session.borrow().blocks().get(index)?.id;
            Some((id, by))
        });
        View {
            following: imp.following.get(),
            top,
            marked: self.marked(),
        }
    }

    /// Show what showed then. Nothing is selected any more.
    pub fn go_back(&self, view: &View) {
        self.deselect();
        self.mark(view.marked);
        if view.following {
            self.follow();
            return;
        }
        let top = view.top.and_then(|(id, by)| {
            let index = self.number_of(id)?;
            self.imp().stack.borrow().at_anchor((index, by))
        });
        if let Some(top) = top {
            self.scroll_to(top);
        }
    }

    fn number_of(&self, id: u64) -> Option<usize> {
        let session = self.session()?;
        let session = session.borrow();
        session
            .blocks()
            .binary_search_by_key(&id, |block| block.id)
            .ok()
    }

    /// Select a place in a block, or the block's command, and bring it into sight,
    /// beside what covers a part of this widget. The block is open by now.
    pub fn show_place(
        &self,
        id: u64,
        ends: Option<(&Mark, &Mark)>,
        covered: Option<graphene::Rect>,
    ) {
        let Some(session) = self.session() else {
            return;
        };
        let is_full_screen = session.borrow().is_full_screen();
        if !is_full_screen {
            self.bring_up_to_size(id);
        }
        let cells = ends.and_then(|(from, to)| Some((from.cell()?, to.cell()?)));
        if ends.is_some() && cells.is_none() {
            // It has scrolled out of what is kept.
            self.deselect();
            return;
        }
        self.select_in(id, cells);
        if is_full_screen {
            return;
        }
        self.imp().following.set(false);
        let sizes = self.sizes();
        let page = f64::from(self.height());
        // Blocks that come into view may get another height, and move this one.
        for _ in 0..8 {
            let place = self
                .number_of(id)
                .and_then(|index| self.imp().stack.borrow().place(index).copied());
            let Some(place) = place else {
                break;
            };
            let (top, height, columns) = match cells {
                Some((from, to)) => (
                    place.rows_top + from.row as f64 * sizes.cell_height,
                    sizes.cell_height,
                    if from.row == to.row {
                        f64::from(from.column)..f64::from(to.column + 1)
                    } else {
                        0.0..f64::MAX
                    },
                ),
                None => (place.top, sizes.header, 0.0..f64::MAX),
            };
            let x = |column: f64| sizes.pad + column * sizes.cell_width;
            let free = beside(covered.as_ref(), x(columns.start)..x(columns.end), page);
            let value = scroll_for(top, height, self.value(), &free);
            let before = self.value();
            self.scroll_to(value);
            if (self.value() - before).abs() < 0.5 {
                break;
            }
        }
    }

    /// Open a block that is folded. False if it isn't.
    pub fn open_block(&self, id: u64) -> bool {
        let is_folded = self.is_folded(id);
        if is_folded {
            self.set_folded(&[id], false);
        }
        is_folded
    }

    /// It has a place in the window, and so a size.
    pub fn is_laid_out(&self) -> bool {
        self.is_mapped() && self.height() > 1
    }

    /// Give a block that doesn't show the size it will have once it does, so that its
    /// rows can be counted.
    fn bring_up_to_size(&self, id: u64) {
        let (Some(index), Some(session)) = (self.number_of(id), self.session()) else {
            return;
        };
        {
            let mut session = session.borrow_mut();
            let size = session.size();
            let block = &mut session.blocks_mut()[index];
            if block.screen.size() == size {
                return;
            }
            block.screen.resize(size);
            let mut known = self.imp().known.borrow_mut();
            known.entry(id).or_default().rows = None;
        }
        self.arrange();
    }
}

/// The part of a view `page` tall in which something at these columns can be seen.
fn beside(covered: Option<&graphene::Rect>, columns: Range<f64>, page: f64) -> Range<f64> {
    let all = 0.0..page;
    let Some(covered) = covered else {
        return all;
    };
    let (left, right) = (
        f64::from(covered.x()),
        f64::from(covered.x() + covered.width()),
    );
    if columns.end <= left || columns.start >= right {
        return all;
    }
    let below = f64::from(covered.y() + covered.height()).clamp(0.0, page);
    // With hardly anything left below, there is no better place.
    if page - below < page / 5.0 {
        return all;
    }
    below..page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_that_can_be_seen_stays_where_it_is() {
        let scroll = |top, value, free: Range<f64>| scroll_for(top, 20.0, value, &free);
        assert_eq!(scroll(1300.0, 1000.0, 0.0..500.0), 1000.0);
        // Above, below, and too near to the edge.
        assert_eq!(scroll(100.0, 1000.0, 0.0..500.0), -140.0);
        assert_eq!(scroll(1600.0, 1000.0, 0.0..500.0), 1360.0);
        assert_eq!(scroll(1470.0, 1000.0, 0.0..500.0), 1230.0);
        // Under something, it goes to the middle of what is free.
        assert_eq!(scroll(1100.0, 1000.0, 300.0..500.0), 710.0);
        assert_eq!(scroll(1400.0, 1000.0, 300.0..500.0), 1000.0);
    }

    #[test]
    fn only_what_is_under_it_has_to_go_below() {
        let covered = graphene::Rect::new(600.0, 10.0, 400.0, 290.0);
        let free = |columns| beside(Some(&covered), columns, 500.0);
        assert_eq!(free(0.0..500.0), 0.0..500.0);
        assert_eq!(free(590.0..620.0), 300.0..500.0);
        assert_eq!(free(1000.0..1100.0), 0.0..500.0);
        assert_eq!(beside(None, 0.0..9.0, 500.0), 0.0..500.0);
        let high = graphene::Rect::new(0.0, 10.0, 400.0, 460.0);
        assert_eq!(beside(Some(&high), 0.0..9.0, 500.0), 0.0..500.0);
    }
}
