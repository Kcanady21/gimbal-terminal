// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding text in all tabs: a panel at the top right, over the terminals. It lists
//! where the text is, in every window, and the place that is chosen shows behind it.

use std::ops::Range;
use std::rc::Weak;
use std::time::{Duration, Instant, SystemTime};

use gtk::pango;

use gterm_engine::find::{Line, Search};
use gterm_engine::select::Cell as At;

use super::*;
use crate::look::tokens::{FIND_W, GAP_M};
use crate::rows::{Row, Rows, Shape};
use crate::terminal::found::{InBlock, Place, View, said_when};

/// The longest a turn of searching takes before the window gets one.
const SLICE: Duration = Duration::from_millis(4);

/// How long nothing is typed before the first place shows. Each letter would jump to
/// another tab otherwise.
const PAUSE: Duration = Duration::from_millis(200);

/// The letters it takes. A single one is everywhere.
const LEAST: usize = 2;

/// The most places that are listed of one command, and of all.
const IN_ONE: usize = 200;
const IN_ALL: usize = 1000;

/// Letters that are shown before what was found, if there are many more.
const BEFORE: usize = 32;
const MANY_MORE: usize = 8;

/// Rows that Page Down goes on by.
const PAGE: i32 = 8;

pub struct Find {
    pub panel: gtk::Box,
    pub entry: gtk::Entry,
    pub count: gtk::Label,
    pub rows: Rows,
    /// What was looked for last.
    last: RefCell<String>,
    open: RefCell<Option<Open>>,
    pub(super) turn: RefCell<Option<glib::SourceId>>,
    pub(super) pause: RefCell<Option<glib::SourceId>>,
}

#[derive(Default)]
struct Open {
    job: Option<Job>,
    /// As many as there are rows.
    hits: Vec<Hit>,
    /// The rows are still about the text before this one.
    is_old: bool,
    /// It was opened on this place, with this text, and goes on from there.
    from: Option<(Weak<TerminalTile>, u64, At, String)>,
    times: usize,
    commands: usize,
    /// Each window in which a place was shown, with the terminal that had the focus.
    windows: Vec<(Weak<TerminalWindow>, TabId)>,
    /// Each terminal in which one was shown, with what it showed before.
    views: Vec<(Weak<TerminalTile>, View)>,
}

struct Hit {
    window: Weak<TerminalWindow>,
    terminal: Weak<TerminalTile>,
    block: u64,
    place: Rc<Place>,
}

/// What is still to be searched.
struct Job {
    text: String,
    /// The next one is the last.
    left: Vec<Where>,
    now: Option<(Where, Search)>,
    /// For the log: since when, in how many turns, and the longest of them.
    since: Instant,
    turns: u32,
    longest: Duration,
}

#[derive(Clone)]
struct Where {
    window: Weak<TerminalWindow>,
    terminal: Weak<TerminalTile>,
    block: u64,
}

enum Step {
    More,
    Found(Where, InBlock),
    Over,
}

impl Job {
    /// Go on a little.
    fn step(&mut self, most: usize) -> Step {
        let Some((_, search)) = &mut self.now else {
            let Some(next) = self.left.pop() else {
                return Step::Over;
            };
            let terminal = next.terminal.upgrade();
            let search = terminal.and_then(|it| it.search_block(next.block, &self.text));
            self.now = search.map(|search| (next, search));
            return Step::More;
        };
        if search.go_on() {
            return Step::More;
        }
        let Some((at, search)) = self.now.take() else {
            return Step::More;
        };
        let found = at
            .terminal
            .upgrade()
            .and_then(|it| it.found_in(at.block, &search, &self.text, most));
        found.map_or(Step::More, |found| Step::Found(at, found))
    }
}

impl Find {
    pub fn new() -> Self {
        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_width_chars(8);
        entry.set_placeholder_text(Some("Find Text in All Tabs"));
        entry.update_property(&[gtk::accessible::Property::Label("Find text in all tabs")]);
        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        field.append(&entry);
        let count = gtk::Label::new(None);
        count.add_css_class("gl-finder-note");
        count.set_xalign(0.0);
        count.set_ellipsize(pango::EllipsizeMode::End);
        count.set_visible(false);
        let rows = Rows::new(Shape::Over);
        rows.scroller.set_visible(false);
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("gl-finder");
        panel.append(&field);
        panel.append(&count);
        panel.append(&rows.scroller);
        panel.set_visible(false);
        Self {
            panel,
            entry,
            count,
            rows,
            last: RefCell::default(),
            open: RefCell::default(),
            turn: RefCell::default(),
            pause: RefCell::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    pub(super) fn has_focus(&self) -> bool {
        let focused = self.panel.root().and_then(|root| root.focus());
        focused.is_some_and(|it| it.is_ancestor(&self.panel))
    }

    fn stop(&self) {
        for source in [&self.turn, &self.pause] {
            if let Some(source) = source.take() {
                source.remove();
            }
        }
    }
}

/// Where the panel goes in a window's terminals, which are so large: at the top right,
/// and no higher than leaves something to see below it.
pub fn place(size: (i32, i32), natural: impl Fn(i32) -> i32, scale: f64) -> gdk::Rectangle {
    let gap = scaled(GAP_M, scale);
    let width = scaled(FIND_W, scale).min(size.0 - 2 * gap).max(1);
    let height = natural(width).min((size.1 - 2 * gap) * 3 / 5).max(1);
    gdk::Rectangle::new(size.0 - gap - width, gap, width, height)
}

impl TerminalWindow {
    pub(super) fn wire_find(self: &Rc<Self>, over: &gtk::Overlay) {
        let weak = Rc::downgrade(self);
        over.connect_get_child_position(move |over, child| {
            let ui = weak.upgrade().filter(|ui| child == &ui.find.panel)?;
            let natural = |width| child.measure(gtk::Orientation::Vertical, width).1;
            let size = (over.width(), over.height());
            Some(place(size, natural, ui.state.scale()))
        });

        let find = &self.find;
        let weak = Rc::downgrade(self);
        find.entry.connect_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.search_text();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            use gdk::Key;
            let held = state & gtk::accelerator_get_default_mod_mask();
            let Some(ui) = weak.upgrade().filter(|_| held.is_empty()) else {
                return glib::Propagation::Proceed;
            };
            match key {
                Key::Escape => ui.leave_find(),
                Key::Return | Key::KP_Enter => ui.go_to_chosen(),
                Key::Down | Key::KP_Down => ui.choose_found(1),
                Key::Up | Key::KP_Up => ui.choose_found(-1),
                Key::Page_Down | Key::KP_Page_Down => ui.choose_found(PAGE),
                Key::Page_Up | Key::KP_Page_Up => ui.choose_found(-PAGE),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        find.entry.add_controller(keys);
        let weak = Rc::downgrade(self);
        find.rows.connect_picked(move |at| {
            if let Some(ui) = weak.upgrade() {
                ui.go_to_found(at as usize);
            }
        });

        // Someone has gone somewhere else in the window. In another window they may
        // only look something up.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(ui) = weak.upgrade().filter(|ui| ui.find.is_open())
                    && !ui.find.has_focus()
                {
                    ui.close_find();
                }
            });
        });
        find.entry.add_controller(focus);
        // A click in a terminal is for that, and it's where one is then.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(ui) = weak.upgrade().filter(|ui| ui.find.is_open()) {
                ui.close_find();
                ui.focus_terminal();
            }
        });
        self.area.add_controller(click);
    }

    /// Open the panel. Once more goes on to the next place.
    pub fn find_text(self: &Rc<Self>) {
        let find = &self.find;
        if find.is_open() {
            self.choose_found(1);
            return;
        }
        let terminal = self.focused_terminal();
        let selected = terminal.selected_text();
        let selected = selected.filter(|text| !text.trim().is_empty() && !text.contains('\n'));
        let from = selected.as_ref().and_then(|text| {
            let (block, cell) = terminal.first_selected()?;
            Some((Rc::downgrade(&terminal), block, cell, text.clone()))
        });
        let text = selected.unwrap_or_else(|| find.last.borrow().clone());
        *find.open.borrow_mut() = Some(Open {
            from,
            ..Open::default()
        });
        find.panel.set_visible(true);
        if find.entry.text() == text {
            self.search_text();
        } else {
            find.entry.set_text(&text);
        }
        find.entry.grab_focus();
        find.entry.select_region(0, -1);
    }

    /// Every terminal, this one first, then the others of this window, and then those
    /// of the others.
    fn all_terminals(self: &Rc<Self>) -> Vec<(Rc<TerminalWindow>, Rc<TerminalTile>)> {
        let mut windows = self.state.window_list();
        windows.sort_by_key(|window| !Rc::ptr_eq(window, self));
        let mut all = Vec::new();
        for window in windows.iter().filter(|window| !window.is_gone()) {
            let mut ids = window.tab_ids();
            ids.sort_by_key(|id| *id != window.focused_id());
            let terminals = ids.iter().filter_map(|id| window.terminal(*id));
            all.extend(terminals.map(|terminal| (window.clone(), terminal)));
        }
        all
    }

    /// Look for what is in the field now.
    fn search_text(self: &Rc<Self>) {
        let find = &self.find;
        find.stop();
        let text = find.entry.text().to_string();
        *find.last.borrow_mut() = text.clone();
        let mut open = find.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        (open.times, open.commands, open.job) = (0, 0, None);
        if text.trim().chars().count() < LEAST {
            open.hits.clear();
            find.rows.set(Vec::new(), 0);
            find.rows.scroller.set_visible(false);
            find.count.set_visible(false);
            return;
        }
        // What was found before stays until there is something new, or nothing.
        open.is_old = true;
        let mut left = Vec::new();
        for (window, terminal) in self.all_terminals() {
            left.extend(terminal.block_ids().into_iter().map(|block| Where {
                window: Rc::downgrade(&window),
                terminal: Rc::downgrade(&terminal),
                block,
            }));
        }
        left.reverse();
        open.job = Some(Job {
            text,
            left,
            now: None,
            since: Instant::now(),
            turns: 0,
            longest: Duration::ZERO,
        });
        let weak = Rc::downgrade(self);
        let turn = glib::idle_add_local(move || match weak.upgrade() {
            Some(ui) if ui.search_on() => glib::ControlFlow::Continue,
            Some(ui) => {
                ui.find.turn.take();
                glib::ControlFlow::Break
            }
            None => glib::ControlFlow::Break,
        });
        *find.turn.borrow_mut() = Some(turn);
        let weak = Rc::downgrade(self);
        let pause = glib::timeout_add_local_once(PAUSE, move || {
            if let Some(ui) = weak.upgrade() {
                ui.find.pause.take();
                ui.show_chosen();
            }
        });
        *find.pause.borrow_mut() = Some(pause);
    }

    /// One turn at the search. False when it's over.
    fn search_on(self: &Rc<Self>) -> bool {
        let find = &self.find;
        let mut open = find.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return false;
        };
        let Some(mut job) = open.job.take() else {
            return false;
        };
        let from = open.from.as_ref().filter(|from| from.3 == job.text);
        let mut chosen = None;
        let started = Instant::now();
        let mut found = Vec::new();
        let mut listed = if open.is_old { 0 } else { open.hits.len() };
        let is_over = loop {
            match job.step(IN_ONE.min(IN_ALL - listed)) {
                Step::Found(at, in_block) => {
                    listed += in_block.places.len();
                    found.push((at, in_block));
                }
                Step::More => {}
                Step::Over => break true,
            }
            if started.elapsed() >= SLICE {
                break false;
            }
        };
        let now = SystemTime::now();
        let mut rows = Vec::new();
        let mut hits = Vec::new();
        for (at, in_block) in found {
            open.times += in_block.count;
            open.commands += 1;
            let elsewhere = !std::ptr::eq(at.window.as_ptr(), Rc::as_ptr(self));
            let mut heading = heading(&in_block, elsewhere, now);
            for place in in_block.places {
                let is_from = from.is_some_and(|(terminal, block, cell, _)| {
                    terminal.ptr_eq(&at.terminal) && *block == at.block && place.starts_at(*cell)
                });
                if is_from {
                    chosen = Some(hits.len());
                }
                let (text, strong) = excerpt(&place.line);
                rows.push(Row {
                    text,
                    is_code: true,
                    about: std::mem::take(&mut heading),
                    strong: Some(strong),
                    ..Row::default()
                });
                hits.push(Hit {
                    window: at.window.clone(),
                    terminal: at.terminal.clone(),
                    block: at.block,
                    place: Rc::new(place),
                });
            }
        }
        if open.is_old && (is_over || !rows.is_empty()) {
            open.is_old = false;
            open.hits = hits;
            find.rows.set(rows, chosen.unwrap_or(0) as u32);
        } else if !rows.is_empty() {
            chosen = chosen.map(|at| at + open.hits.len());
            open.hits.append(&mut hits);
            find.rows.add(rows);
            if let Some(at) = chosen {
                find.rows.choose(at as u32);
            }
        }
        if !open.is_old {
            find.count
                .set_text(&said(open.times, open.commands, open.hits.len()));
            find.count.set_visible(true);
            find.rows.scroller.set_visible(!open.hits.is_empty());
        }
        job.turns += 1;
        job.longest = job.longest.max(started.elapsed());
        if is_over {
            crate::log_verbose!(
                "find",
                "looked everywhere in {:.1} ms, in {} turns, the longest {:.1} ms",
                job.since.elapsed().as_secs_f64() * 1000.0,
                job.turns,
                job.longest.as_secs_f64() * 1000.0
            );
        } else {
            open.job = Some(job);
        }
        !is_over
    }

    /// Go so many places on, or back, and show the one that is there.
    pub(super) fn choose_found(self: &Rc<Self>, by: i32) {
        self.find.rows.go(by);
        if let Some(pause) = self.find.pause.take() {
            pause.remove();
        }
        self.show_chosen();
    }

    /// Show the chosen place behind the panel, which keeps the keyboard.
    fn show_chosen(self: &Rc<Self>) {
        let find = &self.find;
        let found = find.rows.chosen().and_then(|at| {
            let mut open = find.open.borrow_mut();
            let open = open.as_mut().filter(|open| !open.is_old)?;
            let hit = open.hits.get(at as usize)?;
            let (window, terminal) = (hit.window.upgrade()?, hit.terminal.upgrade()?);
            let (block, place) = (hit.block, hit.place.clone());
            // Its terminal can be closed by now.
            window.terminal(id_of(&terminal))?;
            let is_known = |it: &(Weak<TerminalWindow>, TabId)| {
                std::ptr::eq(it.0.as_ptr(), Rc::as_ptr(&window))
            };
            if !open.windows.iter().any(is_known) {
                open.windows
                    .push((Rc::downgrade(&window), window.focused_id()));
            }
            let is_known = |it: &(Weak<TerminalTile>, View)| {
                std::ptr::eq(it.0.as_ptr(), Rc::as_ptr(&terminal))
            };
            if !open.views.iter().any(is_known) {
                open.views
                    .push((Rc::downgrade(&terminal), terminal.view_now()));
            }
            Some((window, terminal, block, place))
        });
        let Some((window, terminal, block, place)) = found else {
            return;
        };
        window.bring_forward(id_of(&terminal));
        let over = Rc::ptr_eq(&window, self).then(|| find.panel.clone().upcast());
        terminal.show_place(block, &place, over.as_ref());
    }

    /// Show this terminal. The keyboard stays where it is.
    fn bring_forward(self: &Rc<Self>, id: TabId) {
        if self.focused_id() != id && self.terminal(id).is_some() {
            let _ = self.edit(|model| model.focus_tab(id));
        }
    }

    pub(super) fn go_to_chosen(self: &Rc<Self>) {
        if let Some(at) = self.find.rows.chosen() {
            self.go_to_found(at as usize);
        }
    }

    /// Go to a place, with the keyboard. All else is as it was.
    fn go_to_found(self: &Rc<Self>, at: usize) {
        self.find.rows.choose(at as u32);
        self.show_chosen();
        let target = self.find.open.borrow().as_ref().and_then(|open| {
            let hit = open.hits.get(at).filter(|_| !open.is_old)?;
            Some((hit.window.upgrade()?, hit.terminal.upgrade()?))
        });
        let Some((window, terminal)) = target else {
            return;
        };
        self.end_find(|it, tile| {
            Rc::ptr_eq(it, &window) && tile.is_none_or(|tile| Rc::ptr_eq(tile, &terminal))
        });
        window.focus_view(id_of(&terminal));
        if !Rc::ptr_eq(&window, self) {
            window.present();
        }
    }

    /// Close the panel, with everything as it was before.
    pub(super) fn leave_find(self: &Rc<Self>) {
        self.end_find(|_, _| false);
        self.focus_terminal();
    }

    /// Close the panel. What shows now goes on to show.
    pub(super) fn close_find(self: &Rc<Self>) {
        self.end_find(|window, tile| tile.is_none_or(|tile| window.focused_id() == id_of(tile)));
    }

    /// Close the panel, and put everything back where it was, unless it stays: a
    /// window with the terminal that shows in it, or one terminal of it.
    fn end_find(
        self: &Rc<Self>,
        stays: impl Fn(&Rc<TerminalWindow>, Option<&Rc<TerminalTile>>) -> bool,
    ) {
        let find = &self.find;
        find.stop();
        let Some(open) = find.open.take() else {
            return;
        };
        find.panel.set_visible(false);
        find.rows.set(Vec::new(), 0);
        for (tile, view) in &open.views {
            let Some(tile) = tile.upgrade() else {
                continue;
            };
            let id = id_of(&tile);
            let window = open.windows.iter().find_map(|(window, _)| {
                let window = window.upgrade()?;
                window.terminal(id).map(|_| window)
            });
            if window.is_some_and(|window| stays(&window, Some(&tile))) {
                tile.stay_here();
            } else {
                tile.go_back(view);
            }
        }
        for (window, id) in &open.windows {
            if let Some(window) = window.upgrade().filter(|window| !stays(window, None)) {
                window.bring_forward(*id);
            }
        }
    }
}

/// Which command it was found in.
fn heading(found: &InBlock, elsewhere: bool, now: SystemTime) -> String {
    let mut parts = vec![if found.command.is_empty() {
        "without a command".to_string()
    } else {
        found.command.clone()
    }];
    if found.count > found.places.len() {
        let all = grouped(found.count);
        parts[0] += &format!(" (the last {} of {all})", found.places.len());
    } else if found.count > 1 {
        parts[0] += &format!(" ({} times)", found.count);
    }
    parts.push(crate::terminal::short(&found.folder));
    if found.running {
        parts.push("running".to_string());
    } else {
        parts.extend(said_when(found.started, now));
    }
    if elsewhere {
        parts.push("in another window".to_string());
    }
    parts.join(" · ")
}

/// A line around what was found in it, and where that is.
fn excerpt(line: &Line) -> (String, Range<usize>) {
    let (before, rest) = line.text.split_at(line.at.start);
    let before = before.trim_start();
    let count = before.chars().count();
    let mut text = String::new();
    if count > BEFORE + MANY_MORE {
        text.push('…');
        text.extend(before.chars().skip(count - BEFORE));
    } else {
        text.push_str(before);
    }
    let start = text.len();
    text.push_str(rest);
    (text.replace('\t', " "), start..start + line.at.len())
}

/// How often something was found.
fn said(times: usize, commands: usize, listed: usize) -> String {
    let mut said = match (times, commands) {
        (0, _) => return "Nothing was found.".to_string(),
        (1, _) => "Found once".to_string(),
        (times, 1) => format!("Found {} times, in one command", grouped(times)),
        (times, commands) => format!(
            "Found {} times, in {} commands",
            grouped(times),
            grouped(commands)
        ),
    };
    if listed < times {
        said += &format!(". {} are listed", grouped(listed));
    }
    said
}

/// 12345 as 12,345.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_shown_from_a_little_before() {
        let line = |text: &str, found: &str| {
            let start = text.find(found).expect("it's there");
            let (text, at) = excerpt(&Line {
                text: text.to_string(),
                at: start..start + found.len(),
            });
            (text[at].to_string(), text)
        };
        assert_eq!(
            line("   an error here", "error"),
            ("error".into(), "an error here".into())
        );
        let long = format!("{}é error here", "x".repeat(100));
        let (found, text) = line(&long, "error");
        assert_eq!(found, "error");
        assert_eq!(text, format!("…{}é error here", "x".repeat(30)));
        assert_eq!(line("a\tb", "b"), ("b".into(), "a b".into()));
        let nearly = format!("{} error", "x".repeat(38));
        assert_eq!(line(&nearly, "error"), ("error".into(), nearly.clone()));
    }

    #[test]
    fn it_says_how_often() {
        assert_eq!(said(0, 0, 0), "Nothing was found.");
        assert_eq!(said(1, 1, 1), "Found once");
        assert_eq!(said(3, 1, 3), "Found 3 times, in one command");
        assert_eq!(said(3, 2, 3), "Found 3 times, in 2 commands");
        assert_eq!(
            said(1_234_567, 1000, 1000),
            "Found 1,234,567 times, in 1,000 commands. 1,000 are listed"
        );
    }

    #[test]
    fn the_panel_is_at_the_top_right_and_leaves_something_to_see() {
        let at = |size, natural: i32| {
            let it = place(size, |_| natural, 1.0);
            (it.x(), it.y(), it.width(), it.height())
        };
        let wide = FIND_W as i32;
        assert_eq!(at((1600, 900), 80), (1584 - wide, 16, wide, 80));
        assert_eq!(at((1600, 900), 2000).3, 520);
        assert_eq!(at((400, 300), 80), (16, 16, 368, 80));
    }
}
