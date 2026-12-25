// SPDX-License-Identifier: GPL-3.0-or-later
//! What can be opened in the output: web addresses, files and folders. With Ctrl held,
//! the one under the pointer is underlined, and a click opens it.
//!
//! Whether there is such a file is looked up beside the window: on a server that is
//! gone, that can take a minute.

use gterm_core::links::{self, What};
use gterm_engine::select::Cell as At;

use super::*;

/// How long anybody waits to hear whether there is such a file.
const PATIENCE: Duration = Duration::from_millis(300);

/// After one that didn't answer, nobody asks for so long. Each question would keep
/// another thread waiting.
const AFTER_NO_ANSWER: Duration = Duration::from_secs(5);

/// The editor that takes a line behind the name of a file.
const EDITOR: &str = "io.github.kcanady21.GimbalText.desktop";

/// Something that can be opened, and where it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    block: u64,
    from: At,
    to: At,
    /// What was written there then.
    text: Option<String>,
    pub leads: Leads,
}

/// Where it leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leads {
    Address(String),
    Folder(PathBuf),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

impl Leads {
    /// For a person to read, or to copy.
    pub fn written(&self) -> String {
        match self {
            Self::Address(address) => address.clone(),
            Self::Folder(path) | Self::File { path, .. } => path.display().to_string(),
        }
    }
}

#[derive(Default)]
pub struct Links {
    /// The one that is underlined.
    shown: RefCell<Option<Link>>,
    /// The cell that was looked at last.
    looked: Cell<Option<(u64, At)>>,
    /// Somebody is finding out whether there is such a file. There is only one at a
    /// time, and who asks in the meantime comes after that.
    pub(super) asking: Cell<bool>,
    /// Ctrl is held, as it counts there.
    held: Cell<bool>,
    /// When a file didn't answer.
    no_answer: Cell<Option<Instant>>,
    /// The one that the next command is about.
    meant: RefCell<Option<Leads>>,
}

/// What could be at a cell.
struct Candidate {
    from: At,
    to: At,
    what: What,
}

/// The first of these that is there.
fn first_there(all: Vec<Candidate>, folder: &Path, home: &Path) -> Option<(At, At, Leads)> {
    for Candidate { from, to, what } in all {
        let file = match what {
            What::Address(address) => return Some((from, to, Leads::Address(address))),
            What::File(file) => file,
        };
        for path in links::places(&file.path, folder, home) {
            let Ok(it) = std::fs::metadata(&path) else {
                continue;
            };
            let leads = if it.is_dir() {
                Leads::Folder(path)
            } else {
                Leads::File {
                    path,
                    line: file.line,
                    column: file.column,
                }
            };
            return Some((from, to, leads));
        }
    }
    None
}

impl TerminalTile {
    /// What could be opened at a point of the output, with the folder it was printed in.
    fn candidates(&self, x: f64, y: f64) -> Option<(u64, Vec<Candidate>, PathBuf)> {
        let (id, cell) = self.output.cell_at(x, y)?;
        let (all, folder) = self.with_block(id, |block| {
            let mut all = Vec::new();
            if let Some(made) = block.screen.made_link_at(cell)
                && let Some(what) = links::made(&made.address, &glib::host_name())
            {
                let (from, to) = (made.from, made.to);
                all.push(Candidate { from, to, what });
            }
            if let Some(line) = block.screen.written_at(cell)
                && let Some(at) = line.at(cell)
            {
                let address = links::address(&line.text, at);
                let found = match address {
                    Some(address) => vec![address],
                    None => links::files(&line.text, at),
                };
                all.extend(found.into_iter().filter_map(|found| {
                    let (from, to) = line.cells(found.at)?;
                    let what = found.what;
                    Some(Candidate { from, to, what })
                }));
            }
            (all, block.folder.clone())
        })?;
        (!all.is_empty()).then_some((id, all, folder))
    }

    fn written_from(&self, block: u64, from: At, to: At) -> Option<String> {
        self.with_block(block, |block| block.screen.text_between(from, to))?
    }

    /// What can be opened at a point of the output, if that's known soon.
    pub async fn link_at(&self, x: f64, y: f64) -> Option<Link> {
        let (block, all, folder) = self.candidates(x, y)?;
        let home = glib::home_dir();
        let no_answer = self.links.no_answer.get();
        let (from, to, leads) = if matches!(all[0].what, What::Address(_)) {
            first_there(all, &folder, &home)
        } else if no_answer.is_some_and(|at| at.elapsed() < AFTER_NO_ANSWER) {
            None
        } else {
            let found = gio::spawn_blocking(move || first_there(all, &folder, &home));
            let found = glib::future_with_timeout(PATIENCE, found).await;
            if found.is_err() {
                self.links.no_answer.set(Some(Instant::now()));
            }
            found.ok()?.ok()?
        }?;
        Some(Link {
            text: self.written_from(block, from, to),
            block,
            from,
            to,
            leads,
        })
    }

    /// Ctrl counts for links here: the program hasn't asked for the mouse, or Shift is
    /// held, too.
    fn means_links(&self, at: (f64, f64), state: gdk::ModifierType) -> bool {
        state.contains(gdk::ModifierType::CONTROL_MASK) && self.program_at(at, state).is_none()
    }

    /// The pointer is there now, or other keys are held: underline what can be opened
    /// under it.
    pub(super) fn look_for_link(self: &Rc<Self>, at: (f64, f64), state: gdk::ModifierType) {
        let is_held = self.means_links(at, state);
        self.links.held.set(is_held);
        let cell = self.output.cell_at(at.0, at.1).filter(|_| is_held);
        if cell.is_some() && self.links.looked.get() == cell {
            return;
        }
        self.links.looked.set(cell);
        let is_in = |link: &Link| {
            cell.is_some_and(|(block, cell)| {
                block == link.block && (link.from..=link.to).contains(&cell)
            })
        };
        if self.links.shown.borrow().as_ref().is_some_and(is_in) {
            return;
        }
        self.show_link(None);
        if cell.is_some() && !self.links.asking.replace(true) {
            self.ask_for_link(at);
        }
    }

    fn ask_for_link(self: &Rc<Self>, at: (f64, f64)) {
        let cell = self.links.looked.get();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(tile) = weak.upgrade() else {
                return;
            };
            let found = tile.link_at(at.0, at.1).await;
            tile.links.asking.set(false);
            let now = tile.links.looked.get();
            if now == cell {
                tile.show_link(found);
            } else if now.is_some() {
                // The pointer has gone on in the meantime.
                tile.links.asking.set(true);
                tile.ask_for_link(tile.pointer_at());
            }
        });
    }

    /// The blocks have moved under a pointer that stands still, or say something else.
    pub(super) fn look_for_link_again(self: &Rc<Self>) {
        if self.links.held.get() {
            self.links.looked.set(None);
            let shown = self.links.shown.borrow().clone();
            if let Some(link) = shown
                && self.written_from(link.block, link.from, link.to) != link.text
            {
                self.show_link(None);
            }
            let mut state = gdk::ModifierType::CONTROL_MASK;
            state.set(
                gdk::ModifierType::SHIFT_MASK,
                self.on_program(self.pointer_at()).is_some(),
            );
            self.look_for_link(self.pointer_at(), state);
        }
    }

    /// The pointer has left, and the underline goes.
    pub(super) fn forget_link(&self) {
        self.links.held.set(false);
        self.links.looked.set(None);
        self.show_link(None);
    }

    fn show_link(&self, link: Option<Link>) {
        let place = link.as_ref().map(|link| (link.block, link.from, link.to));
        self.output.set_link(place);
        *self.links.shown.borrow_mut() = link;
        self.show_shape();
    }

    pub(super) fn shows_link(&self) -> bool {
        self.links.shown.borrow().is_some()
    }

    /// Open what is underlined.
    pub(super) fn open_shown(self: &Rc<Self>) {
        let leads = self
            .links
            .shown
            .borrow()
            .as_ref()
            .map(|link| link.leads.clone());
        if let Some(leads) = leads {
            self.open_link(&leads);
        }
    }

    /// A click with Ctrl came before anybody knew whether something is there.
    pub(super) fn open_at(self: &Rc<Self>, at: (f64, f64), state: gdk::ModifierType) {
        if !self.means_links(at, state) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Some(tile) = weak.upgrade()
                && let Some(link) = tile.link_at(at.0, at.1).await
            {
                tile.open_link(&link.leads);
            }
        });
    }

    /// Let the next command for a link mean this one.
    pub fn mean_link(&self, leads: &Leads) {
        *self.links.meant.borrow_mut() = Some(leads.clone());
    }

    /// Open or copy the link that is meant, or else the one under the pointer.
    pub fn act_on_link(self: &Rc<Self>, copies: bool) {
        let meant = self.links.meant.take();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(tile) = weak.upgrade() else {
                return;
            };
            let leads = match meant {
                None if tile.is_under_pointer() => {
                    let (x, y) = tile.pointer_at();
                    tile.link_at(x, y).await.map(|link| link.leads)
                }
                meant => meant,
            };
            match leads {
                None => tile.below.say("There is no link under the pointer."),
                Some(leads) if copies => tile.output.clipboard().set_text(&leads.written()),
                Some(leads) => tile.open_link(&leads),
            }
        });
    }

    /// Open it in the app for its kind.
    fn open_link(self: &Rc<Self>, leads: &Leads) {
        #[cfg(test)]
        self.shared.opened.borrow_mut().push(leads.clone());
        if cfg!(test) {
            return; // nothing is opened on the person's desktop
        }
        let window = self.frame.root().and_downcast::<gtk::Window>();
        let weak = Rc::downgrade(self);
        let name = leads.written();
        let opened = move |result: Result<(), glib::Error>| {
            if let Err(error) = result
                && let Some(tile) = weak.upgrade()
            {
                crate::log!(
                    "terminal",
                    "tile {}: a link didn't open: {:?}",
                    tile.id,
                    error.domain()
                );
                tile.below.say(&format!("Nothing could open {name}."));
            }
        };
        let nobody = None::<&gio::Cancellable>;
        match leads {
            Leads::Address(address) => {
                gtk::UriLauncher::new(address).launch(window.as_ref(), nobody, opened);
            }
            Leads::File {
                path,
                line: Some(line),
                column,
            } if let Some(editor) = editor_for(path) => {
                // It takes a name with `:12:5` behind it.
                let mut place = path.clone().into_os_string();
                place.push(format!(":{line}"));
                if let Some(column) = column {
                    place.push(format!(":{column}"));
                }
                let context = self.frame.display().app_launch_context();
                opened(editor.launch(&[gio::File::for_path(place)], Some(&context)));
            }
            Leads::File { path, .. } | Leads::Folder(path) => {
                let file = gio::File::for_path(path);
                gtk::FileLauncher::new(Some(&file)).launch(window.as_ref(), nobody, opened);
            }
        }
    }

    /// What is to be said about a point where the pointer rests: the address there,
    /// which can be another than the text says. None if there is none.
    pub(super) fn tip_at(&self, x: f64, y: f64) -> Option<String> {
        let (_, all, _) = self.candidates(x, y)?;
        let What::Address(address) = &all.first()?.what else {
            return None;
        };
        let keys = if self.on_program((x, y)).is_some() {
            "Ctrl+Shift+click"
        } else {
            "Ctrl+click"
        };
        Some(format!("{keys} opens\n{address}"))
    }
}

/// Gimbal Text, if it's the app for this file: it can go to a line.
fn editor_for(path: &Path) -> Option<gio::AppInfo> {
    let (kind, is_guess) = gio::content_type_guess(Some(path), None::<&[u8]>);
    // Whatever has a line number is a text.
    let kind = if is_guess { "text/plain".into() } else { kind };
    let app = gio::AppInfo::default_for_type(&kind, false)?;
    app.id().is_some_and(|id| id == EDITOR).then_some(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_that_is_there_counts() {
        let folder =
            std::env::temp_dir().join(format!("gimbal-terminal-links-{}", std::process::id()));
        let sub = folder.join("sub");
        std::fs::create_dir_all(&sub).expect("folders");
        std::fs::create_dir(folder.join("src")).expect("a folder");
        std::fs::write(folder.join("src/a.rs"), "").expect("a file");
        let first = |line: &str, at: usize| {
            let all = links::files(line, at).into_iter().map(|found| Candidate {
                from: At::default(),
                to: At::default(),
                what: found.what,
            });
            let found = first_there(all.collect(), &sub, Path::new("/nowhere"));
            found.map(|(.., leads)| leads)
        };
        let file = |line, column| Leads::File {
            path: folder.join("src/a.rs"),
            line,
            column,
        };
        assert_eq!(
            first("src/a.rs:3:7: error", 2),
            Some(file(Some(3), Some(7)))
        );
        assert_eq!(first("b/src/a.rs", 2), Some(file(None, None)));
        assert_eq!(first("src/b.rs", 2), None);
        assert_eq!(
            first("a.rs", 2),
            None,
            "a bare name is only looked for here"
        );
        assert_eq!(first("../src", 3), Some(Leads::Folder(folder.join("src"))));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
