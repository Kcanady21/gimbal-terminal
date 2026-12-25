// SPDX-License-Identifier: GPL-3.0-or-later
//! A list to choose from while the keyboard is somewhere else: in the command box,
//! or in a search field. Whoever has the keyboard moves the choice.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib, pango};

/// What a row shows: a text, and beside it, under it or over it a second one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    /// It is a command, and looks like one.
    pub is_code: bool,
    pub about: String,
    pub about_is_code: bool,
    /// At the right end.
    pub side: String,
    /// This part of the text stands out, in bytes.
    pub strong: Option<Range<usize>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Both texts beside each other, in columns.
    Beside,
    /// The second one under the first.
    Under,
    /// The second one over the first, as the heading of the rows that follow.
    Over,
}

type OnPicked = Box<dyn Fn(u32)>;

pub struct Rows {
    pub scroller: gtk::ScrolledWindow,
    list: gtk::ListView,
    given: Given,
    selection: gtk::SingleSelection,
    picked: Rc<RefCell<Option<OnPicked>>>,
}

/// The rows, and as many of them as the list needs to know about.
#[derive(Clone)]
struct Given {
    all: Rc<RefCell<Vec<Row>>>,
    model: gio::ListStore,
}

/// Rows the list gets at a time. GTK makes widgets for up to 200, whether or not
/// they can be seen, and they would take 10 to 20 ms with every key.
const PART: u32 = 40;

impl Given {
    /// Give the list this one, and a part more.
    fn up_to(&self, at: u32) {
        let all = self.all.borrow();
        let (there, end) = (self.model.n_items() as usize, at.saturating_add(PART));
        let end = all.len().min(end as usize);
        if there < end {
            let more = all[there..end].iter().cloned();
            let more: Vec<_> = more.map(glib::BoxedAnyObject::new).collect();
            self.model.extend_from_slice(&more);
        }
    }

    fn has_more(&self) -> bool {
        (self.model.n_items() as usize) < self.all.borrow().len()
    }
}

/// The longest name the first column makes room for, in characters.
const NAME: usize = 48;

impl Rows {
    pub fn new(shape: Shape) -> Self {
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(model.clone()));
        let picked: Rc<RefCell<Option<OnPicked>>> = Rc::default();
        // Makes a column of the first texts, as wide as the longest.
        let names = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let factory = gtk::SignalListItemFactory::new();
        let on_picked = picked.clone();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = Cells::new(shape);
            if shape == Shape::Beside {
                names.add_widget(&row.text);
            }
            // The list's own way to do it would choose whatever is under the
            // pointer when it opens.
            let click = gtk::GestureClick::new();
            let (picked, weak) = (on_picked.clone(), item.downgrade());
            click.connect_released(move |_, _, _, _| {
                if let Some(item) = weak.upgrade()
                    && let Some(picked) = picked.borrow().as_ref()
                {
                    picked(item.position());
                }
            });
            row.line.add_controller(click);
            item.set_child(Some(&row.line));
        });
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(row) = item.item().and_downcast::<glib::BoxedAnyObject>()
                && let Some(cells) = item.child().and_then(|line| Cells::of(&line, shape))
            {
                cells.show(&row.borrow::<Row>());
            }
        });
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list.add_css_class("gl-choice-list");
        if shape == Shape::Over {
            list.add_css_class("gl-with-headings");
        }
        list.set_can_focus(false);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_propagate_natural_width(true);
        scroller.set_can_focus(false);
        scroller.set_child(Some(&list));
        let given = Given {
            all: Rc::default(),
            model,
        };
        // Near the end of what there is, or in a list that has become higher.
        let place = scroller.vadjustment();
        let more = {
            let given = given.clone();
            move |place: &gtk::Adjustment| {
                let left = place.upper() - place.value() - place.page_size();
                if left < place.page_size() && given.has_more() {
                    // This can come in the middle of a layout.
                    let given = given.clone();
                    glib::idle_add_local_once(move || given.up_to(given.model.n_items()));
                }
            }
        };
        place.connect_value_changed(more.clone());
        place.connect_changed(more);
        Self {
            scroller,
            list,
            given,
            selection,
            picked,
        }
    }

    pub fn connect_picked(&self, picked: impl Fn(u32) + 'static) {
        *self.picked.borrow_mut() = Some(Box::new(picked));
    }

    /// Show these, with this one chosen.
    pub fn set(&self, rows: Vec<Row>, chosen: u32) {
        *self.given.all.borrow_mut() = rows;
        self.given.model.remove_all();
        self.given.up_to(chosen);
        self.choose(chosen);
    }

    /// More of them, behind those that are there. The first ones are chosen from.
    pub fn add(&self, rows: Vec<Row>) {
        self.given.all.borrow_mut().extend(rows);
        match self.chosen() {
            Some(at) => self.given.up_to(at),
            None => self.choose(0),
        }
    }

    pub fn len(&self) -> u32 {
        self.given.all.borrow().len() as u32
    }

    pub fn chosen(&self) -> Option<u32> {
        let chosen = self.selection.selected();
        (chosen < self.len()).then_some(chosen)
    }

    pub fn choose(&self, at: u32) {
        if at < self.len() {
            self.given.up_to(at);
            self.selection.set_selected(at);
            self.list
                .scroll_to(at, gtk::ListScrollFlags::NONE, None::<gtk::ScrollInfo>);
        }
    }

    /// Go so many rows down, or up. One step past either end is the other end.
    pub fn go(&self, by: i32) {
        self.choose(step(self.chosen(), by, self.len()));
    }

    #[cfg(test)]
    pub fn rows(&self) -> Vec<Row> {
        self.given.all.borrow().clone()
    }
}

fn step(from: Option<u32>, by: i32, count: u32) -> u32 {
    let last = i64::from(count) - 1;
    let from = from.map_or(-1, i64::from);
    let to = from + i64::from(by);
    let to = if by.abs() == 1 && to < 0 {
        last
    } else if by.abs() == 1 && to > last {
        0
    } else {
        to.clamp(0, last.max(0))
    };
    to as u32
}

/// The widgets of one row.
struct Cells {
    line: gtk::Box,
    text: gtk::Label,
    about: gtk::Label,
    side: gtk::Label,
}

impl Cells {
    fn new(shape: Shape) -> Self {
        let label = |class: &str| {
            let label = gtk::Label::new(None);
            label.add_css_class(class);
            label.set_xalign(0.0);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label
        };
        let (text, about) = (label("gl-choice-text"), label("gl-choice-about"));
        let side = label("gl-choice-side");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.add_css_class("gl-choice");
        match shape {
            Shape::Beside => {
                text.set_max_width_chars(NAME as i32);
                about.set_hexpand(true);
                line.append(&text);
                line.append(&about);
            }
            Shape::Under | Shape::Over => {
                let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
                both.set_hexpand(true);
                both.append(&text);
                if shape == Shape::Under {
                    both.append(&about);
                } else {
                    both.prepend(&about);
                }
                line.append(&both);
            }
        }
        side.set_valign(gtk::Align::Center);
        line.append(&side);
        Self {
            line,
            text,
            about,
            side,
        }
    }

    fn of(line: &gtk::Widget, shape: Shape) -> Option<Self> {
        let line = line.downcast_ref::<gtk::Box>()?.clone();
        let first = line.first_child()?;
        let side = line.last_child().and_downcast::<gtk::Label>()?;
        let first = match first.downcast_ref::<gtk::Label>() {
            Some(text) => text.clone(),
            None => first.first_child().and_downcast::<gtk::Label>()?,
        };
        let second = first.next_sibling().and_downcast::<gtk::Label>()?;
        let (text, about) = match shape {
            Shape::Over => (second, first),
            _ => (first, second),
        };
        Some(Self {
            line,
            text,
            about,
            side,
        })
    }

    fn show(&self, row: &Row) {
        let set = |label: &gtk::Label, text: &str, is_code: bool| {
            // One line: a command can have many.
            let mut lines = text.lines();
            let first = lines.next().unwrap_or_default();
            match lines.count() {
                0 => label.set_text(first),
                1 => label.set_text(&format!("{first}  (+1 line)")),
                more => label.set_text(&format!("{first}  (+{more} lines)")),
            }
            label.set_visible(!text.is_empty());
            if is_code {
                label.add_css_class("code");
            } else {
                label.remove_css_class("code");
            }
        };
        set(&self.text, &row.text, row.is_code);
        let strong = row.strong.as_ref().map(standing_out);
        self.text.set_attributes(strong.as_ref());
        set(&self.about, &row.about, row.about_is_code);
        set(&self.side, &row.side, false);
    }
}

/// Bold and underlined, whatever the theme's colours are.
fn standing_out(part: &Range<usize>) -> pango::AttrList {
    let marks = pango::AttrList::new();
    for mark in [
        pango::AttrInt::new_weight(pango::Weight::Bold),
        pango::AttrInt::new_underline(pango::Underline::Single),
    ] {
        let mut mark: pango::Attribute = mark.into();
        mark.set_start_index(part.start as u32);
        mark.set_end_index(part.end as u32);
        marks.insert(mark);
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::tests::wait;

    #[gtk::test]
    fn a_long_list_gets_its_rows_in_parts() {
        let rows = Rows::new(Shape::Beside);
        let window = gtk::Window::new();
        window.set_child(Some(&rows.scroller));
        rows.scroller.set_max_content_height(200);
        window.present();
        let many = |count: u32| -> Vec<Row> {
            let row = |at: u32| Row {
                text: at.to_string(),
                ..Row::default()
            };
            (0..count).map(row).collect()
        };
        let there = || rows.given.model.n_items();
        rows.set(many(1000), 0);
        assert_eq!((rows.len(), there(), rows.chosen()), (1000, PART, Some(0)));
        // One step up is the last one.
        rows.go(-1);
        assert_eq!((there(), rows.chosen()), (1000, Some(999)));
        rows.set(many(1000), 100);
        assert_eq!((there(), rows.chosen()), (100 + PART, Some(100)));
        rows.set(many(1000), 0);
        assert_eq!(there(), PART);
        // The wheel gets to the end of them, too.
        let place = rows.scroller.vadjustment();
        wait("the layout", || place.upper() > place.page_size());
        let mut parts = 0;
        while there() < 1000 {
            let before = there();
            wait("more of them", || {
                place.set_value(place.upper() - place.page_size());
                there() > before
            });
            parts += 1;
        }
        assert!(parts > 10, "{parts}");
        rows.set(many(3), 0);
        assert_eq!((rows.len(), there()), (3, 3));
        rows.set(Vec::new(), 0);
        assert_eq!((rows.len(), there(), rows.chosen()), (0, 0, None));
        window.destroy();
    }

    #[test]
    fn one_step_goes_round_and_a_page_stops_at_the_end() {
        assert_eq!(step(Some(0), 1, 3), 1);
        assert_eq!(step(Some(2), 1, 3), 0);
        assert_eq!(step(Some(0), -1, 3), 2);
        assert_eq!(step(None, 1, 3), 0);
        assert_eq!(step(Some(1), 8, 3), 2);
        assert_eq!(step(Some(1), -8, 3), 0);
        assert_eq!(step(None, 1, 0), 0);
    }
}
