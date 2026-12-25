// SPDX-License-Identifier: GPL-3.0-or-later
//! The command box's text view. Behind the text it can show, in grey, how it might
//! go on. That is only drawn: it's no part of the text, and takes no room.

use std::cell::RefCell;

use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango};
use sourceview5::prelude::*;
use sourceview5::subclass::prelude::*;

/// How strong the grey is.
const FAINT: f32 = 0.45;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Editor {
        pub rest: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Editor {
        const NAME: &'static str = "GimbalTerminalEditor";
        type Type = super::Editor;
        type ParentType = sourceview5::View;
    }

    impl ObjectImpl for Editor {}
    impl WidgetImpl for Editor {}
    impl ViewImpl for Editor {}

    impl TextViewImpl for Editor {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            if layer == gtk::TextViewLayer::AboveText {
                self.obj().draw_rest(&snapshot, &self.rest.borrow());
            }
        }
    }
}

glib::wrapper! {
    pub struct Editor(ObjectSubclass<imp::Editor>)
        @extends sourceview5::View, gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleText, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl Editor {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// Show this behind the text, or nothing.
    pub fn set_rest(&self, rest: &str) {
        if *self.imp().rest.borrow() != rest {
            rest.clone_into(&mut self.imp().rest.borrow_mut());
            self.queue_draw();
        }
    }

    pub fn rest(&self) -> String {
        self.imp().rest.borrow().clone()
    }

    /// `rest` as it shows: one line, and a sign that there are more.
    pub fn shown_rest(&self) -> String {
        let rest = self.rest();
        match rest.split_once('\n') {
            Some((line, _)) => format!("{line} …"),
            None => rest,
        }
    }

    fn draw_rest(&self, snapshot: &gtk::Snapshot, rest: &str) {
        if rest.is_empty() {
            return;
        }
        let end = self.iter_location(&self.buffer().end_iter());
        let room = self.visible_rect().width() - end.x();
        let layout = self.create_pango_layout(Some(&self.shown_rest()));
        layout.set_width(room.max(0) * pango::SCALE);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        let color = self.color();
        let faint = gdk::RGBA::new(
            color.red(),
            color.green(),
            color.blue(),
            color.alpha() * FAINT,
        );
        snapshot.save();
        snapshot.translate(&graphene::Point::new(end.x() as f32, end.y() as f32));
        snapshot.append_layout(&layout, &faint);
        snapshot.restore();
    }
}
