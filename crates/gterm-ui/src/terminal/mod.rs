// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/mod.rs
//! A terminal: a command box, and under it one block for each command.
//!
//! The box is a real editor. What it runs goes to bash as one paste, and each
//! command's output is a block of its own (`gterm_engine`). While a program runs it
//! has the keyboard; while bash waits, the box has it.

mod boxes;
mod input;
mod output;
mod stack;
#[cfg(test)]
pub mod tests;
mod text;

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, glib};
use sourceview5::prelude::*;

use gterm_engine::blocks::Event;
use gterm_engine::keys::{Action, Keys};
use gterm_engine::pty::FromShell;
use gterm_engine::session::{Options, Session};

use crate::look::Look;
use input::Stroke;
use output::Output;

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

/// Lines the command box grows to before it scrolls.
const BOX_LINES: i32 = 8;

/// Rows for one step of the wheel in a full-screen program.
const WHEEL_ROWS: usize = 3;

/// What the window has to know about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// It has a new title or tooltip.
    Titled,
    /// The person clicked into the tile.
    Focused,
    /// The shell has ended, and there is nothing to keep the tile for.
    Over,
}

type OnNotice = Box<dyn Fn(Notice)>;

pub struct TerminalTile {
    id: u64,
    /// All of it, cut off where a pane is lower than what is in it.
    frame: gtk::Overlay,
    root: gtk::Box,
    /// The command box with its prompt sign. Hidden for a full-screen program.
    command: gtk::Box,
    command_scroller: gtk::ScrolledWindow,
    view: sourceview5::View,
    output: Output,
    look: Rc<Look>,
    /// Where the shell starts.
    folder: PathBuf,
    session: RefCell<Option<Rc<RefCell<Session>>>>,
    from_shell: RefCell<Option<async_channel::Receiver<FromShell>>>,
    environment: Environment,
    /// Commands to run when bash is ready for them.
    queue: RefCell<VecDeque<String>>,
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
    /// Ticks once a second while a command runs, for its running time.
    clock: RefCell<Option<glib::SourceId>>,
    opened: Instant,
    /// The shell could not be started. Don't try again at every new size.
    failed: Cell<bool>,
    /// A timer is set to start the shell in whatever room there is.
    wants_room: Cell<bool>,
    /// The shell has got as far as taking input, so its end closes the tile.
    was_usable: Cell<bool>,
    /// A timer is set to try the next command again.
    retrying: Cell<bool>,
    on_notice: RefCell<Option<OnNotice>>,
}

impl TerminalTile {
    /// A tile whose shell starts in `folder`, once the tile has a size.
    pub fn new(id: u64, folder: &Path, look: Rc<Look>) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("gl-terminal");
        root.set_hexpand(true);
        root.set_vexpand(true);

        let view = sourceview5::View::new();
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
        let command = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        command.add_css_class("gl-terminal-command");
        command.append(&prompt);
        command.append(&command_scroller);
        root.append(&command);

        let output = Output::new(look.terminal_inks(), look.scale());
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("gl-terminal-scroll");
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&output));
        root.append(&scroller);

        // Without this, a low pane would be as tall as the box and the least of
        // the output, and stand over its neighbour.
        let frame = gtk::Overlay::new();
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        frame.add_overlay(&root);
        frame.set_hexpand(true);
        frame.set_vexpand(true);

        let tile = Rc::new(Self {
            id,
            frame,
            root,
            command,
            command_scroller,
            view,
            output,
            look,
            folder: folder.to_path_buf(),
            session: RefCell::default(),
            from_shell: RefCell::default(),
            environment: environment(folder),
            queue: RefCell::default(),
            names: RefCell::new((title_for(folder), folder.display().to_string())),
            full_screen: Cell::default(),
            keys: RefCell::default(),
            held: RefCell::default(),
            im: gtk::IMMulticontext::new(),
            im_text: RefCell::default(),
            in_key_press: Cell::default(),
            heard: Cell::default(),
            clock: RefCell::default(),
            opened: Instant::now(),
            failed: Cell::default(),
            wants_room: Cell::default(),
            was_usable: Cell::default(),
            retrying: Cell::default(),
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

        // The text view scrolls to the cursor before the box has grown around a
        // new line, and would stay there, with the first line out of sight.
        // Nothing has to scroll before the box is as high as it gets.
        let weak = self.command_scroller.downgrade();
        self.command_scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                let highest = weak.upgrade().map_or(-1, |it| it.max_content_height());
                if adjustment.value() > 0.0 && adjustment.upper() <= f64::from(highest) {
                    adjustment.set_value(0.0);
                }
            });

        // Enter runs what is in the box. Shift+Enter is left to the editor,
        // which starts a new line.
        let enter = gtk::EventControllerKey::new();
        enter.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        enter.connect_key_pressed(move |controller, key, _, state| {
            let Some(tile) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let plain = !state.intersects(gtk::accelerator_get_default_mod_mask());
            if !plain || !matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                return glib::Propagation::Proceed;
            }
            // An input method uses Enter to finish a word.
            let taken = controller
                .current_event()
                .is_some_and(|event| tile.view.im_context_filter_keypress(&event));
            if !taken {
                tile.run_box();
            }
            glib::Propagation::Stop
        });
        self.view.add_controller(enter);

        // The keyboard goes where it is of use: to the program that is
        // running, or else to the box.
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(tile) = weak.upgrade() {
                tile.focus();
                tile.notify(Notice::Focused);
            }
        });
        self.output.add_controller(click);

        let wheel = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |_, _, dy| {
            let took = weak.upgrade().is_some_and(|tile| tile.wheel(dy));
            if took {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.output.add_controller(wheel);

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
            .unwrap_or_else(|| self.folder.clone())
    }

    /// What is running, if anything is.
    pub fn running_command(&self) -> Option<String> {
        self.wants_keys()
            .then(|| self.command_line().unwrap_or("a program".to_string()))
    }

    /// The first line of what runs, if bash told us.
    fn command_line(&self) -> Option<String> {
        let session = self.session()?;
        let session = session.borrow();
        let first = session.running()?.command.lines().next()?.trim();
        (!first.is_empty()).then(|| first.to_string())
    }

    /// Whether what is typed now goes into this terminal.
    pub fn has_keyboard(&self) -> bool {
        self.view.is_focus() || self.output.is_focus()
    }

    /// Put the keyboard where it is of use.
    pub fn focus(&self) {
        if self.wants_keys() {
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

    fn session(&self) -> Option<Rc<RefCell<Session>>> {
        self.session.borrow().clone()
    }

    /// A program is running, so it has the keyboard.
    fn wants_keys(&self) -> bool {
        self.session()
            .is_some_and(|session| session.borrow().running().is_some())
    }

    /// Whether a key pressed now belongs to a program in this tile.
    pub fn takes_keys(&self) -> bool {
        self.output.is_focus() && self.wants_keys()
    }

    // ----- the shell ------------------------------------------------------

    /// The output has a new size: the first starts the shell.
    fn sized(self: &Rc<Self>) {
        let lines = BOX_LINES
            * self
                .output
                .terminal_size(false)
                .map_or(20, |size| i32::try_from(size.cell_height).unwrap_or(20));
        if self.command_scroller.max_content_height() != lines {
            self.command_scroller.set_max_content_height(lines);
            self.fit_box();
        }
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
        let options = Options {
            folder: self.folder.clone(),
            size,
            colors: self.look.terminal_inks().colors(),
            environment: self.environment.clone(),
        };
        match Session::start(options) {
            Ok((session, from_shell)) => {
                crate::log!(
                    "terminal",
                    "tile {} started a shell (session {}) at {}x{} in {}",
                    self.id,
                    session.shell(),
                    size.cols,
                    size.rows,
                    self.folder.display()
                );
                let session = Rc::new(RefCell::new(session));
                *self.session.borrow_mut() = Some(session.clone());
                self.output.set_session(session);
                self.listen(from_shell);
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(FIRST_PROMPT, move || {
                    if let Some(tile) = weak.upgrade() {
                        tile.stop_waiting_for_prompt();
                    }
                });
            }
            Err(error) => {
                crate::log!("terminal", "cannot start a shell: {error}");
                self.failed.set(true);
                self.command.set_sensitive(false);
                let buffer = self.view.buffer();
                buffer.set_text(&format!("The terminal could not start: {error}"));
            }
        }
    }

    /// The text has another size. A text view that needs more room asks for it,
    /// but one that needs less doesn't say so, and it knows only after a few
    /// frames.
    fn fit_box(&self) {
        let frames = Cell::new(0);
        self.view.add_tick_callback(move |view, _| {
            frames.set(frames.get() + 1);
            if frames.get() < 4 {
                return glib::ControlFlow::Continue;
            }
            view.queue_resize();
            glib::ControlFlow::Break
        });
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
                    self.rename();
                    self.run_next();
                }
                Event::TypedAhead(text) => {
                    self.view.buffer().insert_at_cursor(&text);
                }
                Event::Over(exit) => {
                    crate::log!("terminal", "tile {}: the shell ended ({exit:?})", self.id);
                    self.stop_clock();
                    self.command.set_sensitive(false);
                    // One that never got that far has something to say.
                    if self.was_usable.get() {
                        self.notify(Notice::Over);
                    }
                }
            }
        }
        let full_screen = session.borrow().is_full_screen();
        if self.full_screen.replace(full_screen) != full_screen {
            self.fill_with_program(full_screen);
        }
    }

    fn started(self: &Rc<Self>, id: u64) {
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
                    if tile.view.is_focus() {
                        tile.output.grab_focus();
                    }
                }
            }
        });
        if self.clock.borrow().is_none() {
            let weak = Rc::downgrade(self);
            let clock = glib::timeout_add_seconds_local(1, move || {
                if let Some(tile) = weak.upgrade() {
                    tile.output.queue_draw();
                }
                glib::ControlFlow::Continue
            });
            *self.clock.borrow_mut() = Some(clock);
        }
    }

    fn finished(&self, id: u64) {
        self.log_block(id);
        self.output.compress_later(id);
        if self.wants_keys() {
            return;
        }
        self.stop_clock();
        self.output.set_preedit("");
        if self.output.is_focus() {
            self.view.grab_focus();
        }
        // With nothing to type into, keys pressed there would be lost.
        self.output.set_focusable(false);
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
        self.command.set_visible(!full_screen);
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
            None => (title_for(&folder), path),
        };
        if *self.names.borrow() != names {
            *self.names.borrow_mut() = names;
            self.notify(Notice::Titled);
        }
    }

    // ----- running commands -----------------------------------------------

    /// Run what is in the box, and empty it. Undo brings it back.
    pub fn run_box(self: &Rc<Self>) {
        let buffer = self.view.buffer();
        let (mut start, mut end) = buffer.bounds();
        let text = buffer.text(&start, &end, false).to_string();
        if text.trim().is_empty() {
            return;
        }
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.end_user_action();
        self.queue.borrow_mut().push_back(text);
        self.output.follow();
        self.run_next();
    }

    /// Run the next command, if bash waits for one.
    fn run_next(self: &Rc<Self>) {
        let Some(session) = self.session() else {
            return; // the first prompt starts it
        };
        if self.queue.borrow().is_empty() || session.borrow().is_over() {
            return;
        }
        if session.borrow().is_waiting() {
            if let Some(text) = self.queue.borrow_mut().pop_front() {
                session.borrow_mut().run(&text);
            }
        } else if session.borrow().running().is_none() {
            // Bash is between two commands. If its prompt never shows, the
            // session stops waiting for it after a while.
            if self.retrying.replace(true) {
                return;
            }
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(500), move || {
                if let Some(tile) = weak.upgrade() {
                    tile.retrying.set(false);
                    tile.run_next();
                }
            });
        }
    }

    // ----- keys -----------------------------------------------------------

    /// A key for the running program. True if it was used.
    pub fn key_event(self: &Rc<Self>, event: &gdk::KeyEvent, pressed: bool) -> bool {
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

    /// Send text that no single key stands for.
    fn type_text(&self, text: &str) {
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

    /// Copy what is selected in the box. The output can't be selected yet.
    pub fn copy(&self) {
        let buffer = self.view.buffer();
        if buffer.has_selection() {
            buffer.copy_clipboard(&self.view.clipboard());
        }
    }

    /// Paste into the running program, or into the box.
    pub fn paste(self: &Rc<Self>) {
        let clipboard = self.output.clipboard();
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

    /// The wheel over a full-screen program moves inside it. True if it was
    /// used.
    fn wheel(&self, dy: f64) -> bool {
        let Some(session) = self.session() else {
            return false;
        };
        let arrows = session
            .borrow()
            .running()
            .is_some_and(|block| block.screen.wheel_sends_arrows());
        if !arrows {
            return false;
        }
        let key = if dy < 0.0 {
            gdk::Key::Up
        } else {
            gdk::Key::Down
        };
        let stroke = Stroke {
            action: Action::Press,
            keycode: 0,
            key,
            mods: gdk::ModifierType::empty(),
            consumed: gdk::ModifierType::empty(),
            unshifted: None,
        };
        for _ in 0..WHEEL_ROWS {
            self.stroke(&stroke, "");
        }
        true
    }
}

/// What the window's tests ask.
#[cfg(test)]
impl TerminalTile {
    pub fn is_ready(&self) -> bool {
        self.session()
            .is_some_and(|session| session.borrow().is_waiting())
    }

    pub fn run(self: &Rc<Self>, command: &str) {
        self.view.buffer().set_text(command);
        self.run_box();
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
