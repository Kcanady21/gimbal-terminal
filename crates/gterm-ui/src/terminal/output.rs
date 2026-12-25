// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/output.rs
//! The blocks, drawn: one widget that scrolls, and paints only what is in
//! view.
//!
//! It is one widget rather than one for each block. A day's work is thousands
//! of blocks and millions of rows, and only a screenful matters at a time. The
//! places come from `stack`, the text from `text`, and the rows from the
//! library, which keeps a picture only of the blocks in view.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, pango};

use gterm_core::news::duration;
use gterm_engine::blocks::{Block, Kind};
use gterm_engine::select::Cell as At;
use gterm_engine::session::Session;
use gterm_engine::vt::{
    Colors, Cursor, CursorShape, Ink, RowId, Run, Size, Style, Terminal, Underline,
};

use super::stack::{self, Sizes, Stack};
use super::text::{Lines, Type, screen_scale};
use crate::look::scheme::Rgb;
use crate::look::terminal::Inks;
use crate::look::tokens::{GAP_S, LINE_MID, LINE_THIN, scaled};

pub mod blocks;
pub mod place;
mod select;

type OnKeyFrame = Box<dyn Fn(Instant)>;

/// The first and last selected cell of a row.
type Selected = Option<(u16, u16)>;

/// What is kept for a block between frames.
#[derive(Default)]
pub struct Known {
    /// Rows with something in them, once it can't change any more.
    rows: Option<usize>,
    /// The theme its terminal was last given.
    theme: u64,
    /// Only its heading shows.
    folded: bool,
}

/// What is drawn of a block that is in view.
#[derive(Default)]
pub struct Shown {
    /// By the library's own name for a row, which stays with it.
    rows: HashMap<RowId, (Selected, Option<gsk::RenderNode>)>,
    lines: Lines,
    /// The colours `rows` was painted in.
    colors: Option<Colors>,
    /// How wide the command in its heading is, and the words at the right.
    heading_width: f64,
    words: f64,
}

/// How the last frames went, for the log.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frames {
    pub count: u32,
    /// From the start of a frame to its end: layout, drawing and rendering.
    pub longest: Duration,
    pub total: Duration,
    /// Between the ends of two frames.
    pub longest_gap: Duration,
}

/// Times the frames this widget is drawn in.
#[derive(Default)]
pub struct Meter {
    handlers: RefCell<Vec<(gdk::FrameClock, glib::SignalHandlerId)>>,
    started: Cell<Option<Instant>>,
    /// This frame draws the widget.
    drawn: Cell<bool>,
    last: Cell<Option<Instant>>,
    frames: Cell<Frames>,
    /// When a key went to the program, and whether output has come since.
    key: Cell<Option<(Instant, bool)>>,
}

impl Meter {
    fn frame_ended(&self) {
        let Some(started) = self.started.take().filter(|_| self.drawn.take()) else {
            return;
        };
        let now = Instant::now();
        let took = now - started;
        let mut frames = self.frames.get();
        frames.count += 1;
        frames.total += took;
        frames.longest = frames.longest.max(took);
        if let Some(last) = self.last.replace(Some(now)) {
            frames.longest_gap = frames.longest_gap.max(now - last);
        }
        self.frames.set(frames);
        if let Some((pressed, true)) = self.key.get() {
            self.key.set(None);
            crate::log_verbose!(
                "terminal",
                "a key showed after {:.1} ms",
                pressed.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::Output)]
    pub struct Output {
        #[property(get, set = Self::set_hadjustment, nullable, override_interface = gtk::Scrollable)]
        pub hadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(get, set = Self::set_vadjustment, nullable, override_interface = gtk::Scrollable)]
        pub vadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(get, set, override_interface = gtk::Scrollable)]
        pub hscroll_policy: Cell<gtk::ScrollablePolicy>,
        #[property(get, set, override_interface = gtk::Scrollable)]
        pub vscroll_policy: Cell<gtk::ScrollablePolicy>,
        pub scrolled: RefCell<Option<glib::SignalHandlerId>>,

        pub session: RefCell<Option<Rc<RefCell<Session>>>>,
        pub kind: RefCell<Option<Rc<Type>>>,
        pub inks: Cell<Option<Inks>>,
        /// Counts theme changes, so a block knows whether it has the last one.
        pub theme: Cell<u64>,
        pub scale: Cell<f64>,

        pub stack: RefCell<Stack>,
        pub known: RefCell<HashMap<u64, Known>>,
        pub shown: RefCell<HashMap<u64, Shown>>,
        /// The view stays at the end as output comes.
        pub following: Cell<bool>,
        /// Commands that run after this one.
        pub waiting: Cell<usize>,
        /// The block the keyboard is at.
        pub marked: Cell<Option<u64>>,
        pub newest_on_top: Cell<bool>,
        /// Runs after the blocks have been given their places.
        pub on_arranged: RefCell<Option<Box<dyn Fn()>>>,
        pub selection: select::Selection,
        /// What is underlined, because it can be opened: a block, and the first and the
        /// last cell.
        pub link: Cell<Option<(u64, At, At)>>,
        pub arranging: Cell<bool>,
        /// What an input method has not finished yet.
        pub preedit: RefCell<String>,
        pub cursor_at: Cell<Option<gdk::Rectangle>>,
        pub meter: Rc<Meter>,
        /// Watches for a move to a screen with another scale.
        pub rescaled: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
        /// Finished blocks whose scrollback can be made smaller.
        pub to_compress: RefCell<VecDeque<u64>>,
        pub compressing: Cell<bool>,
        /// Runs before the frame that follows a key press, with its time.
        pub on_key_frame: RefCell<Option<OnKeyFrame>>,
        /// Runs once the widget has its first size, and on every new one.
        pub on_size: RefCell<Option<Box<dyn Fn()>>>,
    }

    impl Default for Output {
        fn default() -> Self {
            Self {
                hadjustment: RefCell::default(),
                vadjustment: RefCell::default(),
                hscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                vscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                scrolled: RefCell::default(),
                session: RefCell::default(),
                kind: RefCell::default(),
                inks: Cell::default(),
                theme: Cell::new(1),
                scale: Cell::new(1.0),
                stack: RefCell::default(),
                known: RefCell::default(),
                shown: RefCell::default(),
                following: Cell::new(true),
                waiting: Cell::default(),
                marked: Cell::default(),
                newest_on_top: Cell::default(),
                on_arranged: RefCell::default(),
                selection: select::Selection::default(),
                link: Cell::default(),
                arranging: Cell::default(),
                preedit: RefCell::default(),
                cursor_at: Cell::default(),
                meter: Rc::default(),
                rescaled: RefCell::default(),
                to_compress: RefCell::default(),
                compressing: Cell::default(),
                on_key_frame: RefCell::default(),
                on_size: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Output {
        const NAME: &'static str = "GimbalTerminalOutput";
        type Type = super::Output;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("terminal-output");
            class.set_accessible_role(gtk::AccessibleRole::Terminal);
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for Output {
        fn constructed(&self) {
            self.parent_constructed();
            let output = self.obj();
            output.set_hexpand(true);
            output.set_vexpand(true);
            output.set_overflow(gtk::Overflow::Hidden);
            output.add_css_class("gl-terminal-output");
        }
    }

    impl WidgetImpl for Output {
        fn realize(&self) {
            self.parent_realize();
            if let Some(surface) = self.obj().native().and_then(|native| native.surface()) {
                let weak = self.obj().downgrade();
                let handler = surface.connect_scale_notify(move |_| {
                    if let Some(output) = weak.upgrade() {
                        output.queue_resize();
                    }
                });
                *self.rescaled.borrow_mut() = Some((surface, handler));
            }
            let Some(clock) = self.obj().frame_clock() else {
                return;
            };
            let meter = self.meter.clone();
            let weak = self.obj().downgrade();
            let before = clock.connect_before_paint(move |_| {
                if let Some((pressed, false)) = meter.key.get()
                    && let Some(output) = weak.upgrade()
                    && let Some(answer) = output.imp().on_key_frame.borrow().as_ref()
                {
                    answer(pressed);
                }
                meter.started.set(Some(Instant::now()));
            });
            let meter = self.meter.clone();
            let after = clock.connect_after_paint(move |_| meter.frame_ended());
            *self.meter.handlers.borrow_mut() = vec![(clock.clone(), before), (clock, after)];
        }

        fn unrealize(&self) {
            if let Some((surface, handler)) = self.rescaled.take() {
                surface.disconnect(handler);
            }
            for (clock, handler) in self.meter.handlers.take() {
                clock.disconnect(handler);
            }
            self.parent_unrealize();
        }

        fn size_allocate(&self, _width: i32, _height: i32, _baseline: i32) {
            let output = self.obj();
            output.check_type();
            if let Some(on_size) = self.on_size.borrow().as_ref() {
                on_size();
            }
            output.arrange();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.meter.drawn.set(true);
            self.obj().draw(snapshot);
        }
    }

    impl ScrollableImpl for Output {}

    impl Output {
        fn set_hadjustment(&self, adjustment: Option<gtk::Adjustment>) {
            *self.hadjustment.borrow_mut() = adjustment;
        }

        fn set_vadjustment(&self, adjustment: Option<gtk::Adjustment>) {
            if let (Some(old), Some(handler)) =
                (self.vadjustment.take(), self.scrolled.borrow_mut().take())
            {
                old.disconnect(handler);
            }
            if let Some(adjustment) = &adjustment {
                let weak = self.obj().downgrade();
                let handler = adjustment.connect_value_changed(move |_| {
                    if let Some(output) = weak.upgrade() {
                        output.was_scrolled();
                    }
                });
                *self.scrolled.borrow_mut() = Some(handler);
            }
            *self.vadjustment.borrow_mut() = adjustment;
            self.obj().queue_allocate();
        }
    }
}

glib::wrapper! {
    pub struct Output(ObjectSubclass<imp::Output>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl Output {
    pub fn new(inks: Inks, scale: f64) -> Self {
        let output: Self = glib::Object::new();
        output.imp().inks.set(Some(inks));
        output.imp().scale.set(scale);
        output.update_property(&[gtk::accessible::Property::Label("Terminal output")]);
        output
    }

    /// Show this session's blocks.
    pub fn set_session(&self, session: Rc<RefCell<Session>>) {
        *self.imp().session.borrow_mut() = Some(session);
        self.arrange();
    }

    /// The terminal has gone. This widget may live on in a closing window, and
    /// must not keep the shell.
    pub fn forget_session(&self) {
        self.imp().session.take();
    }

    pub fn connect_sized(&self, on_size: impl Fn() + 'static) {
        *self.imp().on_size.borrow_mut() = Some(Box::new(on_size));
    }

    pub fn connect_arranged(&self, on_arranged: impl Fn() + 'static) {
        *self.imp().on_arranged.borrow_mut() = Some(Box::new(on_arranged));
    }

    pub fn connect_key_frame(&self, answer: impl Fn(Instant) + 'static) {
        *self.imp().on_key_frame.borrow_mut() = Some(Box::new(answer));
    }

    fn session(&self) -> Option<Rc<RefCell<Session>>> {
        self.imp().session.borrow().clone()
    }

    fn inks(&self) -> Inks {
        self.imp().inks.get().expect("set when it was made")
    }

    /// The theme has changed. Blocks take the new colours as they are drawn.
    pub fn set_inks(&self, inks: Inks) {
        let imp = self.imp();
        imp.inks.set(Some(inks));
        imp.theme.set(imp.theme.get() + 1);
        imp.shown.borrow_mut().clear();
        self.arrange();
    }

    pub fn set_scale(&self, scale: f64) {
        self.imp().scale.set(scale);
        self.queue_resize();
    }

    // ----- sizes ----------------------------------------------------------

    fn kind(&self) -> Rc<Type> {
        let mut kind = self.imp().kind.borrow_mut();
        kind.get_or_insert_with(|| Rc::new(Type::of(self))).clone()
    }

    /// A zoom, font or scale change gives the widget another font, and GTK
    /// then allocates it again.
    fn check_type(&self) {
        let imp = self.imp();
        let changed = imp
            .kind
            .borrow()
            .as_ref()
            .is_some_and(|kind| !kind.is_still(self));
        if changed {
            *imp.kind.borrow_mut() = None;
            imp.shown.borrow_mut().clear();
        }
    }

    pub fn sizes(&self) -> Sizes {
        let kind = self.kind();
        let scale = self.imp().scale.get();
        let space = |token: f64| self.on_pixel(f64::from(scaled(token, scale)));
        Sizes {
            cell_width: f64::from(kind.cell_width),
            cell_height: f64::from(kind.cell_height),
            header: f64::from(kind.cell_height) + space(GAP_S),
            gap: 2.0 * space(GAP_S),
            pad: space(GAP_S),
        }
    }

    /// The nearest whole screen pixel.
    fn on_pixel(&self, size: f64) -> f64 {
        let scale = f64::from(self.kind().scale);
        (size * scale).round() / scale
    }

    /// How far the widget's corner is from the next whole screen pixel. At a
    /// scale of 1.5 it may lie in the middle of one.
    fn off_pixel(&self) -> graphene::Point {
        let corner = self.native().and_then(|native| {
            let (x, y) = native.surface_transform();
            let corner = self.compute_point(&native, &graphene::Point::zero())?;
            Some((x + f64::from(corner.x()), y + f64::from(corner.y())))
        });
        let scale = screen_scale(self);
        let off = |at: f64| (at * scale - 0.001).ceil() / scale - at;
        corner.map_or_else(graphene::Point::zero, |(x, y)| point(off(x), off(y)))
    }

    /// The size a program gets: what shows under a block's header, or the
    /// whole widget for a full-screen program. None before the first layout.
    pub fn terminal_size(&self, full_screen: bool) -> Option<Size> {
        let (width, height) = (f64::from(self.width()), f64::from(self.height()));
        if width <= 1.0 || height <= 1.0 {
            return None;
        }
        let sizes = self.sizes();
        let above = if full_screen { 0.0 } else { sizes.header };
        let (cols, rows) = stack::cells(width, height, above, &sizes);
        Some(Size {
            cols,
            rows,
            cell_width: sizes.cell_width.round() as u32,
            cell_height: sizes.cell_height.round() as u32,
        })
    }

    /// Where a point of this widget is on the running program's screen, in
    /// cells. Negative above or left of it.
    pub fn on_program(&self, session: &Session, x: f64, y: f64) -> Option<(f64, f64)> {
        let sizes = self.sizes();
        let block = session.running()?;
        let top = if session.is_full_screen() {
            sizes.pad
        } else {
            let stack = self.imp().stack.borrow();
            let place = stack.place(session.blocks().len() - 1)?;
            place.rows_top + block.screen.history() as f64 * sizes.cell_height - self.value()
        };
        Some((
            (x - sizes.pad) / sizes.cell_width,
            (y - top) / sizes.cell_height,
        ))
    }

    // ----- scrolling ------------------------------------------------------

    fn value(&self) -> f64 {
        self.imp()
            .vadjustment
            .borrow()
            .as_ref()
            .map_or(0.0, |adjustment| adjustment.value())
    }

    fn was_scrolled(&self) {
        if self.imp().arranging.get() {
            return;
        }
        let dragging = self.imp().selection.is_dragging();
        self.imp().following.set(self.is_at_newest() && !dragging);
        self.arrange();
        self.select_to_pointer();
    }

    /// The view shows the newest output.
    fn is_at_newest(&self) -> bool {
        let page = f64::from(self.height());
        self.imp().stack.borrow().is_at_newest(self.value(), page)
    }

    /// Go to the newest output and stay there.
    pub fn follow(&self) {
        if !self.imp().following.replace(true) {
            self.arrange();
        }
    }

    #[cfg(test)]
    pub fn is_following(&self) -> bool {
        self.imp().following.get()
    }

    #[cfg(test)]
    pub fn stack(&self) -> Stack {
        self.imp().stack.borrow().clone()
    }

    // ----- layout ---------------------------------------------------------

    /// Something changed: work out every block's place, bring the ones in view
    /// up to size, and draw.
    pub fn arrange(&self) {
        let imp = self.imp();
        let page = f64::from(self.height());
        if imp.arranging.get() || page <= 1.0 {
            return;
        }
        let Some(session) = self.session() else {
            return;
        };
        imp.arranging.set(true);
        self.arrange_blocks(&mut session.borrow_mut(), page);
        imp.arranging.set(false);
        if let Some(on_arranged) = imp.on_arranged.borrow().as_ref() {
            on_arranged();
        }
        self.queue_draw();
    }

    fn arrange_blocks(&self, session: &mut Session, page: f64) {
        let imp = self.imp();
        if session.is_full_screen() {
            // The place in the list is not kept, so come back to its end.
            imp.following.set(true);
            self.set_scroll(page, page, 0.0);
            let last = session.blocks().len().saturating_sub(1);
            self.keep_in_view(session, &[last]);
            return;
        }
        let sizes = self.sizes();
        let theme = imp.theme.get();
        let (size, colors) = (session.size(), session.colors());
        // What is being read stays put while heights above it change.
        let anchor = imp.stack.borrow().anchor(self.value());
        // Bringing a block up to size can change its height, which can bring
        // another into view. Each pass settles at least one, so this ends; the
        // bound is only for safety.
        for _ in 0..64 {
            let new = {
                let mut known = imp.known.borrow_mut();
                let last = session.blocks().last().map(|block| block.id);
                let blocks = session
                    .blocks()
                    .iter()
                    .map(|block| {
                        let known = known.entry(block.id).or_default();
                        let rows = if known.folded {
                            0
                        } else if Some(block.id) == last {
                            // The last one can still grow, even when no
                            // command runs: a job in the background prints
                            // there.
                            known.rows = None;
                            block.screen.used_rows(block.running)
                        } else {
                            *known
                                .rows
                                .get_or_insert_with(|| block.screen.used_rows(false))
                        };
                        (block.kind != Kind::Note, rows)
                    })
                    .collect();
                Stack::new(blocks, imp.newest_on_top.get(), &sizes)
            };
            let height = new.height;
            let value = if imp.following.get() {
                new.newest(page)
            } else {
                anchor
                    .and_then(|anchor| new.at_anchor(anchor))
                    .unwrap_or(0.0)
                    .min(new.last_value(page))
            };
            let visible = new.visible(value, page);
            *imp.stack.borrow_mut() = new;

            let mut settled = true;
            for index in &visible {
                let block = &mut session.blocks_mut()[*index];
                let mut known = imp.known.borrow_mut();
                let known = known.entry(block.id).or_default();
                if known.theme != theme {
                    block.screen.set_colors(&colors);
                    known.theme = theme;
                }
                if block.screen.size() != size {
                    block.screen.resize(size);
                    let rows = block.screen.used_rows(false);
                    settled &= known.rows.replace(rows) == Some(rows);
                }
            }
            if settled {
                self.set_scroll(height, page, value);
                self.keep_in_view(session, &visible);
                return;
            }
        }
    }

    fn set_scroll(&self, height: f64, page: f64, value: f64) {
        let row = f64::from(self.kind().cell_height);
        if let Some(adjustment) = self.imp().vadjustment.borrow().clone() {
            adjustment.configure(value, 0.0, height.max(page), row, page - row, page);
        }
        let width = f64::from(self.width());
        if let Some(adjustment) = self.imp().hadjustment.borrow().clone() {
            adjustment.configure(0.0, 0.0, width, 1.0, width, width);
        }
    }

    /// Only blocks in view have a picture.
    fn keep_in_view(&self, session: &mut Session, visible: &[usize]) {
        let blocks = session.blocks_mut();
        let ids: HashSet<u64> = visible
            .iter()
            .filter_map(|index| Some(blocks.get(*index)?.id))
            .collect();
        let mut shown = self.imp().shown.borrow_mut();
        shown.retain(|id, _| {
            let stays = ids.contains(id);
            if !stays && let Ok(index) = blocks.binary_search_by_key(id, |block| block.id) {
                blocks[index].screen.hide();
                self.compress_later(*id);
            }
            stays
        });
        for index in visible {
            if let Some(block) = blocks.get_mut(*index) {
                block.screen.show();
                shown.entry(block.id).or_default();
            }
        }
    }

    /// A block has finished, or its program is quiet. Compress its scrollback a
    /// little at a time, whenever nothing else is going on: 100,000 lines go
    /// from 87 MB to 2 MB.
    /// Reading or resizing it expands it again, so this also runs when a block
    /// leaves the view.
    pub fn compress_later(&self, id: u64) {
        let imp = self.imp();
        let mut waiting = imp.to_compress.borrow_mut();
        if !waiting.contains(&id) {
            waiting.push_back(id);
        }
        drop(waiting);
        if imp.compressing.replace(true) {
            return;
        }
        let weak = self.downgrade();
        glib::idle_add_local_full(glib::Priority::LOW, move || {
            let Some(output) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if output.compress_some() {
                return glib::ControlFlow::Continue;
            }
            output.imp().compressing.set(false);
            glib::ControlFlow::Break
        });
    }

    /// One short turn at it. False when there is nothing left to do.
    fn compress_some(&self) -> bool {
        let mut waiting = self.imp().to_compress.borrow_mut();
        let (Some(id), Some(session)) = (waiting.front().copied(), self.session()) else {
            return false;
        };
        let mut session = session.borrow_mut();
        let blocks = session.blocks_mut();
        let block = blocks
            .binary_search_by_key(&id, |block| block.id)
            .ok()
            .map(|index| &mut blocks[index]);
        let more = block.is_some_and(|block| {
            let end = Instant::now() + Duration::from_micros(500);
            while Instant::now() < end {
                if !block.screen.compress_step() {
                    return false;
                }
            }
            true
        });
        if !more {
            waiting.pop_front();
        }
        !waiting.is_empty()
    }

    #[cfg(test)]
    pub fn shows(&self, id: u64) -> bool {
        self.imp().shown.borrow().contains_key(&id)
    }

    // ----- drawing --------------------------------------------------------

    fn draw(&self, snapshot: &gtk::Snapshot) {
        let Some(session) = self.session() else {
            return;
        };
        snapshot.save();
        snapshot.translate(&self.off_pixel());
        self.draw_blocks(snapshot, &session);
        snapshot.restore();
    }

    fn draw_blocks(&self, snapshot: &gtk::Snapshot, session: &RefCell<Session>) {
        let mut session = session.borrow_mut();
        let sizes = self.sizes();
        let kind = self.kind();
        let page = f64::from(self.height());
        self.imp().cursor_at.set(None);
        if session.is_full_screen() {
            if let Some(block) = session.running_mut() {
                let rows = usize::from(block.screen.size().rows);
                self.draw_rows(snapshot, &kind, &sizes, block, 0..rows, sizes.pad);
            }
            return;
        }
        let value = self.on_pixel(self.value());
        let stack = self.imp().stack.borrow().clone();
        let now = Instant::now();
        for index in stack.visible(value, page) {
            let (Some(place), Some(block)) =
                (stack.place(index), session.blocks_mut().get_mut(index))
            else {
                continue;
            };
            self.draw_edge(snapshot, &sizes, block, place, value);
            if block.kind != Kind::Note {
                self.draw_header(snapshot, &kind, &sizes, block, place.top - value, now);
            }
            let rows = place.rows_in(value, page, sizes.cell_height);
            self.draw_rows(snapshot, &kind, &sizes, block, rows, place.rows_top - value);
        }
    }

    /// The line down a block's left side: what it is doing, or how it went.
    fn draw_edge(
        &self,
        snapshot: &gtk::Snapshot,
        sizes: &Sizes,
        block: &Block<Terminal>,
        place: &stack::Place,
        value: f64,
    ) {
        let inks = self.inks();
        let color = if block.running || self.marked() == Some(block.id) {
            rgba(inks.accent, 1.0)
        } else if block.failed() {
            rgba(inks.error, 1.0)
        } else {
            rgba(inks.foreground, 0.2)
        };
        let width = self.on_pixel(f64::from(scaled(LINE_MID, self.imp().scale.get())));
        // A long block's line only needs to reach past the edges of the view.
        let page = f64::from(self.height());
        let top = (place.top - value).max(-page);
        let bottom = (place.bottom - value).min(2.0 * page);
        let left = self.on_pixel(((sizes.pad - width) / 2.0).max(0.0));
        snapshot.append_color(&color, &rect(left, top, width, bottom - top));
    }

    fn draw_header(
        &self,
        snapshot: &gtk::Snapshot,
        kind: &Type,
        sizes: &Sizes,
        block: &Block<Terminal>,
        top: f64,
        now: Instant,
    ) {
        let inks = self.inks();
        let (mut words, failed) = outcome(block, now, self.imp().waiting.get());
        if let Some(known) = self.imp().known.borrow().get(&block.id)
            && known.folded
        {
            words = format!("{} · {words}", folded(known.rows.unwrap_or(0)));
        }
        let space = f64::from(self.width()) - 2.0 * sizes.pad;
        let quiet = if failed {
            rgba(inks.error, 1.0)
        } else {
            rgba(inks.foreground, 0.65)
        };
        let words = self.create_pango_layout(Some(&words));
        let words_width = f64::from(words.pixel_size().0);
        let command = self.create_pango_layout(Some(&one_line(&block.command)));
        let bold = pango::AttrList::new();
        bold.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
        command.set_attributes(Some(&bold));
        command.set_ellipsize(pango::EllipsizeMode::End);
        let room = (space - words_width - 2.0 * sizes.cell_width).max(sizes.cell_width);
        command.set_width((room * f64::from(pango::SCALE)) as i32);

        let line_top = top + self.on_pixel((sizes.header - f64::from(kind.cell_height)) / 2.0);
        let width = f64::from(command.pixel_size().0);
        if let Some(shown) = self.imp().shown.borrow_mut().get_mut(&block.id) {
            (shown.heading_width, shown.words) = (width, words_width);
        }
        if self.marked() == Some(block.id) {
            let left = self.on_pixel(sizes.pad / 2.0);
            let marked = rect(
                left,
                top,
                f64::from(self.width()) - 2.0 * left,
                sizes.header,
            );
            snapshot.append_color(&rgba(inks.selection, 1.0), &marked);
        }
        if self.imp().selection.has_heading(block.id) {
            let marked = rect(sizes.pad, line_top, width, f64::from(kind.cell_height));
            snapshot.append_color(&rgba(inks.selection, 1.0), &marked);
        }
        for (layout, x, color) in [
            (&command, sizes.pad, rgba(inks.foreground, 1.0)),
            (&words, sizes.pad + space - words_width, quiet),
        ] {
            snapshot.save();
            snapshot.translate(&point(x, line_top));
            snapshot.append_layout(layout, &color);
            snapshot.restore();
        }
    }

    /// Paint some of a block's rows, with the first row of the block at `top`.
    fn draw_rows(
        &self,
        snapshot: &gtk::Snapshot,
        kind: &Rc<Type>,
        sizes: &Sizes,
        block: &mut Block<Terminal>,
        rows: std::ops::Range<usize>,
        top: f64,
    ) {
        let mut all = self.imp().shown.borrow_mut();
        let Some(shown) = all.get_mut(&block.id) else {
            return;
        };
        let running = block.running;
        let first = block.screen.refresh(rows.start);
        let Some(picture) = block.screen.picture() else {
            return;
        };
        let colors = picture.colors();
        if shown.colors != Some(colors) {
            *shown = Shown {
                colors: Some(colors),
                heading_width: shown.heading_width,
                words: shown.words,
                ..Shown::default()
            };
        }
        let marked = rgba(self.inks().selection, 1.0);
        let cursor = picture.cursor().filter(|_| running);
        let mut under_cursor = None;
        let Shown {
            rows: known, lines, ..
        } = shown;
        let mut kept = HashMap::with_capacity(rows.len() + 1);
        let y_of = |row: usize| top + row as f64 * sizes.cell_height;
        picture.each_row(|row| {
            let Some(index) = first.checked_add_signed(row.y as isize) else {
                return;
            };
            if !rows.contains(&index) {
                return;
            }
            if cursor.is_some_and(|cursor| i32::from(cursor.row) == row.y) {
                under_cursor = Some((index, row.runs()));
            }
            let selected = row.selected();
            let node = match known.remove(&row.id) {
                Some((was, node)) if !row.changed && was == selected => node,
                _ => match selected {
                    None => lines.get(row.runs(), |runs| paint(runs, kind, &colors, None)),
                    Some(cells) => paint(&row.runs(), kind, &colors, Some((cells, marked))),
                },
            };
            if let Some(node) = &node {
                snapshot.save();
                snapshot.translate(&point(sizes.pad, y_of(index)));
                snapshot.append_node(node);
                snapshot.restore();
            }
            kept.insert(row.id, (selected, node));
        });
        *known = kept;
        lines.frame_done();
        picture.drawn();
        drop(all);

        if let Some((_, from, to)) = self.imp().link.get().filter(|it| it.0 == block.id) {
            let line = self.on_pixel(f64::from(scaled(LINE_THIN, self.imp().scale.get())));
            let columns = block.screen.size().cols;
            for row in from.row.max(rows.start)..(to.row + 1).min(rows.end) {
                let first = if row == from.row { from.column } else { 0 };
                let last = if row == to.row {
                    to.column + 1
                } else {
                    columns
                };
                let under = rect(
                    sizes.pad + f64::from(first) * sizes.cell_width,
                    y_of(row) + sizes.cell_height - line,
                    f64::from(last.saturating_sub(first)) * sizes.cell_width,
                    line,
                );
                snapshot.append_color(&rgba(self.inks().accent, 1.0), &under);
            }
        }

        if let (Some(cursor), Some((index, runs))) = (cursor, under_cursor) {
            snapshot.save();
            snapshot.translate(&point(sizes.pad, y_of(index)));
            self.draw_cursor(snapshot, kind, &colors, cursor, &runs);
            snapshot.restore();
            let x = sizes.pad + f64::from(cursor.column) * sizes.cell_width;
            self.imp().cursor_at.set(Some(gdk::Rectangle::new(
                x as i32,
                y_of(index) as i32,
                sizes.cell_width as i32,
                sizes.cell_height as i32,
            )));
        }
    }

    fn draw_cursor(
        &self,
        snapshot: &gtk::Snapshot,
        kind: &Type,
        colors: &Colors,
        cursor: Cursor,
        runs: &[Run],
    ) {
        let (cell, height) = (kind.cell_width, kind.cell_height);
        let x = f32::from(cursor.column) * cell;
        let ink = color(colors.cursor);
        let line = self.on_pixel(f64::from(scaled(LINE_THIN, self.imp().scale.get()))) as f32;

        let preedit = self.imp().preedit.borrow();
        if !preedit.is_empty() {
            // Shown where it will go, underlined until it is finished.
            let layout = self.create_pango_layout(Some(&preedit));
            let width = layout.pixel_size().0 as f32;
            let paper = color(colors.background);
            snapshot.append_color(&paper, &graphene::Rect::new(x, 0.0, width, height));
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, 0.0));
            snapshot.append_layout(&layout, &color(colors.foreground));
            snapshot.restore();
            let under = graphene::Rect::new(x, height - line, width, line);
            snapshot.append_color(&ink, &under);
            return;
        }

        // The character the cursor is on, to draw it again in reverse.
        let on = runs
            .iter()
            .find(|run| (run.column..run.column + run.width).contains(&cursor.column))
            .and_then(|run| {
                let at = cursor.column - run.column;
                run.characters()
                    .filter(|(cell, _)| *cell <= at)
                    .last()
                    .map(|(_, text)| (run.style, text.to_string()))
            });
        let wide = cursor.wide
            || on
                .as_ref()
                .is_some_and(|(_, text)| cells_of(runs, cursor.column, text) == 2);
        let width = if wide { 2.0 * cell } else { cell };
        let shape = if self.has_focus() {
            cursor.shape
        } else {
            CursorShape::Hollow
        };
        match shape {
            CursorShape::Bar => {
                snapshot.append_color(&ink, &graphene::Rect::new(x, 0.0, line, height));
            }
            CursorShape::Underline => {
                snapshot.append_color(&ink, &graphene::Rect::new(x, height - line, width, line));
            }
            CursorShape::Hollow => {
                let bounds = graphene::Rect::new(x, 0.0, width, height);
                snapshot.append_border(
                    &gsk::RoundedRect::from_rect(bounds, 0.0),
                    &[line; 4],
                    &[ink; 4],
                );
            }
            CursorShape::Block => {
                snapshot.append_color(&ink, &graphene::Rect::new(x, 0.0, width, height));
                if let Some((style, text)) = on {
                    let run = Run {
                        column: cursor.column,
                        width: if wide { 2 } else { 1 },
                        starts: if text.len() == 1 {
                            Vec::new()
                        } else {
                            vec![(0, 0)]
                        },
                        style,
                        text,
                    };
                    kind.draw_text(snapshot, &run, &color(colors.background));
                }
            }
        }
    }

    // ----- typing ---------------------------------------------------------

    pub fn set_preedit(&self, text: &str) {
        *self.imp().preedit.borrow_mut() = text.to_string();
        self.queue_draw();
    }

    /// Where the program's cursor was last drawn, for an input method's own
    /// window.
    pub fn cursor_at(&self) -> Option<gdk::Rectangle> {
        self.imp().cursor_at.get()
    }

    /// A key has gone to the program. Its answer is wanted in the next frame.
    pub fn note_key(&self) {
        let key = &self.imp().meter.key;
        if key.get().is_none() {
            key.set(Some((Instant::now(), false)));
        }
        self.queue_draw();
    }

    /// How many commands are still to come.
    pub fn set_waiting(&self, waiting: usize) {
        if self.imp().waiting.replace(waiting) != waiting {
            self.queue_draw();
        }
    }

    /// The program has printed something.
    pub fn note_output(&self) {
        let key = &self.imp().meter.key;
        if let Some((pressed, _)) = key.get() {
            key.set(Some((pressed, true)));
        }
    }

    /// How the frames since the last call went.
    pub fn take_frames(&self) -> Frames {
        self.imp().meter.last.set(None);
        self.imp().meter.frames.take()
    }
}

/// How many cells the character at `column` takes.
fn cells_of(runs: &[Run], column: u16, text: &str) -> u16 {
    runs.iter()
        .find(|run| (run.column..run.column + run.width).contains(&column))
        .map_or(1, |run| {
            let mut after = run
                .characters()
                .skip_while(|(cell, other)| run.column + cell != column || *other != text);
            match (after.next(), after.next()) {
                (Some((from, _)), Some((to, _))) => to - from,
                (Some((from, _)), None) => run.width - from,
                _ => 1,
            }
        })
}

/// Draw one row at the origin, with these cells in the colour of a selection.
/// None when it shows nothing.
fn paint(
    runs: &[Run],
    kind: &Type,
    colors: &Colors,
    selected: Option<((u16, u16), gdk::RGBA)>,
) -> Option<gsk::RenderNode> {
    let snapshot = gtk::Snapshot::new();
    // All the backgrounds, and then all the text. GTK draws many things of one
    // kind at once, and going back and forth for each cell takes three times as
    // long. A letter that leans over its cell is also not cut off by the next.
    let looks: Vec<Look> = runs
        .iter()
        .map(|run| Look::of(&run.style, colors))
        .collect();
    for (run, look) in runs.iter().zip(&looks) {
        if let Some(paper) = look.paper {
            let x = f32::from(run.column) * kind.cell_width;
            let wide = f32::from(run.width) * kind.cell_width;
            snapshot.append_color(&paper, &graphene::Rect::new(x, 0.0, wide, kind.cell_height));
        }
    }
    if let Some(((first, last), marked)) = selected {
        let x = f32::from(first) * kind.cell_width;
        let wide = f32::from(last + 1 - first) * kind.cell_width;
        let bounds = graphene::Rect::new(x, 0.0, wide, kind.cell_height);
        snapshot.append_color(&marked, &bounds);
    }
    for (run, look) in runs.iter().zip(&looks) {
        if run.style.invisible() {
            continue;
        }
        let draw = |run: &Run, ink: &gdk::RGBA, under: &gdk::RGBA| {
            kind.draw_text(&snapshot, run, ink);
            kind.draw_lines(&snapshot, run, ink, under);
        };
        match selected {
            // Text that was chosen for a background of its own can't be read
            // on this one.
            Some(((first, last), _)) if look.paper.is_some() => {
                let plain = color(colors.foreground);
                for (columns, ink, under) in [
                    (0..first, &look.ink, &look.under),
                    (first..last + 1, &plain, &plain),
                    (last + 1..u16::MAX, &look.ink, &look.under),
                ] {
                    if let Some(part) = run.part(columns) {
                        draw(&part, ink, under);
                    }
                }
            }
            _ => draw(run, &look.ink, &look.under),
        }
    }
    snapshot.to_node()
}

/// A style's colours, looked up.
struct Look {
    ink: gdk::RGBA,
    /// None where the window shows through.
    paper: Option<gdk::RGBA>,
    under: gdk::RGBA,
}

impl Look {
    fn of(style: &Style, colors: &Colors) -> Self {
        let find = |ink: Ink| match ink {
            Ink::Default => None,
            Ink::Palette(index) => Some(color(colors.palette[usize::from(index)])),
            Ink::Rgb(r, g, b) => Some(color(gterm_engine::vt::Rgb { r, g, b })),
        };
        // Bold text in one of the eight plain colours is the brighter one, as
        // programs from before bold fonts expect.
        let own = match style.ink {
            Ink::Palette(index @ 0..=7) if style.bold() => Ink::Palette(index + 8),
            ink => ink,
        };
        let mut ink = find(own).unwrap_or_else(|| color(colors.foreground));
        let mut paper = find(style.paper);
        if style.inverse() {
            let back = paper.unwrap_or_else(|| color(colors.background));
            paper = Some(ink);
            ink = back;
        }
        if style.faint() {
            ink.set_alpha(0.6);
        }
        let under = match style.underline {
            Underline::None => ink,
            _ => find(style.underline_ink).unwrap_or(ink),
        };
        Self { ink, paper, under }
    }
}

fn color(rgb: gterm_engine::vt::Rgb) -> gdk::RGBA {
    let part = |value: u8| f32::from(value) / 255.0;
    gdk::RGBA::new(part(rgb.r), part(rgb.g), part(rgb.b), 1.0)
}

fn rgba(rgb: Rgb, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(rgb.r as f32, rgb.g as f32, rgb.b as f32, alpha)
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> graphene::Rect {
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

fn point(x: f64, y: f64) -> graphene::Point {
    graphene::Point::new(x as f32, y as f32)
}

/// A command as a heading: its first line, and how many more there are.
fn one_line(command: &str) -> String {
    let mut lines = command.lines().map(str::trim_end);
    let first = lines
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .replace('\t', " ");
    match command.trim().lines().count() {
        0 | 1 => first,
        count => format!("{first}  (+{} lines)", count - 1),
    }
}

/// What a header says about how its command went, and whether that is bad.
/// `waiting` commands come after the one that runs.
fn outcome(block: &Block<Terminal>, now: Instant, waiting: usize) -> (String, bool) {
    if block.kind == Kind::Refused {
        return ("not run".to_string(), true);
    }
    let time = duration(block.elapsed(now));
    if block.running {
        // A fraction that changes with every frame says nothing.
        let seconds = block.elapsed(now).as_secs();
        let mut words = "running".to_string();
        if seconds > 0 {
            words += &format!(" · {}", duration(Duration::from_secs(seconds)));
        }
        if waiting > 0 {
            words += &format!(" · {waiting} to come");
        }
        return (words, false);
    }
    match block.exit {
        Some(0) | None => (time, false),
        Some(code) => (format!("exit {code} · {time}"), true),
    }
}

/// What a folded block says about what it hides.
fn folded(rows: usize) -> String {
    match rows {
        1 => "1 line folded".to_string(),
        rows => format!("{rows} lines folded"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_is_one_line_however_long_the_command() {
        assert_eq!(one_line("ls -l"), "ls -l");
        assert_eq!(one_line("  ls"), "  ls");
        assert_eq!(
            one_line("for i in 1 2; do\n\techo $i\ndone"),
            "for i in 1 2; do  (+2 lines)"
        );
        assert_eq!(one_line("\n\necho\thi\n"), "echo hi");
        assert_eq!(one_line(""), "");
    }

    fn colors() -> Colors {
        let mut palette = [gterm_engine::vt::Rgb::default(); 256];
        for (index, slot) in palette.iter_mut().enumerate() {
            slot.r = index as u8;
        }
        Colors {
            foreground: gterm_engine::vt::Rgb {
                r: 255,
                g: 255,
                b: 255,
            },
            background: gterm_engine::vt::Rgb::default(),
            cursor: gterm_engine::vt::Rgb::default(),
            palette,
        }
    }

    #[test]
    fn the_window_shows_through_where_no_colour_was_asked_for() {
        let look = Look::of(&Style::default(), &colors());
        assert_eq!(look.paper, None);
        assert_eq!(look.ink, color(colors().foreground));
        let mut style = Style::default();
        (style.ink, style.paper) = (Ink::Palette(3), Ink::Rgb(1, 2, 3));
        let look = Look::of(&style, &colors());
        assert_eq!(look.ink, color(colors().palette[3]));
        assert_eq!(
            look.paper,
            Some(color(gterm_engine::vt::Rgb { r: 1, g: 2, b: 3 }))
        );
    }
}
