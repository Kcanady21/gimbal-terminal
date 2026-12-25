// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/keys.rs
#![allow(unsafe_code)]
//! Turning a key press into what a program reads.
//!
//! The library does the encoding, from the modes the program has set: plain
//! xterm sequences, or the Kitty keyboard protocol, which tells Shift+Enter
//! from Enter. This module gives it the physical key, by the names of the W3C's
//! KeyboardEvent codes.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};

use crate::sys::{self, Handle};
use crate::vt::Terminal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Release,
    Press,
    Repeat,
}

/// Modifier keys, as key/event.h's bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods(u16);

impl Mods {
    pub const SHIFT: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const SUPER: Self = Self(1 << 3);
    pub const CAPS_LOCK: Self = Self(1 << 4);
    pub const NUM_LOCK: Self = Self(1 << 5);

    pub fn with(self, other: Self, on: bool) -> Self {
        if on { Self(self.0 | other.0) } else { self }
    }

    pub(crate) fn bits(self) -> u16 {
        self.0
    }

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// One key event, as the window system reports it.
#[derive(Clone, Copy, Debug)]
pub struct KeyPress<'a> {
    pub action: Action,
    /// The hardware code: evdev's, plus 8, which is XKB's.
    pub keycode: u32,
    /// The XKB symbol, which carries remaps such as Caps Lock as Escape.
    pub keyval: u32,
    pub mods: Mods,
    /// Modifiers already used to make `text`: Shift, for a capital letter.
    pub consumed: Mods,
    /// What the key types, before Ctrl or Alt change it.
    pub text: &'a str,
    /// What the key types with no modifier at all.
    pub unshifted: Option<char>,
    /// The input method is in the middle of a character.
    pub composing: bool,
}

pub struct Keys {
    encoder: NonNull<c_void>,
    event: NonNull<c_void>,
}

impl Default for Keys {
    fn default() -> Self {
        Self::new()
    }
}

impl Keys {
    pub fn new() -> Self {
        let make = |new: unsafe extern "C" fn(*const c_void, *mut Handle) -> i32| {
            let mut raw = null_mut();
            // SAFETY: both take an allocator and fill a handle.
            unsafe { new(null(), &mut raw) };
            NonNull::new(raw).expect("libghostty-vt has no memory")
        };
        Self {
            encoder: make(sys::ghostty_key_encoder_new),
            event: make(sys::ghostty_key_event_new),
        }
    }

    /// The bytes for `key`, in the modes `terminal`'s program has set. Empty
    /// for a key that sends nothing, such as Shift alone.
    pub fn encode(&mut self, terminal: &Terminal, key: &KeyPress<'_>) -> Vec<u8> {
        let event = self.event.as_ptr();
        let action = match key.action {
            Action::Release => 0,
            Action::Press => 1,
            Action::Repeat => 2,
        };
        let code = key_code(key.keycode, key.keyval);
        // The library wants no control characters here. It makes those itself.
        let text = if key.text.chars().any(char::is_control) {
            ""
        } else {
            key.text
        };
        let mut out = vec![0; 128];
        // SAFETY: live handles. The event keeps `text`'s pointer, so it is
        // taken back below before `text` goes.
        unsafe {
            sys::ghostty_key_encoder_set_from_terminal(self.encoder.as_ptr(), terminal.handle());
            sys::ghostty_key_event_set_action(event, action);
            sys::ghostty_key_event_set_key(event, code);
            sys::ghostty_key_event_set_mods(event, key.mods.0);
            sys::ghostty_key_event_set_consumed_mods(event, key.consumed.0);
            sys::ghostty_key_event_set_composing(event, key.composing);
            sys::ghostty_key_event_set_unshifted_codepoint(
                event,
                key.unshifted.map_or(0, u32::from),
            );
            sys::ghostty_key_event_set_utf8(
                event,
                sys::Str {
                    ptr: text.as_ptr(),
                    len: text.len(),
                },
            );
            let mut written = 0;
            let mut result = sys::ghostty_key_encoder_encode(
                self.encoder.as_ptr(),
                event,
                out.as_mut_ptr(),
                out.len(),
                &mut written,
            );
            if result == sys::OUT_OF_SPACE {
                out.resize(written, 0);
                result = sys::ghostty_key_encoder_encode(
                    self.encoder.as_ptr(),
                    event,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut written,
                );
            }
            sys::ghostty_key_event_set_utf8(
                event,
                sys::Str {
                    ptr: null(),
                    len: 0,
                },
            );
            out.truncate(if result == sys::SUCCESS { written } else { 0 });
        }
        out
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        // SAFETY: each is freed once.
        unsafe {
            sys::ghostty_key_event_free(self.event.as_ptr());
            sys::ghostty_key_encoder_free(self.encoder.as_ptr());
        }
    }
}

/// The library's key for a press. Keys that do something, rather than type,
/// go by their symbol, so a remap in the keyboard settings counts. The others
/// go by where they are.
fn key_code(keycode: u32, keyval: u32) -> i32 {
    by_symbol(keyval)
        .or_else(|| by_place(keycode.checked_sub(8)?))
        .unwrap_or(0)
}

/// XKB symbols (xkbcommon-keysyms.h) of keys that don't type.
fn by_symbol(keyval: u32) -> Option<i32> {
    Some(match keyval {
        0xff08 => 53,                                      // BackSpace
        0xff09 | 0xfe20 => 64,                             // Tab, and Shift+Tab
        0xff0d => 58,                                      // Return
        0xff13 => 150,                                     // Pause
        0xff14 => 149,                                     // Scroll_Lock
        0xff1b => 120,                                     // Escape
        0xff50 => 71,                                      // Home
        0xff51 => 76,                                      // Left
        0xff52 => 78,                                      // Up
        0xff53 => 77,                                      // Right
        0xff54 => 75,                                      // Down
        0xff55 => 74,                                      // Page_Up
        0xff56 => 73,                                      // Page_Down
        0xff57 => 69,                                      // End
        0xff61 => 148,                                     // Print
        0xff63 => 72,                                      // Insert
        0xff67 => 55,                                      // Menu
        0xff7f => 79,                                      // Num_Lock
        0xff8d => 97,                                      // KP_Enter
        0xff95 => 114,                                     // KP_Home
        0xff96 => 112,                                     // KP_Left
        0xff97 => 109,                                     // KP_Up
        0xff98 => 111,                                     // KP_Right
        0xff99 => 110,                                     // KP_Down
        0xff9a => 118,                                     // KP_Page_Up
        0xff9b => 119,                                     // KP_Page_Down
        0xff9c => 115,                                     // KP_End
        0xff9d => 113,                                     // KP_Begin
        0xff9e => 116,                                     // KP_Insert
        0xff9f => 117,                                     // KP_Delete
        0xffbe..=0xffd6 => 121 + (keyval - 0xffbe) as i32, // F1 to F25
        0xffe1 => 61,                                      // Shift_L
        0xffe2 => 62,                                      // Shift_R
        0xffe3 => 56,                                      // Control_L
        0xffe4 => 57,                                      // Control_R
        0xffe5 => 54,                                      // Caps_Lock
        0xffe7 | 0xffeb => 59,                             // Meta_L, Super_L
        0xffe8 | 0xffec => 60,                             // Meta_R, Super_R
        0xffe9 => 51,                                      // Alt_L
        0xffea | 0xfe03 => 52,                             // Alt_R, AltGr
        0xffff => 68,                                      // Delete
        _ => return None,
    })
}

/// evdev's codes (linux/input-event-codes.h) of the keys that type.
fn by_place(evdev: u32) -> Option<i32> {
    Some(match evdev {
        2..=10 => 7 + (evdev - 2) as i32, // 1 to 9
        11 => 6,                          // 0
        12 => 46,                         // -
        13 => 16,                         // =
        // The rows of letters, left to right.
        16..=25 => [36, 42, 24, 37, 39, 44, 40, 28, 34, 35][(evdev - 16) as usize],
        26 => 3, // [
        27 => 4, // ]
        30..=38 => [20, 38, 23, 25, 26, 27, 29, 30, 31][(evdev - 30) as usize],
        39 => 49, // ;
        40 => 48, // '
        41 => 1,  // `
        43 => 2,  // \
        44..=50 => [45, 43, 22, 41, 21, 33, 32][(evdev - 44) as usize],
        51 => 5,                             // ,
        52 => 47,                            // .
        53 => 50,                            // /
        55 => 104,                           // keypad *
        57 => 63,                            // space
        71..=73 => 87 + (evdev - 71) as i32, // keypad 7 to 9
        74 => 107,                           // keypad -
        75..=77 => 84 + (evdev - 75) as i32, // keypad 4 to 6
        78 => 90,                            // keypad +
        79..=81 => 81 + (evdev - 79) as i32, // keypad 1 to 3
        82 => 80,                            // keypad 0
        83 => 95,                            // keypad .
        86 => 17,                            // the key beside a short left Shift
        89 => 18,                            // Japanese ro
        92 => 65,                            // Convert
        93 => 66,                            // Katakana/Hiragana
        94 => 67,                            // Non-convert
        98 => 96,                            // keypad /
        117 => 98,                           // keypad =
        121 => 94,                           // keypad ,
        124 => 19,                           // yen
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::{Colors, Rgb, Size};

    fn terminal(modes: &str) -> Terminal {
        let zero = Rgb::default();
        let mut terminal = Terminal::new(
            Size {
                cols: 20,
                rows: 4,
                cell_width: 8,
                cell_height: 16,
            },
            &Colors {
                foreground: zero,
                background: zero,
                cursor: zero,
                palette: [zero; 256],
            },
        );
        terminal.write(modes.as_bytes());
        terminal
    }

    const NONE: Mods = Mods(0);

    /// A press by evdev code and symbol, as text.
    fn press(modes: &str, evdev: u32, keyval: u32, mods: Mods, text: &str) -> String {
        let key = KeyPress {
            action: Action::Press,
            keycode: evdev + 8,
            keyval,
            mods,
            consumed: Mods::default().with(
                Mods::SHIFT,
                mods.has(Mods::SHIFT) && !text.is_empty() && !mods.has(Mods::CTRL),
            ),
            text,
            unshifted: text.to_lowercase().chars().next(),
            composing: false,
        };
        String::from_utf8(Keys::new().encode(&terminal(modes), &key)).expect("text")
    }

    #[test]
    fn text_goes_through_as_it_is() {
        assert_eq!(press("", 30, 'a' as u32, NONE, "a"), "a");
        assert_eq!(press("", 30, 'A' as u32, Mods::SHIFT, "A"), "A");
        assert_eq!(press("", 18, 0xe9, NONE, "é"), "é");
        assert_eq!(press("", 57, ' ' as u32, NONE, " "), " ");
    }

    #[test]
    fn control_and_alt_keys_are_what_programs_expect() {
        assert_eq!(press("", 46, 'c' as u32, Mods::CTRL, "c"), "\x03");
        assert_eq!(press("", 32, 'd' as u32, Mods::CTRL, "d"), "\x04");
        assert_eq!(press("", 44, 'z' as u32, Mods::CTRL, "z"), "\x1a");
        assert_eq!(press("", 43, '\\' as u32, Mods::CTRL, "\\"), "\x1c");
        assert_eq!(press("", 57, ' ' as u32, Mods::CTRL, " "), "\0");
        assert_eq!(press("", 48, 'b' as u32, Mods::ALT, "b"), "\x1bb");
    }

    #[test]
    fn keys_that_do_not_type_have_their_sequences() {
        assert_eq!(press("", 28, 0xff0d, NONE, "\r"), "\r");
        assert_eq!(press("", 15, 0xff09, NONE, "\t"), "\t");
        assert_eq!(press("", 15, 0xfe20, Mods::SHIFT, ""), "\x1b[Z");
        assert_eq!(press("", 1, 0xff1b, NONE, "\x1b"), "\x1b");
        assert_eq!(press("", 14, 0xff08, NONE, "\x08"), "\x7f");
        assert_eq!(press("", 103, 0xff52, NONE, ""), "\x1b[A");
        assert_eq!(press("", 103, 0xff52, Mods::CTRL, ""), "\x1b[1;5A");
        assert_eq!(press("", 111, 0xffff, NONE, ""), "\x1b[3~");
        assert_eq!(press("", 104, 0xff55, NONE, ""), "\x1b[5~");
        assert_eq!(press("", 59, 0xffbe, NONE, ""), "\x1bOP");
        assert_eq!(press("", 88, 0xffc9, NONE, ""), "\x1b[24~");
        assert_eq!(press("", 42, 0xffe1, Mods::SHIFT, ""), "", "Shift alone");
    }

    #[test]
    fn the_programs_modes_are_followed() {
        // vim and less ask for application cursor keys.
        assert_eq!(press("\x1b[?1h", 103, 0xff52, NONE, ""), "\x1bOA");
        // The Kitty protocol: Shift+Enter and Escape are their own keys.
        let kitty = "\x1b[>1u";
        assert_eq!(press(kitty, 28, 0xff0d, NONE, "\r"), "\r");
        assert_eq!(press(kitty, 28, 0xff0d, Mods::SHIFT, "\r"), "\x1b[13;2u");
        assert_eq!(press(kitty, 1, 0xff1b, NONE, "\x1b"), "\x1b[27u");
    }

    #[test]
    fn a_remapped_key_counts_as_what_it_became() {
        // Caps Lock as Escape: the place is Caps Lock's, the symbol Escape's.
        assert_eq!(press("", 58, 0xff1b, NONE, "\x1b"), "\x1b");
        // The keypad with Num Lock off moves the cursor.
        assert_eq!(press("", 72, 0xff97, NONE, ""), "\x1b[A");
        // And with it on, it types.
        assert_eq!(press("", 72, 0xffb8, Mods::NUM_LOCK, "8"), "8");
    }

    #[test]
    fn nothing_is_sent_while_a_character_is_being_composed() {
        let key = KeyPress {
            action: Action::Press,
            keycode: 30 + 8,
            keyval: 'a' as u32,
            mods: NONE,
            consumed: NONE,
            text: "a",
            unshifted: Some('a'),
            composing: true,
        };
        assert!(Keys::new().encode(&terminal(""), &key).is_empty());
    }

    #[test]
    fn every_letter_and_digit_has_its_own_key() {
        let mut codes: Vec<i32> = (0..128).filter_map(by_place).collect();
        let count = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), count, "no key is listed twice");
        for code in (6..=15).chain(20..=45).chain(80..=89) {
            assert!(codes.contains(&code), "{code}");
        }
    }
}
