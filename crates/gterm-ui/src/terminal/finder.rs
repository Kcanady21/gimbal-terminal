// SPDX-License-Identifier: GPL-3.0-or-later
//! The panel to find a command in: among the snippets, in the history and in the
//! examples, or only among the examples for one command. It is over the output, under
//! the command box, and what is taken from it goes into the box.

use std::time::{SystemTime, UNIX_EPOCH};

use gtk::pango;
use gtk::prelude::*;

use gterm_core::find::{self, Hit, Query};
use gterm_core::history::Earlier;
use gterm_core::pages::All;
use gterm_core::shell_text::{Quote, end_of_command, here, quoted};
use gterm_core::snippets::{Part, Snippet, parts, plain};

use crate::look::tokens::{FINDER_W, GAP_M, GAP_S, scaled};

use super::*;
use crate::rows::{Row, Rows, Shape};

pub struct Finder {
    pub panel: gtk::Box,
    pub entry: gtk::Entry,
    title: gtk::Label,
    about: gtk::Label,
    pub manual: gtk::Button,
    head: gtk::Box,
    pub rows: Rows,
    note: gtk::Label,
    open: RefCell<Option<Open>>,
    /// A search is going on, and the text has changed since it began.
    searching: Cell<bool>,
    again: Cell<bool>,
}

struct Open {
    sources: Sources,
    hits: Vec<Hit>,
    /// The command this is all about, if it was opened for one.
    name: Option<String>,
    /// What goes when something is taken: this part of this text.
    text: String,
    from: usize,
    to: usize,
}

/// What is searched. All of it can be read from another thread.
#[derive(Clone, Default)]
struct Sources {
    snippets: Arc<Vec<Snippet>>,
    earlier: Arc<Vec<Earlier>>,
    pages: Arc<All>,
    /// The programs on this computer.
    there: Arc<HashSet<String>>,
    /// Only the first page, and all of it.
    one_page: bool,
}

impl Sources {
    fn search(&self, query: &Query) -> Vec<Hit> {
        if self.one_page {
            return find::on_page(query, &self.pages);
        }
        let mut hits = find::snippets(query, &self.snippets);
        hits.extend(find::earlier(query, &self.earlier));
        hits.extend(find::examples(query, &self.pages, &self.there));
        hits
    }

    fn row(&self, hit: &Hit, now: SystemTime) -> Row {
        match *hit {
            Hit::Snippet(at) => Row {
                text: self.snippets[at].name.clone(),
                about: plain(&self.snippets[at].command),
                about_is_code: true,
                side: "snippet".to_string(),
                ..Row::default()
            },
            Hit::Earlier(at) => Row {
                text: self.earlier[at].command.to_string(),
                is_code: true,
                about: when_and_where(&self.earlier[at], now),
                ..Row::default()
            },
            Hit::Example(page, number) => {
                let (about, command) = self.example(page, number);
                let program = self.pages.page(page).map(|page| page.program());
                let is_there = program.is_some_and(|program| self.there.contains(program));
                let is_missing = !self.one_page && !is_there;
                Row {
                    text: about.to_string(),
                    about: plain(command),
                    about_is_code: true,
                    side: if is_missing { "not installed" } else { "" }.to_string(),
                    ..Row::default()
                }
            }
        }
    }

    /// What it does, and its command.
    fn example(&self, page: usize, number: usize) -> (&str, &str) {
        let page = self.pages.page(page);
        page.and_then(|page| page.example(number))
            .unwrap_or_default()
    }

    fn parts(&self, hit: &Hit) -> Vec<Part> {
        match *hit {
            Hit::Snippet(at) => parts(&self.snippets[at].command),
            Hit::Earlier(at) => vec![Part::Text(self.earlier[at].command.to_string())],
            Hit::Example(page, number) => parts(self.example(page, number).1),
        }
    }
}

impl Finder {
    pub fn new() -> Self {
        let label = |class: &str| {
            let label = gtk::Label::new(None);
            label.add_css_class(class);
            label.set_xalign(0.0);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label
        };
        let (title, about) = (label("gl-finder-title"), label("gl-finder-note"));
        about.set_hexpand(true);
        let manual = gtk::Button::with_label("Open the Manual");
        manual.add_css_class("gl-terminal-back");
        manual.set_focus_on_click(false);
        manual.set_valign(gtk::Align::Center);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.add_css_class("gl-finder-head");
        head.append(&title);
        head.append(&about);
        head.append(&manual);

        let entry = gtk::Entry::new();
        entry.set_hexpand(true);
        entry.set_width_chars(8);
        let field = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        field.add_css_class("gl-field");
        field.append(&entry);

        let rows = Rows::new(Shape::Under);
        let note = label("gl-finder-note");
        note.set_wrap(true);

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        panel.add_css_class("gl-finder");
        panel.set_halign(gtk::Align::Fill);
        panel.set_valign(gtk::Align::Start);
        panel.append(&head);
        panel.append(&field);
        panel.append(&rows.scroller);
        panel.append(&note);
        panel.set_visible(false);
        Self {
            panel,
            entry,
            title,
            about,
            manual,
            head,
            rows,
            note,
            open: RefCell::default(),
            searching: Cell::default(),
            again: Cell::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    /// What the panel says where it has nothing to show.
    #[cfg(test)]
    pub fn said(&self) -> Option<String> {
        self.note.get_visible().then(|| self.note.text().into())
    }

    #[cfg(test)]
    pub fn heading(&self) -> Option<(String, String)> {
        let shows = self.head.get_visible();
        shows.then(|| (self.title.text().into(), self.about.text().into()))
    }
}

impl TerminalTile {
    pub(super) fn wire_finder(self: &Rc<Self>) {
        let finder = &self.finder;
        let weak = Rc::downgrade(self);
        finder.entry.connect_changed(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.search();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            use gdk::Key;
            let held = state & gtk::accelerator_get_default_mod_mask();
            let Some(tile) = weak.upgrade().filter(|_| held.is_empty()) else {
                return glib::Propagation::Proceed;
            };
            let rows = &tile.finder.rows;
            match key {
                Key::Escape => tile.close_finder(),
                Key::Return | Key::KP_Enter | Key::Tab => {
                    if let Some(at) = rows.chosen() {
                        tile.take_found(at);
                    }
                }
                Key::Down | Key::KP_Down => rows.go(1),
                Key::Up | Key::KP_Up => rows.go(-1),
                Key::Page_Down | Key::KP_Page_Down => rows.go(PAGE),
                Key::Page_Up | Key::KP_Page_Up => rows.go(-PAGE),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        finder.entry.add_controller(keys);
        let weak = Rc::downgrade(self);
        finder.rows.connect_picked(move |at| {
            if let Some(tile) = weak.upgrade() {
                tile.take_found(at);
            }
        });
        let weak = Rc::downgrade(self);
        finder.manual.connect_clicked(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.notify(Notice::Command("terminal.manual"));
            }
        });

        // Someone has gone somewhere else in the window. In another window they may
        // only look something up.
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(tile) = weak.upgrade().filter(|tile| tile.finder.is_open())
                    && !tile.finder_has_focus()
                {
                    tile.forget_finder();
                }
            });
        });
        let weak = Rc::downgrade(self);
        focus.connect_enter(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.notify(Notice::Focused);
            }
        });
        finder.entry.add_controller(focus);
    }

    pub(super) fn finder_has_focus(&self) -> bool {
        let focused = self.finder.panel.root().and_then(|root| root.focus());
        focused.is_some_and(|it| it.is_ancestor(&self.finder.panel))
    }

    /// Find a command among the snippets, in the history and in the examples. Once
    /// more goes on to the next one, as in bash.
    pub fn find_command(self: &Rc<Self>) {
        if self.start.program.is_some() {
            return;
        }
        if self.finder.is_open() {
            self.finder.rows.go(1);
            return;
        }
        let started = Instant::now();
        let (text, cursor) = (self.box_text(), self.cursor());
        // One line is what is looked for, and what is found takes its place. Of
        // several, the one with the cursor stays, unless it's empty.
        let is_one = !text.trim_end().contains('\n');
        let (from, to) = if is_one {
            (0, text.len())
        } else {
            (cursor, cursor)
        };
        let mut history = self.shared.history.borrow_mut();
        let earlier = history
            .commands()
            .map(|all| all.clone())
            .unwrap_or_default();
        drop(history);
        self.shared.read_snippets();
        let sources = Sources {
            snippets: Arc::new(self.shared.snippets.borrow().clone()),
            earlier: Arc::new(earlier),
            ..Sources::default()
        };
        let seed = if is_one {
            text.trim().to_string()
        } else {
            String::new()
        };
        self.open_finder(Open {
            sources,
            hits: Vec::new(),
            name: None,
            text,
            from,
            to,
        });
        self.finder
            .entry
            .set_placeholder_text(Some("Find a Command"));
        self.finder.entry.set_text(&seed);
        self.finder.entry.select_region(0, -1);
        self.show_hits(self.search_now());
        crate::log_verbose!(
            "terminal",
            "tile {}: the panel is there after {:.1} ms",
            self.id,
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.read_all_examples();
    }

    /// The examples take a moment to read, so they join the others later.
    fn read_all_examples(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let shared = self.shared.clone();
        glib::spawn_future_local(async move {
            let there = gio::spawn_blocking(programs);
            let pages = shared.help.all_pages().await;
            let there = there.await.unwrap_or_default();
            let Some(tile) = weak.upgrade() else {
                return;
            };
            if let Some(open) = tile.finder.open.borrow_mut().as_mut()
                && open.name.is_none()
            {
                open.sources.pages = pages;
                open.sources.there = Arc::new(there);
            }
            tile.search();
        });
    }

    /// Show examples for the command at the cursor. With none there, look for one.
    pub fn show_help(self: &Rc<Self>) {
        if self.start.program.is_some() {
            return;
        }
        if self.finder.is_open() {
            self.close_finder();
            return;
        }
        let (text, cursor) = (self.box_text(), self.cursor());
        let here = here(&text, cursor);
        let subject = here.iter().flat_map(|here| here.subject());
        let words: Vec<String> = subject.clone().map(|word| word.plain.clone()).collect();
        let Some(first) = subject.map(|word| word.start).next() else {
            self.find_command();
            return;
        };
        if words[0].is_empty() {
            self.find_command();
            return;
        }
        let to = end_of_command(&text, cursor);
        let weak = Rc::downgrade(self);
        let shared = self.shared.clone();
        glib::spawn_future_local(async move {
            let name = shared.help.name_for(&words).await;
            let named = name.clone().unwrap_or_else(|| words[0].clone());
            let about = shared.help.about(&named).await.unwrap_or_default();
            let page = shared
                .help
                .pages()
                .await
                .and_then(|pages| pages.page(&named));
            let has_manual = shared.help.manual(&named).await.is_some();
            let Some(tile) = weak.upgrade().filter(|tile| !tile.finder.is_open()) else {
                return;
            };
            let has_examples = page.as_ref().is_some_and(|page| !page.examples.is_empty());
            let title = page
                .as_ref()
                .map_or(named.clone(), |page| page.title.clone());
            tile.open_finder(Open {
                sources: Sources {
                    pages: Arc::new(All::new(page)),
                    one_page: true,
                    ..Sources::default()
                },
                hits: Vec::new(),
                name: Some(named.clone()),
                text,
                from: first,
                to,
            });
            let finder = &tile.finder;
            finder.title.set_text(&title);
            finder.about.set_text(&about);
            finder.manual.set_visible(has_manual);
            finder.head.set_visible(true);
            finder
                .entry
                .set_placeholder_text(Some("Search These Examples"));
            finder.entry.set_text("");
            finder
                .entry
                .parent()
                .inspect(|field| field.set_visible(has_examples));
            tile.show_hits(tile.search_now());
            if has_examples {
                finder.entry.grab_focus();
            }
        });
    }

    fn open_finder(self: &Rc<Self>, open: Open) {
        self.completion.close();
        self.drop_suggestion();
        let finder = &self.finder;
        finder.head.set_visible(false);
        finder
            .entry
            .parent()
            .inspect(|field| field.set_visible(true));
        *finder.open.borrow_mut() = Some(open);
        // What a search from before finds is about something else.
        finder.again.set(finder.searching.get());
        self.place_finder();
        finder.panel.set_visible(true);
        finder.entry.grab_focus();
    }

    /// Under the box, as wide as is good to read, and never over the edge.
    pub(super) fn place_finder(&self) {
        let scale = self.look.scale();
        let gap = scaled(GAP_S, scale);
        let panel = &self.finder.panel;
        let below = |bounds: gtk::graphene::Rect| (bounds.y() + bounds.height()) as i32;
        let above = self.command.compute_bounds(&self.frame).map_or(0, below) + gap;
        panel.set_margin_top(above);
        panel.set_margin_start(gap);
        let left_over = self.frame.width() - gap - scaled(FINDER_W, scale);
        panel.set_margin_end(left_over.max(gap));
        // What is around the rows: the search field, and the edges.
        let around = 6 * scaled(GAP_M, scale);
        let room = self.frame.height() - above - gap - around;
        self.finder
            .rows
            .scroller
            .set_max_content_height(room.max(around));
    }

    /// Put the panel away. The keyboard goes back to the box.
    pub(super) fn close_finder(&self) {
        if self.finder.is_open() {
            self.forget_finder();
            self.view.grab_focus();
        }
    }

    fn forget_finder(&self) {
        self.finder.open.take();
        self.finder.panel.set_visible(false);
        self.finder.rows.set(Vec::new(), 0);
    }

    fn query(&self) -> Query {
        Query::new(&self.finder.entry.text())
    }

    fn search_now(&self) -> Vec<Hit> {
        let open = self.finder.open.borrow();
        let query = self.query();
        open.as_ref()
            .map_or_else(Vec::new, |open| open.sources.search(&query))
    }

    /// Search for what is in the field, away from the window. While that goes on, a
    /// new text waits.
    fn search(self: &Rc<Self>) {
        let Some(sources) = self
            .finder
            .open
            .borrow()
            .as_ref()
            .map(|open| open.sources.clone())
        else {
            return;
        };
        if self.finder.searching.replace(true) {
            self.finder.again.set(true);
            return;
        }
        let query = self.query();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || {
                let started = Instant::now();
                (sources.search(&query), started.elapsed())
            });
            let found = found.await;
            let Some(tile) = weak.upgrade() else {
                return;
            };
            tile.finder.searching.set(false);
            if tile.finder.again.take() {
                tile.search();
            } else if let Ok((hits, took)) = found {
                crate::log_verbose!(
                    "terminal",
                    "tile {}: {} found in {:.1} ms",
                    tile.id,
                    hits.len(),
                    took.as_secs_f64() * 1000.0
                );
                tile.show_hits(hits);
            }
        });
    }

    fn show_hits(&self, hits: Vec<Hit>) {
        let finder = &self.finder;
        let mut open = finder.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        let now = SystemTime::now();
        let rows: Vec<Row> = hits.iter().map(|hit| open.sources.row(hit, now)).collect();
        let is_empty = rows.is_empty();
        // More of the same behind what was there leaves the choice where it is.
        let goes_on = !open.hits.is_empty() && hits.starts_with(&open.hits);
        let chosen = finder.rows.chosen().filter(|_| goes_on).unwrap_or(0);
        open.hits = hits;
        finder.rows.set(rows, chosen);
        let note = match (&open.name, self.query().is_empty()) {
            _ if !is_empty => CREDIT.to_string(),
            (Some(name), true) => format!("There are no examples for “{name}”."),
            (None, true) => {
                "Nothing has been run or saved yet. Type what you want to do.".to_string()
            }
            _ => "Nothing was found.".to_string(),
        };
        finder.note.set_text(&note);
        finder.note.set_visible(is_empty || open.name.is_some());
        finder.rows.scroller.set_visible(!is_empty);
    }

    pub(super) fn take_found(&self, at: u32) {
        let taken = self.finder.open.borrow().as_ref().and_then(|open| {
            let hit = open.hits.get(at as usize)?;
            Some((
                open.sources.parts(hit),
                open.text.clone(),
                open.from,
                open.to,
            ))
        });
        let Some((mut parts, text, mut from, mut to)) = taken else {
            return;
        };
        self.close_finder();
        let now = self.box_text();
        if now != text {
            // It has changed all the same, so nothing of it goes.
            (from, to) = (self.cursor(), self.cursor());
        }
        // On a line of its own among others.
        let line = now[..from].rsplit('\n').next().unwrap_or_default();
        if from == to && !line.trim().is_empty() {
            parts.insert(0, Part::Text("\n".to_string()));
        }
        self.put_parts(from, to, &parts);
    }

    /// Open the manual of the command the panel is about, or of the one in the box.
    pub fn open_manual(self: &Rc<Self>) {
        let name = self
            .finder
            .open
            .borrow()
            .as_ref()
            .and_then(|open| open.name.clone());
        self.close_finder();
        let weak = Rc::downgrade(self);
        let (text, cursor) = (self.box_text(), self.cursor());
        let shared = self.shared.clone();
        glib::spawn_future_local(async move {
            let name = match name {
                Some(name) => Some(name),
                None => {
                    let here = here(&text, cursor);
                    let words = here.iter().flat_map(|here| here.subject());
                    let words: Vec<String> = words.map(|word| word.plain.clone()).collect();
                    shared.help.name_for(&words).await
                }
            };
            let (Some(tile), Some(name)) = (weak.upgrade(), name) else {
                return;
            };
            // What bash has built in is in bash's own help.
            let is_builtin = shared.help.is_builtin(&name).await;
            let command = if is_builtin { "help -m" } else { "man" };
            let name = quoted(&name, Quote::None, true);
            tile.output.back_to_newest();
            tile.run_list(vec![format!("{command} {name}")], None);
        });
    }
}

/// Rows that Page Down goes on by.
const PAGE: i32 = 8;

/// Whose the examples are. Their licence asks for it.
const CREDIT: &str = "Examples from the tldr pages, CC BY 4.0";

/// The names of all programs on the path.
fn programs() -> HashSet<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path);
    let files = folders.filter_map(|folder| std::fs::read_dir(folder).ok());
    files
        .flatten()
        .flatten()
        .filter_map(|file| file.file_name().into_string().ok())
        .collect()
}

fn when_and_where(earlier: &Earlier, now: SystemTime) -> String {
    let folder = super::tools::short(Path::new(&*earlier.folder));
    let when = when(earlier.time, now);
    match (earlier.folder.is_empty(), when) {
        (true, None) => "from bash's history".to_string(),
        (true, Some(when)) => when,
        (false, None) => folder,
        (false, Some(when)) => format!("{folder} · {when}"),
    }
}

/// A time as a person would say it.
pub(super) fn when(time: u64, now: SystemTime) -> Option<String> {
    if time == 0 {
        return None;
    }
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let ago = now.saturating_sub(time);
    let local = |time: u64| glib::DateTime::from_unix_local(time as i64).ok();
    Some(match ago {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", ago / 60),
        3600..86400 => format!("{} h ago", ago / 3600),
        _ => {
            let (then, today) = (local(time)?, local(now)?);
            let format = if then.year() == today.year() {
                "%-d %b"
            } else {
                "%-d %b %Y"
            };
            then.format(format).ok()?.to_string()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_time_is_said_as_a_person_would() {
        let now = UNIX_EPOCH + Duration::from_secs(1_766_664_000); // 2025-12-25, noon
        let ago = |seconds: u64| when(1_766_664_000 - seconds, now);
        assert_eq!(ago(5).as_deref(), Some("just now"));
        assert_eq!(ago(150).as_deref(), Some("2 min ago"));
        assert_eq!(ago(7300).as_deref(), Some("2 h ago"));
        assert!(ago(5 * 86400).is_some_and(|it| it.starts_with("20 ") && !it.contains("2025")));
        assert!(ago(400 * 86400).is_some_and(|it| it.ends_with(" 2024")));
        assert_eq!(when(0, now), None);
        let from_bash = Earlier {
            command: "ls".into(),
            folder: "".into(),
            time: 0,
        };
        assert_eq!(when_and_where(&from_bash, now), "from bash's history");
        let earlier = Earlier {
            command: "ls".into(),
            folder: "/etc".into(),
            time: 1_766_663_990,
        };
        assert_eq!(when_and_where(&earlier, now), "/etc · just now");
    }
}
