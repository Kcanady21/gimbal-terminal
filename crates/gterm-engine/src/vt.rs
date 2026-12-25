// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/vt.rs
#![allow(unsafe_code)]
//! One terminal: its grid, its scrollback and the picture that is drawn from
//! it. The safe side of libghostty-vt.
//!
//! The library's own rules, all from terminal.h at 1.0.2:
//!
//! - a callback must not write to the terminal that called it, and nothing
//!   checks for that. So the callbacks here only note things in [`Heard`], and
//!   the caller acts once the call has returned;
//! - strings in a callback are gone when it returns, so they are copied;
//! - every call on one terminal must come one after the other. A `Terminal`
//!   is not `Send`, so they do.

use std::ffi::{CStr, c_void};
use std::ptr::{NonNull, null, null_mut};
use std::time::{Duration, Instant};

use crate::sys::{self, Handle};

/// How many lines a command's output keeps. By lines, not bytes: the same
/// lines take more bytes in a wider window.
pub const SCROLLBACK_LINES: usize = 100_000;

/// The number of the private OSC the shell's markers use (`shell.rs`).
pub const MARKER_OSC: &str = "7717";

/// The longest marker kept: a folder can be 4,096 bytes (`PATH_MAX`).
const MARKER_BYTES: usize = 8192;

/// A program that asks to hold the screen and forgets to let go is ignored
/// after this long. The library has no clock of its own.
const LONGEST_HOLD: Duration = Duration::from_secs(1);

/// The DEC private modes asked about (modes.h).
const MODE_FOCUS: u16 = 1004;
const MODE_ALTERNATE_SCROLL: u16 = 1007;
const MODE_BRACKETED_PASTE: u16 = 2004;
const MODE_SYNCHRONIZED: u16 = 2026;
const MODE_GRAPHEMES: u16 = 2027;

/// Whether the library that is installed is one this crate was written for.
/// The app offers no terminal, and says this, when it isn't.
pub fn check_library() -> Result<String, String> {
    // SAFETY: returns a static, null-terminated string.
    let version = unsafe { CStr::from_ptr(sys::ghostty_version()) }
        .to_string_lossy()
        .into_owned();
    if version.starts_with("1.") {
        Ok(version)
    } else {
        Err(format!(
            "The terminal needs libghostty-vt 1.x, and this is {version}."
        ))
    }
}

/// A terminal's size in cells, and one cell's in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u32,
    pub cell_height: u32,
}

pub use crate::sys::{Rgb, RowId};

/// The colours a terminal starts with. A program can change them for its own
/// block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub palette: [Rgb; 256],
}

/// A program asks for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// It rang the bell.
    Bell,
    /// It has something to say (OSC 9 and 777). Either can be empty.
    Message { title: String, body: String },
}

/// The longest part of a message that is kept, in characters.
const MESSAGE: usize = 200;

/// What a callback learned. Only plain notes: see the module's rules.
#[derive(Default)]
struct Heard {
    note: Option<Vec<u8>>,
    /// The last one. A message says more than a bell.
    call: Option<Call>,
    replies: Vec<u8>,
    held_since: Option<Instant>,
    /// The picture's render state while one is shown, for the hold callback.
    picture: Option<Handle>,
    /// The row the picture starts at, and how many rows the screen has.
    top: usize,
    rows: usize,
}

pub struct Terminal {
    raw: NonNull<c_void>,
    /// From `Box::into_raw`. The callbacks reach it through the same pointer,
    /// so it is never held as a reference across a library call.
    heard: NonNull<Heard>,
    size: Size,
    /// An OSC has ended but its terminator may not have: `ESC \` can be split
    /// between two reads.
    ending: bool,
    picture: Option<Picture>,
}

/// What [`Terminal::feed`] did with some bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct Fed {
    /// How many bytes it took. Less than all of them only with a `note`.
    pub used: usize,
    /// The content of a marker OSC that has just ended. Bytes, since a folder's
    /// name need not be text.
    pub note: Option<Vec<u8>>,
}

unsafe extern "C" fn on_unknown(_: Handle, user: *mut c_void, sequence: *const sys::Unknown) {
    // SAFETY: `user` is this terminal's `Heard`, and the sequence lives for
    // the call. Tag 1 is OSC, the only kind read here.
    unsafe {
        if (*sequence).tag != 1 || (*sequence).value.osc.truncated {
            return;
        }
        let content = (*sequence).value.osc.content;
        let bytes = std::slice::from_raw_parts(content.ptr, content.len);
        if bytes.starts_with(MARKER_OSC.as_bytes()) {
            (*user.cast::<Heard>()).note = Some(bytes.to_vec());
        }
    }
}

unsafe extern "C" fn on_bell(_: Handle, user: *mut c_void) {
    // SAFETY: `user` is this terminal's `Heard`.
    unsafe { (*user.cast::<Heard>()).call.get_or_insert(Call::Bell) };
}

unsafe extern "C" fn on_message(_: Handle, user: *mut c_void, message: *const sys::Notification) {
    let read = |text: &sys::Str| {
        // SAFETY: both strings live for the call.
        let bytes = unsafe { std::slice::from_raw_parts(text.ptr, text.len) };
        let text = String::from_utf8_lossy(bytes);
        let plain = text.split(char::is_control).collect::<Vec<_>>().join(" ");
        plain.trim().chars().take(MESSAGE).collect::<String>()
    };
    // SAFETY: as above, and the message lives for the call, too.
    unsafe {
        let (title, body) = (read(&(*message).title), read(&(*message).body));
        if !(title.is_empty() && body.is_empty()) {
            (*user.cast::<Heard>()).call = Some(Call::Message { title, body });
        }
    }
}

unsafe extern "C" fn on_reply(_: Handle, user: *mut c_void, data: *const u8, len: usize) {
    // SAFETY: as above; the bytes live for the call.
    unsafe {
        (*user.cast::<Heard>())
            .replies
            .extend_from_slice(std::slice::from_raw_parts(data, len));
    }
}

/// What this terminal calls itself. The library's own name has "ghostty" in it,
/// and some programs would then use what only Ghostty can show.
unsafe extern "C" fn on_name(_: Handle, _: *mut c_void) -> sys::Str {
    const NAME: &str = concat!("gimbal-terminal ", env!("CARGO_PKG_VERSION"));
    sys::Str {
        ptr: NAME.as_ptr(),
        len: NAME.len(),
    }
}

unsafe extern "C" fn on_hold(terminal: Handle, user: *mut c_void, held: bool) {
    // SAFETY: as above. The picture is this terminal's own. Reading the
    // terminal into it is what the library asks for at this moment: it holds
    // exactly the frame the program wants left on screen.
    unsafe {
        let heard = user.cast::<Heard>();
        if held && let Some(picture) = (*heard).picture {
            sys::ghostty_render_state_update(picture, terminal);
            // A view of the end has moved down with the output.
            let (mut at_end, mut total) = (false, 0usize);
            let data = sys::data::VIEWPORT_ACTIVE;
            sys::ghostty_terminal_get(terminal, data, (&raw mut at_end).cast());
            let data = sys::data::TOTAL_ROWS;
            sys::ghostty_terminal_get(terminal, data, (&raw mut total).cast());
            if at_end {
                (*heard).top = total.saturating_sub((*heard).rows);
            }
        }
        (*heard).held_since = held.then(Instant::now);
    }
}

impl Terminal {
    pub fn new(size: Size, colors: &Colors) -> Self {
        let mut raw = null_mut();
        // SAFETY: a null allocator is the library's own; `raw` receives the
        // handle.
        let result = unsafe {
            sys::ghostty_terminal_new(null(), &mut raw, size.cols.max(1), size.rows.max(1))
        };
        assert_eq!(result, sys::SUCCESS, "libghostty-vt has no memory");
        let mut terminal = Self {
            raw: NonNull::new(raw).expect("a terminal handle"),
            heard: NonNull::from(Box::leak(Box::<Heard>::default())),
            size,
            ending: false,
            picture: None,
        };
        // SAFETY: `heard` outlives the terminal (see `drop`), and each
        // function has the type terminal.h gives for its option.
        unsafe {
            terminal.set(sys::option::USERDATA, terminal.heard.as_ptr().cast());
            terminal.set(sys::option::WRITE_PTY, on_reply as *const c_void);
            terminal.set(sys::option::UNKNOWN_SEQUENCE, on_unknown as *const c_void);
            terminal.set(sys::option::XTVERSION, on_name as *const c_void);
            terminal.set(sys::option::RENDER_HOLD, on_hold as *const c_void);
            terminal.set(sys::option::BELL, on_bell as *const c_void);
            terminal.set(
                sys::option::DESKTOP_NOTIFICATION,
                on_message as *const c_void,
            );
            for (option, limit) in [
                (sys::option::UNKNOWN_MAX_BYTES, MARKER_BYTES),
                (sys::option::SCROLLBACK_MAX_BYTES, usize::MAX),
                (sys::option::SCROLLBACK_MAX_LINES, SCROLLBACK_LINES),
            ] {
                terminal.set(option, (&raw const limit).cast());
            }
            // No pictures: they are not drawn yet, and a program that hears
            // they are would leave a gap for one.
            let limit = 0u64;
            let option = sys::option::KITTY_IMAGE_STORAGE_LIMIT;
            terminal.set(option, (&raw const limit).cast());
            // Count a joined emoji as the one character it is, as Ghostty
            // does. A program can turn it off for itself.
            let graphemes = sys::Mode {
                mode: MODE_GRAPHEMES,
                value: true,
            };
            terminal.set(sys::option::MODE_DEFAULT, (&raw const graphemes).cast());
        }
        // The first size also has to carry the cell's, for programs that ask.
        terminal.apply_size();
        terminal.set_colors(colors);
        terminal
    }

    /// Set one option. Failing would mean this crate and the library disagree
    /// about the option, which the tests catch, so it is not reported.
    ///
    /// # Safety
    /// `value` must be what terminal.h says `option` takes.
    unsafe fn set(&mut self, option: i32, value: *const c_void) {
        // SAFETY: the caller's promise.
        let result = unsafe { sys::ghostty_terminal_set(self.raw.as_ptr(), option, value) };
        debug_assert_eq!(result, sys::SUCCESS, "option {option}");
    }

    /// Read one value.
    ///
    /// # Safety
    /// `T` must be the type terminal.h gives for `data`.
    unsafe fn get<T: Default>(&self, data: i32) -> T {
        let mut value = T::default();
        // SAFETY: the caller's promise.
        unsafe { sys::ghostty_terminal_get(self.raw.as_ptr(), data, (&raw mut value).cast()) };
        value
    }

    fn mode(&self, mode: u16) -> bool {
        let mut value = sys::Mode { mode, value: false };
        // SAFETY: MODE takes and fills this struct.
        unsafe {
            sys::ghostty_terminal_get(self.raw.as_ptr(), sys::data::MODE, (&raw mut value).cast());
        }
        value.value
    }

    // ----- writing --------------------------------------------------------

    /// Give the terminal a program's output, up to and including the next
    /// marker. Call again with the rest: a marker can mean that the rest
    /// belongs to another terminal.
    pub fn feed(&mut self, data: &[u8]) -> Fed {
        let mut used = 0;
        loop {
            if self.ending {
                // A marker can end in `ESC \`. The library stops after the
                // ESC; the last byte still belongs here, not to the next
                // terminal, where it would show as a stray backslash.
                if !self.at_ground() {
                    used += self.write_until(&data[used..], sys::boundary::GROUND);
                    if !self.at_ground() {
                        return Fed { used, note: None };
                    }
                }
                self.ending = false;
                // SAFETY: no library call is running, so nothing else uses it.
                if let Some(note) = unsafe { (*self.heard.as_ptr()).note.take() } {
                    return Fed {
                        used,
                        note: Some(note),
                    };
                }
            }
            if used == data.len() {
                return Fed { used, note: None };
            }
            let before = used;
            used += self.write_until(&data[used..], sys::boundary::OSC_END);
            debug_assert!(used > before);
        }
    }

    fn at_ground(&self) -> bool {
        // SAFETY: VT_GROUND is a bool.
        unsafe { self.get(sys::data::VT_GROUND) }
    }

    /// Write up to the first `boundary`; the number of bytes it took. Sets
    /// `ending` at the end of an OSC.
    fn write_until(&mut self, data: &[u8], boundary: u32) -> usize {
        if data.is_empty() {
            return 0;
        }
        let mut stop = sys::WriteStop {
            size: size_of::<sys::WriteStop>(),
            ..Default::default()
        };
        // SAFETY: the slice is valid for its length and `stop.size` is set.
        let result = unsafe {
            sys::ghostty_terminal_vt_write_until(
                self.raw.as_ptr(),
                data.as_ptr(),
                data.len(),
                boundary,
                &mut stop,
            )
        };
        if result == sys::SUCCESS && stop.reached & sys::boundary::OSC_END != 0 {
            self.ending = true;
        }
        stop.consumed
    }

    /// Write something of our own, with no markers in it.
    pub fn write(&mut self, data: &[u8]) {
        // SAFETY: the slice is valid for its length.
        unsafe { sys::ghostty_terminal_vt_write(self.raw.as_ptr(), data.as_ptr(), data.len()) }
    }

    /// Empty the screen and the scrollback, keeping the modes the shell set.
    pub fn wipe(&mut self) {
        self.write(b"\x1b[H\x1b[2J\x1b[3J");
    }

    /// What the terminal answers to the program: cursor reports, colour
    /// queries. It goes to the pty, in order.
    pub fn take_replies(&mut self) -> Vec<u8> {
        // SAFETY: no library call is running, so nothing else uses it.
        unsafe { std::mem::take(&mut (*self.heard.as_ptr()).replies) }
    }

    /// Whether the program has asked for the person since the last time.
    pub fn take_call(&mut self) -> Option<Call> {
        // SAFETY: no library call is running, so nothing else uses it.
        unsafe { (*self.heard.as_ptr()).call.take() }
    }

    // ----- size and colours -----------------------------------------------

    pub fn size(&self) -> Size {
        self.size
    }

    /// Change the size, rewrapping long lines. Does nothing if it is the same.
    pub fn resize(&mut self, size: Size) {
        if self.size != size {
            self.size = size;
            self.apply_size();
        }
    }

    fn apply_size(&mut self) {
        let size = self.size;
        // SAFETY: no library call is running.
        unsafe { (*self.heard.as_ptr()).rows = usize::from(size.rows.max(1)) };
        // SAFETY: a live terminal.
        let result = unsafe {
            sys::ghostty_terminal_resize(
                self.raw.as_ptr(),
                size.cols.max(1),
                size.rows.max(1),
                size.cell_width,
                size.cell_height,
            )
        };
        debug_assert_eq!(result, sys::SUCCESS);
    }

    pub fn set_colors(&mut self, colors: &Colors) {
        // SAFETY: each option takes a colour, and the palette takes 256.
        unsafe {
            self.set(
                sys::option::COLOR_FOREGROUND,
                (&raw const colors.foreground).cast(),
            );
            self.set(
                sys::option::COLOR_BACKGROUND,
                (&raw const colors.background).cast(),
            );
            self.set(sys::option::COLOR_CURSOR, (&raw const colors.cursor).cast());
            self.set(
                sys::option::COLOR_PALETTE,
                (&raw const colors.palette).cast(),
            );
        }
    }

    // ----- what is in it --------------------------------------------------

    /// A full-screen program (vim, htop, less) is on the alternate screen.
    pub fn full_screen(&self) -> bool {
        // SAFETY: ACTIVE_SCREEN is an enum; 1 is the alternate screen.
        unsafe { self.get::<i32>(sys::data::ACTIVE_SCREEN) == 1 }
    }

    /// The program takes a paste as a paste, not as typing.
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// The program wants the mouse for itself.
    pub fn wants_mouse(&self) -> bool {
        // SAFETY: MOUSE_TRACKING is a bool.
        unsafe { self.get(sys::data::MOUSE_TRACKING) }
    }

    /// The program wants to know when its window gets and loses the focus.
    pub fn wants_focus(&self) -> bool {
        self.mode(MODE_FOCUS)
    }

    /// The wheel should send arrow keys to a full-screen program.
    pub fn wheel_sends_arrows(&self) -> bool {
        self.full_screen() && !self.wants_mouse() && self.mode(MODE_ALTERNATE_SCROLL)
    }

    /// Every row, scrollback included.
    fn total_rows(&self) -> usize {
        // SAFETY: TOTAL_ROWS is a size_t.
        unsafe { self.get(sys::data::TOTAL_ROWS) }
    }

    /// The rows above the part the program draws on.
    pub fn history(&self) -> usize {
        self.total_rows()
            .saturating_sub(usize::from(self.size.rows.max(1)))
    }

    /// The rows from the top down to the last one with anything in it; with
    /// `cursor`, down to the cursor's at least.
    pub fn used_rows(&self, cursor: bool) -> usize {
        let rows = usize::from(self.size.rows.max(1));
        let history = self.history();
        let mut used = (0..rows)
            .rev()
            .find(|y| self.row_shows(*y as u32))
            .map_or(0, |y| y + 1);
        if cursor {
            // SAFETY: CURSOR_Y is a uint16_t.
            let y: u16 = unsafe { self.get(sys::data::CURSOR_Y) };
            used = used.max(usize::from(y) + 1);
        }
        history + used
    }

    /// Whether a row of the active screen has text or a coloured background.
    fn row_shows(&self, y: u32) -> bool {
        const ACTIVE: i32 = 0;
        let point = sys::Point {
            tag: ACTIVE,
            value: sys::PointValue {
                coordinate: sys::Coordinate { x: 0, y },
            },
        };
        let mut at = sys::GridRef {
            node: null_mut(),
            x: 0,
            y: 0,
        };
        // SAFETY: a live terminal, and nothing changes it while `at` is used.
        // The cells of a row sit next to each other in its page, so stepping
        // `x` stays inside the row.
        unsafe {
            if sys::ghostty_terminal_grid_ref(self.raw.as_ptr(), point, &mut at) != sys::SUCCESS {
                return false;
            }
            let first = at.x;
            for x in 0..self.size.cols.max(1) {
                at.x = first + x;
                let mut cell = 0;
                let (mut text, mut tag) = (false, 0i32);
                sys::ghostty_grid_ref_cell(&at, &mut cell);
                sys::ghostty_cell_get(cell, sys::cell::HAS_TEXT, (&raw mut text).cast());
                if text {
                    return true;
                }
                sys::ghostty_cell_get(cell, sys::cell::CONTENT_TAG, (&raw mut tag).cast());
                if tag >= CONTENT_BACKGROUND_PALETTE {
                    return true;
                }
            }
        }
        false
    }

    /// Its text, scrollback included, with wrapped lines rejoined. Blank lines
    /// at the end are left out.
    pub fn text(&self) -> String {
        self.format(false, true, None)
    }

    /// The same with colour codes, as a program would print it.
    pub fn styled_text(&self) -> String {
        self.format(true, true, None)
    }

    /// The same as [`Self::text`], but one line for each row of the screen.
    pub fn row_text(&self) -> String {
        self.format(false, false, None)
    }

    pub(crate) fn format(
        &self,
        styled: bool,
        unwrap: bool,
        only: Option<&sys::Selection>,
    ) -> String {
        let (emit, extras) = (i32::from(styled), 0u32);
        let (mut formatter, mut ptr, mut len) = (null_mut(), null_mut(), 0);
        // SAFETY: the formatter is freed before the terminal can change or go,
        // each option has the type formatter.h gives, and the buffer is copied
        // before it is given back.
        unsafe {
            if sys::ghostty_formatter_terminal_new(null(), &mut formatter, self.raw.as_ptr())
                != sys::SUCCESS
            {
                return String::new();
            }
            sys::ghostty_formatter_set(formatter, sys::format::EMIT, (&raw const emit).cast());
            sys::ghostty_formatter_set(formatter, sys::format::UNWRAP, (&raw const unwrap).cast());
            sys::ghostty_formatter_set(formatter, sys::format::EXTRAS, (&raw const extras).cast());
            if let Some(only) = only {
                let only = (&raw const *only).cast();
                sys::ghostty_formatter_set(formatter, sys::format::SELECTION, only);
            }
            let result = sys::ghostty_formatter_format_alloc(formatter, null(), &mut ptr, &mut len);
            let text = if result == sys::SUCCESS && len > 0 {
                String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
            } else {
                String::new()
            };
            sys::ghostty_free(null(), ptr, len);
            sys::ghostty_formatter_free(formatter);
            text
        }
    }

    // ----- memory ---------------------------------------------------------

    /// One small step of compressing the scrollback, under a tenth of a
    /// millisecond. True while there is more to do.
    pub fn compress_step(&mut self) -> bool {
        const INCREMENTAL: i32 = 0;
        const PENDING: i32 = 1;
        let mut result = 0;
        // SAFETY: a live terminal.
        unsafe {
            sys::ghostty_terminal_compress(self.raw.as_ptr(), INCREMENTAL, &mut result);
        }
        result == PENDING
    }

    /// The bytes its rows take.
    pub fn memory(&self) -> u64 {
        let mut memory = sys::Memory {
            size: size_of::<sys::Memory>(),
            ..Default::default()
        };
        // SAFETY: the struct matches terminal.h and its size is set.
        unsafe {
            sys::ghostty_terminal_get(
                self.raw.as_ptr(),
                sys::data::MEMORY_USAGE,
                (&raw mut memory).cast(),
            );
        }
        memory.primary_resident
    }

    // ----- the picture ----------------------------------------------------

    /// Keep a picture to draw from. Only a terminal that is on screen needs
    /// one.
    pub fn show(&mut self) {
        if self.picture.is_none() {
            let picture = Picture::new();
            // SAFETY: no library call is running. `hide` and `drop` clear it
            // before the picture goes.
            unsafe { (*self.heard.as_ptr()).picture = Some(picture.state.as_ptr()) };
            self.picture = Some(picture);
        }
    }

    pub fn hide(&mut self) {
        // SAFETY: no library call is running.
        unsafe { (*self.heard.as_ptr()).picture = None };
        self.picture = None;
    }

    pub fn picture(&mut self) -> Option<&mut Picture> {
        self.picture.as_mut()
    }

    /// Bring the picture up to date, showing the screenful that starts at row
    /// `top`, or the last one if there is no full screen after it. While a
    /// program holds the screen it keeps the last finished frame. Gives back
    /// the row the picture really starts at.
    pub fn refresh(&mut self, top: usize) -> usize {
        let Some(state) = self.picture.as_ref().map(|picture| picture.state) else {
            return top;
        };
        // SAFETY: no library call is running.
        if let Some(since) = unsafe { (*self.heard.as_ptr()).held_since } {
            if since.elapsed() < LONGEST_HOLD {
                // SAFETY: as above.
                return unsafe { (*self.heard.as_ptr()).top };
            }
            // It never let go. Writing the end of the hold ourselves runs the
            // callback, which clears `held_since`.
            self.write(format!("\x1b[?{MODE_SYNCHRONIZED}l").as_bytes());
        }
        const BOTTOM: i32 = 1;
        const ROW: i32 = 3;
        let last = self.history();
        let scroll = sys::Scroll {
            tag: if top >= last { BOTTOM } else { ROW },
            value: sys::ScrollValue { row: top },
        };
        let top = top.min(last);
        // SAFETY: a live terminal and its own render state, and no library
        // call is running when `heard` is used.
        unsafe {
            sys::ghostty_terminal_scroll_viewport(self.raw.as_ptr(), scroll);
            sys::ghostty_render_state_update(state.as_ptr(), self.raw.as_ptr());
            (*self.heard.as_ptr()).top = top;
        }
        top
    }

    /// The program is holding the screen, so new output isn't shown yet.
    #[cfg(test)]
    fn is_held(&self) -> bool {
        // SAFETY: no library call is running.
        unsafe { (*self.heard.as_ptr()).held_since.is_some() }
    }

    pub(crate) fn handle(&self) -> Handle {
        self.raw.as_ptr()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.hide();
        // SAFETY: freed once, and the terminal, which can call back into
        // `heard`, goes first.
        unsafe {
            sys::ghostty_terminal_free(self.raw.as_ptr());
            drop(Box::from_raw(self.heard.as_ptr()));
        }
    }
}

// ----- drawing --------------------------------------------------------------

/// `GhosttyCellContentTag` from this value on: no text, only a background.
const CONTENT_GRAPHEME: i32 = 1;
const CONTENT_BACKGROUND_PALETTE: i32 = 2;

/// Rows captured above and below the screenful, for a part-row at either edge
/// and for the header's height while a long block is scrolled.
pub const OVERSCAN_ABOVE: u16 = 1;
pub const OVERSCAN_BELOW: u16 = 4;

/// A colour as the program chose it. The palette is looked up when drawing, so
/// a finished block follows the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ink {
    #[default]
    Default,
    Palette(u8),
    Rgb(u8, u8, u8),
}

impl Ink {
    fn read(color: sys::StyleColor) -> Self {
        match color.tag {
            1 => Self::Palette(color.value[0]),
            2 => Self::Rgb(color.value[0], color.value[1], color.value[2]),
            _ => Self::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// How a run of cells looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub ink: Ink,
    pub paper: Ink,
    pub underline_ink: Ink,
    pub underline: Underline,
    flags: u8,
}

impl Style {
    fn read(style: &sys::Style) -> Self {
        Self {
            ink: Ink::read(style.fg),
            paper: Ink::read(style.bg),
            underline_ink: Ink::read(style.underline),
            underline: match (style.flags >> 8) & 7 {
                0 => Underline::None,
                2 => Underline::Double,
                3 => Underline::Curly,
                4 => Underline::Dotted,
                5 => Underline::Dashed,
                _ => Underline::Single,
            },
            flags: style.flags as u8,
        }
    }

    pub fn bold(&self) -> bool {
        self.flags & 1 != 0
    }
    pub fn italic(&self) -> bool {
        self.flags & 2 != 0
    }
    pub fn faint(&self) -> bool {
        self.flags & 4 != 0
    }
    pub fn inverse(&self) -> bool {
        self.flags & 16 != 0
    }
    pub fn invisible(&self) -> bool {
        self.flags & 32 != 0
    }
    pub fn strikethrough(&self) -> bool {
        self.flags & 64 != 0
    }
    pub fn overline(&self) -> bool {
        self.flags & 128 != 0
    }

    /// Blank cells in this style look like nothing at all.
    fn blank_is_invisible(&self) -> bool {
        self.paper == Ink::Default
            && self.underline == Underline::None
            && !self.inverse()
            && !self.strikethrough()
            && !self.overline()
    }
}

/// Neighbouring cells with one style.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Run {
    pub column: u16,
    /// In cells.
    pub width: u16,
    pub style: Style,
    pub text: String,
    /// Where each character starts: its byte in `text` and its cell in the
    /// run. Empty when each is one byte in one cell, which most text is.
    pub starts: Vec<(u32, u16)>,
}

impl Run {
    /// The cell, from the start of the run, that the byte at `offset` is in.
    pub fn cell_of(&self, offset: usize) -> u16 {
        if self.starts.is_empty() {
            return offset as u16;
        }
        match self
            .starts
            .binary_search_by_key(&(offset as u32), |(byte, _)| *byte)
        {
            Ok(index) => self.starts[index].1,
            Err(0) => 0,
            Err(index) => self.starts[index - 1].1,
        }
    }

    /// Each character with its cell, from the start of the run.
    pub fn characters(&self) -> impl Iterator<Item = (u16, &str)> {
        let plain = self.starts.is_empty();
        let count = if plain {
            self.text.len()
        } else {
            self.starts.len()
        };
        (0..count).map(move |index| {
            if plain {
                return (index as u16, &self.text[index..=index]);
            }
            let (from, cell) = self.starts[index];
            let to = self
                .starts
                .get(index + 1)
                .map_or(self.text.len(), |(to, _)| *to as usize);
            (cell, &self.text[from as usize..to])
        })
    }

    /// The characters in these columns of the row, as a run of their own.
    pub fn part(&self, columns: std::ops::Range<u16>) -> Option<Self> {
        let mut part = Self {
            style: self.style,
            ..Self::default()
        };
        let mut all = self.characters().peekable();
        while let Some((cell, text)) = all.next() {
            let end = all.peek().map_or(self.width, |(next, _)| *next);
            let column = self.column + cell;
            if columns.contains(&column) {
                if part.width == 0 {
                    part.column = column;
                }
                part.push(text, end - cell);
            }
        }
        (part.width > 0).then_some(part)
    }

    fn push(&mut self, text: &str, cells: u16) {
        let simple = text.len() == 1 && cells == 1;
        if self.starts.is_empty() && !simple {
            // The first character that isn't simple: write down the others.
            self.starts = (0..self.text.len())
                .map(|index| (index as u32, index as u16))
                .collect();
            self.starts.push((self.text.len() as u32, self.width));
        } else if !self.starts.is_empty() {
            self.starts.push((self.text.len() as u32, self.width));
        }
        self.text.push_str(text);
        self.width += cells;
    }

    /// Leave out blank cells at the end that show nothing.
    fn trim(&mut self) {
        if !self.style.blank_is_invisible() {
            return;
        }
        let kept = self.text.trim_end_matches(' ').len();
        self.width -= (self.text.len() - kept) as u16;
        self.text.truncate(kept);
        self.starts.retain(|(byte, _)| (*byte as usize) < kept);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Bar,
    Block,
    Underline,
    Hollow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub column: u16,
    /// From the top of the screenful the picture shows.
    pub row: u16,
    pub shape: CursorShape,
    /// It sits on a character two cells wide.
    pub wide: bool,
}

/// A copy of what is on screen, that the library keeps up to date row by row.
pub struct Picture {
    state: NonNull<c_void>,
    rows: NonNull<c_void>,
    cells: NonNull<c_void>,
}

/// One row of a [`Picture`], valid until the next refresh.
pub struct Row<'a> {
    picture: &'a Picture,
    /// From the top of the screenful. Rows just outside it are negative, or
    /// past the last.
    pub y: i32,
    /// Stays with the row while it scrolls.
    pub id: RowId,
    pub changed: bool,
}

impl Picture {
    fn new() -> Self {
        let make = |new: unsafe extern "C" fn(*const c_void, *mut Handle) -> i32| {
            let mut raw = null_mut();
            // SAFETY: each of the three takes an allocator and fills a handle.
            unsafe { new(null(), &mut raw) };
            NonNull::new(raw).expect("libghostty-vt has no memory")
        };
        let picture = Self {
            state: make(sys::ghostty_render_state_new),
            rows: make(sys::ghostty_render_state_row_iterator_new),
            cells: make(sys::ghostty_render_state_row_cells_new),
        };
        let overscan = sys::Overscan {
            above: OVERSCAN_ABOVE,
            below: OVERSCAN_BELOW,
        };
        // SAFETY: OVERSCAN takes this struct.
        unsafe {
            sys::ghostty_render_state_set(
                picture.state.as_ptr(),
                sys::render::OPT_OVERSCAN,
                (&raw const overscan).cast(),
            );
        }
        picture
    }

    fn get<T>(&self, data: i32, out: &mut T) -> bool {
        // SAFETY: private; each caller passes the type render.h gives.
        unsafe {
            sys::ghostty_render_state_get(self.state.as_ptr(), data, (out as *mut T).cast())
                == sys::SUCCESS
        }
    }

    /// Visit every row, from the top down.
    pub fn each_row(&mut self, mut visit: impl FnMut(Row<'_>)) {
        let mut everything = 0i32;
        self.get(sys::render::DIRTY, &mut everything);
        const FULL: i32 = 2;
        let mut rows = self.rows.as_ptr();
        self.get(sys::render::ROW_ITERATOR, &mut rows);
        // SAFETY: the iterator was just filled from this state, which doesn't
        // change while it is borrowed here. Each value has render.h's type.
        unsafe {
            while sys::ghostty_render_state_row_iterator_next(rows) {
                let (mut y, mut id, mut changed) = (0i32, RowId::default(), false);
                sys::ghostty_render_state_row_get(
                    rows,
                    sys::render::ROW_VIEWPORT_Y,
                    (&raw mut y).cast(),
                );
                sys::ghostty_render_state_row_get(rows, sys::render::ROW_ID, (&raw mut id).cast());
                sys::ghostty_render_state_row_get(
                    rows,
                    sys::render::ROW_DIRTY,
                    (&raw mut changed).cast(),
                );
                visit(Row {
                    picture: self,
                    y,
                    id,
                    changed: changed || everything == FULL,
                });
            }
        }
    }

    /// Everything has been drawn: from here on only new changes count.
    pub fn drawn(&mut self) {
        // SAFETY: a live state.
        unsafe { sys::ghostty_render_state_clean(self.state.as_ptr()) };
    }

    /// Where the program's cursor is, if it shows one.
    pub fn cursor(&self) -> Option<Cursor> {
        let mut cursor = sys::RenderCursor {
            size: size_of::<sys::RenderCursor>(),
            ..Default::default()
        };
        self.get(sys::render::CURSOR, &mut cursor);
        (cursor.in_viewport && cursor.visible).then_some(Cursor {
            // On the second half of a wide character, the cursor is on the
            // character.
            column: cursor.x.saturating_sub(u16::from(cursor.wide_tail)),
            row: cursor.y,
            shape: match cursor.style {
                0 => CursorShape::Bar,
                2 => CursorShape::Underline,
                3 => CursorShape::Hollow,
                _ => CursorShape::Block,
            },
            wide: cursor.wide_tail,
        })
    }

    /// The colours in force, with whatever the program changed.
    pub fn colors(&self) -> Colors {
        let zero = Rgb::default();
        let mut colors = sys::RenderColors {
            size: size_of::<sys::RenderColors>(),
            background: zero,
            foreground: zero,
            cursor: zero,
            cursor_has_value: false,
            palette: [zero; 256],
        };
        self.get(sys::render::COLORS, &mut colors);
        Colors {
            foreground: colors.foreground,
            background: colors.background,
            cursor: if colors.cursor_has_value {
                colors.cursor
            } else {
                colors.foreground
            },
            palette: colors.palette,
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: each is freed once.
        unsafe {
            sys::ghostty_render_state_row_cells_free(self.cells.as_ptr());
            sys::ghostty_render_state_row_iterator_free(self.rows.as_ptr());
            sys::ghostty_render_state_free(self.state.as_ptr());
        }
    }
}

impl Row<'_> {
    /// The first and last of its cells that are selected.
    pub fn selected(&self) -> Option<(u16, u16)> {
        let mut cells = sys::RowSelection {
            size: size_of::<sys::RowSelection>(),
            ..Default::default()
        };
        // SAFETY: the iterator is on this row for as long as `self` lives, and
        // the struct's size is set.
        let result = unsafe {
            sys::ghostty_render_state_row_get(
                self.picture.rows.as_ptr(),
                sys::render::ROW_SELECTION,
                (&raw mut cells).cast(),
            )
        };
        (result == sys::SUCCESS).then_some((cells.start, cells.end))
    }

    /// The row's cells, gathered into runs of one style.
    pub fn runs(&self) -> Vec<Run> {
        let picture = self.picture;
        let mut cells = picture.cells.as_ptr();
        let mut view = sys::CellsView {
            ptr: null(),
            len: 0,
        };
        // SAFETY: the iterator is on this row for as long as `self` lives, and
        // the raw cells it lends live until the next update.
        let raw = unsafe {
            sys::ghostty_render_state_row_get(
                picture.rows.as_ptr(),
                sys::render::ROW_CELLS,
                (&raw mut cells).cast(),
            );
            sys::ghostty_render_state_row_get(
                picture.rows.as_ptr(),
                sys::render::ROW_CELLS_RAW,
                (&raw mut view).cast(),
            );
            if view.ptr.is_null() {
                return Vec::new();
            }
            std::slice::from_raw_parts(view.ptr, view.len)
        };

        const WIDE: i32 = 1;
        const SPACER_TAIL: i32 = 2;
        let mut runs: Vec<Run> = Vec::new();
        let (mut last_id, mut last_style) = (0u16, Style::default());
        let mut cluster = [0u8; 256];
        for (x, cell) in raw.iter().enumerate() {
            let (mut codepoint, mut tag, mut wide, mut id) = (0u32, 0i32, 0i32, 0u16);
            let keys = [
                sys::cell::CODEPOINT,
                sys::cell::CONTENT_TAG,
                sys::cell::WIDE,
                sys::cell::STYLE_ID,
            ];
            let mut values: [*mut c_void; 4] = [
                (&raw mut codepoint).cast(),
                (&raw mut tag).cast(),
                (&raw mut wide).cast(),
                (&raw mut id).cast(),
            ];
            // SAFETY: four keys and four values of screen.h's types.
            unsafe {
                sys::ghostty_cell_get_multi(
                    *cell,
                    keys.len(),
                    keys.as_ptr(),
                    values.as_mut_ptr(),
                    null_mut(),
                );
            }
            if wide == SPACER_TAIL {
                continue; // the second half of the character before
            }
            let style = if tag >= CONTENT_BACKGROUND_PALETTE {
                Style {
                    paper: background_only(*cell, tag),
                    ..Style::default()
                }
            } else if id == 0 {
                Style::default()
            } else {
                if id != last_id {
                    let mut style = sys::Style::default();
                    // SAFETY: `x` is inside the row; CELL_STYLE fills a style.
                    unsafe {
                        sys::ghostty_render_state_row_cells_select(cells, x as u16);
                        sys::ghostty_render_state_row_cells_get(
                            cells,
                            sys::render::CELL_STYLE,
                            (&raw mut style).cast(),
                        );
                    }
                    (last_id, last_style) = (id, Style::read(&style));
                }
                last_style
            };

            if runs.last().is_none_or(|run| run.style != style) {
                if let Some(run) = runs.last_mut() {
                    run.trim();
                }
                runs.push(Run {
                    column: x as u16,
                    style,
                    ..Run::default()
                });
            }
            let run = runs.last_mut().expect("a run was just pushed");
            let cells_wide = if wide == WIDE { 2 } else { 1 };
            if tag == CONTENT_GRAPHEME {
                let mut buffer = sys::Buffer {
                    ptr: cluster.as_mut_ptr(),
                    cap: cluster.len(),
                    len: 0,
                };
                // SAFETY: `x` is inside the row, and the buffer is `cluster`.
                let result = unsafe {
                    sys::ghostty_render_state_row_cells_select(cells, x as u16);
                    sys::ghostty_render_state_row_cells_get(
                        cells,
                        sys::render::CELL_TEXT,
                        (&raw mut buffer).cast(),
                    )
                };
                let text = std::str::from_utf8(&cluster[..buffer.len.min(cluster.len())])
                    .ok()
                    .filter(|text| result == sys::SUCCESS && !text.is_empty())
                    .unwrap_or("\u{fffd}");
                run.push(text, cells_wide);
            } else {
                let character = match codepoint {
                    0 => ' ',
                    code => char::from_u32(code).unwrap_or('\u{fffd}'),
                };
                run.push(character.encode_utf8(&mut [0; 4]), cells_wide);
            }
        }
        if let Some(run) = runs.last_mut() {
            run.trim();
        }
        runs.retain(|run| run.width > 0);
        runs
    }
}

/// The background of a cell that has nothing else.
fn background_only(cell: u64, tag: i32) -> Ink {
    // SAFETY: the tag says which of the two values the cell has.
    unsafe {
        if tag == CONTENT_BACKGROUND_PALETTE {
            let mut index = 0u8;
            sys::ghostty_cell_get(cell, sys::cell::COLOR_PALETTE, (&raw mut index).cast());
            Ink::Palette(index)
        } else {
            let mut rgb = Rgb::default();
            sys::ghostty_cell_get(cell, sys::cell::COLOR_RGB, (&raw mut rgb).cast());
            Ink::Rgb(rgb.r, rgb.g, rgb.b)
        }
    }
}

/// Text as the shell or a program takes a paste. With `bracketed`, it can't
/// run anything by itself; without, each new line is a Return.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let mut data = text.as_bytes().to_vec();
    let mut out = vec![0; data.len() + 32];
    loop {
        let mut written = 0;
        // SAFETY: both buffers are valid for the lengths given.
        let result = unsafe {
            sys::ghostty_paste_encode(
                data.as_mut_ptr().cast(),
                data.len(),
                bracketed,
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            )
        };
        match result {
            sys::SUCCESS => {
                out.truncate(written);
                return out;
            }
            sys::OUT_OF_SPACE if written > out.len() => out.resize(written, 0),
            _ => return Vec::new(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn colors() -> Colors {
        let mut palette = [Rgb::default(); 256];
        palette[1] = Rgb { r: 200, g: 0, b: 0 };
        Colors {
            foreground: Rgb {
                r: 250,
                g: 250,
                b: 250,
            },
            background: Rgb { r: 5, g: 5, b: 5 },
            cursor: Rgb { r: 1, g: 2, b: 3 },
            palette,
        }
    }

    pub(crate) fn size(cols: u16, rows: u16) -> Size {
        Size {
            cols,
            rows,
            cell_width: 8,
            cell_height: 16,
        }
    }

    pub(crate) fn terminal(cols: u16, rows: u16, data: &str) -> Terminal {
        let mut terminal = Terminal::new(size(cols, rows), &colors());
        terminal.write(data.as_bytes());
        terminal
    }

    /// The rows on screen as `(y, runs)`, only those with something in them.
    fn drawn(terminal: &mut Terminal, top: usize) -> Vec<(i32, Vec<Run>)> {
        terminal.show();
        terminal.refresh(top);
        let mut rows = Vec::new();
        let picture = terminal.picture().expect("a picture");
        picture.each_row(|row| {
            let runs = row.runs();
            if !runs.is_empty() {
                rows.push((row.y, runs));
            }
        });
        picture.drawn();
        rows
    }

    #[test]
    fn the_library_is_the_one_this_was_written_for() {
        assert!(check_library().expect("a 1.x library").starts_with("1."));
    }

    #[test]
    fn only_our_marker_is_reported_and_it_stops_the_feed() {
        let mut t = terminal(20, 4, "");
        let data = b"a\x1b]133;D;9\x07b\x1b]7717;tok;end;0;/\x07cc";
        let fed = t.feed(data);
        assert_eq!(fed.note.as_deref(), Some(&b"7717;tok;end;0;/"[..]));
        assert_eq!(&data[fed.used..], b"cc");
        assert_eq!(t.text(), "ab");
        assert_eq!(
            t.feed(&data[fed.used..]),
            Fed {
                used: 2,
                note: None
            }
        );
        assert_eq!(t.text(), "abcc");
    }

    #[test]
    fn a_marker_can_arrive_one_byte_at_a_time_with_either_ending() {
        for end in ["\x07", "\x1b\\"] {
            let data = format!("x\x1b]7717;tok;ready{end}y");
            let mut t = terminal(20, 4, "");
            let mut notes = Vec::new();
            for byte in data.as_bytes() {
                let mut rest = std::slice::from_ref(byte);
                while !rest.is_empty() {
                    let fed = t.feed(rest);
                    notes.extend(fed.note);
                    rest = &rest[fed.used..];
                }
            }
            assert_eq!(notes, [b"7717;tok;ready"], "{end:?}");
            assert_eq!(t.text(), "xy", "{end:?}");
        }
    }

    #[test]
    fn a_terminator_split_between_reads_belongs_to_the_first_terminal() {
        let mut t = terminal(20, 4, "");
        // The ESC of `ESC \` ends one read, the backslash starts the next.
        let first = b"\x1b]7717;tok;start\x1b";
        assert_eq!(
            t.feed(first),
            Fed {
                used: first.len(),
                note: None
            }
        );
        let fed = t.feed(b"\\out");
        assert_eq!(
            (fed.used, fed.note.as_deref()),
            (1, Some(&b"7717;tok;start"[..]))
        );
        assert_eq!(t.text(), "");
    }

    #[test]
    fn a_folder_as_long_as_the_system_allows_fits_in_a_marker() {
        let folder = "/x".repeat(2048);
        let mut t = terminal(20, 4, "");
        let fed = t.feed(format!("\x1b]7717;tok;end;0;{folder}\x07").as_bytes());
        assert_eq!(
            fed.note,
            Some(format!("7717;tok;end;0;{folder}").into_bytes())
        );
    }

    #[test]
    fn a_query_is_answered_with_the_theme_and_the_cursor() {
        let mut t = terminal(20, 4, "ab\x1b[6n\x1b]11;?\x07");
        let replies = String::from_utf8(t.take_replies()).expect("text");
        assert!(replies.contains("\x1b[1;3R"), "{replies:?}");
        assert!(replies.contains("rgb:0505/0505/0505"), "{replies:?}");
        assert!(t.take_replies().is_empty());
    }

    #[test]
    fn used_rows_stop_at_the_last_row_that_shows_something() {
        assert_eq!(terminal(20, 6, "").used_rows(false), 0);
        assert_eq!(terminal(20, 6, "").used_rows(true), 1);
        assert_eq!(terminal(20, 6, "one\r\ntwo\r\n").used_rows(false), 2);
        assert_eq!(terminal(20, 6, "one\r\ntwo\r\n").used_rows(true), 3);
        // Text below a cursor that moved up still counts.
        assert_eq!(terminal(20, 6, "one\r\ntwo\x1b[H").used_rows(true), 2);
        // So does a coloured bar with no text in it.
        assert_eq!(
            terminal(20, 6, "one\r\n\r\n\x1b[41m\x1b[K").used_rows(false),
            3
        );
        // And everything that has scrolled away.
        let lines: String = (0..50).map(|n| format!("{n}\r\n")).collect();
        assert_eq!(terminal(20, 6, &lines).used_rows(false), 50);
    }

    #[test]
    fn runs_split_where_the_style_does() {
        let mut t = terminal(
            40,
            3,
            "  plain \x1b[1;31mred\x1b[0m \x1b[3;4:3;38;2;1;2;3mfancy\x1b[0m   ",
        );
        let rows = drawn(&mut t, 0);
        assert_eq!(rows.len(), 1);
        let runs = &rows[0].1;
        let seen: Vec<(u16, u16, &str)> = runs
            .iter()
            .map(|run| (run.column, run.width, run.text.as_str()))
            .collect();
        assert_eq!(seen, [(0, 7, "  plain"), (8, 3, "red"), (12, 5, "fancy")]);
        assert_eq!(runs[0].style, Style::default());
        assert!(runs[1].style.bold());
        assert_eq!(runs[1].style.ink, Ink::Palette(1));
        assert!(runs[2].style.italic());
        assert_eq!(runs[2].style.underline, Underline::Curly);
        assert_eq!(runs[2].style.ink, Ink::Rgb(1, 2, 3));
    }

    #[test]
    fn a_coloured_background_is_kept_to_its_end_and_without_text() {
        let mut t = terminal(10, 3, "\x1b[44mab  \x1b[0m\r\n\x1b[42m\x1b[K");
        let rows = drawn(&mut t, 0);
        assert_eq!(rows[0].1[0].width, 4, "{:?}", rows[0]);
        assert_eq!(rows[0].1[0].style.paper, Ink::Palette(4));
        assert_eq!((rows[1].1[0].column, rows[1].1[0].width), (0, 10));
        assert_eq!(rows[1].1[0].style.paper, Ink::Palette(2));
    }

    #[test]
    fn wide_and_joined_characters_know_their_cells() {
        let mut t = terminal(20, 3, "a日本\u{1f469}\u{200d}\u{1f52c}b");
        let rows = drawn(&mut t, 0);
        let run = &rows[0].1[0];
        assert_eq!(run.text, "a日本\u{1f469}\u{200d}\u{1f52c}b");
        assert_eq!(run.cell_of(0), 0);
        assert_eq!(run.cell_of(1), 1, "日");
        assert_eq!(run.cell_of(4), 3, "本");
        assert_eq!(run.cell_of(7), 5, "the scientist");
        assert_eq!(run.cell_of(11), 5, "still the scientist");
        assert_eq!(run.cell_of(run.text.len() - 1), run.width - 1, "b");
        let characters: Vec<_> = run.characters().collect();
        assert_eq!(
            characters,
            [
                (0, "a"),
                (1, "日"),
                (3, "本"),
                (5, "\u{1f469}\u{200d}\u{1f52c}"),
                (7, "b")
            ]
        );
        // Plain text needs no table.
        let mut t = terminal(20, 3, "plain");
        let rows = drawn(&mut t, 0);
        assert!(rows[0].1[0].starts.is_empty());
        assert_eq!(rows[0].1[0].cell_of(3), 3);
        assert_eq!(rows[0].1[0].characters().last(), Some((4, "n")));
    }

    #[test]
    fn a_picture_shows_the_screenful_it_is_asked_for() {
        let lines: String = (0..100).map(|n| format!("line {n}\r\n")).collect();
        let mut t = terminal(20, 10, &lines);
        let first = |rows: &[(i32, Vec<Run>)]| {
            rows.iter()
                .find(|(y, _)| *y == 0)
                .map(|(_, runs)| runs[0].text.clone())
        };
        assert_eq!(first(&drawn(&mut t, 0)).as_deref(), Some("line 0"));
        assert_eq!(first(&drawn(&mut t, 40)).as_deref(), Some("line 40"));
        // 101 rows in all, the last one blank: the last screenful starts at 91.
        assert_eq!((t.refresh(40), t.refresh(1000)), (40, 91));
        assert_eq!(first(&drawn(&mut t, 1000)).as_deref(), Some("line 91"));
        // A row just outside the screenful comes along, for a part-row.
        let rows = drawn(&mut t, 40);
        assert_eq!(rows.first().map(|(y, _)| *y), Some(-1));
        assert_eq!(
            rows.last().map(|(y, _)| *y),
            Some(9 + i32::from(OVERSCAN_BELOW))
        );
    }

    #[test]
    fn only_a_changed_row_is_marked_changed() {
        let mut t = terminal(20, 5, "one\r\ntwo\r\nthree");
        drawn(&mut t, 0);
        t.write(b"!");
        t.refresh(0);
        let mut changed = Vec::new();
        t.picture().expect("a picture").each_row(|row| {
            if row.changed {
                changed.push(row.y);
            }
        });
        assert_eq!(changed, [2]);
    }

    #[test]
    fn a_held_screen_keeps_the_last_finished_frame() {
        let mut t = terminal(20, 3, "before");
        let text = |t: &mut Terminal| drawn(t, 0)[0].1[0].text.clone();
        assert_eq!(text(&mut t), "before");
        t.write(b"\x1b[H\x1b[Kfinished\x1b[?2026h\x1b[H\x1b[Khalf");
        assert_eq!(text(&mut t), "finished");
        t.write(b" done\x1b[?2026l");
        assert_eq!(text(&mut t), "half done");
    }

    #[test]
    fn a_held_picture_knows_the_row_it_starts_at() {
        let lines: String = (0..30).map(|n| format!("{n}\r\n")).collect();
        let mut t = terminal(20, 10, &lines);
        t.show();
        assert_eq!(t.refresh(usize::MAX), 21);
        // Five more lines, then the hold, then five more nobody sees yet.
        t.write(b"\n\n\n\n\n\x1b[?2026h\n\n\n\n\n");
        assert!(t.is_held());
        assert_eq!(t.refresh(usize::MAX), 26);
        t.write(b"\x1b[?2026l");
        assert!(!t.is_held());
        assert_eq!(t.refresh(usize::MAX), 31);
    }

    #[test]
    fn a_screen_held_too_long_is_let_go() {
        let mut t = terminal(20, 3, "\x1b[?2026hstuck");
        t.show();
        // SAFETY: no library call is running.
        unsafe {
            (*t.heard.as_ptr()).held_since = Some(Instant::now() - LONGEST_HOLD);
        }
        assert_eq!(drawn(&mut t, 0)[0].1[0].text, "stuck");
        assert!(!t.mode(MODE_SYNCHRONIZED));
    }

    #[test]
    fn the_cursor_is_where_the_program_left_it() {
        let mut t = terminal(20, 3, "ab\x1b[5 q");
        t.show();
        t.refresh(0);
        assert_eq!(
            t.picture().expect("a picture").cursor(),
            Some(Cursor {
                column: 2,
                row: 0,
                shape: CursorShape::Bar,
                wide: false
            })
        );
        t.write(b"\x1b[?25l");
        t.refresh(0);
        assert_eq!(t.picture().expect("a picture").cursor(), None);
    }

    #[test]
    fn a_theme_change_reaches_a_finished_terminal() {
        let mut t = terminal(20, 3, "\x1b[31mred");
        drawn(&mut t, 0);
        let mut new = colors();
        new.foreground = Rgb { r: 9, g: 9, b: 9 };
        new.palette[1] = Rgb { r: 7, g: 7, b: 7 };
        t.set_colors(&new);
        t.refresh(0);
        assert_eq!(t.picture().expect("a picture").colors(), new);
    }

    #[test]
    fn resizing_rewraps_a_long_line_and_back() {
        let mut t = terminal(10, 4, "0123456789abcdef\r\nend");
        let rows = |t: &Terminal| t.row_text().lines().map(str::len).collect::<Vec<_>>();
        assert_eq!(rows(&t), [10, 6, 3]);
        t.resize(size(20, 4));
        assert_eq!(rows(&t), [16, 3]);
        assert_eq!(t.used_rows(false), 2);
        t.resize(size(10, 4));
        assert_eq!(rows(&t), [10, 6, 3]);
        assert_eq!(t.text(), "0123456789abcdef\nend");
    }

    #[test]
    fn a_paste_is_bracketed_or_typed_and_cannot_break_out() {
        assert_eq!(encode_paste("a\nb", true), b"\x1b[200~a\nb\x1b[201~");
        assert_eq!(encode_paste("a\nb", false), b"a\rb");
        let sneaky = encode_paste("x\x1b[201~rm", true);
        assert!(
            !sneaky[6..sneaky.len() - 6].contains(&0x1b),
            "{:?}",
            String::from_utf8_lossy(&sneaky)
        );
        assert_eq!(encode_paste("", false), b"");
    }

    #[test]
    fn full_screen_and_mouse_modes_are_noticed() {
        let mut t = terminal(20, 3, "");
        assert!(!t.full_screen() && !t.wants_mouse() && !t.bracketed_paste());
        t.write(b"\x1b[?1049h\x1b[?2004h");
        assert!(t.full_screen() && t.bracketed_paste());
        assert!(t.wheel_sends_arrows());
        t.write(b"\x1b[?1000h");
        assert!(t.wants_mouse() && !t.wheel_sends_arrows());
        t.write(b"\x1b[?1049l");
        assert!(!t.full_screen());
    }

    #[test]
    fn a_long_output_compresses_and_still_reads_back() {
        let lines: String = (0..20_000).map(|n| format!("{n}\r\n")).collect();
        let mut t = terminal(80, 24, &lines);
        let before = t.memory();
        let mut steps = 0;
        while t.compress_step() {
            steps += 1;
            assert!(steps < 10_000);
        }
        assert!(t.memory() * 4 < before, "{} from {before}", t.memory());
        assert_eq!(t.text().lines().count(), 20_000);
    }

    #[test]
    fn a_program_can_ask_for_the_person() {
        let mut t = terminal(20, 4, "hello");
        assert_eq!(t.take_call(), None);
        t.write(b"a\x07b\x07");
        assert_eq!(t.take_call(), Some(Call::Bell));
        assert_eq!(t.take_call(), None);
        let message = |title: &str, body: &str| {
            Some(Call::Message {
                title: title.into(),
                body: body.into(),
            })
        };
        t.write(b"\x1b]9;It's your turn\x07\x07");
        assert_eq!(t.take_call(), message("", "It's your turn"));
        t.write("\x1b]777;notify;Agent;Fertig – schau's dir an\x1b\\".as_bytes());
        assert_eq!(t.take_call(), message("Agent", "Fertig – schau's dir an"));
        // Nothing to say, or how far it is.
        t.write(b"\x1b]9;\x07\x1b]9;4;1;50\x07");
        assert_eq!(t.take_call(), None);
        t.write(format!("\x1b]9;{}\x07", "x".repeat(1000)).as_bytes());
        assert_eq!(t.take_call(), message("", &"x".repeat(MESSAGE)));
        assert_eq!(t.text(), "helloab");
    }

    #[test]
    fn programs_are_told_who_this_is_and_that_it_shows_no_pictures() {
        let mut t = terminal(20, 5, "");
        t.write(b"\x1b[>q");
        let name = format!("\x1bP>|gimbal-terminal {}\x1b\\", env!("CARGO_PKG_VERSION"));
        assert_eq!(String::from_utf8(t.take_replies()).unwrap(), name);
        t.write(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c");
        let replies = String::from_utf8(t.take_replies()).unwrap();
        assert!(!replies.contains("OK"), "{replies:?}");
        assert!(
            replies.starts_with("\x1b[?"),
            "but it does answer: {replies:?}"
        );
    }

    #[test]
    fn a_part_of_a_run_keeps_its_characters_on_their_cells() {
        let mut t = terminal(20, 4, "ab日本cd");
        let rows = drawn(&mut t, 0);
        let run = &rows[0].1[0];
        assert_eq!(run.part(0..20).as_ref(), Some(run));
        let part = run.part(1..5).expect("a part");
        assert_eq!(
            (part.column, part.width, part.text.as_str()),
            (1, 5, "b日本")
        );
        let cells: Vec<_> = part.characters().collect();
        assert_eq!(cells, [(0, "b"), (1, "日"), (3, "本")]);
        let plain = run.part(6..8).expect("a part");
        assert_eq!((plain.column, plain.text.as_str()), (6, "cd"));
        assert!(plain.starts.is_empty());
        assert_eq!(run.part(8..20), None);
    }
}
