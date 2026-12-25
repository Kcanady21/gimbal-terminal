// SPDX-License-Identifier: GPL-3.0-or-later
//! The mouse over the output. It selects text, unless the program that runs has
//! asked for it. Then the program gets it, and Shift is for selecting.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};

use gterm_engine::mouse::{Action, Button, Event, Mouse};

use super::input::{Stroke, mods};
use super::{Notice, TerminalTile};

/// Rows for one step of the wheel. A program moves this much for each step it
/// hears of, near enough, so a touchpad gives it one for as many rows.
const WHEEL_ROWS: f64 = 3.0;

/// What a button that is down does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Holding {
    #[default]
    Nothing,
    Selecting,
    /// It went down on a link, which opens if it also comes up there.
    Link,
    /// The program was told, and hears of its release too.
    Program(Button),
}

/// Whole steps out of small ones.
#[derive(Default)]
struct Steps(Cell<f64>);

impl Steps {
    /// Add `by`, and take the whole steps there are now.
    fn take(&self, by: f64) -> i32 {
        let before = self.0.get();
        let sum = if before * by < 0.0 { by } else { before + by };
        // Ten times 0.1 is not quite 1.
        let whole = (sum + sum.signum() * 1e-6).trunc();
        self.0.set(sum - whole);
        whole as i32
    }
}

#[derive(Default)]
pub struct Pointer {
    mouse: RefCell<Mouse>,
    holding: Cell<Holding>,
    /// How often the button went down in a row.
    clicks: Cell<i32>,
    /// Where it was last.
    at: Cell<(f64, f64)>,
    steps: Steps,
    /// It shows that the program has it.
    is_arrow: Cell<bool>,
}

fn button(number: u32) -> Option<Button> {
    Some(match number {
        gdk::BUTTON_PRIMARY => Button::Left,
        gdk::BUTTON_MIDDLE => Button::Middle,
        gdk::BUTTON_SECONDARY => Button::Right,
        8 => Button::Back,
        9 => Button::Forward,
        _ => return None,
    })
}

impl TerminalTile {
    pub(super) fn wire_pointer(self: &Rc<Self>) {
        self.output.set_cursor_from_name(Some("text"));
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |click, clicks, x, y| {
            if let Some(tile) = weak.upgrade() {
                let state = click.current_event_state();
                tile.pointer_pressed(click.current_button(), clicks, (x, y), state);
            }
        });
        let weak = Rc::downgrade(self);
        click.connect_released(move |click, _, x, y| {
            if let Some(tile) = weak.upgrade() {
                tile.pointer_released((x, y), click.current_event_state());
            }
        });
        // Something else took the mouse in the middle of it.
        let weak = Rc::downgrade(self);
        click.connect_cancel(move |click, _| {
            if let Some(tile) = weak.upgrade() {
                tile.pointer_released(tile.pointer.at.get(), click.current_event_state());
            }
        });
        self.output.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_enter(move |motion, x, y| {
            if let Some(tile) = weak.upgrade() {
                tile.pointer_moved((x, y), motion.current_event_state());
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |motion, x, y| {
            if let Some(tile) = weak.upgrade() {
                tile.pointer_moved((x, y), motion.current_event_state());
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.forget_link();
            }
        });
        self.output.add_controller(motion);
        self.output.set_has_tooltip(true);
        let weak = Rc::downgrade(self);
        self.output
            .connect_query_tooltip(move |_, x, y, _, tooltip| {
                let tip = weak
                    .upgrade()
                    .filter(|tile| tile.pointer.holding.get() == Holding::Nothing)
                    .and_then(|tile| tile.tip_at(x.into(), y.into()));
                tooltip.set_text(tip.as_deref());
                tip.is_some()
            });

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |wheel, dx, dy| {
            let took = weak.upgrade().is_some_and(|tile| {
                // Sideways is for the columns of the window.
                let state = wheel.current_event_state();
                dy.abs() > dx.abs() && tile.wheel(dy, wheel.unit(), state)
            });
            if took {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.output.add_controller(wheel);

        let weak = Rc::downgrade(self);
        self.output.connect_has_focus_notify(move |output| {
            if let Some(tile) = weak.upgrade() {
                tile.focus_changed(output.has_focus());
            }
        });
    }

    /// Where it was last.
    pub(super) fn pointer_at(&self) -> (f64, f64) {
        self.pointer.at.get()
    }

    pub(super) fn is_under_pointer(&self) -> bool {
        let flags = self.output.state_flags();
        flags.contains(gtk::StateFlags::PRELIGHT)
    }

    /// Keys such as Ctrl are held now, or no longer.
    pub fn modifiers_changed(self: &Rc<Self>, state: gdk::ModifierType) {
        if self.is_under_pointer() && self.pointer.holding.get() == Holding::Nothing {
            self.look_for_link(self.pointer_at(), state);
        }
    }

    /// Its shape says what a click does.
    pub(super) fn show_shape(&self) {
        let name = if self.shows_link() {
            "pointer"
        } else if self.pointer.is_arrow.get() {
            "default"
        } else {
            "text"
        };
        self.output.set_cursor_from_name(Some(name));
    }

    /// Where a point is on the running program's screen, in cells, if the
    /// program has asked for the mouse.
    pub(super) fn on_program(&self, (x, y): (f64, f64)) -> Option<(f64, f64)> {
        let session = self.session()?;
        let session = session.borrow();
        session
            .running()
            .filter(|block| block.screen.wants_mouse())?;
        self.output.on_program(&session, x, y)
    }

    /// The program this point belongs to. With Shift, the person selects.
    pub(super) fn program_at(
        &self,
        at: (f64, f64),
        state: gdk::ModifierType,
    ) -> Option<(f64, f64)> {
        self.on_program(at)
            .filter(|(_, y)| *y >= 0.0 && !state.contains(gdk::ModifierType::SHIFT_MASK))
    }

    pub(super) fn pointer_pressed(
        self: &Rc<Self>,
        number: u32,
        clicks: i32,
        at: (f64, f64),
        state: gdk::ModifierType,
    ) {
        self.pointer.at.set(at);
        self.focus();
        self.notify(Notice::Focused);
        let Some(button) = button(number) else {
            return;
        };
        if let Some(cell) = self.program_at(at, state) {
            self.output.deselect();
            self.pointer.holding.set(Holding::Program(button));
            self.tell_program(Action::Press, Some(button), cell, state);
            return;
        }
        match button {
            Button::Left if self.shows_link() => self.pointer.holding.set(Holding::Link),
            Button::Left => {
                self.pointer.holding.set(Holding::Selecting);
                self.pointer.clicks.set(clicks);
                // Shift only means "longer" where it isn't needed to select.
                let extend =
                    state.contains(gdk::ModifierType::SHIFT_MASK) && self.on_program(at).is_none();
                self.output.begin_selecting(at.0, at.1, clicks, extend);
                self.only_the_output_is_selected();
            }
            Button::Middle => {
                let allowed = gtk::Settings::default()
                    .is_some_and(|settings| settings.is_gtk_enable_primary_paste());
                if allowed {
                    self.paste_from(&self.output.primary_clipboard());
                }
            }
            Button::Right => self.notify(Notice::Menu(at.0 as i32, at.1 as i32)),
            _ => {}
        }
    }

    pub(super) fn pointer_moved(self: &Rc<Self>, at: (f64, f64), state: gdk::ModifierType) {
        self.pointer.at.set(at);
        match self.pointer.holding.get() {
            Holding::Selecting => {
                self.output.drag_selection(at.0, at.1);
                self.only_the_output_is_selected();
            }
            Holding::Program(button) => {
                if let Some(cell) = self.on_program(at) {
                    self.tell_program(Action::Move, Some(button), cell, state);
                }
            }
            Holding::Link => self.look_for_link(at, state),
            Holding::Nothing => {
                self.look_for_link(at, state);
                let cell = self.program_at(at, state);
                if self.pointer.is_arrow.replace(cell.is_some()) != cell.is_some() {
                    self.show_shape();
                }
                if let Some(cell) = cell {
                    self.tell_program(Action::Move, None, cell, state);
                }
            }
        }
    }

    pub(super) fn pointer_released(self: &Rc<Self>, at: (f64, f64), state: gdk::ModifierType) {
        self.pointer.at.set(at);
        match self.pointer.holding.take() {
            Holding::Nothing => {}
            Holding::Link => self.open_shown(),
            Holding::Selecting => {
                self.output.end_selecting();
                if let Some(text) = self.output.selected_text() {
                    self.output.primary_clipboard().set_text(&text);
                } else if self.pointer.clicks.get() == 1 {
                    self.clicked(at.1);
                    self.open_at(at, state);
                }
            }
            Holding::Program(button) => {
                if let Some(cell) = self.on_program(at) {
                    self.tell_program(Action::Release, Some(button), cell, state);
                }
            }
        }
    }

    /// A click that selected nothing. On a heading it marks the block, or opens
    /// it if it's folded, and anywhere else it takes the mark away.
    fn clicked(&self, y: f64) {
        let header = self.output.sizes().header;
        let on_heading = self
            .output
            .under(y)
            .filter(|under| under.is_command && y < under.top + header);
        match on_heading {
            Some(under) if under.folded => {
                self.act_on(under.id, || self.notify(Notice::Command("block.fold")));
            }
            Some(under) if self.output.marked() != Some(under.id) => {
                self.output.mark(Some(under.id));
                self.only_the_output_is_selected();
            }
            _ => self.output.mark(None),
        }
    }

    /// It selects something, or a program has it.
    pub(super) fn pointer_is_busy(&self) -> bool {
        self.pointer.holding.get() != Holding::Nothing || self.pointer.is_arrow.get()
    }

    /// There is one selection in a terminal, or one marked block, so it's clear
    /// what gets copied.
    pub(super) fn only_the_output_is_selected(&self) {
        let buffer = self.view.buffer();
        let has_one = self.output.has_selection() || self.output.marked().is_some();
        if has_one && buffer.has_selection() {
            buffer.place_cursor(&buffer.iter_at_mark(&buffer.get_insert()));
        }
    }

    fn tell_program(
        &self,
        action: Action,
        button: Option<Button>,
        (x, y): (f64, f64),
        state: gdk::ModifierType,
    ) {
        let Some(session) = self.session() else {
            return;
        };
        let mut session = session.borrow_mut();
        let Some(block) = session.running() else {
            return;
        };
        let event = Event {
            action,
            button,
            mods: mods(state),
            x,
            y,
        };
        let bytes = self
            .pointer
            .mouse
            .borrow_mut()
            .encode(&block.screen, &event);
        if bytes.is_empty() {
            return;
        }
        session.type_keys(bytes, "");
        drop(session);
        // The next frame waits a moment for the answer. Most programs have none
        // to a pointer that only passes over them.
        if button.is_some() {
            self.output.note_key();
        }
    }

    /// The wheel over a program that has asked for the mouse, or over a
    /// full-screen one, moves inside it. True if it was used.
    pub(super) fn wheel(&self, dy: f64, unit: gdk::ScrollUnit, state: gdk::ModifierType) -> bool {
        let rows = match unit {
            gdk::ScrollUnit::Surface => dy / self.output.sizes().cell_height,
            _ => dy * WHEEL_ROWS,
        };
        if let Some(cell) = self.program_at(self.pointer.at.get(), state) {
            let steps = self.pointer.steps.take(rows / WHEEL_ROWS);
            let button = if steps < 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            for _ in 0..steps.abs() {
                self.tell_program(Action::Press, Some(button), cell, state);
            }
            return true;
        }
        let arrows = self.session().is_some_and(|session| {
            session
                .borrow()
                .running()
                .is_some_and(|block| block.screen.wheel_sends_arrows())
        });
        if !arrows {
            return false;
        }
        let steps = self.pointer.steps.take(rows);
        let stroke = Stroke {
            action: gterm_engine::keys::Action::Press,
            keycode: 0,
            key: if steps < 0 {
                gdk::Key::Up
            } else {
                gdk::Key::Down
            },
            mods: gdk::ModifierType::empty(),
            consumed: gdk::ModifierType::empty(),
            unshifted: None,
        };
        for _ in 0..steps.abs() {
            self.stroke(&stroke, "");
        }
        true
    }

    /// Tell a program that wants to know (DEC mode 1004).
    pub(super) fn focus_changed(&self, has_focus: bool) {
        let Some(session) = self.session() else {
            return;
        };
        let mut session = session.borrow_mut();
        let wants = session
            .running()
            .is_some_and(|block| block.screen.wants_focus());
        if wants {
            let news = if has_focus { b"\x1b[I" } else { b"\x1b[O" };
            session.type_keys(news.to_vec(), "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_steps_add_up_and_turning_round_starts_again() {
        let steps = Steps::default();
        assert_eq!(steps.take(1.0), 1);
        assert_eq!(steps.take(-3.0), -3);
        let taken: Vec<i32> = (0..10).map(|_| steps.take(0.1)).collect();
        assert_eq!(taken, [0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(steps.take(0.9), 0);
        assert_eq!(steps.take(-0.2), 0);
        assert_eq!(steps.take(0.2), 0, "the 0.9 is forgotten");
        assert_eq!(steps.take(2.5), 2);
        assert_eq!(steps.take(0.3), 1);
    }

    #[test]
    fn every_button_a_mouse_has_is_known() {
        let known: Vec<_> = (1..=10).map(button).collect();
        assert_eq!(
            known[..3],
            [
                Some(Button::Left),
                Some(Button::Middle),
                Some(Button::Right)
            ]
        );
        assert_eq!(
            known[7..],
            [Some(Button::Back), Some(Button::Forward), None]
        );
        assert!(
            known[3..7].iter().all(Option::is_none),
            "the wheel is no button"
        );
    }
}
