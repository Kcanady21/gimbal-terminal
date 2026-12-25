// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-core/src/command.rs
//! The command registry: the one catalogue of named actions.
//!
//! Nothing here performs an action. Menus, buttons and shortcuts build an
//! [`Invocation`] and validate it here; the UI's dispatcher does the work.
//! The keybinding editor reads the same list, and every later feature adds its
//! command here first.

use std::fmt;

/// Something that can call a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Ui,
    Hotkey,
}

impl Caller {
    pub fn as_str(self) -> &'static str {
        match self {
            Caller::Ui => "Ui",
            Caller::Hotkey => "Hotkey",
        }
    }
}

impl fmt::Display for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The type and bounds of one argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArgKind {
    /// An integer in an inclusive range.
    Number {
        min: i64,
        max: i64,
    },
    /// A decimal number in an inclusive range. Opacity uses this so the
    /// command's value reads as the config's own 0.50–1.00.
    Decimal {
        min: f64,
        max: f64,
    },
    /// A non-empty string.
    Text,
    Bool,
    /// One of a fixed list, matched exactly.
    Choice(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub args: &'static [ArgSpec],
}

const TAB_INDEX: ArgKind = ArgKind::Number { min: 0, max: 999 };
/// The window opacity, in the config's own range.
const OPACITY: ArgKind = ArgKind::Decimal {
    min: 0.50,
    max: 1.00,
};
/// `reading_colors`' three values, in menu order.
const READING_COLORS: &[&str] = crate::config::READING_COLORS;

/// Every command. The UI may only call these.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "app.quit",
        summary: "Quit Gimbal Terminal.",
        args: &[],
    },
    CommandSpec {
        name: "app.settings",
        summary: "Open Settings.",
        args: &[],
    },
    CommandSpec {
        name: "shortcut.set",
        summary: "Bind an accelerator to a command, taking it from any command that has it.",
        args: &[
            ArgSpec {
                name: "accelerator",
                kind: ArgKind::Text,
                required: true,
            },
            ArgSpec {
                name: "command",
                kind: ArgKind::Text,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "shortcut.remove",
        summary: "Remove one accelerator from whichever command has it.",
        args: &[ArgSpec {
            name: "accelerator",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "shortcut.reset",
        summary: "Restore one command's default shortcuts.",
        args: &[ArgSpec {
            name: "command",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "shortcut.reset-all",
        summary: "Restore every bindable command's default shortcuts.",
        args: &[],
    },
    CommandSpec {
        name: "window.new",
        summary: "Open a new window.",
        args: &[],
    },
    CommandSpec {
        name: "find.open",
        summary: "Find text in all tabs.",
        args: &[],
    },
    CommandSpec {
        name: "find.open-from-box",
        summary: "Find text in all tabs, from the command box.",
        args: &[],
    },
    CommandSpec {
        name: "tab.new",
        summary: "Open a terminal in a tab of its own.",
        args: &[],
    },
    CommandSpec {
        name: "tab.close",
        summary: "Close the terminal that has the focus.",
        args: &[],
    },
    CommandSpec {
        name: "tab.next",
        summary: "Switch to the next tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.previous",
        summary: "Switch to the previous tab.",
        args: &[],
    },
    CommandSpec {
        name: "tab.move",
        summary: "Move a tab to another position.",
        args: &[
            ArgSpec {
                name: "from",
                kind: TAB_INDEX,
                required: true,
            },
            ArgSpec {
                name: "to",
                kind: TAB_INDEX,
                required: true,
            },
        ],
    },
    CommandSpec {
        name: "terminal.copy",
        summary: "Copy the selected text.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.paste",
        summary: "Paste into the program that runs, or into the command box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.previous-command",
        summary: "Bring back the command before this one, in the command box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.next-command",
        summary: "Go on to the command after this one, in the command box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.complete",
        summary: "Complete the word at the cursor, in the command box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.find-command",
        summary: "Find a command among the snippets, in the history and in the examples.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.help",
        summary: "Show examples for the command in the box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.manual",
        summary: "Open the manual of the command in the box.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.suggestions",
        summary: "Choose whether the rest of a command from the history is shown.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::ON_OFF),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.suggestions-next",
        summary: "Show the rest of a command from the history, or not.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.explanations",
        summary: "Choose whether the command being written is explained.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::ON_OFF),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.explanations-next",
        summary: "Explain the command being written, or not.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.notify-after",
        summary: "Choose how long a command runs before its end is told, or never.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::NOTIFY_AFTER),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.notify-after-next",
        summary: "Tell of the end of a command after another time, or never.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.program-calls",
        summary: "Choose whether a program can ask for you.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::ON_OFF),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.program-calls-next",
        summary: "Let programs ask for you, or not.",
        args: &[],
    },
    CommandSpec {
        name: "link.open",
        summary: "Open the address, file or folder under the pointer.",
        args: &[],
    },
    CommandSpec {
        name: "link.copy",
        summary: "Copy the address or the path under the pointer.",
        args: &[],
    },
    CommandSpec {
        name: "tab.bring-back",
        summary: "Choose whether the next start opens what is open now.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::ON_OFF),
            required: true,
        }],
    },
    CommandSpec {
        name: "tab.bring-back-next",
        summary: "Bring back the tabs at the next start, or not.",
        args: &[],
    },
    CommandSpec {
        name: "snippet.save",
        summary: "Save a command as a snippet: the one in the box, or else the marked one.",
        args: &[],
    },
    CommandSpec {
        name: "snippet.new",
        summary: "Write a new snippet.",
        args: &[],
    },
    CommandSpec {
        name: "snippet.edit",
        summary: "Change a snippet.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "snippet.delete",
        summary: "Delete a snippet.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.when-one-fails",
        summary: "Choose what happens to a list of commands when one of them fails.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::WHEN_ONE_FAILS),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.when-one-fails-next",
        summary: "Stop a list of commands when one fails, or go on with it.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.newest-block",
        summary: "Choose whether the newest command is at the bottom or at the top.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::NEWEST_BLOCK),
            required: true,
        }],
    },
    CommandSpec {
        name: "terminal.newest-block-next",
        summary: "Put the newest command at the other end of the list.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.page-up",
        summary: "Scroll the output up by a page.",
        args: &[],
    },
    CommandSpec {
        name: "terminal.page-down",
        summary: "Scroll the output down by a page.",
        args: &[],
    },
    CommandSpec {
        name: "block.previous",
        summary: "Go to the command above, and mark it.",
        args: &[],
    },
    CommandSpec {
        name: "block.next",
        summary: "Go to the command below, and mark it.",
        args: &[],
    },
    CommandSpec {
        name: "block.copy",
        summary: "Copy a command and its output.",
        args: &[],
    },
    CommandSpec {
        name: "block.copy-command",
        summary: "Copy a command.",
        args: &[],
    },
    CommandSpec {
        name: "block.copy-output",
        summary: "Copy a command's output.",
        args: &[],
    },
    CommandSpec {
        name: "block.run-again",
        summary: "Run a command again.",
        args: &[],
    },
    CommandSpec {
        name: "block.fold",
        summary: "Fold or unfold a command's output.",
        args: &[],
    },
    CommandSpec {
        name: "block.fold-all",
        summary: "Fold the output of every command.",
        args: &[],
    },
    CommandSpec {
        name: "block.unfold-all",
        summary: "Unfold the output of every command.",
        args: &[],
    },
    CommandSpec {
        name: "group.split",
        summary: "Make one split group from the selected pills.",
        args: &[],
    },
    CommandSpec {
        name: "group.add-tab",
        summary: "Move the focused tile into another pill, splitting it.",
        args: &[ArgSpec {
            name: "index",
            kind: TAB_INDEX,
            required: true,
        }],
    },
    CommandSpec {
        name: "group.close",
        summary: "Close every tile in the focused split group.",
        args: &[],
    },
    CommandSpec {
        name: "group.rename",
        summary: "Rename the focused split group.",
        args: &[ArgSpec {
            name: "name",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "split.new-tile",
        summary: "Open a terminal in a pane of this tab.",
        args: &[],
    },
    CommandSpec {
        name: "split.add-column",
        summary: "Add a column at the right end of the split.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-to-own-tab",
        summary: "Move the pane to a tab of its own.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-left",
        summary: "Move the focused tile to the previous column.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-right",
        summary: "Move the focused tile to the next column, or a new one at the edge.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-up",
        summary: "Reorder the focused tile up within its column.",
        args: &[],
    },
    CommandSpec {
        name: "split.move-tile-down",
        summary: "Reorder the focused tile down within its column.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-left",
        summary: "Move the focus to the tile on the left.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-right",
        summary: "Move the focus to the tile on the right.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-up",
        summary: "Move the focus to the tile above.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-down",
        summary: "Move the focus to the tile below.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-previous",
        summary: "Move the focus to the previous tile in reading order.",
        args: &[],
    },
    CommandSpec {
        name: "split.focus-next",
        summary: "Move the focus to the next tile in reading order.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-up",
        summary: "Increase the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-down",
        summary: "Decrease the interface scale by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.scale-reset",
        summary: "Reset the interface scale to 1.00.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-larger",
        summary: "Increase the interface's text size by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-smaller",
        summary: "Decrease the interface's text size by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.ui-text-reset",
        summary: "Reset the interface's text size to 1.00.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-in",
        summary: "Make the terminals' text larger.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-out",
        summary: "Make the terminals' text smaller.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-zoom-reset",
        summary: "Set the terminals' text back to its normal size.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-larger",
        summary: "Increase the gap between split panes by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-smaller",
        summary: "Decrease the gap between split panes by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.split-gap-reset",
        summary: "Reset the gap between split panes to 16 px.",
        args: &[],
    },
    CommandSpec {
        name: "view.set-opacity",
        summary: "Set the window opacity.",
        args: &[ArgSpec {
            name: "value",
            kind: OPACITY,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.opacity-up",
        summary: "Make the window more opaque by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.opacity-down",
        summary: "Make the window more transparent by one step.",
        args: &[],
    },
    CommandSpec {
        name: "view.opacity-reset",
        summary: "Reset the window opacity to 85 %.",
        args: &[],
    },
    CommandSpec {
        name: "view.reading-colors",
        summary: "Choose the terminals' colours: theme, gray or paper.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(READING_COLORS),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.reading-colors-next",
        summary: "Go to the next of the terminals' colours.",
        args: &[],
    },
    CommandSpec {
        name: "view.title-bar",
        summary: "Choose Gimbal Terminal's own title bar or the desktop's.",
        args: &[ArgSpec {
            name: "value",
            kind: ArgKind::Choice(crate::config::TITLE_BAR_MODES),
            required: true,
        }],
    },
    CommandSpec {
        name: "view.interface-font",
        summary: "Set the interface font.",
        args: &[ArgSpec {
            name: "font",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.interface-font-default",
        summary: "Use the desktop's interface font.",
        args: &[],
    },
    CommandSpec {
        name: "view.text-font",
        summary: "Set the terminals' font.",
        args: &[ArgSpec {
            name: "font",
            kind: ArgKind::Text,
            required: true,
        }],
    },
    CommandSpec {
        name: "view.text-font-default",
        summary: "Use the desktop's monospace font.",
        args: &[],
    },
];

pub fn spec(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| command.name == name)
}

/// Every command a shortcut may run: no required argument, and not one of
/// the keybinding editor's own writes (Gimbal Files' `bindable_commands`
/// rule, P2as). A shortcut supplies no arguments, so a command that needs one
/// could never run.
pub fn bindable_commands() -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|command| {
            command.args.iter().all(|argument| !argument.required)
                && !command.name.starts_with("shortcut.")
        })
        .map(|command| command.name)
        .collect()
}

/// The commands that are only about the command box. A running program gets
/// their keys, as it gets every key that is no shortcut.
pub fn is_for_the_box(name: &str) -> bool {
    matches!(
        name,
        "terminal.previous-command"
            | "terminal.next-command"
            | "terminal.complete"
            | "terminal.find-command"
            | "terminal.help"
            | "terminal.manual"
            | "find.open-from-box"
    )
}

/// The commands that are about the list of blocks. A full-screen program hides
/// that, and gets their keys.
pub fn is_for_the_blocks(name: &str) -> bool {
    name.starts_with("block.") || matches!(name, "terminal.page-up" | "terminal.page-down")
}

pub fn is_bindable(name: &str) -> bool {
    bindable_commands().contains(&name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    Number(i64),
    Decimal(f64),
    Text(String),
    Bool(bool),
}

impl fmt::Display for ArgValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgValue::Number(value) => write!(f, "{value}"),
            ArgValue::Decimal(value) => write!(f, "{value:.2}"),
            ArgValue::Text(value) => f.write_str(value),
            ArgValue::Bool(value) => write!(f, "{value}"),
        }
    }
}

/// One call: a command name and its arguments, in the order given.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Invocation {
    name: String,
    args: Vec<(String, ArgValue)>,
}

impl Invocation {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, name: &str, value: impl Into<ArgValue>) -> Self {
        self.args.push((name.to_string(), value.into()));
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn args(&self) -> &[(String, ArgValue)] {
        &self.args
    }

    /// One argument's value, if present.
    pub fn get(&self, name: &str) -> Option<&ArgValue> {
        self.args
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
}

impl From<i64> for ArgValue {
    fn from(value: i64) -> Self {
        ArgValue::Number(value)
    }
}

impl From<f64> for ArgValue {
    fn from(value: f64) -> Self {
        ArgValue::Decimal(value)
    }
}

impl From<bool> for ArgValue {
    fn from(value: bool) -> Self {
        ArgValue::Bool(value)
    }
}

impl From<&str> for ArgValue {
    fn from(value: &str) -> Self {
        ArgValue::Text(value.to_string())
    }
}

impl From<String> for ArgValue {
    fn from(value: String) -> Self {
        ArgValue::Text(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandErrorKind {
    UnknownCommand,
    UnknownArgument,
    DuplicateArgument,
    MissingArgument,
    WrongType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError {
    pub kind: CommandErrorKind,
    pub command: String,
    pub detail: String,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} ({})",
            self.command,
            self.detail,
            error_label(self.kind)
        )
    }
}

fn error_label(kind: CommandErrorKind) -> &'static str {
    match kind {
        CommandErrorKind::UnknownCommand => "unknown command",
        CommandErrorKind::UnknownArgument => "unknown argument",
        CommandErrorKind::DuplicateArgument => "duplicate argument",
        CommandErrorKind::MissingArgument => "missing argument",
        CommandErrorKind::WrongType => "wrong type",
    }
}

/// Check an invocation against the catalogue.
pub fn validate(invocation: &Invocation) -> Result<&'static CommandSpec, CommandError> {
    let Some(command) = spec(invocation.name()) else {
        return Err(CommandError {
            kind: CommandErrorKind::UnknownCommand,
            command: invocation.name().to_string(),
            detail: format!("no command is named {:?}", invocation.name()),
        });
    };
    for (index, (name, _)) in invocation.args().iter().enumerate() {
        if invocation.args()[..index]
            .iter()
            .any(|(earlier, _)| earlier == name)
        {
            return Err(CommandError {
                kind: CommandErrorKind::DuplicateArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is given twice"),
            });
        }
    }
    for (name, _) in invocation.args() {
        if !command.args.iter().any(|arg| arg.name == name) {
            return Err(CommandError {
                kind: CommandErrorKind::UnknownArgument,
                command: command.name.to_string(),
                detail: format!("{name:?} is not an argument of {}", command.name),
            });
        }
    }
    for arg in command.args {
        let value = invocation.get(arg.name);
        let Some(value) = value else {
            if arg.required {
                return Err(CommandError {
                    kind: CommandErrorKind::MissingArgument,
                    command: command.name.to_string(),
                    detail: format!("{:?} is required", arg.name),
                });
            }
            continue;
        };
        if !matches(arg.kind, value) {
            return Err(CommandError {
                kind: CommandErrorKind::WrongType,
                command: command.name.to_string(),
                detail: format!("{:?} is not {}", arg.name, kind_label(arg.kind)),
            });
        }
    }
    Ok(command)
}

fn matches(kind: ArgKind, value: &ArgValue) -> bool {
    match (kind, value) {
        (ArgKind::Number { min, max }, ArgValue::Number(number)) => (min..=max).contains(number),
        (ArgKind::Decimal { min, max }, ArgValue::Decimal(number)) => {
            number.is_finite() && (min..=max).contains(number)
        }
        (ArgKind::Text, ArgValue::Text(text)) => !text.trim().is_empty(),
        (ArgKind::Bool, ArgValue::Bool(_)) => true,
        (ArgKind::Choice(options), ArgValue::Text(text)) => options.contains(&text.as_str()),
        _ => false,
    }
}

fn kind_label(kind: ArgKind) -> String {
    match kind {
        ArgKind::Number { min, max } => format!("a number in {min}–{max}"),
        ArgKind::Decimal { min, max } => format!("a number in {min:.2}–{max:.2}"),
        ArgKind::Text => "a non-empty string".to_string(),
        ArgKind::Bool => "true or false".to_string(),
        ArgKind::Choice(options) => format!("one of {}", options.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_a_unique_name_and_a_summary() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(!command.summary.is_empty(), "{}", command.name);
            assert!(command.name.contains('.'), "{}", command.name);
            assert!(
                !COMMANDS[..index]
                    .iter()
                    .any(|earlier| earlier.name == command.name),
                "{} is listed twice",
                command.name
            );
            for arg in command.args {
                assert!(!arg.name.is_empty());
            }
        }
    }

    #[test]
    fn every_default_shortcut_names_a_command() {
        for (name, accelerators) in crate::config::DEFAULT_SHORTCUTS {
            assert!(spec(name).is_some(), "{name} has no command");
            assert!(!accelerators.is_empty(), "{name} has no accelerator");
            for accelerator in *accelerators {
                assert!(!accelerator.is_empty(), "{name} has an empty shortcut");
            }
        }
    }

    #[test]
    fn a_bindable_command_takes_no_required_argument() {
        let bindable = bindable_commands();
        assert!(bindable.contains(&"app.settings"));
        assert!(!bindable.contains(&"group.rename"));
        assert!(!bindable.contains(&"shortcut.set"));
        for name in bindable {
            let command = spec(name).expect("a catalogue entry");
            assert!(
                command.args.iter().all(|argument| !argument.required),
                "{name} takes a required argument"
            );
            assert!(!name.starts_with("shortcut."), "{name} writes shortcuts");
        }
    }

    #[test]
    fn every_bindable_command_has_an_action_to_run() {
        // `install_actions` installs one GAction per no-argument command, so a
        // bindable command with an optional-only argument would have a
        // shortcut that never fires.
        for name in bindable_commands() {
            let command = spec(name).expect("a catalogue entry");
            assert!(
                command.args.is_empty(),
                "{name} is bindable but has no installed action"
            );
        }
    }

    #[test]
    fn the_text_zoom_commands_exist() {
        for name in [
            "view.text-zoom-in",
            "view.text-zoom-out",
            "view.text-zoom-reset",
        ] {
            assert!(spec(name).is_some(), "{name}");
        }
    }

    #[test]
    fn a_plain_invocation_validates() {
        let command = validate(&Invocation::new("app.quit")).expect("app.quit");
        assert_eq!(command.name, "app.quit");
    }

    #[test]
    fn an_unknown_command_is_refused() {
        let error = validate(&Invocation::new("app.explode")).expect_err("unknown");
        assert_eq!(error.kind, CommandErrorKind::UnknownCommand);
    }

    #[test]
    fn unknown_and_duplicate_arguments_are_refused() {
        let error = validate(&Invocation::new("window.new").arg("path", "/tmp/x"))
            .expect_err("unknown argument");
        assert_eq!(error.kind, CommandErrorKind::UnknownArgument);
        assert!(error.detail.contains("path"), "{error}");

        let error = validate(&Invocation::new("app.quit").arg("x", 1i64).arg("x", 2i64))
            .expect_err("duplicate");
        assert_eq!(error.kind, CommandErrorKind::DuplicateArgument);
    }

    #[test]
    fn tab_move_needs_two_indices_in_range() {
        let command = validate(
            &Invocation::new("tab.move")
                .arg("from", 1i64)
                .arg("to", 3i64),
        )
        .expect("tab.move");
        assert_eq!(command.name, "tab.move");

        let error =
            validate(&Invocation::new("tab.move").arg("from", 1i64)).expect_err("missing to");
        assert_eq!(error.kind, CommandErrorKind::MissingArgument);

        let error = validate(
            &Invocation::new("tab.move")
                .arg("from", 1i64)
                .arg("to", -1i64),
        )
        .expect_err("negative to");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
    }

    #[test]
    fn opacity_takes_a_decimal_in_the_configs_range() {
        let command = validate(&Invocation::new("view.set-opacity").arg("value", 0.65f64))
            .expect("a decimal opacity");
        assert_eq!(command.name, "view.set-opacity");
        for value in [0.50f64, 1.00] {
            validate(&Invocation::new("view.set-opacity").arg("value", value))
                .unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        for value in [0.49f64, 1.01, -1.0] {
            let error = validate(&Invocation::new("view.set-opacity").arg("value", value))
                .expect_err("out of range");
            assert_eq!(error.kind, CommandErrorKind::WrongType, "{value}");
        }
        let error = validate(&Invocation::new("view.set-opacity").arg("value", 85i64))
            .expect_err("an integer is not a decimal value");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
    }

    #[test]
    fn reading_colors_takes_only_the_three_values() {
        for value in crate::config::READING_COLORS {
            validate(&Invocation::new("view.reading-colors").arg("value", *value))
                .unwrap_or_else(|error| panic!("{value}: {error}"));
        }
        let error = validate(&Invocation::new("view.reading-colors").arg("value", "sepia"))
            .expect_err("not a reading colour");
        assert_eq!(error.kind, CommandErrorKind::WrongType);
        for name in [
            "view.opacity-up",
            "view.opacity-down",
            "view.opacity-reset",
            "view.reading-colors-next",
        ] {
            assert!(spec(name).is_some(), "{name}");
        }
    }

    #[test]
    fn argument_rules() {
        let number = ArgKind::Number { min: 0, max: 10 };
        assert!(!matches(number, &ArgValue::Number(11)));
        assert!(matches(number, &ArgValue::Number(10)));
        assert!(!matches(ArgKind::Text, &ArgValue::Text("  ".into())));
        assert!(matches(ArgKind::Text, &ArgValue::Text("x".into())));
        assert!(!matches(
            ArgKind::Choice(&["a", "b"]),
            &ArgValue::Text("c".into())
        ));
        assert!(!matches(ArgKind::Bool, &ArgValue::Number(1)));
    }

    #[test]
    fn the_error_display_names_the_command() {
        let error = validate(&Invocation::new("nope")).expect_err("unknown");
        assert!(error.to_string().starts_with("nope: "), "{error}");
        assert!(error.to_string().contains("unknown command"), "{error}");
    }
}
