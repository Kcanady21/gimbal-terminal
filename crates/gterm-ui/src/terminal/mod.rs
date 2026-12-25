// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/mod.rs
//! A terminal: a command box, and under it one block for each command.
//!
//! The box is a real editor. What it runs goes to bash as one paste, and each
//! command's output is a block of its own (`gterm_engine`). While a program runs it
//! has the keyboard; while bash waits, the box has it.

mod blanks;
mod boxes;
mod choices;
mod command_box;
mod completion;
mod editor;
mod finder;
pub mod found;
mod input;
pub mod links;
mod news;
mod output;
mod pointer;
mod restart;
mod stack;
#[cfg(test)]
pub mod tests;
mod text;
mod tools;
mod typing;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use sourceview5::prelude::*;

use gterm_core::config::{Config, ON};
use gterm_core::history::{Earlier, History, Walk};
use gterm_core::lists::{Ended, Lists};
use gterm_core::news::Mark;
use gterm_core::snippets::{self, Snippet};
use gterm_core::tabs::OpenTab;
use gterm_engine::blocks::{Event, Kind};
use gterm_engine::keys::{Action, Keys};
use gterm_engine::pty::FromShell;
use gterm_engine::session::{Options, Session};
use gterm_engine::vt::Call;

use crate::help::Help;
use crate::look::Look;
use command_box::{BOX_LINES, Below};
use completion::Completion;
use editor::Editor;
use finder::Finder;
use input::Stroke;
use links::Links;
use output::Output;
pub use output::blocks::What;
use pointer::Pointer;
use restart::Restart;
use tools::Tools;
pub use tools::short;
use typing::Explanation;

/// What a terminal sends for Ctrl+C. The program that gets it ends, or does
/// what it likes.
const CONTROL_C: u8 = 0x03;

/// How long bash may take to start a command. It needs less than a millisecond.
const STARTING: Duration = Duration::from_millis(20);

/// How long a command runs before it gets the keyboard. Most are over by then,
/// so the focus stays put, and what is typed next goes into the box.
const KEYBOARD_AFTER: Duration = Duration::from_millis(100);

/// The longest the shell's output is taken in before the window gets a turn.
const SLICE: Duration = Duration::from_millis(4);

/// How long the frame after a key press waits for the program's answer.
///
/// GTK starts a frame after every key press, whether or not there is something
/// to draw, and spaces the next one a whole refresh later
/// (gtk-4.22.4/gdk/gdksurface.c:2267, gdkframeclockidle.c:689). Vim answers in
/// 0.3 ms, just too late for the first, and would show 7 to 17 ms later.
const ANSWER: Duration = Duration::from_millis(2);

/// How long bash may take to its first prompt. After that it counts as a
/// program of its own: another shell, or a start-up file that asks something.
const FIRST_PROMPT: Duration = Duration::from_secs(5);

/// Columns and rows a shell should start with. The first layout of a new pane
/// can be a few cells, and what a start-up file prints would be squeezed into
/// that.
const ROOM: (u16, u16) = (20, 4);

/// How long to wait for that much room. The pane may really be that small.
const ROOM_AFTER: Duration = Duration::from_millis(100);

/// A program that prints less than this in a second leaves time to make smaller
/// what it printed before.
const QUIET: u64 = 4096;

/// What the window has to know about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// It has a new title or tooltip.
    Titled,
    /// The person clicked into the tile.
    Focused,
    /// The person asked for a menu, at this point of the output.
    Menu(i32, i32),
    /// A button in the tile stands for this command.
    Command(&'static str),
    /// More commands wait in it.
    Waits,
    /// What was sent at once is over.
    Ended,
    /// The program that runs asks for the person.
    Called,
    /// The shell has ended, and there is nothing to keep the tile for.
    Over,
}

type OnNotice = Box<dyn Fn(Notice)>;

/// What all terminals go by.
pub struct Shared {
    pub look: Rc<Look>,
    pub history: Rc<RefCell<History>>,
    /// In a list of commands, one that fails keeps the rest from running.
    pub stop_if_one_fails: Cell<bool>,
    /// The newest block is at the top of the list.
    pub newest_on_top: Cell<bool>,
    /// Show the rest of a command from the history, and say what it does.
    pub suggests: Cell<bool>,
    pub explains: Cell<bool>,
    pub help: Help,
    pub snippets: RefCell<Vec<Snippet>>,
    /// None keeps them in memory only.
    snippets_file: Option<PathBuf>,
    /// Those who show the snippets, until they say that they don't any more.
    on_snippets: RefCell<Vec<Box<dyn Fn() -> bool>>>,
    /// What a test would have opened.
    #[cfg(test)]
    pub opened: RefCell<Vec<links::Leads>>,
}

impl Shared {
    pub fn new(
        look: Rc<Look>,
        history: History,
        help: Help,
        snippets_file: Option<PathBuf>,
        config: &Config,
    ) -> Rc<Self> {
        let shared = Rc::new(Self {
            look,
            history: Rc::new(RefCell::new(history)),
            stop_if_one_fails: Cell::default(),
            newest_on_top: Cell::default(),
            suggests: Cell::default(),
            explains: Cell::default(),
            help,
            snippets: RefCell::default(),
            snippets_file,
            on_snippets: RefCell::default(),
            #[cfg(test)]
            opened: RefCell::default(),
        });
        shared.read_snippets();
        shared.take(config);
        shared
    }

    /// Go by these settings from now on. The terminals hear of it from
    /// [`TerminalTile::settings_changed`].
    pub fn take(&self, config: &Config) {
        self.stop_if_one_fails.set(config.stops_if_one_fails());
        self.newest_on_top.set(config.newest_on_top());
        self.suggests.set(config.suggestions == ON);
        self.explains.set(config.explanations == ON);
    }

    /// Read the snippets, which can have been changed by hand. If they can't be
    /// read, this says why, and the ones that are there stay.
    pub fn read_snippets(&self) -> Option<String> {
        let file = self.snippets_file.as_ref()?;
        match snippets::load(file) {
            Ok(all) => {
                *self.snippets.borrow_mut() = all;
                None
            }
            Err(error) => {
                // The whole error shows the line that is wrong, and that's a command.
                crate::log!("snippets", "cannot read them: {}", error.kind());
                Some(error.to_string())
            }
        }
    }

    /// Add a snippet, or put it in place of an old one.
    pub fn save_snippet(&self, old: Option<&Snippet>, new: &Snippet) -> io::Result<()> {
        if let Some(file) = &self.snippets_file {
            snippets::save(file, old, new)?;
            self.read_snippets();
        } else {
            let mut all = self.snippets.borrow_mut();
            match all.iter_mut().find(|it| Some(&**it) == old) {
                Some(it) => new.clone_into(it),
                None => all.push(new.clone()),
            }
        }
        self.snippets_changed();
        Ok(())
    }

    pub fn delete_snippet(&self, snippet: &Snippet) -> io::Result<()> {
        if let Some(file) = &self.snippets_file {
            snippets::remove(file, snippet)?;
            self.read_snippets();
        } else {
            self.snippets.borrow_mut().retain(|it| it != snippet);
        }
        self.snippets_changed();
        Ok(())
    }

    /// Hear when the snippets have changed, as long as this gives true.
    pub fn connect_snippets(&self, changed: impl Fn() -> bool + 'static) {
        self.on_snippets.borrow_mut().push(Box::new(changed));
    }

    fn snippets_changed(&self) {
        let all = self.on_snippets.take();
        let mut still: Vec<_> = all.into_iter().filter(|changed| changed()).collect();
        self.on_snippets.borrow_mut().append(&mut still);
    }
}

/// What runs in a terminal from the start.
#[derive(Clone, Default)]
pub struct Start {
    /// Its folder, and what hadn't ended there when the app did.
    pub tab: OpenTab,
    /// None for a shell.
    pub program: Option<Program>,
}

impl Start {
    pub fn shell(folder: &Path) -> Self {
        let tab = OpenTab {
            folder: folder.to_path_buf(),
            ..OpenTab::default()
        };
        Self { tab, program: None }
    }
}

/// `gimbal-terminal -e`: a program in place of a shell.
#[derive(Clone)]
pub struct Program {
    pub arguments: Vec<OsString>,
    /// Its exit code, once it has one.
    pub exit: Rc<Cell<Option<i32>>>,
}

/// What a shell says for a program that isn't there, and for one it may not
/// run.
const NOT_FOUND: i32 = 127;
const NOT_RUN: i32 = 126;

pub struct TerminalTile {
    id: u64,
    /// All of it, cut off where a pane is lower than what is in it.
    frame: gtk::Overlay,
    root: gtk::Box,
    /// The command box with its prompt sign. Hidden for a full-screen program.
    command: gtk::Box,
    command_scroller: gtk::ScrolledWindow,
    view: Editor,
    below: Below,
    completion: Completion,
    explanation: Explanation,
    finder: Finder,
    /// The app is writing in the box, not the person.
    filling: Cell<bool>,
    /// The text and the cursor the last time either changed.
    typed_at: Cell<(u64, i32)>,
    changes: Cell<u64>,
    /// Whether these are folders, for as long as one command is written.
    folders: RefCell<HashMap<PathBuf, bool>>,
    output: Output,
    /// The output with the buttons for a block over it.
    over: gtk::Overlay,
    tools: Tools,
    /// The block a button or a menu is about, while its command runs.
    acting_on: Cell<Option<u64>>,
    pointer: Pointer,
    links: Links,
    /// Counts the places that were to be shown, so that only the last one is.
    showing: Cell<u64>,
    /// The blocks that were folded, and are open to show something in them.
    opened_for: RefCell<Vec<u64>>,
    shared: Rc<Shared>,
    look: Rc<Look>,
    start: Start,
    restart: Restart,
    /// The texts that were run in this terminal.
    own_commands: RefCell<Vec<Arc<str>>>,
    /// The texts that haven't ended yet, each with the number of its list.
    texts: RefCell<Vec<(u64, Earlier)>>,
    /// For how many more frames the box is watched after a change.
    box_frames: Cell<u32>,
    /// Going back through them, until a command runs.
    walk: RefCell<Option<Walk>>,
    session: RefCell<Option<Rc<RefCell<Session>>>>,
    from_shell: RefCell<Option<async_channel::Receiver<FromShell>>>,
    environment: Environment,
    /// Commands to run when bash is ready for them.
    lists: RefCell<Lists>,
    /// How the last one ended, until bash is back at its prompt.
    ended: Cell<Option<Ended>>,
    /// Since when the commands run that were sent at once, and how many have so far.
    run: Cell<Option<(Instant, usize)>>,
    /// Those that are over, until the window has heard of it.
    over_now: RefCell<Option<news::Over>>,
    /// What the running program asked for last, and whether it was heard just now.
    call: RefCell<Option<Call>>,
    heard_call: Cell<bool>,
    /// What happened since somebody last looked.
    news: Cell<Option<Mark>>,
    /// Ctrl+C was the last key it got.
    stopped: Cell<bool>,
    /// Keys that came between two commands of a list, and whether each was
    /// pressed. The next command gets them.
    early: RefCell<Vec<(gdk::KeyEvent, bool)>>,
    /// The keyboard has gone from the box to a program since Enter was last
    /// pressed there. If it's in the box again, the person has put it there.
    given_away: Cell<bool>,
    /// What it is called, and the longer story in the tooltip.
    names: RefCell<(String, String)>,
    full_screen: Cell<bool>,
    keys: RefCell<Keys>,
    /// Keys held down: a second press without a release is a repeat.
    held: RefCell<HashSet<u32>>,
    im: gtk::IMMulticontext,
    /// What the input method made of the key press it is looking at.
    im_text: RefCell<Option<String>>,
    in_key_press: Cell<bool>,
    /// Bytes the shell has sent since the last block ended, for the log.
    heard: Cell<u64>,
    /// How many of them there were a second ago, and when the running program's
    /// output was last made smaller.
    heard_before: Cell<u64>,
    heard_small: Cell<u64>,
    /// Ticks once a second while a command runs, for its running time.
    clock: RefCell<Option<glib::SourceId>>,
    opened: Instant,
    /// Nothing could be started. Don't try again at every new size.
    failed: Cell<bool>,
    /// A program ended badly, and what it said is still there to read. Enter
    /// closes the tile.
    waits_for_enter: Cell<bool>,
    /// A timer is set to start the shell in whatever room there is.
    wants_room: Cell<bool>,
    /// The shell has got as far as taking input, so its end closes the tile.
    was_usable: Cell<bool>,
    /// A timer is set to look at what waits again.
    looking_again: Cell<bool>,
    on_notice: RefCell<Option<OnNotice>>,
}

impl TerminalTile {
    /// A tile whose shell or program starts once the tile has a size.
    pub fn new(id: u64, start: Start, shared: &Rc<Shared>) -> Rc<Self> {
        let look = shared.look.clone();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("gl-terminal");
        root.set_hexpand(true);
        root.set_vexpand(true);

        let view = Editor::new();
        view.add_css_class("gl-editor");
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_hexpand(true);
        view.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Label("Command")]);
        let buffer = view
            .buffer()
            .downcast::<sourceview5::Buffer>()
            .expect("a source view has a source buffer");
        buffer.set_language(
            sourceview5::LanguageManager::default()
                .language("sh")
                .as_ref(),
        );
        buffer.set_highlight_matching_brackets(true);

        let command_scroller = gtk::ScrolledWindow::new();
        command_scroller.add_css_class("gl-editor-scroll");
        // A scrollbar would make one line as tall as three.
        command_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
        command_scroller.set_propagate_natural_height(true);
        command_scroller.set_child(Some(&view));

        let prompt = gtk::Label::new(Some("❯"));
        prompt.add_css_class("gl-terminal-prompt");
        prompt.set_valign(gtk::Align::Start);
        prompt.set_accessible_role(gtk::AccessibleRole::Presentation);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.append(&prompt);
        let explanation = Explanation::new();
        let typing = gtk::Overlay::new();
        typing.set_child(Some(&command_scroller));
        typing.add_overlay(&explanation.label);
        line.append(&typing);
        let below = Below::new();
        let command = gtk::Box::new(gtk::Orientation::Vertical, 0);
        command.add_css_class("gl-terminal-command");
        command.append(&line);
        command.append(&below.row);
        root.append(&command);

        let output = Output::new(look.terminal_inks(), look.scale());
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-terminal-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&output));
        let tools = Tools::new();
        let over = gtk::Overlay::new();
        over.set_child(Some(&scroller));
        over.add_overlay(&tools.frame);
        root.append(&over);

        // Without this, a low pane would be as tall as the box and the least of
        // the output, and stand over its neighbour.
        let frame = gtk::Overlay::new();
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        frame.add_overlay(&root);
        let (completion, finder) = (Completion::new(), Finder::new());
        frame.add_overlay(&completion.frame);
        frame.add_overlay(&finder.panel);
        frame.set_hexpand(true);
        frame.set_vexpand(true);

        // There is nothing to type a command for.
        let only_program = start.program.is_some();
        command.set_visible(!only_program);
        output.set_focusable(only_program);

        let folder = &start.tab.folder;
        let names = start.program.as_ref().map_or_else(
            || (title_for(folder), folder.display().to_string()),
            |program| {
                let name = Path::new(&program.arguments[0]);
                let name = name.file_name().unwrap_or(name.as_os_str());
                (name.to_string_lossy().into(), folder.display().to_string())
            },
        );
        let environment = environment(folder);
        let tile = Rc::new(Self {
            id,
            frame,
            root,
            command,
            command_scroller,
            view,
            below,
            completion,
            explanation,
            finder,
            filling: Cell::default(),
            typed_at: Cell::default(),
            folders: RefCell::default(),
            changes: Cell::default(),
            output,
            over,
            tools,
            acting_on: Cell::default(),
            pointer: Pointer::default(),
            links: Links::default(),
            showing: Cell::default(),
            opened_for: RefCell::default(),
            shared: shared.clone(),
            look,
            start,
            restart: Restart::default(),
            own_commands: RefCell::default(),
            texts: RefCell::default(),
            box_frames: Cell::default(),
            walk: RefCell::default(),
            session: RefCell::default(),
            from_shell: RefCell::default(),
            environment,
            lists: RefCell::default(),
            ended: Cell::default(),
            run: Cell::default(),
            over_now: RefCell::default(),
            call: RefCell::default(),
            heard_call: Cell::default(),
            news: Cell::default(),
            stopped: Cell::default(),
            early: RefCell::default(),
            given_away: Cell::default(),
            names: RefCell::new(names),
            full_screen: Cell::default(),
            keys: RefCell::default(),
            held: RefCell::default(),
            im: gtk::IMMulticontext::new(),
            im_text: RefCell::default(),
            in_key_press: Cell::default(),
            heard: Cell::default(),
            heard_before: Cell::default(),
            heard_small: Cell::default(),
            clock: RefCell::default(),
            opened: Instant::now(),
            failed: Cell::default(),
            waits_for_enter: Cell::default(),
            wants_room: Cell::default(),
            was_usable: Cell::default(),
            looking_again: Cell::default(),
            on_notice: RefCell::default(),
        });
        tile.restyle();
        tile.wire();
        tile
    }

    /// Hear about changes the window has to act on.
    pub fn connect_notice(&self, on_notice: impl Fn(Notice) + 'static) {
        *self.on_notice.borrow_mut() = Some(Box::new(on_notice));
    }

    fn notify(&self, notice: Notice) {
        if let Some(on_notice) = self.on_notice.borrow().as_ref() {
            on_notice(notice);
        }
    }

    fn wire(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.output.connect_sized(move || {
            if let Some(tile) = weak.upgrade() {
                tile.sized();
            }
        });

        let weak = Rc::downgrade(self);
        self.output.connect_key_frame(move |pressed| {
            if let Some(tile) = weak.upgrade() {
                tile.wait_for_answer(pressed + ANSWER);
            }
        });

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            match weak.upgrade() {
                Some(tile) if enter && tile.waits_for_enter.get() => {
                    tile.notify(Notice::Over);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.output.add_controller(keys);

        self.wire_pointer();
        self.wire_tools();
        self.wire_blanks();
        self.wire_completion();
        self.wire_finder();
        self.wire_clicks_beside();
        self.wire_box();

        for widget in [
            self.view.upcast_ref::<gtk::Widget>(),
            self.output.upcast_ref(),
        ] {
            let focus = gtk::EventControllerFocus::new();
            let weak = Rc::downgrade(self);
            focus.connect_enter(move |_| {
                if let Some(tile) = weak.upgrade() {
                    tile.notify(Notice::Focused);
                }
            });
            widget.add_controller(focus);
        }

        self.im.set_client_widget(Some(&self.output));
        // Holding `e` in Vim is a motion. Gimbal OS's popup for accents, and
        // on-screen keyboards, leave a field alone that says it is this.
        self.im.set_input_purpose(gtk::InputPurpose::Terminal);
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(self);
        focus.connect_enter(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.im.focus_in();
                tile.output.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        focus.connect_leave(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.im.focus_out();
                tile.held.borrow_mut().clear();
                tile.output.set_preedit("");
            }
        });
        self.output.add_controller(focus);
        let weak = Rc::downgrade(self);
        self.im.connect_commit(move |_, text| {
            if let Some(tile) = weak.upgrade() {
                tile.im_committed(text);
            }
        });
        let weak = Rc::downgrade(self);
        self.im.connect_preedit_changed(move |im| {
            if let Some(tile) = weak.upgrade() {
                tile.output.set_preedit(&im.preedit_string().0);
            }
        });
    }

    // ----- what the window asks -------------------------------------------

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn widget(&self) -> gtk::Widget {
        self.frame.clone().upcast()
    }

    /// Where its menu hangs.
    pub fn output_widget(&self) -> gtk::Widget {
        self.output.clone().upcast()
    }

    /// Whether there is something to copy.
    pub fn has_selection(&self) -> bool {
        self.output.has_selection()
            || self.output.marked().is_some()
            || self.view.buffer().has_selection()
    }

    /// What is selected in the output.
    pub fn selected_text(&self) -> Option<String> {
        self.output.selected_text()
    }

    /// The folder it is in, or the command that runs.
    pub fn title(&self) -> String {
        self.names.borrow().0.clone()
    }

    pub fn tooltip(&self) -> String {
        self.names.borrow().1.clone()
    }

    /// The folder the shell is in, for a new terminal beside this one.
    pub fn current_folder(&self) -> PathBuf {
        self.session()
            .map(|session| session.borrow().folder().to_path_buf())
            .unwrap_or_else(|| self.start.tab.folder.clone())
    }

    /// What is running, if anything is.
    pub fn running_command(&self) -> Option<String> {
        self.is_busy()
            .then(|| self.command_line().unwrap_or("a program".to_string()))
    }

    /// The first line of what runs, if bash told us, or of what comes next.
    fn command_line(&self) -> Option<String> {
        let session = self.session()?;
        let session = session.borrow();
        let lists = self.lists.borrow();
        let command = match session.running() {
            Some(block) => &block.command,
            None => lists.now()?,
        };
        let first = command.lines().next()?.trim();
        (!first.is_empty()).then(|| first.to_string())
    }

    /// Whether what is typed now goes into this terminal.
    pub fn has_keyboard(&self) -> bool {
        self.view.is_focus() || self.output.is_focus() || self.finder_has_focus()
    }

    /// Put the keyboard where it is of use.
    pub fn focus(&self) {
        if self.finder.is_open() {
            self.finder.entry.grab_focus();
        } else if self.wants_keys() || self.start.program.is_some() {
            self.output.grab_focus();
        } else {
            self.view.grab_focus();
        }
    }

    /// The theme, the reading colours or the zoom changed.
    pub fn restyle(&self) {
        let inks = self.look.terminal_inks();
        if let Some(session) = self.session() {
            session.borrow_mut().set_colors(inks.colors());
        }
        self.output.set_inks(inks);
        if let Ok(buffer) = self.view.buffer().downcast::<sourceview5::Buffer>() {
            buffer.set_style_scheme(self.look.style_scheme().as_ref());
        }
        self.restyle_blanks();
        let reading = self.look.reading().css_class();
        for widget in [
            self.root.upcast_ref::<gtk::Widget>(),
            self.view.upcast_ref(),
            self.command_scroller.upcast_ref(),
        ] {
            for class in ["gl-reading-gray", "gl-reading-paper"] {
                widget.remove_css_class(class);
            }
            if let Some(class) = reading {
                widget.add_css_class(class);
            }
        }
    }

    pub fn set_scale(&self, scale: f64) {
        self.output.set_scale(scale);
    }

    /// One of the settings all terminals go by has changed.
    pub fn settings_changed(self: &Rc<Self>) {
        let stop = self.shared.stop_if_one_fails.get();
        self.below.stop.set_active(stop);
        self.output
            .set_newest_on_top(self.shared.newest_on_top.get());
        self.typed_at.take();
        self.typing_changed();
    }

    /// It's there for one program, and has no shell.
    pub fn is_one_program(&self) -> bool {
        self.start.program.is_some()
    }

    /// A program has all of the tile.
    pub fn is_full_screen(&self) -> bool {
        self.full_screen.get()
    }

    fn session(&self) -> Option<Rc<RefCell<Session>>> {
        self.session.borrow().clone()
    }

    /// A program is running, so it has the keyboard.
    fn wants_keys(&self) -> bool {
        self.session()
            .is_some_and(|session| session.borrow().running().is_some())
    }

    /// A program is running, or a list of commands hasn't come to its end.
    fn is_busy(&self) -> bool {
        self.wants_keys() || self.lists.borrow().now().is_some()
    }

    /// Whether a key pressed now belongs to a program in this tile.
    pub fn takes_keys(&self) -> bool {
        self.output.is_focus() && self.is_busy()
    }

    // ----- the shell ------------------------------------------------------

    /// The output has a new size: the first starts the shell.
    fn sized(self: &Rc<Self>) {
        // Whole lines, or the first one that shows is cut through.
        let line = self.view.line_yrange(&self.view.buffer().start_iter()).1;
        let lines = BOX_LINES * line.max(1);
        if self.command_scroller.max_content_height() != lines {
            self.command_scroller.set_max_content_height(lines);
            self.fit_box();
        }
        // This comes in the middle of a layout, which these would change.
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(tile) = weak.upgrade() {
                tile.follow_typing();
                tile.place_explanation();
                if tile.finder.is_open() {
                    tile.place_finder();
                }
            }
        });
        let Some(size) = self.output.terminal_size(self.full_screen.get()) else {
            return;
        };
        if let Some(session) = self.session() {
            session.borrow_mut().resize(size);
            return;
        }
        if self.failed.get() {
            return;
        }
        if (size.cols < ROOM.0 || size.rows < ROOM.1) && self.opened.elapsed() < ROOM_AFTER {
            if !self.wants_room.replace(true) {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(ROOM_AFTER, move || {
                    if let Some(tile) = weak.upgrade() {
                        tile.sized();
                    }
                });
            }
            return;
        }
        let Some(folder) = self.start_folder() else {
            return;
        };
        let program = self.start.program.as_ref();
        let options = Options {
            folder: folder.clone(),
            program: program.map(|program| program.arguments.clone()),
            size,
            colors: self.look.terminal_inks().colors(),
            environment: self.environment.clone(),
        };
        match Session::start(options) {
            Ok((session, from_shell)) => {
                crate::log!(
                    "terminal",
                    "tile {} started a {} (session {}) at {}x{} in {}",
                    self.id,
                    if program.is_some() {
                        "program"
                    } else {
                        "shell"
                    },
                    session.shell(),
                    size.cols,
                    size.rows,
                    folder.display()
                );
                let running = session.running().map(|block| block.id);
                let session = Rc::new(RefCell::new(session));
                *self.session.borrow_mut() = Some(session.clone());
                self.output.set_session(session);
                self.listen(from_shell);
                if let Some(id) = running {
                    self.was_usable.set(true);
                    self.started(id);
                    return;
                }
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(FIRST_PROMPT, move || {
                    if let Some(tile) = weak.upgrade() {
                        tile.stop_waiting_for_prompt();
                    }
                });
            }
            Err(error) => {
                crate::log!("terminal", "tile {} cannot start: {error}", self.id);
                self.failed.set(true);
                if let Some(program) = program {
                    let (code, reason) = why_not(&program.arguments[0], &error);
                    program.exit.set(Some(code));
                    eprintln!("{reason}");
                    self.stay_until_enter(&reason);
                    return;
                }
                self.command.set_sensitive(false);
                let buffer = self.view.buffer();
                buffer.set_text(&format!("The terminal could not start: {error}"));
            }
        }
    }

    /// Leave everything there to be read, with this above it.
    fn stay_until_enter(&self, reason: &str) {
        let note = gtk::Label::new(Some(&format!("{reason} Press Enter to close.")));
        note.add_css_class("gl-terminal-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        self.waits_for_enter.set(true);
        // This can come in the middle of a layout, which it would change.
        let root = self.root.clone();
        glib::idle_add_local_once(move || root.prepend(&note));
    }

    fn stop_waiting_for_prompt(self: &Rc<Self>) {
        let started = self
            .session()
            .and_then(|session| session.borrow_mut().stop_waiting_for_prompt());
        if let Some(Event::Started(id)) = started {
            crate::log!("terminal", "tile {}: no prompt came", self.id);
            self.was_usable.set(true);
            self.started(id);
            self.output.arrange();
        }
    }

    /// Hold the frame that follows a key press until the program has answered,
    /// or until `end`.
    fn wait_for_answer(self: &Rc<Self>, end: Instant) {
        let Some(from_shell) = self.from_shell.borrow().clone() else {
            return;
        };
        while Instant::now() < end {
            if let Ok(message) = from_shell.try_recv() {
                self.hear(message);
                self.output.arrange();
                return;
            }
            std::thread::sleep(Duration::from_micros(50));
        }
    }

    /// Take in what the shell sends, a little at a time.
    fn listen(self: &Rc<Self>, from_shell: async_channel::Receiver<FromShell>) {
        *self.from_shell.borrow_mut() = Some(from_shell.clone());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(mut message) = from_shell.recv().await {
                let Some(tile) = weak.upgrade() else {
                    return;
                };
                let end = Instant::now() + SLICE;
                loop {
                    tile.hear(message);
                    if Instant::now() >= end {
                        break;
                    }
                    match from_shell.try_recv() {
                        Ok(next) => message = next,
                        Err(_) => break,
                    }
                }
                tile.output.arrange();
                drop(tile);
                if !from_shell.is_empty() {
                    // A flood: keys and drawing go first.
                    glib::timeout_future_with_priority(
                        glib::Priority::DEFAULT_IDLE,
                        Duration::ZERO,
                    )
                    .await;
                }
            }
        });
    }

    fn hear(self: &Rc<Self>, message: FromShell) {
        let Some(session) = self.session() else {
            return;
        };
        if let FromShell::Output(data) = &message {
            self.heard.set(self.heard.get() + data.len() as u64);
            self.output.note_output();
        }
        let events = session.borrow_mut().hear(message);
        for event in events {
            match event {
                Event::Started(id) => self.started(id),
                Event::Finished(id) => self.finished(id),
                Event::Ready => {
                    if !self.was_usable.replace(true) {
                        crate::log!(
                            "terminal",
                            "tile {} was ready {} ms after it opened",
                            self.id,
                            self.opened.elapsed().as_millis()
                        );
                    }
                    // Something that came with it can have sent the next one.
                    if session.borrow().is_waiting() {
                        self.prompt_shows();
                    }
                }
                Event::Called(call) => self.called(call),
                Event::TypedAhead(text) => {
                    self.view.buffer().insert_at_cursor(&text);
                    self.run_next();
                }
                Event::Over(exit) => {
                    crate::log!("terminal", "tile {}: the shell ended ({exit:?})", self.id);
                    self.stop_clock();
                    self.lists.take();
                    self.command.set_sensitive(false);
                    if let Some(program) = &self.start.program {
                        program.exit.set(exit);
                        if exit != Some(0) {
                            self.stay_until_enter("It ended with an error.");
                            continue;
                        }
                    }
                    // One that never got that far has something to say.
                    if self.was_usable.get() {
                        self.notify(Notice::Over);
                    }
                }
            }
        }
        let full_screen = session.borrow().is_full_screen();
        if self.full_screen.replace(full_screen) != full_screen {
            self.output.deselect();
            self.completion.close();
            self.close_finder();
            self.fill_with_program(full_screen);
            self.tools_for(None);
        }
    }

    fn started(self: &Rc<Self>, id: u64) {
        self.stopped.set(false);
        self.output.set_focusable(true);
        self.output.take_frames();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(KEYBOARD_AFTER, move || {
            if let Some(tile) = weak.upgrade() {
                let still = tile.session().is_some_and(|session| {
                    session
                        .borrow()
                        .running()
                        .is_some_and(|block| block.id == id)
                });
                if still {
                    // One that is over by now would only make its name flicker.
                    tile.rename();
                    if tile.view.is_focus() && !tile.given_away.replace(true) {
                        tile.output.grab_focus();
                    }
                }
            }
        });
        if self.clock.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let clock = glib::timeout_add_seconds_local(1, move || {
                if let Some(tile) = weak.upgrade() {
                    tile.a_second_passed();
                }
                glib::ControlFlow::Continue
            });
            *self.clock.borrow_mut() = Some(clock);
        }
        for (event, pressed) in self.early.take() {
            self.key_event(&event, pressed);
        }
    }

    /// While a program runs: show its new running time, and see whether what it
    /// has printed can be made smaller. That can be 155 MB, for days.
    fn a_second_passed(&self) {
        self.output.queue_draw();
        let heard = self.heard.get();
        let lately = heard.saturating_sub(self.heard_before.replace(heard));
        if lately < QUIET && self.heard_small.replace(heard) != heard {
            let running = self
                .session()
                .and_then(|session| session.borrow().running().map(|block| block.id));
            if let Some(id) = running {
                self.output.compress_later(id);
            }
        }
    }

    fn finished(self: &Rc<Self>, id: u64) {
        self.log_block(id);
        self.note_ending(id);
        self.output.compress_later(id);
        if self.wants_keys() {
            return;
        }
        self.stop_clock();
        self.output.set_preedit("");
        // Between two commands of a list the keyboard stays: the next one can
        // ask for a password.
        if self.lists.borrow().waiting() == 0 {
            self.keyboard_to_box();
        }
        self.look_again();
    }

    /// Nothing runs, so typing is for the box.
    fn keyboard_to_box(&self) {
        if self.wants_keys() || self.start.program.is_some() {
            return;
        }
        self.early.take();
        self.given_away.set(false);
        if self.output.is_focus() {
            self.view.grab_focus();
        }
        // With nothing to type into, keys pressed there would be lost.
        self.output.set_focusable(false);
    }

    /// How the command that was sent has ended.
    fn note_ending(&self, id: u64) {
        let ended = self.session().and_then(|session| {
            let session = session.borrow();
            let block = session.blocks().iter().rev().find(|it| it.id == id)?;
            match block.kind {
                Kind::Note => None, // something in the background printed
                Kind::Refused => Some(Ended::Badly),
                Kind::Command => Some(Ended::with(block.exit)),
            }
        });
        if ended.is_some() {
            // A program can catch Ctrl+C and end as if nothing was. Bash can miss
            // one that comes just as it starts a program.
            let stopped = self.stopped.get().then_some(Ended::Stopped);
            self.ended.set(stopped.or(ended));
        }
    }

    /// How it went, and how the window kept up. Never the command itself: it
    /// can have a password in it.
    fn log_block(&self, id: u64) {
        let Some(session) = self.session() else {
            return;
        };
        let session = session.borrow();
        let Some(block) = session.blocks().iter().rev().find(|block| block.id == id) else {
            return;
        };
        let frames = self.output.take_frames();
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        crate::log!(
            "terminal",
            "tile {} block {id}: exit {:?} after {:.0} ms; {} bytes; {} frames, {:.1} ms each, \
             the longest {:.1} ms, at most {:.1} ms apart",
            self.id,
            block.exit,
            ms(block.elapsed(Instant::now())),
            self.heard.take(),
            frames.count,
            ms(frames.total) / f64::from(frames.count.max(1)),
            ms(frames.longest),
            ms(frames.longest_gap)
        );
    }

    fn stop_clock(&self) {
        if let Some(clock) = self.clock.borrow_mut().take() {
            clock.remove();
        }
    }

    /// Give the whole tile to a full-screen program, or take it back. The new
    /// size reaches the program with the next layout.
    fn fill_with_program(&self, full_screen: bool) {
        let had_focus = self.view.is_focus();
        self.command
            .set_visible(!full_screen && self.start.program.is_none());
        if full_screen && had_focus {
            self.output.grab_focus();
        }
        crate::log!(
            "terminal",
            "tile {}: a full-screen program {}",
            self.id,
            if full_screen { "started" } else { "ended" }
        );
    }

    /// Name it after what it does now.
    fn rename(&self) {
        let folder = self.current_folder();
        let path = folder.display().to_string();
        let names = match self.command_line() {
            Some(command) => (command.clone(), format!("{command}\n{path}")),
            // A program that ended badly keeps its name.
            None if self.start.program.is_some() => return,
            None => (title_for(&folder), path),
        };
        if *self.names.borrow() != names {
            *self.names.borrow_mut() = names;
            self.notify(Notice::Titled);
        }
    }

    // ----- keys -----------------------------------------------------------

    /// A key for the running program. True if it was used.
    pub fn key_event(self: &Rc<Self>, event: &gdk::KeyEvent, pressed: bool) -> bool {
        if !self.wants_keys() {
            // Bash would take it for a part of the next command.
            if pressed && input::is_ctrl_c(event) {
                self.interrupt();
            } else {
                self.early.borrow_mut().push((event.clone(), pressed));
            }
            return true;
        }
        let keycode = event.keycode();
        let action = if !pressed {
            if !self.held.borrow_mut().remove(&keycode) {
                return false; // pressed before the program had the keyboard
            }
            Action::Release
        } else if self.held.borrow_mut().insert(keycode) {
            Action::Press
        } else {
            Action::Repeat
        };
        if pressed && !event.is_modifier() {
            // What the program shows next may have nothing to do with it.
            self.output.deselect();
        }
        let stroke = Stroke::of(event, action);
        if let Some(at) = self.output.cursor_at() {
            self.im.set_cursor_location(&at);
        }
        // The input method goes first. It types plain letters too, so what it
        // makes of this press is caught, and sent as this key.
        self.in_key_press.set(true);
        let taken = self.im.filter_keypress(event);
        self.in_key_press.set(false);
        let made = self.im_text.borrow_mut().take();
        match made {
            Some(text) if text == stroke.text() => self.stroke(&stroke, &text),
            Some(text) => self.type_text(&text),
            // In the middle of a character.
            None if taken => {}
            None => self.stroke(&stroke, &stroke.text()),
        }
        true
    }

    /// Send one key, as the program has asked for keys.
    fn stroke(&self, stroke: &Stroke, text: &str) {
        let Some(session) = self.session() else {
            return;
        };
        let mut session = session.borrow_mut();
        let Some(block) = session.running() else {
            return;
        };
        let bytes = self
            .keys
            .borrow_mut()
            .encode(&block.screen, &stroke.press(text));
        if bytes.is_empty() {
            return;
        }
        self.stopped.set(bytes == [CONTROL_C]);
        // What it types, for telling its echo from output later.
        let typed = match stroke.key {
            gdk::Key::Return | gdk::Key::KP_Enter => "\r",
            gdk::Key::BackSpace => "\u{7f}",
            _ if stroke
                .mods
                .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) =>
            {
                ""
            }
            _ => text,
        };
        session.type_keys(bytes, typed);
        drop(session);
        self.output.note_key();
        self.output.follow();
    }

    /// Ctrl+C, wherever the keyboard is: stop what runs, and the rest of its
    /// list with it.
    fn interrupt(self: &Rc<Self>) {
        if self.wants_keys() {
            let key = gdk::Key::c;
            let stroke = Stroke {
                action: Action::Press,
                keycode: 0,
                key,
                mods: gdk::ModifierType::CONTROL_MASK,
                consumed: gdk::ModifierType::empty(),
                unshifted: key.to_unicode(),
            };
            self.stroke(&stroke, &stroke.text());
        } else if self.lists.borrow().is_sent() && self.ended.get().is_none() {
            // Bash has the next one, and starts it in a moment.
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(STARTING, move || {
                if let Some(tile) = weak.upgrade().filter(|tile| tile.is_busy()) {
                    tile.interrupt();
                }
            });
        } else {
            self.stop_list();
        }
    }

    /// Send text that no single key stands for.
    fn type_text(&self, text: &str) {
        self.stopped.set(false);
        if let Some(session) = self.session() {
            session
                .borrow_mut()
                .type_keys(text.as_bytes().to_vec(), text);
            self.output.note_key();
            self.output.follow();
        }
    }

    fn im_committed(&self, text: &str) {
        if self.in_key_press.get() {
            self.im_text
                .borrow_mut()
                .get_or_insert_default()
                .push_str(text);
        } else if self.wants_keys() {
            self.type_text(text);
        }
    }

    /// Copy what is selected, in the output or in the box, or the marked block.
    pub fn copy(&self) {
        if let Some(text) = self.output.selected_text() {
            self.output.clipboard().set_text(&text);
            return;
        }
        if self.output.marked().is_some() {
            self.copy_block(What::Both);
            return;
        }
        let buffer = self.view.buffer();
        if buffer.has_selection() {
            buffer.copy_clipboard(&self.view.clipboard());
        }
    }

    /// Paste into the running program, or into the box.
    pub fn paste(self: &Rc<Self>) {
        self.paste_from(&self.output.clipboard());
    }

    fn paste_from(self: &Rc<Self>, clipboard: &gdk::Clipboard) {
        let clipboard = clipboard.clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(Some(text)) = clipboard.read_text_future().await else {
                return;
            };
            if let Some(tile) = weak.upgrade() {
                tile.take_paste(&text);
            }
        });
    }

    /// The program may have ended while the clipboard was read. Bash would then
    /// run what is pasted, so it goes into the box, where only Enter runs it.
    fn take_paste(&self, text: &str) {
        match self.session().filter(|_| self.wants_keys()) {
            Some(session) => session.borrow_mut().paste(text),
            None => self.view.buffer().insert_at_cursor(text),
        }
    }
}

/// What the window's tests ask.
#[cfg(test)]
impl TerminalTile {
    pub fn is_finding(&self) -> bool {
        self.finder.is_open()
    }

    pub fn is_ready(&self) -> bool {
        self.session()
            .is_some_and(|session| session.borrow().is_waiting())
    }

    /// Ctrl+C.
    pub fn stop(self: &Rc<Self>) {
        self.interrupt();
    }

    pub fn run(self: &Rc<Self>, command: &str) {
        self.view.buffer().set_text(command);
        self.run_box();
    }

    /// A point on a character: the left part of its cell.
    pub fn point_on(&self, block: usize, row: usize, column: usize) -> (f64, f64) {
        let sizes = self.output.sizes();
        let place = *self.output.stack().place(block).expect("a place");
        let scrolled = self.output.vadjustment().expect("one").value();
        (
            sizes.pad + (column as f64 + 0.25) * sizes.cell_width,
            place.rows_top + (row as f64 + 0.5) * sizes.cell_height - scrolled,
        )
    }

    /// The shell's process, which is also its session.
    pub fn shell(&self) -> Option<i32> {
        self.session().map(|session| session.borrow().shell())
    }

    pub fn size(&self) -> Option<gterm_engine::vt::Size> {
        self.session().map(|session| session.borrow().size())
    }
}

impl Drop for TerminalTile {
    fn drop(&mut self) {
        self.stop_clock();
        self.im.set_client_widget(None::<&gtk::Widget>);
        self.output.forget_session();
        crate::log!("terminal", "tile {} closed", self.id);
    }
}

/// Why a program could not be started, as an exit code and in words.
fn why_not(program: &std::ffi::OsStr, error: &io::Error) -> (i32, String) {
    let name = program.to_string_lossy();
    match error.kind() {
        io::ErrorKind::NotFound => (NOT_FOUND, format!("There is no program called “{name}”.")),
        io::ErrorKind::PermissionDenied => (
            NOT_RUN,
            format!("“{name}” isn't a program that can be run."),
        ),
        _ => (NOT_RUN, format!("“{name}” could not be started: {error}.")),
    }
}

/// A folder's last name, `~` for home.
fn title_for(folder: &Path) -> String {
    if folder == glib::home_dir() {
        "~".to_string()
    } else {
        folder
            .file_name()
            .map_or_else(|| "/".to_string(), |name| name.to_string_lossy().into())
    }
}

type Environment = Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>;

/// What to change for the shell: nothing.
#[cfg(not(test))]
fn environment(_folder: &Path) -> Environment {
    Vec::new()
}

/// A test's shell has the test's scratch folder for a home, or none at all. It
/// never reads the person's, or writes to it.
#[cfg(test)]
fn environment(folder: &Path) -> Environment {
    let home = if folder.starts_with(std::env::temp_dir()) {
        folder
    } else {
        Path::new("/nowhere")
    };
    vec![
        ("HOME".into(), Some(home.into())),
        ("HISTFILE".into(), Some("".into())),
        ("INPUTRC".into(), Some("/dev/null".into())),
        ("SHELL".into(), None),
    ]
}
