// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/session.rs
//! One shell with its blocks: the part a tile talks to.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Instant;

use crate::blocks::{Block, Blocks, Event, Screen};
use crate::pty::{FromShell, Pty};
use crate::shell::{self, Marker, StartupFile, Token};
use crate::vt::{Colors, Size, Terminal, encode_paste};
use crate::words::{Asking, KEY, Pipes, Question};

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
    /// A program and its arguments, to run in place of a shell.
    pub program: Option<Vec<OsString>>,
    pub size: Size,
    pub colors: Colors,
    /// Set or, with `None`, removed for the shell. Tests set `HOME` here.
    pub environment: Vec<(OsString, Option<OsString>)>,
}

pub struct Session {
    pty: Pty,
    token: Token,
    pipes: Pipes,
    blocks: Blocks<Terminal>,
    /// The size and colours the next terminal is made with.
    fresh: Rc<RefCell<(Size, Colors)>>,
    /// Gone once bash has read it.
    startup: Option<StartupFile>,
    /// Bash takes a paste as a paste. Off only if the person's inputrc says so.
    takes_paste: bool,
}

impl Session {
    /// Start bash, or the program. Give what comes through the channel to
    /// [`Self::hear`]. A program is running from the first moment.
    pub fn start(options: Options) -> io::Result<(Self, async_channel::Receiver<FromShell>)> {
        let token = Token::random()?;
        let folder = if options.folder.is_dir() {
            options.folder
        } else {
            std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
        };
        let bash = shell::program(std::env::var_os("SHELL"));
        let ready = |program: &OsStr| {
            let mut command = Command::new(program);
            command
                .current_dir(&folder)
                .env("TERM", TERM)
                .env("COLORTERM", "truecolor")
                .env("TERM_PROGRAM", "gimbal-terminal")
                .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
                // Set by the terminal Gimbal Terminal was started from, if any.
                .env_remove("COLUMNS")
                .env_remove("LINES");
            for (name, value) in &options.environment {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                };
            }
            command
        };
        let mut startup = None;
        let mut shown = None;
        let (pty, from_shell) = match options.program.as_deref() {
            Some([program, arguments @ ..]) => {
                shown = Some(command_line(program, arguments));
                let mut command = ready(program);
                command.args(arguments);
                match Pty::spawn(command, options.size) {
                    // `-e "vim notes.txt"` is a command line in one piece.
                    Err(error)
                        if error.kind() == io::ErrorKind::NotFound
                            && arguments.is_empty()
                            && program.to_string_lossy().trim().contains(' ') =>
                    {
                        shown = Some(program.to_string_lossy().into_owned());
                        let mut command = ready(bash.as_os_str());
                        command.arg("-c").arg(program);
                        Pty::spawn(command, options.size)?
                    }
                    started => started?,
                }
            }
            _ => {
                let file = StartupFile::write(&token)?;
                let mut command = ready(bash.as_os_str());
                command
                    .arg("--rcfile")
                    .arg(file.path())
                    .arg("-i")
                    // Another shell's hooks, exported, would run before ours
                    // exist.
                    .env_remove("PROMPT_COMMAND")
                    .env_remove("PS0");
                startup = Some(file);
                Pty::spawn(command, options.size)?
            }
        };
        let fresh = Rc::new(RefCell::new((options.size, options.colors)));
        let next = fresh.clone();
        let mut blocks = Blocks::new(&folder, move || {
            let (size, colors) = &*next.borrow();
            Terminal::new(*size, colors)
        });
        if let Some(shown) = shown {
            blocks.only_program(shown, Instant::now());
        }
        Ok((
            Self {
                pty,
                pipes: Pipes::new(token.pipes()),
                token,
                blocks,
                fresh,
                startup,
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
            let call = screen.take_call();
            self.pty.write(replies);
            // Bash itself rings when it can't make sense of a key.
            events.extend(call.filter(|_| self.running().is_some()).map(Event::Called));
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

    /// Something was typed into the last program that bash may still have on its
    /// line. If so, [`Event::TypedAhead`] follows a moment after the prompt.
    pub fn has_typed_ahead(&self) -> bool {
        self.blocks.has_typed_ahead()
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

    /// Ask the shell what could come next. None if it isn't waiting for a command.
    pub fn ask(&mut self, question: &Question) -> Option<Asking> {
        if !self.blocks.is_at_prompt() {
            return None;
        }
        let asking = self.pipes.ask(question).ok()?;
        self.pty.write(KEY.to_vec());
        Some(asking)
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

/// A program and its arguments as a person would type them, without the folder
/// the program is in.
fn command_line(program: &OsStr, arguments: &[OsString]) -> String {
    let name = Path::new(program).file_name().unwrap_or(program);
    std::iter::once(name)
        .chain(arguments.iter().map(OsString::as_os_str))
        .map(|word| {
            let word = word.to_string_lossy();
            let plain = |c: char| c.is_alphanumeric() || "%+,-./:=@_~".contains(c);
            if !word.is_empty() && word.chars().all(plain) {
                word.into_owned()
            } else {
                format!("'{}'", word.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `unix-line-discard` in bash, whichever keys the person uses.
const CONTROL_U: u8 = 0x15;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Kind;
    use crate::vt::{Call, Rgb};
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
                program: None,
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
    fn only_a_program_that_runs_can_ask_for_the_person() {
        let mut bash = Bash::new();
        bash.run("printf 'a\\ab'; sleep 0.05; printf '\\e]9;Look here\\a'");
        let calls: Vec<Call> = bash
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Called(call) => Some(call.clone()),
                _ => None,
            })
            .collect();
        let message = Call::Message {
            title: String::new(),
            body: "Look here".into(),
        };
        assert_eq!(calls, [Call::Bell, message]);
        // A key that bash has no use for makes it ring.
        bash.events.clear();
        bash.session.pty.write(b"\x1b[99~".to_vec());
        bash.listen(Duration::from_millis(100));
        assert!(!bash.events.iter().any(|it| matches!(it, Event::Called(_))));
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

    /// Run a program in place of a shell, to its end.
    fn program(words: &[&str]) -> io::Result<(Session, Vec<Event>)> {
        let (mut session, from) = Session::start(Options {
            folder: "/usr".into(),
            program: Some(words.iter().map(OsString::from).collect()),
            size: SIZE,
            colors: Colors {
                foreground: Rgb::default(),
                background: Rgb::default(),
                cursor: Rgb::default(),
                palette: [Rgb::default(); 256],
            },
            environment: Vec::new(),
        })?;
        assert!(session.running().is_some(), "from the first moment");
        let mut events = Vec::new();
        let end = Instant::now() + Duration::from_secs(10);
        while !session.is_over() {
            assert!(Instant::now() < end, "it never ended");
            match from.try_recv() {
                Ok(message) => events.extend(session.hear(message)),
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        Ok((session, events))
    }

    #[test]
    fn a_program_can_run_in_place_of_a_shell() {
        let (session, events) =
            program(&["sh", "-c", "pwd; echo \"$1\"; exit 3", "x", "a  b"]).expect("sh");
        let block = &session.blocks()[0];
        assert_eq!(block.screen.text(), "/usr\na  b");
        assert_eq!(block.command, "sh -c 'pwd; echo \"$1\"; exit 3' x 'a  b'");
        assert_eq!((block.exit, block.running), (Some(3), false));
        assert_eq!(events, [Event::Finished(block.id), Event::Over(Some(3))]);
        assert_eq!(session.blocks().len(), 1);
    }

    #[test]
    fn a_command_line_in_one_piece_goes_through_the_shell() {
        let (session, _) = program(&["echo one | tr o 0"]).expect("a command line");
        assert_eq!(session.blocks()[0].screen.text(), "0ne");
        assert_eq!(session.blocks()[0].command, "echo one | tr o 0");
        // The whole path is not what a person would call it.
        let sh = shell::program(None);
        let whole = std::env::var_os("PATH")
            .and_then(|path| {
                std::env::split_paths(&path)
                    .map(|folder| folder.join(&sh))
                    .find(|file| file.is_file())
            })
            .expect("bash");
        let whole = whole.to_str().expect("text");
        let (session, _) = program(&[whole, "-c", "true"]).expect("bash");
        assert_eq!(session.blocks()[0].command, "bash -c true");
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let error = program(&["no-such-program"]).err().expect("an error");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        let error = program(&["/usr"]).err().expect("an error");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_command_with_a_space_in_front_stays_out_of_bashs_own_history() {
        for (bashrc, expected) in [
            ("", "echo kept\nexit\n"),
            ("HISTCONTROL=erasedups", "echo kept\nexit\n"),
            ("HISTCONTROL=ignoreboth", "echo kept\nexit\n"),
        ] {
            let mut bash = Bash::with(bashrc, "");
            for command in [" echo secret", "echo kept", "exit"] {
                bash.session.run(command);
                bash.wait(command, |bash| {
                    bash.session.is_waiting() || bash.session.is_over()
                });
            }
            let file = std::fs::read_to_string(bash.home.join(".bash_history"));
            assert_eq!(file.expect("bash wrote it"), expected, "{bashrc}");
        }
    }

    // ----- what could come next -------------------------------------------

    use crate::words::{Answer, What};
    use gterm_core::shell_text::here;

    impl Bash {
        fn start_asking(&mut self, text: &str) -> Asking {
            let here = here(text, text.len()).expect("a command");
            let question = Question::about(text, &here);
            self.session.ask(&question).expect("it waits")
        }

        #[track_caller]
        fn ask(&mut self, text: &str) -> Answer {
            let asking = self.start_asking(text);
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(answer) = asking.answer_now() {
                    return answer;
                }
                assert!(Instant::now() < end, "no answer to {text:?}");
                self.listen(Duration::from_millis(1));
            }
        }

        #[track_caller]
        fn found(&mut self, text: &str) -> Vec<String> {
            let answer = self.ask(text).found.into_iter();
            answer.map(|(_, text)| text).collect()
        }

        /// The processes in the shell's session.
        fn processes(&self) -> usize {
            let shell = self.session.shell().to_string();
            let all = std::fs::read_dir("/proc").expect("/proc").flatten();
            all.filter(|entry| {
                std::fs::read_to_string(entry.path().join("stat")).is_ok_and(|stat| {
                    let rest = stat.rsplit(')').next().unwrap_or_default();
                    let fields: Vec<&str> = rest.split_whitespace().collect();
                    fields.first() != Some(&"Z") && fields.get(3) == Some(&shell.as_str())
                })
            })
            .count()
        }

        fn pipes_left(&self) -> usize {
            let base = self.session.token.pipes();
            let left = ["ask", "say"].map(|end| base.with_extension(end).exists());
            left.into_iter().filter(|there| *there).count()
        }
    }

    #[test]
    fn the_waiting_shell_knows_what_could_come_next() {
        let mut bash = Bash::with("alias qzxa=ls\nqzxf() { :; }\nQZXV=1\n", "");
        bash.run("mkdir -p 'my dir/in' Docs; touch 'my file' \"it's\" docker .hidden");
        let mut found = bash.ask("qzx").found;
        found.sort();
        let names = [(What::Alias, "qzxa"), (What::Function, "qzxf")];
        assert_eq!(found, names.map(|(what, name)| (what, name.to_string())));
        // One that is made now counts, too.
        bash.run("qzxnew() { :; }");
        assert_eq!(bash.found("qzxn"), ["qzxnew"]);
        assert!(bash.found("ec").contains(&"echo".to_string()));
        assert_eq!(bash.found("echo $QZX"), ["QZXV"]);
        assert_eq!(bash.found("echo \"${QZX"), ["QZXV"]);
        // What answers has variables, too, and they are nobody's business.
        bash.run("count=7; complete -v vars");
        for (start, expected) in [
            ("kin", vec![]),
            ("piec", vec![]),
            ("spe", vec![]),
            ("COMP_LIN", vec![]),
            ("coun", vec!["count"]),
        ] {
            assert_eq!(bash.found(&format!("echo ${start}")), expected);
            assert_eq!(bash.found(&format!("vars {start}")), expected);
        }

        let mut files = bash.ask("nothing my").found;
        files.sort();
        let both = [(What::Folder, "my dir"), (What::File, "my file")];
        assert_eq!(files, both.map(|(what, name)| (what, name.to_string())));
        assert!(bash.ask("nothing my").are_files);
        assert_eq!(bash.found("nothing 'my f"), ["my file"]);
        assert_eq!(bash.found("nothing my\\ dir/"), ["my dir/in"]);
        assert_eq!(bash.found("nothing ~/my\\ f"), ["~/my file"]);
        assert_eq!(
            bash.ask("nothing ~/Docs").found,
            [(What::Folder, "~/Docs".into())]
        );
        assert_eq!(bash.found("nothing $HOME/Docs"), ["$HOME/Docs"]);
        assert_eq!(bash.found("nothing >it"), ["it's"]);
        let mut either = bash.found("nothing do");
        either.sort();
        assert_eq!(either, ["Docs", "docker"], "capitals don't matter");
        assert_eq!(bash.found("nothing zzz"), [""; 0]);
        assert_eq!(bash.session.blocks().len(), 3, "nothing of it shows");
    }

    #[test]
    fn a_completion_gets_what_bash_would_give_it() {
        let show = r#"
            _show() {
              COMPREPLY=("$1|$2|$3|${#COMP_WORDS[@]}|$COMP_CWORD|$COMP_LINE|$COMP_POINT")
              compopt -o nospace
            }
            complete -F _show thing
            alias t='thing one'
            alias grab='grab --all'
            complete -W "one two three" -o nosort list
            _later() { complete -W "loaded" "$1"; return 124; }
            complete -D -F _later
            _empty() { COMPREPLY=(); }
            complete -o default -F _empty files
            complete -F _empty none
            complete -d folders
            _names() { compopt -o filenames; COMPREPLY=("a b" Docs); }
            complete -F _names names
            _quoted() { [[ ${COMP_WORDS[-1]} == \'* ]] && COMPREPLY=("${COMP_WORDS[-1]}|$2|$COMP_LINE"); }
            complete -F _quoted quoted
        "#;
        let mut bash = Bash::with(show, "");
        bash.run("mkdir Docs; touch 'a b'");
        assert_eq!(bash.found("thing a b"), ["thing|b|a|3|2|thing a b|9"]);
        assert_eq!(bash.found("ls; thing "), ["thing||thing|2|1|thing |6"]);
        assert_eq!(bash.found("thing --x=y"), ["thing|y|=|4|3|thing --x=y|11"]);
        assert_eq!(
            bash.found("thing 'a b"),
            ["thing|a b|thing|2|1|thing 'a b|10"]
        );
        assert_eq!(
            bash.found("./bin/thing x"),
            ["./bin/thing|x|./bin/thing|2|1|./bin/thing x|13"]
        );
        // An alias is what it stands for.
        assert_eq!(bash.found("t a"), ["thing|a|one|3|2|thing one a|11"]);
        assert!(bash.ask("thing ").no_space);
        let list = bash.ask("list t");
        assert!(list.in_order && !list.no_space && !list.are_files);
        assert_eq!(
            list.found,
            ["two", "three"].map(|it| (What::Word, it.to_string()))
        );
        assert_eq!(
            bash.found("other "),
            ["loaded"],
            "what a package has for it"
        );
        assert_eq!(bash.found("grab "), ["loaded"], "not without end");
        assert_eq!(
            bash.found("files a"),
            ["a b"],
            "files if there's nothing else"
        );
        assert_eq!(bash.found("none a"), [""; 0]);
        assert_eq!(bash.found("none ./a"), ["./a b"], "but a path is one");
        // However it is quoted, it comes as if after one open quote.
        for word in ["a\\ b", "'a b", "\"a b", "'a 'b", "a' b"] {
            let found = bash.found(&format!("quoted {word}"));
            assert_eq!(found, ["'a b|a b|quoted 'a b"], "{word}");
        }
        assert_eq!(
            bash.found("quoted x=it\\'s"),
            [r"'it'\''s|it's|quoted x='it'\''s"]
        );
        assert_eq!(bash.found("folders "), ["Docs"]);
        let names = bash.ask("names ").found;
        assert_eq!(
            names,
            [(What::File, "a b".into()), (What::Folder, "Docs".into())]
        );
        // Nothing of all this has changed the shell itself.
        let (kept, _) = bash.result("complete -p | grep -c loaded; type -t compopt");
        assert_eq!(kept, "0\nbuiltin");
    }

    #[test]
    fn asking_leaves_the_shell_as_it_was() {
        for keys in ["emacs", "vi"] {
            let mut bash = Bash::with(&format!("set -o {keys}\nset -u\n"), "");
            for (before, after, expected) in [
                ("(exit 9)", "echo $?", "9"),
                ("echo one two", "echo $_", "two"),
                ("false | true | (exit 3)", "echo ${PIPESTATUS[*]}", "1 0 3"),
            ] {
                bash.run(before);
                bash.ask("ec");
                assert_eq!(bash.result(after).0, expected, "{after} with {keys}");
            }
            // Right before a command, and with nobody waiting for the answer.
            drop(bash.start_asking("ec"));
            let asking = bash.start_asking("ec");
            assert_eq!(bash.result("echo behind"), ok("behind"));
            bash.wait("the answer", |_| asking.answer_now().is_some());
            bash.session.run("read x");
            bash.wait("it to run", |bash| bash.session.running().is_some());
            let here = here("ec", 2).expect("a command");
            assert!(bash.session.ask(&Question::about("ec", &here)).is_none());
            bash.type_text("\r");
            bash.wait("the end", |bash| bash.session.is_waiting());
        }
    }

    #[test]
    fn a_completion_that_hangs_is_ended_with_all_it_started() {
        let hang = "_hang() { sleep 1000 | cat; }\ncomplete -F _hang hang\n\
                    _stay() { trap '' TERM; while :; do sleep 0.05; done; }\ncomplete -F _stay stay\n";
        let mut bash = Bash::with(hang, "");
        let before = bash.processes();
        for command in ["hang ", "stay "] {
            let asking = bash.start_asking(command);
            bash.wait("the copy", |bash| bash.processes() > before);
            assert_eq!(
                bash.result("echo free"),
                ok("free"),
                "the shell isn't held up"
            );
            bash.wait("the pipes to go", |bash| bash.pipes_left() == 0);
            drop(asking);
            bash.wait("the end of it all", |bash| bash.processes() == before);
        }
        // The next question stops the one before.
        let _first = bash.start_asking("hang ");
        bash.listen(Duration::from_millis(100));
        assert_eq!(bash.found("ech"), ["echo"]);
        bash.wait("the end of the first", |bash| bash.processes() == before);
        drop(bash.start_asking("hang "));
        let base = bash.session.token.pipes();
        drop(bash);
        assert!(!base.with_extension("ask").exists() && !base.with_extension("say").exists());
    }
}
