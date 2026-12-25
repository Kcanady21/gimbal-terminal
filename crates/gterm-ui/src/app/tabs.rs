// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeping what is open, so that the next start brings it back.
//!
//! It's written a second after something changes, so a crash or a power cut loses no
//! more than that. Quitting keeps everything, too. What the person closes stays closed.

use std::sync::Arc;
use std::time::Duration;

use gterm_core::config::ON;
use gterm_core::tabs::{Open, TabsFile};

use super::*;

/// How long after a change it's written. What else changes until then goes along.
const SOON: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Keeping {
    /// None if this isn't the app that has the tabs, but one for a single program, or a
    /// test.
    file: RefCell<Option<Arc<TabsFile>>>,
    started: Cell<bool>,
    /// It will be written in a moment.
    is_due: Cell<bool>,
    /// The app is about to end, and the file has what comes back.
    is_over: Cell<bool>,
    /// What was written last, and how many times that was.
    written: RefCell<String>,
    count: Cell<u64>,
}

impl Keeping {
    pub fn new(file: Option<PathBuf>) -> Self {
        let file = file.map(|file| Arc::new(TabsFile::new(file)));
        Self {
            file: RefCell::new(file),
            ..Self::default()
        }
    }

    /// Tests have a file of their own, or none.
    #[cfg(test)]
    pub fn use_file(&self, file: &Path) {
        *self.file.borrow_mut() = Some(Arc::new(TabsFile::new(file.to_path_buf())));
    }

    fn next(&self) -> u64 {
        self.count.set(self.count.get() + 1);
        self.count.get()
    }
}

impl State {
    /// The file, if what is open is to be kept.
    fn tabs_file(&self) -> Option<Arc<TabsFile>> {
        let is_on = self.config.borrow().bring_back_tabs == ON && !self.keeping.is_over.get();
        self.keeping.file.borrow().clone().filter(|_| is_on)
    }

    /// Something has changed about the tabs, or what runs in them.
    pub fn tabs_changed(self: &Rc<Self>) {
        if self.tabs_file().is_none() || self.keeping.is_due.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(SOON, move || {
            if let Some(state) = weak.upgrade() {
                state.keeping.is_due.set(false);
                state.write_tabs();
            }
        });
    }

    fn tabs_text(&self) -> String {
        let windows = self.window_list();
        let last = self.active_window();
        let is_last = |window| last.as_ref().is_some_and(|last| Rc::ptr_eq(last, window));
        let open = Open {
            focused: windows.iter().position(is_last).unwrap_or(0),
            windows: windows.iter().map(|window| window.to_keep()).collect(),
        };
        open.to_text()
    }

    /// Write what is open, if that's anything new. The window doesn't wait for the disk.
    fn write_tabs(self: &Rc<Self>) {
        let Some(file) = self.tabs_file() else {
            return;
        };
        let text = self.tabs_text();
        if *self.keeping.written.borrow() == text {
            return;
        }
        self.keeping.written.borrow_mut().clone_from(&text);
        let number = self.keeping.next();
        let written = gio::spawn_blocking(move || file.write(number, &text));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Ok(Err(error)) = written.await {
                crate::log!("tabs", "cannot write them: {error}");
                if let Some(state) = weak.upgrade() {
                    state.keeping.written.take(); // the next change tries again
                }
            }
        });
    }

    /// The app is about to end: what is open now comes back, whatever closes from here
    /// on.
    pub fn keep_for_next_start(&self) {
        if let Some(file) = self.tabs_file() {
            if let Err(error) = file.write(self.keeping.next(), &self.tabs_text()) {
                crate::log!("tabs", "cannot write them: {error}");
            }
            self.keeping.is_over.set(true);
        }
    }

    /// This window is about to close. If it's the last one, that is how most people
    /// quit, and its tabs come back. A single terminal was only closed.
    pub fn window_closes(&self, window: &TerminalWindow) {
        if self.windows.borrow().len() == 1 && window.tab_count() > 1 {
            self.keep_for_next_start();
        }
    }

    /// A window opened or closed.
    pub(super) fn windows_changed(self: &Rc<Self>) {
        if self.windows.borrow().is_empty() {
            self.keep_for_next_start();
            return;
        }
        // If one opens after the end, it wasn't the end.
        let was_over = self.keeping.is_over.get();
        self.keeping
            .is_over
            .set(was_over && self.is_closing_all.get());
        self.tabs_changed();
    }

    /// The setting. Off also forgets what is there.
    pub(super) fn bring_back_changed(self: &Rc<Self>) {
        self.tabs_changed();
        let file = self.keeping.file.borrow().clone();
        if let Some(file) = file.filter(|_| self.config.borrow().bring_back_tabs != ON) {
            self.keeping.written.take();
            if let Err(error) = file.remove(self.keeping.next()) {
                crate::log!("tabs", "cannot remove the file: {error}");
            }
        }
    }

    /// Somebody started the app, or started it again while it runs. The first start
    /// brings back what was open, and that is enough unless a folder was meant.
    pub fn start(self: &Rc<Self>, folder: &Path, is_meant: bool) {
        let is_first = !self.keeping.started.replace(true);
        let mut windows = if is_first {
            self.bring_back()
        } else {
            Vec::new()
        };
        if windows.is_empty() || is_meant {
            let window = TerminalWindow::new(self, &self.application, Start::shell(folder));
            self.register_window(&window);
            windows.push(window);
        }
        if let Some(front) = windows.last() {
            self.note_focused(front);
        }
        show_in_turn(windows.into_iter());
    }

    /// Make the windows that were open when the app ended. The one that was used last
    /// comes at the end.
    fn bring_back(self: &Rc<Self>) -> Vec<Rc<TerminalWindow>> {
        let Some(file) = self.tabs_file() else {
            return Vec::new();
        };
        let open = match file.take() {
            Ok(None) => return Vec::new(),
            Ok(Some(text)) => Open::from_text(&text),
            Err(error) => Err(error.to_string()),
        };
        let open = match open {
            Ok(open) => open,
            Err(reason) => {
                crate::log!("tabs", "cannot read what was open: {reason}");
                return Vec::new();
            }
        };
        let mut windows = Vec::new();
        let mut last = None;
        for (index, saved) in open.windows.into_iter().enumerate() {
            let Some(window) = TerminalWindow::again(self, &self.application, saved) else {
                continue;
            };
            self.register_window(&window);
            if index == open.focused {
                last = Some(window);
            } else {
                windows.push(window);
            }
        }
        windows.extend(last);
        crate::log!(
            "tabs",
            "brought back {} window(s) with {} terminal(s)",
            windows.len(),
            windows.iter().map(|it| it.tab_count()).sum::<usize>()
        );
        windows
    }
}

/// How long a window may take to its first picture before the next one comes up.
const FIRST_PICTURE: Duration = Duration::from_millis(500);

/// Show these windows one after the other, so that the last one ends up in front. The
/// desktop goes by which of them has something to show first.
fn show_in_turn(mut windows: std::vec::IntoIter<Rc<TerminalWindow>>) {
    let Some(window) = windows.find(|window| !window.is_gone()) else {
        return;
    };
    window.present();
    if windows.len() == 0 {
        return;
    }
    let rest = Rc::new(RefCell::new(Some(windows)));
    let go_on = move || {
        if let Some(windows) = rest.take() {
            show_in_turn(windows);
        }
    };
    let frames = Cell::new(0);
    let next = go_on.clone();
    window.gtk_window().add_tick_callback(move |_, _| {
        // GTK draws nothing before the desktop has answered
        // (gtk-4.22.4/gdk/wayland/gdktoplevel-wayland.c:980). By the second frame, the
        // first one is there.
        if frames.replace(frames.get() + 1) == 0 {
            return glib::ControlFlow::Continue;
        }
        glib::idle_add_local_once(next.clone());
        glib::ControlFlow::Break
    });
    glib::timeout_add_local_once(FIRST_PICTURE, go_on);
}
