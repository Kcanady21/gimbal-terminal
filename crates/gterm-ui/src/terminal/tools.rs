// SPDX-License-Identifier: GPL-3.0-or-later
//! The buttons at a block's heading, while the pointer is over the block: copy
//! it, run it again, fold it. They stay in sight when the heading has gone.
//!
//! What they do is done by named commands, which mean one block: the one that is
//! acted on here, or else the marked one, or the newest.

use std::time::Duration;

use super::output::blocks::{Under, What};
use super::*;

/// How long the copy button says that it has copied.
const COPIED: Duration = Duration::from_millis(1200);

const COPY_ICON: &str = "edit-copy-symbolic";
const DONE_ICON: &str = "object-select-symbolic";
const AGAIN_ICON: &str = "view-refresh-symbolic";
const FOLD_ICON: &str = "pan-up-symbolic";
const OPEN_ICON: &str = "pan-down-symbolic";

pub struct Tools {
    /// Puts them in their place, with its margins, and hides them.
    pub frame: gtk::Box,
    /// What they look like. This can be measured while the frame is hidden.
    row: gtk::Box,
    pub copy: gtk::Button,
    pub again: gtk::Button,
    pub fold: gtk::Button,
    /// The block they are for.
    block: Cell<Option<u64>>,
    /// Where the pointer is, from the top of the output.
    y: Cell<Option<f64>>,
    /// They are about to be put in their place.
    placing: Cell<bool>,
}

fn button(icon: &str, label: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.set_focus_on_click(false);
    button.add_css_class("gl-block-tool");
    button.set_child(Some(&gtk::Image::from_icon_name(icon)));
    name(&button, icon, label);
    button
}

fn name(button: &gtk::Button, icon: &str, label: &str) {
    if let Some(image) = button.child().and_downcast::<gtk::Image>() {
        image.set_icon_name(Some(icon));
    }
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
}

impl Tools {
    pub fn new() -> Self {
        let copy = button(COPY_ICON, "Copy Command and Output");
        let again = button(AGAIN_ICON, "Run Again");
        let fold = button(FOLD_ICON, "Fold Output");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.add_css_class("gl-block-tools");
        for button in [&copy, &again, &fold] {
            row.append(button);
        }
        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        frame.set_halign(gtk::Align::End);
        frame.set_valign(gtk::Align::Start);
        frame.set_visible(false);
        frame.append(&row);
        Self {
            frame,
            row,
            copy,
            again,
            fold,
            block: Cell::default(),
            y: Cell::default(),
            placing: Cell::default(),
        }
    }
}

/// Where the buttons go, `height` tall, as the distance from the top and from
/// the right of the view. None when there is no room for them in the block.
fn place(under: &Under, height: f64, sizes: &super::stack::Sizes) -> Option<(f64, f64)> {
    let in_heading = (sizes.header - height) / 2.0;
    let (top, right) = if under.is_command && under.top >= 0.0 {
        // Beside the words that say how it went.
        let words = sizes.pad + under.words + sizes.cell_width;
        (under.top + in_heading, words)
    } else {
        (under.top.max(0.0) + in_heading.max(0.0), sizes.pad)
    };
    (top + height <= under.bottom.max(under.top + sizes.header)).then_some((top, right))
}

impl TerminalTile {
    pub(super) fn wire_tools(self: &Rc<Self>) {
        // The pointer is over the block also when it is over its buttons.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        motion.connect_enter(move |_, _, y| {
            if let Some(tile) = weak.upgrade() {
                tile.tools_for(Some(y));
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, _, y| {
            if let Some(tile) = weak.upgrade() {
                tile.tools_for(Some(y));
            }
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(tile) = weak.upgrade() {
                tile.tools_for(None);
            }
        });
        self.over.add_controller(motion);

        // The blocks move under a pointer that stands still. This comes in the
        // middle of a layout, which the buttons would change.
        let weak = Rc::downgrade(self);
        self.output.connect_arranged(move || {
            let Some(tile) = weak
                .upgrade()
                .filter(|tile| tile.tools.y.get().is_some() && !tile.tools.placing.replace(true))
            else {
                return;
            };
            let weak = Rc::downgrade(&tile);
            glib::idle_add_local_once(move || {
                if let Some(tile) = weak.upgrade() {
                    tile.tools.placing.set(false);
                    tile.tools_for(tile.tools.y.get());
                    tile.look_for_link_again();
                }
            });
        });

        for (button, command) in [
            (&self.tools.copy, "block.copy"),
            (&self.tools.again, "block.run-again"),
            (&self.tools.fold, "block.fold"),
        ] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(tile) = weak.upgrade()
                    && let Some(block) = tile.tools.block.get()
                {
                    tile.act_on(block, || tile.notify(Notice::Command(command)));
                    tile.tools_for(tile.tools.y.get());
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.tools.copy.connect_clicked(move |copy| {
            name(copy, DONE_ICON, "Copied");
            let weak = weak.clone();
            glib::timeout_add_local_once(COPIED, move || {
                if let Some(tile) = weak.upgrade() {
                    name(&tile.tools.copy, COPY_ICON, "Copy Command and Output");
                }
            });
        });
    }

    /// Show the buttons for the block at `y`, if they are of use there.
    pub(super) fn tools_for(&self, y: Option<f64>) {
        let tools = &self.tools;
        tools.y.set(y);
        let under = y
            .filter(|_| !self.pointer_is_busy())
            .and_then(|y| self.output.under(y))
            .filter(|under| under.is_command || under.has_output);
        let height = f64::from(tools.row.measure(gtk::Orientation::Vertical, -1).1);
        let found =
            under.and_then(|under| Some((under, place(&under, height, &self.output.sizes())?)));
        let Some((under, (top, right))) = found else {
            tools.block.set(None);
            tools.frame.set_visible(false);
            return;
        };
        tools.block.set(Some(under.id));
        tools
            .again
            .set_visible(under.is_command && !under.running && self.start.program.is_none());
        tools
            .fold
            .set_visible(under.is_command && !under.running && under.has_output);
        if under.folded {
            name(&tools.fold, OPEN_ICON, "Unfold Output");
        } else {
            name(&tools.fold, FOLD_ICON, "Fold Output");
        }
        tools.frame.set_margin_top(top as i32);
        tools.frame.set_margin_end(right as i32);
        tools.frame.set_visible(true);
    }

    // ----- what the commands do -------------------------------------------

    /// Let the commands for a block mean this one.
    pub fn act_on(&self, block: u64, run: impl FnOnce()) {
        self.acting_on.set(Some(block));
        run();
        self.acting_on.set(None);
    }

    fn meant(&self) -> Option<u64> {
        self.acting_on.get().or_else(|| self.output.meant())
    }

    /// What there is at `y` of the output, for a menu.
    pub fn under(&self, y: f64) -> Option<Under> {
        self.output.under(y)
    }

    /// The first line of a block's command.
    pub fn command_name(&self, block: u64) -> String {
        let command = self.output.text_of(block, What::Command);
        command_box::name_of(&command.unwrap_or_default())
    }

    pub fn copy_block(&self, what: What) {
        let text = self.meant().and_then(|id| self.output.text_of(id, what));
        if let Some(text) = text {
            self.output.clipboard().set_text(&text);
        }
    }

    /// The command a snippet is made of: what is in the box, or else the one that is
    /// meant.
    pub fn command_to_save(&self) -> String {
        let acting_on = self.acting_on.get();
        if acting_on.is_none() && !self.box_text().trim().is_empty() {
            return self.box_as_snippet();
        }
        let command = self
            .meant()
            .and_then(|id| self.output.text_of(id, What::Command));
        snippets::from_command(&command.unwrap_or_default())
    }

    pub fn fold_block(&self) {
        if let Some(id) = self.meant() {
            self.output.fold(id);
        }
    }

    pub fn fold_all(&self, folded: bool) {
        self.output.fold_all(folded);
    }

    /// Go to the command above or below.
    pub fn go(&self, up: bool) {
        self.output.go(up);
        self.only_the_output_is_selected();
    }

    pub fn go_by_page(&self, up: bool) {
        if !self.full_screen.get() {
            self.output.go_by_page(up);
        }
    }

    /// Run a block's command again. In another folder it can mean something
    /// else, so there it only goes into the box.
    pub fn run_again(self: &Rc<Self>) {
        let found = self.meant().and_then(|id| {
            let session = self.session()?;
            let session = session.borrow();
            let index = session
                .blocks()
                .binary_search_by_key(&id, |it| it.id)
                .ok()?;
            let block = &session.blocks()[index];
            (!block.running).then(|| (block.command.trim_end().to_string(), block.folder.clone()))
        });
        let Some((command, folder)) = found.filter(|(command, _)| !command.trim().is_empty())
        else {
            return;
        };
        if self.start.program.is_some() {
            return;
        }
        let here = self.current_folder();
        if folder == here {
            self.output.back_to_newest();
            let kept = self.remember(&command);
            self.run_list(vec![command], kept);
            return;
        }
        self.bring_into_box(&command, command.chars().count());
        self.below.say(&format!(
            "This ran in {}, and you are in {}. Enter runs it here.",
            short(&folder),
            short(&here)
        ));
        if !self.takes_keys() {
            self.view.grab_focus();
        }
    }
}

/// A folder as a person writes it.
pub fn short(folder: &Path) -> String {
    match folder.strip_prefix(glib::home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => folder.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: super::stack::Sizes = super::stack::Sizes {
        cell_width: 10.0,
        cell_height: 20.0,
        header: 30.0,
        gap: 12.0,
        pad: 8.0,
    };

    const UNDER: Under = Under {
        id: 1,
        top: 100.0,
        bottom: 300.0,
        words: 60.0,
        is_command: true,
        running: false,
        folded: false,
        has_output: true,
    };

    #[test]
    fn the_buttons_are_beside_the_words_and_then_at_the_top_of_the_view() {
        assert_eq!(place(&UNDER, 24.0, &SIZES), Some((103.0, 78.0)));
        let gone = Under {
            top: -150.0,
            bottom: 50.0,
            ..UNDER
        };
        assert_eq!(place(&gone, 24.0, &SIZES), Some((3.0, 8.0)));
        // The block's last row is about to go, too.
        let last = Under {
            bottom: 20.0,
            ..gone
        };
        assert_eq!(place(&last, 24.0, &SIZES), None);
        // Only a heading is room enough.
        let folded = Under {
            bottom: 130.0,
            ..UNDER
        };
        assert_eq!(place(&folded, 24.0, &SIZES), Some((103.0, 78.0)));
        // What a job in the background printed has no heading.
        let note = Under {
            is_command: false,
            ..UNDER
        };
        assert_eq!(place(&note, 24.0, &SIZES), Some((103.0, 8.0)));
    }

    #[test]
    fn a_folder_in_the_home_folder_is_short() {
        let home = glib::home_dir();
        assert_eq!(short(&home), "~");
        assert_eq!(short(&home.join("src/x")), "~/src/x");
        assert_eq!(short(Path::new("/usr/share")), "/usr/share");
    }
}
