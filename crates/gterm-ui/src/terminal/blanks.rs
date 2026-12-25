// SPDX-License-Identifier: GPL-3.0-or-later
//! The places in a command that are still to be filled in, as marks in the box.
//! Typing in one makes it ordinary text.

use sourceview5::prelude::*;

use gterm_core::snippets::Part;

use super::*;

const BLANK: &str = "blank";

impl TerminalTile {
    pub(super) fn wire_blanks(self: &Rc<Self>) {
        let buffer = self.view.buffer();
        buffer.create_tag(Some(BLANK), &[]);
        // Before the text is there, or gone.
        let weak = Rc::downgrade(self);
        buffer.connect_insert_text(move |buffer, at, _| {
            if let Some(tile) = weak.upgrade().filter(|tile| !tile.filling.get()) {
                tile.is_filled_in(buffer, at, at);
            }
        });
        let weak = Rc::downgrade(self);
        buffer.connect_delete_range(move |buffer, from, to| {
            if let Some(tile) = weak.upgrade().filter(|tile| !tile.filling.get()) {
                tile.is_filled_in(buffer, from, to);
            }
        });
    }

    fn blank_tag(&self) -> Option<gtk::TextTag> {
        self.view.buffer().tag_table().lookup(BLANK)
    }

    /// Its colour is the selection's, so it follows the theme.
    pub(super) fn restyle_blanks(&self) {
        if let Some(tag) = self.blank_tag() {
            let color = self.look.terminal_inks().selection;
            let channel = |value: f64| value as f32;
            tag.set_background_rgba(Some(&gdk::RGBA::new(
                channel(color.r),
                channel(color.g),
                channel(color.b),
                0.6,
            )));
        }
    }

    /// The marks this change touches go.
    fn is_filled_in(&self, buffer: &gtk::TextBuffer, from: &gtk::TextIter, to: &gtk::TextIter) {
        let Some(tag) = self.blank_tag() else {
            return;
        };
        for iter in [from, to] {
            // At its very start or end, what is typed is outside it.
            if iter.has_tag(&tag) && !iter.starts_tag(Some(&tag)) {
                let (mut start, mut end) = (*iter, *iter);
                start.backward_to_tag_toggle(Some(&tag));
                end.forward_to_tag_toggle(Some(&tag));
                buffer.remove_tag(&tag, &start, &end);
            }
        }
    }

    /// Put a command in the box in place of what is between these, in bytes, and
    /// go to the first place to fill in.
    pub(super) fn put_parts(&self, from: usize, to: usize, parts: &[Part]) {
        let text = self.box_text();
        let buffer = self.view.buffer();
        let offset = |bytes: usize| text[..bytes].chars().count() as i32;
        let (from, to) = (offset(from), offset(to));
        self.filling.set(true);
        buffer.begin_user_action();
        buffer.delete(
            &mut buffer.iter_at_offset(from),
            &mut buffer.iter_at_offset(to),
        );
        let mut at = buffer.iter_at_offset(from);
        for part in parts {
            match part {
                Part::Text(text) => buffer.insert(&mut at, text),
                Part::Blank(name) => buffer.insert_with_tags_by_name(&mut at, name, &[BLANK]),
            }
        }
        buffer.end_user_action();
        self.filling.set(false);
        buffer.place_cursor(&at);
        if parts.iter().any(|part| matches!(part, Part::Blank(_))) {
            buffer.place_cursor(&buffer.iter_at_offset(from));
            self.go_to_blank(false);
        }
    }

    /// Where the next place to fill in is, or the one before, from the cursor and
    /// then round from the other end.
    fn blank(&self, back: bool) -> Option<(gtk::TextIter, gtk::TextIter)> {
        let buffer = self.view.buffer();
        let tag = self.blank_tag()?;
        let mut all = Vec::new();
        let mut at = buffer.start_iter();
        while at.starts_tag(Some(&tag)) || at.forward_to_tag_toggle(Some(&tag)) {
            if at.starts_tag(Some(&tag)) {
                let mut end = at;
                end.forward_to_tag_toggle(Some(&tag));
                all.push((at, end));
                at = end;
            }
        }
        let (start, end) = buffer.selection_bounds().unwrap_or_else(|| {
            let cursor = buffer.iter_at_mark(&buffer.get_insert());
            (cursor, cursor)
        });
        if back {
            let before = all.iter().rev().find(|(_, last)| *last <= start);
            before.or(all.last()).copied()
        } else {
            // The one that is selected starts before the end of the selection.
            let after = all
                .iter()
                .find(|(first, _)| *first >= end && (start != end || *first >= start));
            after.or(all.first()).copied()
        }
    }

    /// Select the next place to fill in, or the one before. False if there is none.
    pub(super) fn go_to_blank(&self, back: bool) -> bool {
        let Some((start, end)) = self.blank(back) else {
            return false;
        };
        self.view.buffer().select_range(&end, &start);
        self.view
            .scroll_mark_onscreen(&self.view.buffer().get_insert());
        true
    }

    /// Select the first place to fill in.
    pub(super) fn go_to_first_blank(&self) -> bool {
        self.view
            .buffer()
            .place_cursor(&self.view.buffer().start_iter());
        self.go_to_blank(false)
    }

    /// What the first of them stands for.
    pub(super) fn first_blank(&self) -> Option<String> {
        let buffer = self.view.buffer();
        let tag = self.blank_tag()?;
        let mut at = buffer.start_iter();
        if !at.starts_tag(Some(&tag)) && !at.forward_to_tag_toggle(Some(&tag)) {
            return None;
        }
        let mut end = at;
        end.forward_to_tag_toggle(Some(&tag));
        Some(buffer.text(&at, &end, false).to_string())
    }

    /// What is in the box, with `{{…}}` around what is still to be filled in.
    pub(super) fn box_as_snippet(&self) -> String {
        let buffer = self.view.buffer();
        let Some(tag) = self.blank_tag() else {
            return snippets::from_command(&self.box_text());
        };
        let mut out = String::new();
        let mut at = buffer.start_iter();
        while !at.is_end() {
            let is_blank = at.has_tag(&tag);
            let mut end = at;
            if !end.forward_to_tag_toggle(Some(&tag)) {
                end = buffer.end_iter();
            }
            let text = buffer.text(&at, &end, false);
            if is_blank {
                out += &format!("{{{{{text}}}}}");
            } else {
                out += &snippets::from_command(&text);
            }
            at = end;
        }
        out
    }

    /// One of them is selected, as it was.
    pub(super) fn is_on_blank(&self) -> bool {
        let buffer = self.view.buffer();
        let selected = buffer.selection_bounds();
        selected.is_some_and(|(start, end)| {
            self.blank_tag()
                .is_some_and(|tag| start.starts_tag(Some(&tag)) && end.ends_tag(Some(&tag)))
        })
    }
}
