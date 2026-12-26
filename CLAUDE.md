# Gimbal Terminal: rules for agents

Gimbal Terminal is Gimbal OS's terminal, in Rust on GTK4 + libadwaita, for
Wayland. Each command's output is a block of its own, under a command box that
is a real editor. Since 0.1.0 it is the default terminal, for Kyle to try, with
Ghostty beside it (gimbal-nix, `desktop/terminal.nix`). Kyle owns it and approves
every change. Read
`../gimbal-terminal-prompts/SCOPE.md` for the settled decisions, the brief you
were given, and the newest file in `docs/notes/` before writing code.

## Layout

```
Cargo.toml            the workspace; every dependency pinned with =x.y.z
crates/gterm-engine   libghostty-vt's C API, bash on a pty, one block for each
                      command, searching one, and what Tab can mean. Uses
                      gterm-core. No GTK
crates/gterm-core     commands, settings, command line, the model of tabs, groups
                      and columns; the history, snippets, manuals and examples;
                      reading a command that is being written, links in a line,
                      what a notification says, what is open. No GTK
crates/gterm-ui       the app
  src/terminal/       one terminal: the box and what helps while typing, the
                      output, the drawing, the keys, links
  src/window.rs       one window: its terminals and what the model says of them.
                      Under window/: finding, the menus, what to tell the person
  src/app/tabs.rs     what is open, kept for the next start
  src/split.rs        the columns: tiles, dragging, borders, scrolling
packaging/, nix/      desktop file, icon, NixOS module
scripts/check.sh      fmt, clippy, tests, release build, cargo deny
docs/notes/           one file per part
```

- `gterm-core` has `#![forbid(unsafe_code)]`. Neither it nor `gterm-engine` may
  depend on GTK, GDK, libadwaita or GtkSourceView (`deny.toml` enforces it).
- `gterm-engine` is the only crate that calls C itself. `unsafe` is allowed in
  eight of its files: `sys.rs` (the bindings), `vt.rs`, `select.rs`, `find.rs`,
  `links.rs`, `keys.rs` and `mouse.rs` (their safe wrappers) and `pty.rs` (one
  `pre_exec`). Each block has a `// SAFETY:` comment, and no raw pointer leaves the
  crate. In `gterm-ui`, only the blur module has any.
- Files copied from Gimbal Text name their source in the second line. A fix in
  one of them may be needed there too, and the other way round: say so in your
  notes.

## Paths and toolchain

```
PROJ="/home/kyle/Documents/03.) Code-Projects/gimbal-terminal"
T="$HOME/.rustup/toolchains/1.95.0-x86_64-unknown-linux-gnu/bin"
```

Quote every path: the folder names contain a space and parentheses. On Gimbal OS
the build libraries come from a shell:
`nix-shell ~/.claude/skills/gimbal-os/shells/rust-gtk.nix`. Run every cargo
command with `PATH="$T:$PATH"`.

The examples (the tldr pages) come from the flake. An app started from the repo
looks for them in `target/share/`: copy the `share/` of `nix build .#examples`
there. Without them it has none.

## Done means (every change)

`scripts/check.sh` passes. It runs the tests on a private display
(`scripts/headless.sh`), because they open real windows, and on Kyle's desktop
those take the keyboard. Run any other UI test the same way:
`scripts/headless.sh cargo test -p gterm-ui <name>`. **Never run UI tests on the
desktop's own display.**

## What you may run

- The commands above. Cargo may download the crates pinned in `Cargo.lock`.
  Nothing else may be downloaded.
- The app, only with `HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and
  `XDG_DATA_HOME` in a folder of your own under `/tmp/gimbal-terminal-*`, and
  stopped by its PID. If Kyle's is running, a plain start opens a window in it:
  don't start one then. Look with `pgrep -a gimbal-termina`, without the last
  letter: the installed one is called `.gimbal-termina`. Never use
  `dbus-run-session`.
- Live runs with typed keys are Claude's, with
  `../gimbal-terminal-prompts/live-tools`, on a private display. The whole desktop
  with a login, the launcher and Noctalia is gimbal-nix's
  `checks/default-terminal.nix`, in a virtual machine.

## What you must never do

- Only Claude and ChatGPT (the reviewer) run git commands. Commits stay local;
  push only when Kyle says "push". No `sudo` for any agent.
- No typing or clicking into the desktop: no `/dev/uinput`, `wtype`, `ydotool` or
  `xdotool`. No compositor actions, no changes to `~/.config`, no `gsettings set`.
- **A test never reads or writes the person's `~/.bashrc` or `~/.bash_history`.**
  Its shells have the test's scratch folder as their home.
  Nothing a test makes ends up in the person's `~/.config` or `~/.local`.
- **Never log a command or its output.** Either can hold a password. Say which
  block it was, how long it took and how much it printed.
- **Never give another program what was typed.** It can be a password, and anyone
  on the computer sees what a program was started with. Look first which names
  there are, and pass on only one of those (`gterm-engine/src/help.rs`). Tab is the
  exception: the person's own bash does there what it does in any terminal.
- Never write output to disk. Commands go into the history file, the ones the
  person saves into `snippets.toml`, and nowhere else. `tabs.toml` has folders and
  the layout; of a command that is running, only when it was started.
- **Never put a command into a notification.** The desktop keeps a list of those.
  Only a name that is known to be one goes in (`Help::short_name`).
- **A test never uses the desktop's message bus.** It is the person's own: what a
  test sends there shows up on their screen (`cfg!(test)` in `app.rs`).

## How to write the code

- **Verify, don't recall.** Check every name against the pinned crate's source in
  `~/.cargo/registry/src/*/<crate>-<version>/`, GTK's C source in
  `../gimbal-refs/gtk-4.22.4/`, libadwaita's in `../gimbal-refs/libadwaita-1.9.1/`,
  and libghostty-vt's headers. Cite `file:line` for what isn't obvious.
- **Every action is a named command** in `gterm-core/src/command.rs`. Menus,
  buttons and shortcuts only dispatch those.
- **A program can do anything at any time:** end, change its name, print without
  end, ask for the keyboard. Nothing the person is doing (a drag, an open menu, a
  question) may break because of it.
- **The window never waits for a program, or for a folder.** Reading and writing are
  threads' work. On a server that is gone, even asking whether there is a folder takes
  minutes: `ask.rs` asks beside the window.
- **No fixed sizes, colours, fonts or durations in widgets.** Sizes are design
  tokens times the scale; colours come from the live theme; fonts from the
  desktop or the settings; durations go through `motion::ms`. Only `look/` builds
  CSS.
- **Nothing that is measured may get slower by more than a tenth.** The numbers
  are in `docs/notes/`, the newest in `M5.md`.
- **No new dependency without a reason,** pinned with `=x.y.z`.
- **License header** in every source file:
  `// SPDX-License-Identifier: GPL-3.0-or-later`.
- **Plain words** in everything the person reads: no jargon, no command names.
- Tests for everything in `gterm-core` and `gterm-engine`. In `gterm-ui`, put
  decisions in pure functions and test those; test the rest with real shells.

## Notes

Each part writes `docs/notes/<part>.md`: what was built, what was checked and how
(commands and their output), what still needs Kyle's hands, and anything to
change outside your files.
