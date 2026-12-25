// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/input.rs
//! Keys on their way to a program: what GTK says about a key press, put as the
//! terminal wants it.

use gtk::gdk;
use gtk::glib::translate::IntoGlib;
use gtk::prelude::*;

use gterm_engine::keys::{Action, KeyPress, Mods};

/// One key press or release, without the GTK event it came from, so that tests
/// can make one.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub action: Action,
    /// The hardware code.
    pub keycode: u32,
    pub key: gdk::Key,
    pub mods: gdk::ModifierType,
    /// The modifiers that went into choosing `key`.
    pub consumed: gdk::ModifierType,
    /// The same key with nothing held.
    pub unshifted: Option<char>,
}

impl Stroke {
    pub fn of(event: &gdk::KeyEvent, action: Action) -> Self {
        let keycode = event.keycode();
        let unshifted = event
            .display()
            .and_then(|display| {
                display.translate_key(keycode, gdk::ModifierType::empty(), event.layout() as i32)
            })
            .and_then(|(key, ..)| key.to_unicode());
        Self {
            action,
            keycode,
            key: event.keyval(),
            mods: event.modifier_state(),
            consumed: event.consumed_modifiers(),
            unshifted,
        }
    }

    /// The character this key types by itself, before Ctrl or Alt change what
    /// is sent.
    pub fn text(&self) -> String {
        self.key
            .to_unicode()
            .filter(|character| !character.is_control())
            .map(String::from)
            .unwrap_or_default()
    }

    /// As the encoder takes it. `text` is what an input method made of it, or
    /// [`Self::text`].
    pub fn press<'a>(&self, text: &'a str) -> KeyPress<'a> {
        KeyPress {
            action: self.action,
            keycode: self.keycode,
            keyval: self.key.into_glib(),
            mods: mods(self.mods),
            consumed: mods(self.consumed),
            text,
            unshifted: self.unshifted,
            composing: false,
        }
    }
}

/// Ctrl+C, also with a layout that has no C there.
pub fn is_ctrl_c(event: &gdk::KeyEvent) -> bool {
    event.matches(gdk::Key::c, gdk::ModifierType::CONTROL_MASK) != gdk::KeyMatch::None
}

pub fn mods(state: gdk::ModifierType) -> Mods {
    use gdk::ModifierType as M;
    Mods::default()
        .with(Mods::SHIFT, state.contains(M::SHIFT_MASK))
        .with(Mods::CTRL, state.contains(M::CONTROL_MASK))
        .with(Mods::ALT, state.contains(M::ALT_MASK))
        .with(Mods::SUPER, state.contains(M::SUPER_MASK))
        .with(Mods::CAPS_LOCK, state.contains(M::LOCK_MASK))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdk::ModifierType as M;

    fn stroke(key: gdk::Key, mods: M) -> Stroke {
        Stroke {
            action: Action::Press,
            keycode: 38,
            key,
            mods,
            consumed: M::empty(),
            unshifted: None,
        }
    }

    #[test]
    fn only_keys_that_type_have_text() {
        assert_eq!(stroke(gdk::Key::a, M::empty()).text(), "a");
        assert_eq!(stroke(gdk::Key::eacute, M::empty()).text(), "é");
        for key in [
            gdk::Key::Return,
            gdk::Key::Tab,
            gdk::Key::Escape,
            gdk::Key::BackSpace,
        ] {
            assert_eq!(stroke(key, M::empty()).text(), "", "{key:?}");
        }
        assert_eq!(stroke(gdk::Key::Up, M::empty()).text(), "");
    }
}
