// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/session.rs
//! One shell with its blocks: the part a tile talks to.

use std::cell::RefCell;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Instant;

use crate::blocks::{Block, Blocks, Event, Screen};
use crate::pty::{FromShell, Pty};
use crate::shell::{self, Marker, StartupFile, Token};
use crate::vt::{Colors, Size, Terminal, encode_paste};

/// What terminals are told they are. A name of our own would be unknown on
/// other machines, which breaks programs over ssh.
const TERM: &str = "xterm-256color";

impl Screen for Terminal {
    fn text(&self) -> String {
        Terminal::text(self)
    }
    fn wipe(&mut self) {
        Terminal::wipe(self);
    }
    fn write_text(&mut self, text: &str) {
        self.write(text.replace('\n', "\r\n").as_bytes());
    }
}

pub struct Options {
    /// Where the shell starts. The home folder if this one is gone.
    pub folder: PathBuf,
    pub size: Size,
    pub colors: Colors,
    /// Set or, with `None`, removed for the shell. Tests set `HOME` here.
    pub environment: Vec<(OsString, Option<OsString>)>,
}

pub struct Session {
    pty: Pty,
    token: Token,
    blocks: Blocks<Terminal>,
    /// The size and colours the next terminal is made with.
    fresh: Rc<RefCell<(Size, Colors)>>,
    /// Gone once bash has read it.
    startup: Option<StartupFile>,
    /// Bash takes a paste as a paste. Off only if the person's inputrc says so.
    takes_paste: bool,
}

impl Session {
    /// Start bash. Give what comes through the channel to [`Self::hear`].
    pub fn start(options: Options) -> io::Result<(Self, async_channel::Receiver<FromShell>)> {
        let token = Token::random()?;
        let startup = StartupFile::write(&token)?;
        let folder = if options.folder.is_dir() {
            options.folder
        } else {
            std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
        };
        let mut command = Command::new(shell::program(std::env::var_os("SHELL")));
        command
            .arg("--rcfile")
            .arg(startup.path())
            .arg("-i")
            .current_dir(&folder)
            .env("TERM", TERM)
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "gimbal-terminal")
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
            // Another shell's hooks, exported, would run before ours exist.
            .env_remove("PROMPT_COMMAND")
            .env_remove("PS0")
            // Set by the terminal Gimbal Terminal was started from, if any.
            .env_remove("COLUMNS")
            .env_remove("LINES");
        for (name, value) in options.environment {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let (pty, from_shell) = Pty::spawn(command, options.size)?;
        let fresh = Rc::new(RefCell::new((options.size, options.colors)));
        let next = fresh.clone();
        let blocks = Blocks::new(&folder, move || {
            let (size, colors) = &*next.borrow();
            Terminal::new(*size, colors)
        });
        Ok((
            Self {
                pty,
                token,
                blocks,
                fresh,
                startup: Some(startup),
                takes_paste: true,
            },
            from_shell,
        ))
    }

    /// Take in what the shell sent.
    pub fn hear(&mut self, message: FromShell) -> Vec<Event> {
        match message {
            FromShell::Output(data) => self.output(&data),
            FromShell::Over(exit) => self.blocks.over(exit, Instant::now()),
        }
    }

    /// Give the bytes to whichever terminal they belong to. A marker switches
    /// terminals at exactly the right byte.
    pub fn output(&mut self, data: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut rest = data;
        while !rest.is_empty() {
            let screen = self.blocks.screen();
            let fed = screen.feed(rest);
            rest = &rest[fed.used..];
            let replies = screen.take_replies();
            self.pty.write(replies);
            if let Some(marker) = fed.note.and_then(|note| self.token.parse(&note)) {
                if marker == Marker::Ready {
                    // Bash has read its start-up file, and has said by now
                    // whether it takes pastes.
                    self.startup = None;
                    self.takes_paste = self.blocks.waiting_screen().bracketed_paste();
                }
                events.extend(self.blocks.marker(marker, Instant::now()));
            }
        }
        let settled = self.blocks.settle(Instant::now());
        if matches!(settled, Some(Event::TypedAhead(_))) {
            // The person gets it back in the command box. Left here, it would
            // run together with the next command.
            self.pty.write(vec![CONTROL_U]);
        }
        events.extend(settled);
        events
    }

    /// Give up on the first prompt: see [`Blocks::stop_waiting_for_prompt`].
    pub fn stop_waiting_for_prompt(&mut self) -> Option<Event> {
        self.blocks.stop_waiting_for_prompt(Instant::now())
    }

    /// Whether [`Self::run`] would start its command now.
    pub fn is_waiting(&self) -> bool {
        self.blocks.is_waiting(Instant::now())
    }

    /// Run what the person wrote: one paste, then Return. So a loop over
    /// several lines arrives whole.
    pub fn run(&mut self, text: &str) {
        let mut data = Vec::new();
        if self.blocks.has_typed_ahead() {
            data.push(CONTROL_U);
        }
        data.extend(encode_paste(text, self.takes_paste));
        data.push(b'\r');
        self.blocks.sent(text, Instant::now());
        self.pty.write(data);
    }

    /// Send keys to the running program. `text` is what they type, if
    /// anything.
    pub fn type_keys(&mut self, keys: Vec<u8>, text: &str) {
        self.blocks.typed(text);
        self.pty.write(keys);
    }

    /// Paste into the running program.
    pub fn paste(&mut self, text: &str) {
        let bracketed = self
            .blocks
            .running()
            .is_some_and(|block| block.screen.bracketed_paste());
        self.pty.write(encode_paste(text, bracketed));
    }

    pub fn resize(&mut self, size: Size) {
        if self.fresh.borrow().0 == size {
            return;
        }
        self.fresh.borrow_mut().0 = size;
        self.blocks.waiting_screen().resize(size);
        if let Some(block) = self.blocks.running_mut() {
            block.screen.resize(size);
        }
        self.pty.resize(size);
    }

    pub fn size(&self) -> Size {
        self.fresh.borrow().0
    }

    /// Use these colours from now on. A finished block takes them when it is
    /// next drawn: see [`Self::colors`].
    pub fn set_colors(&mut self, colors: Colors) {
        self.fresh.borrow_mut().1 = colors;
        self.blocks.waiting_screen().set_colors(&colors);
        if let Some(block) = self.blocks.running_mut() {
            block.screen.set_colors(&colors);
        }
    }

    pub fn colors(&self) -> Colors {
        self.fresh.borrow().1
    }

    pub fn blocks(&self) -> &[Block<Terminal>] {
        self.blocks.list()
    }

    pub fn blocks_mut(&mut self) -> &mut [Block<Terminal>] {
        self.blocks.list_mut()
    }

    pub fn running(&self) -> Option<&Block<Terminal>> {
        self.blocks.running()
    }

    pub fn running_mut(&mut self) -> Option<&mut Block<Terminal>> {
        self.blocks.running_mut()
    }

    /// A program has the whole tile.
    pub fn is_full_screen(&self) -> bool {
        self.running()
            .is_some_and(|block| block.screen.full_screen())
    }

    pub fn is_over(&self) -> bool {
        self.blocks.is_over()
    }

    pub fn folder(&self) -> &Path {
        self.blocks.folder()
    }

    /// The shell's process id, which is also its session's.
    pub fn shell(&self) -> i32 {
        self.pty.shell()
    }
}

/// `unix-line-discard` in bash, whichever keys the person uses.
const CONTROL_U: u8 = 0x15;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Kind;
    use crate::vt::Rgb;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    const SIZE: Size = Size {
        cols: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };

    /// Real bash, in a home folder of its own.
    struct Bash {
        session: Session,
        from: async_channel::Receiver<FromShell>,
        events: Vec<Event>,
        home: PathBuf,
    }

    impl Drop for Bash {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    impl Bash {
        fn new() -> Self {
            Self::with("", "")
        }

        /// With these in `~/.bashrc` and `~/.inputrc`.
        fn with(bashrc: &str, inputrc: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let home = std::env::temp_dir().join(format!(
                "gimbal-terminal-term-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&home).expect("a new home");
            std::fs::write(home.join(".bashrc"), bashrc).expect(".bashrc");
            std::fs::write(home.join(".inputrc"), inputrc).expect(".inputrc");
            let (session, from) = Session::start(Options {
                folder: home.clone(),
                size: SIZE,
                colors: Colors {
                    foreground: Rgb::default(),
                    background: Rgb::default(),
                    cursor: Rgb::default(),
                    palette: [Rgb::default(); 256],
                },
                environment: vec![
                    ("HOME".into(), Some(home.clone().into())),
                    ("HISTFILE".into(), None),
                    ("INPUTRC".into(), Some(home.join(".inputrc").into())),
                    ("SHELL".into(), None),
                ],
            })
            .expect("bash");
            let mut bash = Self {
                session,
                from,
                events: Vec::new(),
                home,
            };
            bash.wait("the first prompt", |bash| bash.session.is_waiting());
            bash
        }

        /// Take in what comes for `time`.
        fn listen(&mut self, time: Duration) {
            let end = Instant::now() + time;
            while Instant::now() < end {
                match self.from.try_recv() {
                    Ok(message) => self.events.extend(self.session.hear(message)),
                    Err(_) => std::thread::sleep(Duration::from_millis(1)),
                }
            }
        }

        fn wait(&mut self, what: &str, done: impl Fn(&Bash) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !done(self) {
                assert!(
                    Instant::now() < end,
                    "timed out waiting for {what}: {:?}",
                    self.session.blocks.waiting_screen().text()
                );
                self.listen(Duration::from_millis(1));
            }
        }

        fn run(&mut self, text: &str) {
            self.session.run(text);
            self.wait(text, |bash| bash.session.is_waiting());
        }

        /// Run it, and give back what its block shows and its exit code.
        fn result(&mut self, text: &str) -> (String, Option<i32>) {
            let before = self.session.blocks().len();
            self.run(text);
            assert_eq!(self.session.blocks().len(), before + 1, "{text:?}");
            let block = self.session.blocks().last().expect("a block");
            assert_eq!(block.command, text);
            assert!(!block.running);
            (block.screen.text(), block.exit)
        }

        fn type_text(&mut self, text: &str) {
            self.session.type_keys(text.as_bytes().to_vec(), text);
        }

        fn running_text(&self) -> String {
            self.session
                .running()
                .map(|block| block.screen.text())
                .unwrap_or_default()
        }

        /// Wait for the last line on screen to start with this.
        fn wait_for_line(&mut self, start: &str) {
            self.wait(start, |bash| {
                bash.running_text()
                    .lines()
                    .last()
                    .is_some_and(|line| line.starts_with(start))
            });
        }
    }

    fn ok(text: &str) -> (String, Option<i32>) {
        (text.to_string(), Some(0))
    }

    #[test]
    fn commands_come_back_as_blocks_with_their_codes() {
        let mut bash = Bash::new();
        assert_eq!(bash.result("echo hi"), ok("hi"));
        assert_eq!(bash.result("false"), (String::new(), Some(1)));
        assert_eq!(bash.result("(exit 7)"), (String::new(), Some(7)));
        assert_eq!(
            bash.result("for i in 1 2; do\n  echo line $i\ndone"),
            ok("line 1\nline 2")
        );
        assert_eq!(bash.result("cat <<EOF\nhere\nEOF"), ok("here"));
        assert_eq!(bash.result("printf half"), ok("half"));
        assert_eq!(bash.result("echo next"), ok("next"));
        assert_eq!(
            bash.result("echo '日本 é 👩\u{200d}👩\u{200d}👧'"),
            ok("日本 é 👩\u{200d}👩\u{200d}👧")
        );
        assert_eq!(bash.result("echo 'a\tb'"), ok("a       b"));
    }

    #[test]
    fn a_program_reads_the_keyboard_and_a_password_stays_hidden() {
        let mut bash = Bash::new();
        bash.session.run("read -p 'name? ' x; echo got $x");
        bash.wait_for_line("name?");
        bash.type_text("bob\r");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        assert_eq!(bash.session.blocks()[0].screen.text(), "name? bob\ngot bob");
        bash.session
            .run("read -rsp 'password: ' x; echo; echo ${#x}");
        bash.wait_for_line("password:");
        bash.type_text("secret\r");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        assert_eq!(bash.session.blocks()[1].screen.text(), "password:\n6");
    }

    #[test]
    fn clearing_the_screen_only_clears_the_commands_own_block() {
        let mut bash = Bash::new();
        assert_eq!(bash.result("echo first"), ok("first"));
        for wipe in ["clear", "reset", "printf '\\ec'"] {
            assert_eq!(
                bash.result(&format!("echo before; {wipe}; echo after")).0,
                "after",
                "{wipe}"
            );
        }
        assert_eq!(bash.session.blocks()[0].screen.text(), "first");
    }

    #[test]
    fn a_full_screen_program_leaves_the_blocks_as_they_were() {
        let mut bash = Bash::new();
        bash.run("echo first");
        bash.session
            .run("printf '\\e[?1049hFULL'; read x; printf '\\e[?1049l'; echo back");
        bash.wait("the full screen", |bash| bash.session.is_full_screen());
        bash.wait_for_line("FULL");
        bash.type_text("\r");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        assert!(!bash.session.is_full_screen());
        let texts: Vec<_> = bash
            .session
            .blocks()
            .iter()
            .map(|block| block.screen.text())
            .collect();
        assert_eq!(texts, ["first", "back"]);
    }

    #[test]
    fn what_a_program_leaves_on_does_not_reach_the_next_block() {
        let mut bash = Bash::new();
        bash.run("printf '\\e[?25l\\e[?1000h\\e[31mred'");
        bash.run("echo plain");
        let blocks = bash.session.blocks();
        assert!(blocks[0].screen.styled_text().contains("38;5;1"));
        assert!(!blocks[1].screen.styled_text().contains("38;5;1"));
        assert!(!blocks[1].screen.wants_mouse());
    }

    #[test]
    fn printed_markers_change_nothing() {
        let mut bash = Bash::new();
        assert_eq!(bash.result("printf 'a\\e]133;D;9\\ab\\n'"), ok("ab"));
        assert_eq!(
            bash.result("printf 'a\\e]7717;guess;end;9;/\\ab\\n'"),
            ok("ab")
        );
    }

    #[test]
    fn a_nested_shell_with_the_standard_markers_is_one_block() {
        let mut bash = Bash::new();
        // What fish sends by default, here or over ssh.
        let marked = "PS1='\\[\\e]133;D;5\\a\\e]133;A\\a\\]inner> \\[\\e]133;B\\a\\]'\n\
                      PS0='\\e]133;C\\a'\n";
        std::fs::write(bash.home.join("marked.bash"), marked).expect("a file");
        bash.session.run("bash --rcfile ~/marked.bash -i");
        bash.wait_for_line("inner>");
        bash.type_text("echo inside\r");
        bash.wait("the inner command", |bash| {
            bash.running_text().matches("inner>").count() == 2
        });
        bash.type_text("exit 4\r");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        assert_eq!(bash.session.blocks().len(), 1);
        assert_eq!(bash.session.blocks()[0].exit, Some(4));
        assert!(
            bash.session.blocks()[0]
                .screen
                .text()
                .contains("\ninside\n")
        );
    }

    #[test]
    fn the_folder_follows_cd_even_with_a_strange_name() {
        let mut bash = Bash::new();
        assert_eq!(bash.session.folder(), bash.home);
        bash.run("mkdir 'a;b é' && cd 'a;b é'");
        assert_eq!(bash.session.folder(), bash.home.join("a;b é"));
        assert_eq!(bash.session.blocks()[0].folder, bash.home);
        bash.run("cd /");
        assert_eq!(bash.session.folder(), Path::new("/"));
    }

    #[test]
    fn the_persons_own_hooks_keep_working() {
        let mut bash = Bash::with(
            "ran=0\nPROMPT_COMMAND='ran=$((ran+1)); PS1=\"fancy $ran> \"'\nPS0='(mine)'\n",
            "",
        );
        assert_eq!(bash.result("false").1, Some(1));
        assert_eq!(bash.result("echo $? $((ran > 1))"), ok("(mine)1 1"));
        // As a list, and with `set -u` and Vi keys.
        let mut bash = Bash::with("PROMPT_COMMAND=('one=1' 'two=2')\nset -u\nset -o vi\n", "");
        assert_eq!(bash.result("echo $one $two"), ok("1 2"));
        assert_eq!(bash.result("echo fine"), ok("fine"));
    }

    #[test]
    fn scripts_that_change_the_prompt_do_not_lose_the_markers() {
        let mut bash = Bash::new();
        bash.run("PS1=\"(venv) $PS1\"");
        assert_eq!(bash.result("echo one"), ok("one"));
        // Replacing the hooks costs one exit code, at most.
        bash.run("PROMPT_COMMAND='history -a'");
        assert_eq!(bash.result("(exit 7)").1, Some(7));
        bash.run("PS0=");
        assert_eq!(bash.result("echo two"), ok("two"));
        // One added after ours that hides the marker, as starship's does.
        bash.run("PROMPT_COMMAND+=('PS1=\"star> \"')");
        assert_eq!(bash.result("echo three"), ok("three"));
        assert_eq!(bash.result("echo four"), ok("four"));
        // Removing them altogether.
        bash.run("unset PROMPT_COMMAND");
        assert_eq!(bash.result("echo five").0, "five");
    }

    #[test]
    fn a_command_longer_than_the_screen_runs_once() {
        let mut bash = Bash::new();
        let long = "x".repeat(12_000);
        assert_eq!(bash.result(&format!("echo {long}")), ok(&long));
        assert_eq!(bash.result("echo after"), ok("after"));
    }

    #[test]
    fn bash_says_why_it_would_not_run_something() {
        let mut bash = Bash::new();
        let (text, exit) = bash.result("echo a; )");
        assert!(text.starts_with("bash: syntax error near"), "{text:?}");
        assert_eq!(exit, Some(2));
        assert_eq!(bash.session.blocks()[0].kind, Kind::Refused);
        // The echo of a long line wraps, and is still left out.
        let (text, _) = bash.result(&format!("echo {}; )", "y".repeat(300)));
        assert!(text.starts_with("bash: syntax error near"), "{text:?}");
        let blocks = bash.session.blocks().len();
        for nothing in ["", "   ", "# a comment"] {
            bash.run(nothing);
        }
        assert_eq!(bash.session.blocks().len(), blocks);
    }

    #[test]
    fn a_background_job_gets_a_note_and_a_resize_does_not() {
        let mut bash = Bash::new();
        bash.run("(sleep 0.3; echo late) & true");
        bash.session.resize(Size { cols: 100, ..SIZE });
        bash.listen(Duration::from_millis(150));
        assert_eq!(
            bash.session.blocks().len(),
            1,
            "a redrawn prompt is nothing"
        );
        bash.wait("the note", |bash| bash.session.blocks().len() == 2);
        let note = &bash.session.blocks()[1];
        assert_eq!((note.kind, note.screen.text()), (Kind::Note, "late".into()));
        let (text, _) = bash.result("tput cols");
        // Bash reports the finished job in whichever block comes next.
        assert!(text.starts_with("100\n[1]+  Done"), "{text:?}");
    }

    #[test]
    fn a_greeting_is_shown_before_the_first_command() {
        let bash = Bash::with("echo Welcome\n", "");
        let blocks = bash.session.blocks();
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            (blocks[0].kind, blocks[0].screen.text()),
            (Kind::Note, "Welcome".into())
        );
    }

    #[test]
    fn typing_too_early_is_noticed_and_cleared() {
        let mut bash = Bash::new();
        bash.session.run("sleep 0.2");
        bash.wait("the start", |bash| bash.session.running().is_some());
        bash.type_text("ec");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        bash.wait("the echo", |bash| {
            bash.events.contains(&Event::TypedAhead("ec".into()))
        });
        assert_eq!(bash.result("echo clean"), ok("clean"));
        assert_eq!(bash.session.blocks().len(), 2, "its echo is not output");
        // Without waiting for its echo, the next command still runs alone.
        bash.session.run("sleep 0.2");
        bash.wait("the start", |bash| bash.session.running().is_some());
        bash.type_text("junk");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        assert_eq!(bash.result("echo alone"), ok("alone"));
    }

    #[test]
    fn a_whole_line_typed_too_early_runs_as_its_own_command() {
        let mut bash = Bash::new();
        bash.session.run("sleep 0.2");
        bash.wait("the start", |bash| bash.session.running().is_some());
        bash.type_text("echo second\r");
        bash.wait("both", |bash| {
            bash.session.blocks().len() == 2 && bash.session.is_waiting()
        });
        let second = &bash.session.blocks()[1];
        assert_eq!(second.command, "echo second");
        assert_eq!(second.screen.text(), "second");
    }

    #[test]
    fn a_shell_that_does_not_take_pastes_still_runs_commands() {
        let mut bash = Bash::with("", "set enable-bracketed-paste off\n");
        assert!(!bash.session.takes_paste);
        assert_eq!(bash.result("echo hi"), ok("hi"));
    }

    #[test]
    fn the_shell_ending_closes_its_block_and_the_startup_file_is_gone() {
        let mut bash = Bash::new();
        assert!(bash.session.startup.is_none(), "removed once read");
        bash.session.run("exit 3");
        bash.wait("the end", |bash| bash.session.is_over());
        assert_eq!(bash.events.last(), Some(&Event::Over(Some(3))));
        let block = &bash.session.blocks()[0];
        assert_eq!((block.exit, block.running), (Some(3), false));
        assert!(!bash.session.is_waiting());
    }

    #[test]
    fn programs_are_told_which_terminal_this_is() {
        let mut bash = Bash::new();
        assert_eq!(
            bash.result("echo $TERM $COLORTERM $TERM_PROGRAM"),
            ok("xterm-256color truecolor gimbal-terminal")
        );
        assert_eq!(bash.result("tty -s && stty size"), ok("24 80"));
    }

    #[test]
    fn a_flood_ends_with_ctrl_c_and_keeps_only_its_last_lines() {
        let mut bash = Bash::new();
        bash.session.run("yes");
        bash.wait("a flood", |bash| {
            bash.session
                .running()
                .is_some_and(|block| block.screen.used_rows(true) > 50_000)
        });
        bash.session.type_keys(vec![3], "");
        bash.wait("the prompt", |bash| bash.session.is_waiting());
        let block = &bash.session.blocks()[0];
        assert_eq!(block.exit, Some(130));
        let rows = block.screen.used_rows(false);
        assert!((50_000..=101_000).contains(&rows), "{rows}");
    }
}
