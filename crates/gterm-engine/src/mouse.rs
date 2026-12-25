// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(unsafe_code)]
//! Turning what the mouse does into what a program reads.
//!
//! A program asks for the mouse, says how much of it it wants (presses, drags,
//! every movement) and in which form. The library keeps track of that and does
//! the encoding. Whoever calls this decides whether the program gets the event
//! at all: with Shift held, the person selects text.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};

use crate::keys::Mods;
use crate::sys::{self, Handle};
use crate::vt::Terminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press,
    Release,
    Move,
}

/// The numbers are mouse/event.h's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left = 1,
    Right = 2,
    Middle = 3,
    WheelUp = 4,
    WheelDown = 5,
    WheelLeft = 6,
    WheelRight = 7,
    Back = 8,
    Forward = 9,
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub action: Action,
    /// The one pressed or released, or held during a movement.
    pub button: Option<Button>,
    pub mods: Mods,
    /// In cells, from the top left corner of the program's screen.
    pub x: f64,
    pub y: f64,
}

pub struct Mouse {
    encoder: NonNull<c_void>,
    event: NonNull<c_void>,
}

impl Default for Mouse {
    fn default() -> Self {
        Self::new()
    }
}

impl Mouse {
    pub fn new() -> Self {
        let make = |new: unsafe extern "C" fn(*const c_void, *mut Handle) -> i32| {
            let mut raw = null_mut();
            // SAFETY: both take an allocator and fill a handle.
            unsafe { new(null(), &mut raw) };
            NonNull::new(raw).expect("libghostty-vt has no memory")
        };
        let mouse = Self {
            encoder: make(sys::ghostty_mouse_encoder_new),
            event: make(sys::ghostty_mouse_event_new),
        };
        // A movement inside one cell says nothing new.
        mouse.set(sys::mouse::TRACK_LAST_CELL, &true);
        mouse
    }

    fn set<T>(&self, option: i32, value: &T) {
        // SAFETY: private; each caller passes the type mouse/encoder.h gives.
        unsafe {
            sys::ghostty_mouse_encoder_set(
                self.encoder.as_ptr(),
                option,
                (value as *const T).cast(),
            );
        }
    }

    /// The bytes for `event`, as `terminal`'s program wants them. Empty if it
    /// has not asked for this kind.
    pub fn encode(&mut self, terminal: &Terminal, event: &Event) -> Vec<u8> {
        let size = terminal.size();
        let cell = (size.cell_width.max(1), size.cell_height.max(1));
        let screen = sys::MouseSize {
            size: size_of::<sys::MouseSize>(),
            width: u32::from(size.cols.max(1)) * cell.0,
            height: u32::from(size.rows.max(1)) * cell.1,
            cell_width: cell.0,
            cell_height: cell.1,
            padding: [0; 4],
        };
        let is_wheel = matches!(
            event.button,
            Some(Button::WheelUp | Button::WheelDown | Button::WheelLeft | Button::WheelRight)
        );
        let held = event.button.is_some() && !is_wheel && event.action != Action::Release;
        let action = match event.action {
            Action::Press => 0,
            Action::Release => 1,
            Action::Move => 2,
        };
        let position = sys::MousePosition {
            x: (event.x * f64::from(cell.0)) as f32,
            y: (event.y * f64::from(cell.1)) as f32,
        };
        let raw = self.event.as_ptr();
        let mut out = vec![0; 128];
        let mut written = 0;
        // SAFETY: live handles, and a sized struct in `screen`.
        let result = unsafe {
            sys::ghostty_mouse_encoder_set_from_terminal(self.encoder.as_ptr(), terminal.handle());
            self.set(sys::mouse::SIZE, &screen);
            self.set(sys::mouse::ANY_BUTTON_PRESSED, &held);
            sys::ghostty_mouse_event_set_action(raw, action);
            match event.button {
                Some(button) => sys::ghostty_mouse_event_set_button(raw, button as i32),
                None => sys::ghostty_mouse_event_clear_button(raw),
            };
            sys::ghostty_mouse_event_set_mods(raw, event.mods.bits());
            sys::ghostty_mouse_event_set_position(raw, position);
            sys::ghostty_mouse_encoder_encode(
                self.encoder.as_ptr(),
                raw,
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            )
        };
        out.truncate(if result == sys::SUCCESS { written } else { 0 });
        out
    }
}

impl Drop for Mouse {
    fn drop(&mut self) {
        // SAFETY: each is freed once.
        unsafe {
            sys::ghostty_mouse_event_free(self.event.as_ptr());
            sys::ghostty_mouse_encoder_free(self.encoder.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::tests::terminal;

    fn event(action: Action, button: Option<Button>, x: f64, y: f64) -> Event {
        Event {
            action,
            button,
            mods: Mods::default(),
            x,
            y,
        }
    }

    /// What a program that sent `asked` gets for these, one after the other.
    fn heard(asked: &str, events: &[Event]) -> Vec<String> {
        let t = terminal(80, 24, asked);
        let mut mouse = Mouse::new();
        events
            .iter()
            .map(|event| String::from_utf8_lossy(&mouse.encode(&t, event)).into_owned())
            .collect()
    }

    use Action::{Move, Press, Release};
    use Button::{Back, Left, Middle, Right, WheelDown, WheelUp};

    #[test]
    fn a_program_that_never_asked_hears_nothing() {
        let events = [
            event(Press, Some(Left), 3.5, 2.5),
            event(Press, Some(WheelUp), 3.5, 2.5),
        ];
        assert_eq!(heard("", &events), ["", ""]);
    }

    #[test]
    fn buttons_and_the_wheel_in_the_form_programs_use_today() {
        let events = [
            event(Press, Some(Left), 0.0, 0.0),
            event(Release, Some(Left), 4.9, 2.1),
            event(Press, Some(Middle), 4.0, 2.0),
            event(Press, Some(Right), 79.9, 23.9),
            event(Press, Some(WheelUp), 1.0, 1.0),
            event(Press, Some(WheelDown), 1.0, 1.0),
            event(Press, Some(Back), 1.0, 1.0),
        ];
        assert_eq!(
            heard("\x1b[?1000h\x1b[?1006h", &events),
            [
                "\x1b[<0;1;1M",
                "\x1b[<0;5;3m",
                "\x1b[<1;5;3M",
                "\x1b[<2;80;24M",
                "\x1b[<64;2;2M",
                "\x1b[<65;2;2M",
                "\x1b[<128;2;2M",
            ]
        );
    }

    #[test]
    fn a_drag_and_a_movement_only_for_those_who_asked() {
        let events = [
            event(Move, None, 1.0, 1.0),
            event(Press, Some(Left), 1.0, 1.0),
            event(Move, Some(Left), 2.0, 1.0),
            event(Move, Some(Left), 2.6, 1.4),
        ];
        let sgr = |mode: &str| heard(&format!("\x1b[?{mode}h\x1b[?1006h"), &events);
        assert_eq!(sgr("1000"), ["", "\x1b[<0;2;2M", "", ""]);
        // The last one is still in the same cell.
        assert_eq!(sgr("1002"), ["", "\x1b[<0;2;2M", "\x1b[<32;3;2M", ""]);
        assert_eq!(
            sgr("1003"),
            ["\x1b[<35;2;2M", "\x1b[<0;2;2M", "\x1b[<32;3;2M", ""]
        );
    }

    #[test]
    fn a_drag_that_leaves_the_screen_stays_at_its_edge() {
        let events = [
            event(Press, Some(Left), 1.0, 1.0),
            event(Move, Some(Left), -3.0, 40.0),
            event(Release, Some(Left), 200.0, -1.0),
        ];
        assert_eq!(
            heard("\x1b[?1002h\x1b[?1006h", &events),
            ["\x1b[<0;2;2M", "\x1b[<32;1;24M", "\x1b[<0;80;1m"]
        );
    }

    #[test]
    fn ctrl_and_the_old_form() {
        let mut press = event(Press, Some(Left), 4.0, 2.0);
        press.mods = Mods::default().with(Mods::CTRL, true);
        assert_eq!(heard("\x1b[?1000h\x1b[?1006h", &[press]), ["\x1b[<16;5;3M"]);
        // Three bytes, each 32 more than its value.
        assert_eq!(heard("\x1b[?1000h", &[press]), ["\x1b[M0%#"]);
    }
}
