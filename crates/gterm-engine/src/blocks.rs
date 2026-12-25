// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/blocks.rs
//! One block for each command. The rules, with no terminal and no shell in
//! them, so every order of markers can be tested.
//!
//! What bash really does, all seen with real bash (`M5a-probe`):
//!
//! - it repeats [`Marker::Start`] for each command in one paste, with a single
//!   `End` after the last. They stay one block;
//! - it repeats [`Marker::Ready`] whenever it redraws the prompt. It is waiting
//!   only after an `End` and then a `Ready`;
//! - an `End` with no `Start` means it ran nothing. If it said why (a syntax
//!   error, `!` history), that is a failed block;
//! - a `Ready` while a command runs means a script replaced the hooks, so the
//!   end never came. The block ends without an exit code;
//! - a shell that ends leaves its last block open.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::shell::Marker;
use crate::vt::Call;

/// What the rules need of a terminal.
pub trait Screen {
    /// All its text, wrapped lines rejoined, without blank lines at the end.
    fn text(&self) -> String;
    /// Empty it, scrollback too.
    fn wipe(&mut self);
    fn write_text(&mut self, text: &str);
}

/// How long a prompt that should have come may take before the shell counts as
/// waiting anyway. A hook that hides our marker must not lock the person out.
const LATE_READY: Duration = Duration::from_millis(400);
/// The same for a command that was sent and never started: a comment, with the
/// hooks gone.
const LATE_START: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A command that ran, or is running.
    Command,
    /// Bash would not run it, and the block says why.
    Refused,
    /// Output no command here printed: a greeting from `~/.bashrc`, a prompt
    /// hook, or a job in the background.
    Note,
}

pub struct Block<S> {
    /// Never reused, so what is drawn can be kept by it.
    pub id: u64,
    pub kind: Kind,
    /// Empty for a note.
    pub command: String,
    /// Where it ran.
    pub folder: PathBuf,
    pub started: SystemTime,
    clock: Instant,
    /// Set when it has finished.
    pub took: Option<Duration>,
    /// None when bash never said.
    pub exit: Option<i32>,
    pub running: bool,
    pub screen: S,
}

impl<S> Block<S> {
    /// It ran and said it failed, or never got to run.
    pub fn failed(&self) -> bool {
        self.kind == Kind::Refused || self.exit.is_some_and(|code| code != 0)
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.took
            .unwrap_or_else(|| now.saturating_duration_since(self.clock))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// Before the first prompt.
    Starting,
    /// At a prompt, with nothing sent.
    Waiting,
    /// Text was sent, and bash has not started it.
    Sent { text: String, at: Instant },
    /// The last block is running.
    Running,
    /// Between a command's end and the next prompt, while the hooks run.
    Settling { since: Instant },
    /// The shell has ended.
    Over,
}

/// Something the tile has to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A block started to run.
    Started(u64),
    /// A block finished, or was added finished.
    Finished(u64),
    /// Bash waits for a command.
    Ready,
    /// The running program asks for the person.
    Called(Call),
    /// Typed while a command ran, and read by nothing. It was on bash's line,
    /// where nobody sees it, so it has been taken off.
    TypedAhead(String),
    /// The shell has ended.
    Over(Option<i32>),
}

pub struct Blocks<S> {
    make: Box<dyn FnMut() -> S>,
    /// Takes everything while no command runs: the echo of what was sent, and
    /// whatever else prints.
    waiting: S,
    list: Vec<Block<S>>,
    phase: Phase,
    /// The last block is a note that can still grow.
    note_open: bool,
    /// What was typed into the last command, to know its echo from output.
    typed: String,
    folder: PathBuf,
    next_id: u64,
}

impl<S: Screen> Blocks<S> {
    pub fn new(folder: &Path, mut make: impl FnMut() -> S + 'static) -> Self {
        Self {
            waiting: make(),
            make: Box::new(make),
            list: Vec::new(),
            phase: Phase::Starting,
            note_open: false,
            typed: String::new(),
            folder: folder.to_path_buf(),
            next_id: 1,
        }
    }

    pub fn list(&self) -> &[Block<S>] {
        &self.list
    }

    pub fn list_mut(&mut self) -> &mut [Block<S>] {
        &mut self.list
    }

    /// The folder the shell is in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn running(&self) -> Option<&Block<S>> {
        self.list.last().filter(|_| self.phase == Phase::Running)
    }

    pub fn running_mut(&mut self) -> Option<&mut Block<S>> {
        let running = self.phase == Phase::Running;
        self.list.last_mut().filter(|_| running)
    }

    pub fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }

    /// Whether a command can be sent now.
    pub fn is_waiting(&self, now: Instant) -> bool {
        match &self.phase {
            Phase::Waiting => true,
            Phase::Settling { since } => now.saturating_duration_since(*since) >= LATE_READY,
            Phase::Sent { at, .. } => now.saturating_duration_since(*at) >= LATE_START,
            Phase::Starting | Phase::Running | Phase::Over => false,
        }
    }

    /// Bash is at its prompt for certain, and takes a key press as one.
    pub fn is_at_prompt(&self) -> bool {
        self.phase == Phase::Waiting
    }

    /// The terminal the shell's output belongs to now.
    pub fn screen(&mut self) -> &mut S {
        let in_block = match self.phase {
            Phase::Running => true,
            Phase::Waiting => self.note_open,
            _ => false,
        };
        match self.list.last_mut().filter(|_| in_block) {
            Some(block) => &mut block.screen,
            None => &mut self.waiting,
        }
    }

    pub fn waiting_screen(&mut self) -> &mut S {
        &mut self.waiting
    }

    /// `text` has been sent to the shell.
    pub fn sent(&mut self, text: &str, now: Instant) {
        self.note_open = false;
        self.typed.clear();
        self.waiting.wipe();
        self.phase = Phase::Sent {
            text: text.to_string(),
            at: now,
        };
    }

    /// `text` was typed into the running program. A backspace takes one
    /// character back.
    pub fn typed(&mut self, text: &str) {
        for character in text.chars() {
            match character {
                '\u{8}' | '\u{7f}' => {
                    self.typed.pop();
                }
                '\r' | '\n' => self.typed.push('\n'),
                character if character.is_control() => {}
                character => self.typed.push(character),
            }
        }
        // Enough to know an echo by, not a copy of a day in an editor.
        const KEPT: usize = 4096;
        if self.typed.len() > 2 * KEPT {
            let cut = self.typed.ceil_char_boundary(self.typed.len() - KEPT);
            self.typed.drain(..cut);
        }
    }

    /// What was typed after the last Return.
    fn typed_line(&self) -> &str {
        self.typed.rsplit('\n').next().unwrap_or_default()
    }

    /// Something typed may still be on bash's line.
    pub fn has_typed_ahead(&self) -> bool {
        !self.typed_line().is_empty()
    }

    /// The first prompt has not come. The start-up file may have gone over to
    /// another shell, which sends no markers. Show what there is as one running
    /// program, so that it can be seen and typed into.
    pub fn stop_waiting_for_prompt(&mut self, now: Instant) -> Option<Event> {
        if self.phase != Phase::Starting {
            return None;
        }
        self.phase = Phase::Running;
        let screen = std::mem::replace(&mut self.waiting, (self.make)());
        let id = self.push(Kind::Command, "shell".to_string(), screen, now);
        Some(Event::Started(id))
    }

    /// There is no shell, only this program. It has started already.
    pub fn only_program(&mut self, command: String, now: Instant) {
        self.phase = Phase::Running;
        let screen = (self.make)();
        self.push(Kind::Command, command, screen, now);
    }

    pub fn marker(&mut self, marker: Marker, now: Instant) -> Vec<Event> {
        match marker {
            Marker::Start => self.start(now),
            Marker::End { exit, folder } => self.end(exit, folder, now),
            Marker::Ready => self.ready(now),
        }
    }

    fn start(&mut self, now: Instant) -> Vec<Event> {
        let command = match &self.phase {
            // The next command of the same paste.
            Phase::Running | Phase::Over => return Vec::new(),
            Phase::Sent { text, .. } => text.clone(),
            // Typed while the last command ran, Return and all: what bash
            // echoed is the command.
            _ if self.note_open => String::new(),
            _ => self.waiting.text().trim().to_string(),
        };
        self.note_open = false;
        self.typed.clear();
        self.waiting.wipe();
        self.phase = Phase::Running;
        let screen = (self.make)();
        let id = self.push(Kind::Command, command, screen, now);
        vec![Event::Started(id)]
    }

    fn end(&mut self, exit: Option<i32>, folder: PathBuf, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        match std::mem::replace(&mut self.phase, Phase::Settling { since: now }) {
            Phase::Over => {
                self.phase = Phase::Over;
                return events;
            }
            Phase::Running => {
                events.extend(self.finish(exit, now));
                self.waiting.wipe();
            }
            Phase::Sent { text, .. } => {
                let lines = text.lines().count().max(1);
                events.extend(self.refuse(text, lines, exit, now));
            }
            // Nothing was sent: Return, or a line typed while the last command
            // ran. Bash's echo of it is one line.
            Phase::Waiting if !self.note_open => {
                let echo = self.waiting.text();
                let command = echo.lines().next().unwrap_or_default().trim().to_string();
                events.extend(self.refuse(command, 1, exit, now));
            }
            // What has printed since the last prompt, or since the start,
            // waits for `ready`.
            Phase::Waiting | Phase::Starting | Phase::Settling { .. } => {}
        }
        self.note_open = false;
        self.folder = folder;
        events
    }

    fn ready(&mut self, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        match self.phase {
            Phase::Running => {
                // The hooks were replaced, so the end never came.
                events.extend(self.finish(None, now));
                self.waiting.wipe();
            }
            Phase::Starting | Phase::Settling { .. } => {}
            // Bash drew the prompt again.
            Phase::Waiting | Phase::Sent { .. } | Phase::Over => return events,
        }
        self.phase = Phase::Waiting;
        // A greeting, or a prompt hook that printed.
        events.extend(self.settle(now));
        events.push(Event::Ready);
        events
    }

    /// Call after giving the shell's output to [`Self::screen`]. While bash
    /// waits, anything that shows is output of a job in the background, or the
    /// echo of something typed too early.
    pub fn settle(&mut self, now: Instant) -> Option<Event> {
        if self.phase != Phase::Waiting || self.note_open {
            return None;
        }
        let text = self.waiting.text();
        let shown = text.trim();
        if shown.is_empty() {
            return None;
        }
        if self.typed_line().ends_with(shown) {
            let event = Event::TypedAhead(shown.to_string());
            self.typed.clear();
            self.waiting.wipe();
            return Some(event);
        }
        if self.typed.contains(shown) {
            // The rest of the echo is still coming, or the start of a whole
            // line that was typed.
            return None;
        }
        let screen = std::mem::replace(&mut self.waiting, (self.make)());
        let id = self.push(Kind::Note, String::new(), screen, now);
        let block = self.list.last_mut().expect("just pushed");
        (block.running, block.took) = (false, Some(Duration::ZERO));
        self.note_open = true;
        Some(Event::Finished(id))
    }

    /// The shell has ended with this exit code.
    pub fn over(&mut self, exit: Option<i32>, now: Instant) -> Vec<Event> {
        let mut events = Vec::new();
        match std::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Over => return events,
            Phase::Running => events.extend(self.finish(exit, now)),
            // Whatever it said last: that the start-up file is broken, say.
            Phase::Sent { text, .. } => {
                let lines = text.lines().count().max(1);
                events.extend(self.refuse(text, lines, exit, now));
            }
            Phase::Starting | Phase::Settling { .. } => {
                self.phase = Phase::Waiting;
                events.extend(self.settle(now));
                self.phase = Phase::Over;
            }
            Phase::Waiting => {}
        }
        self.note_open = false;
        events.push(Event::Over(exit));
        events
    }

    fn push(&mut self, kind: Kind, command: String, screen: S, now: Instant) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.list.push(Block {
            id,
            kind,
            command,
            folder: self.folder.clone(),
            started: SystemTime::now(),
            clock: now,
            took: None,
            exit: None,
            running: true,
            screen,
        });
        id
    }

    fn finish(&mut self, exit: Option<i32>, now: Instant) -> Option<Event> {
        let block = self.list.last_mut().filter(|block| block.running)?;
        block.running = false;
        block.exit = exit;
        block.took = Some(now.saturating_duration_since(block.clock));
        Some(Event::Finished(block.id))
    }

    /// Bash ran nothing. What it printed after the echo of the command says
    /// why; if that is nothing, it was a blank line or a comment.
    fn refuse(
        &mut self,
        command: String,
        echo_lines: usize,
        exit: Option<i32>,
        now: Instant,
    ) -> Option<Event> {
        let text = self.waiting.text();
        let said = text.lines().skip(echo_lines).collect::<Vec<_>>().join("\n");
        self.waiting.wipe();
        if said.trim().is_empty() {
            return None;
        }
        let mut screen = (self.make)();
        screen.write_text(&said);
        let id = self.push(Kind::Refused, command, screen, now);
        let block = self.list.last_mut().expect("just pushed");
        (block.running, block.exit) = (false, exit);
        block.took = Some(Duration::ZERO);
        Some(Event::Finished(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal that only remembers its text.
    #[derive(Default)]
    struct Paper(String);

    impl Screen for Paper {
        fn text(&self) -> String {
            self.0.trim_end().to_string()
        }
        fn wipe(&mut self) {
            self.0.clear();
        }
        fn write_text(&mut self, text: &str) {
            self.0.push_str(text);
        }
    }

    /// A shell acted out by hand.
    struct Shell {
        blocks: Blocks<Paper>,
        now: Instant,
        events: Vec<Event>,
    }

    impl Shell {
        /// Before its first prompt.
        fn new() -> Self {
            Self {
                blocks: Blocks::new(Path::new("/home/me"), Paper::default),
                now: Instant::now(),
                events: Vec::new(),
            }
        }

        /// At its first prompt.
        fn ready() -> Self {
            Self::new().end(0).prompt()
        }

        fn mark(mut self, marker: Marker) -> Self {
            self.now += Duration::from_millis(10);
            let events = self.blocks.marker(marker, self.now);
            self.events.extend(events);
            self
        }
        fn start(self) -> Self {
            self.mark(Marker::Start)
        }
        fn end(self, exit: i32) -> Self {
            self.end_in(exit, "/home/me")
        }
        fn end_in(self, exit: i32, folder: &str) -> Self {
            self.mark(Marker::End {
                exit: Some(exit),
                folder: PathBuf::from(folder),
            })
        }
        fn prompt(self) -> Self {
            self.mark(Marker::Ready)
        }
        fn send(mut self, text: &str) -> Self {
            assert!(self.blocks.is_waiting(self.now), "not waiting for {text:?}");
            self.blocks.sent(text, self.now);
            // Bash echoes it and moves to the next line.
            self.print(&format!("{text}\n"))
        }
        fn print(mut self, text: &str) -> Self {
            self.blocks.screen().write_text(text);
            let event = self.blocks.settle(self.now);
            self.events.extend(event);
            self
        }
        fn over(mut self, exit: i32) -> Self {
            let events = self.blocks.over(Some(exit), self.now);
            self.events.extend(events);
            self
        }
        /// Each block as `(command, output, exit)`.
        fn seen(&self) -> Vec<(&str, String, Option<i32>)> {
            self.blocks
                .list()
                .iter()
                .map(|block| (block.command.as_str(), block.screen.text(), block.exit))
                .collect()
        }
    }

    #[test]
    fn a_command_is_a_block_with_its_output_and_exit_code() {
        let shell = Shell::ready()
            .send("echo hi")
            .start()
            .print("hi\n")
            .end_in(0, "/tmp")
            .prompt()
            .send("false")
            .start()
            .end(1)
            .prompt();
        assert_eq!(
            shell.seen(),
            [
                ("echo hi", "hi".to_string(), Some(0)),
                ("false", String::new(), Some(1))
            ]
        );
        let blocks = shell.blocks.list();
        assert_eq!(blocks[0].folder, Path::new("/home/me"));
        assert_eq!(blocks[1].folder, Path::new("/tmp"), "where it ran");
        assert_eq!(shell.blocks.folder(), Path::new("/home/me"));
        assert_eq!(blocks[0].took, Some(Duration::from_millis(10)));
        assert!(!blocks[0].failed() && blocks[1].failed());
        assert_eq!(
            shell.events,
            [
                Event::Ready,
                Event::Started(1),
                Event::Finished(1),
                Event::Ready,
                Event::Started(2),
                Event::Finished(2),
                Event::Ready
            ]
        );
    }

    #[test]
    fn several_commands_in_one_paste_stay_one_block() {
        let shell = Shell::ready()
            .send("echo a\nfalse\necho b")
            .start()
            .print("a\n")
            .start()
            .start()
            .print("b\n")
            .end(0)
            .prompt();
        assert_eq!(
            shell.seen(),
            [("echo a\nfalse\necho b", "a\nb".to_string(), Some(0))]
        );
    }

    #[test]
    fn a_prompt_drawn_again_changes_nothing() {
        // A command longer than the screen makes bash redraw while it echoes.
        let shell = Shell::ready().prompt().prompt();
        assert_eq!(shell.events, [Event::Ready]);
        let shell = shell.send("a very long command").prompt().prompt();
        assert!(!shell.blocks.is_waiting(shell.now));
        let shell = shell.start().print("out").end(0).prompt();
        assert_eq!(shell.seen().len(), 1);
    }

    #[test]
    fn a_syntax_error_is_a_failed_block_with_only_the_reason() {
        let shell = Shell::ready()
            .send("echo a\n)")
            .print("bash: syntax error\nbash: `)'\n")
            .end(2)
            .prompt();
        assert_eq!(
            shell.seen(),
            [(
                "echo a\n)",
                "bash: syntax error\nbash: `)'".to_string(),
                Some(2)
            )]
        );
        let block = &shell.blocks.list()[0];
        assert!(block.kind == Kind::Refused && block.failed() && !block.running);
        assert!(shell.blocks.is_waiting(shell.now));
    }

    #[test]
    fn a_blank_line_or_a_comment_makes_no_block() {
        let shell = Shell::ready()
            .send("")
            .end(0)
            .prompt()
            .send("# only this")
            .end(0)
            .prompt()
            .end(0)
            .prompt();
        assert!(shell.seen().is_empty());
        assert!(shell.blocks.is_waiting(shell.now));
    }

    #[test]
    fn lost_hooks_end_the_block_without_an_exit_code() {
        let shell = Shell::ready()
            .send("PROMPT_COMMAND=")
            .start()
            .prompt()
            .send("echo hi")
            .start()
            .print("hi")
            .end(0)
            .prompt();
        assert_eq!(
            shell.seen(),
            [
                ("PROMPT_COMMAND=", String::new(), None),
                ("echo hi", "hi".to_string(), Some(0))
            ]
        );
        assert!(!shell.blocks.list()[0].failed(), "nobody said it failed");
    }

    #[test]
    fn a_missing_prompt_or_start_does_not_lock_the_person_out() {
        let mut shell = Shell::ready()
            .send("eval \"$(starship init)\"")
            .start()
            .end(0);
        assert!(!shell.blocks.is_waiting(shell.now));
        shell.now += LATE_READY;
        assert!(shell.blocks.is_waiting(shell.now));
        let mut shell = shell.send("# nothing");
        assert!(!shell.blocks.is_waiting(shell.now));
        shell.now += LATE_START;
        assert!(shell.blocks.is_waiting(shell.now));
    }

    #[test]
    fn a_shell_that_ends_closes_its_last_block() {
        let shell = Shell::ready().send("exit 3").start().print("exit").over(3);
        assert_eq!(shell.seen(), [("exit 3", "exit".to_string(), Some(3))]);
        assert_eq!(shell.events.last(), Some(&Event::Over(Some(3))));
        assert!(shell.blocks.is_over() && shell.blocks.running().is_none());
        assert!(!shell.blocks.is_waiting(shell.now + Duration::from_secs(9)));
        // Nothing after that wakes it up.
        let shell = shell.start().end(0).prompt().over(1);
        assert_eq!(shell.seen().len(), 1);
        assert_eq!(shell.events.last(), Some(&Event::Over(Some(3))));
    }

    #[test]
    fn a_shell_that_ends_while_waiting_is_just_over() {
        let shell = Shell::ready().over(0);
        assert!(shell.seen().is_empty() && shell.blocks.is_over());
    }

    #[test]
    fn a_shell_that_cannot_start_still_says_why() {
        let shell = Shell::new().print("bash: no such file\n").over(127);
        assert_eq!(shell.seen(), [("", "bash: no such file".to_string(), None)]);
    }

    #[test]
    fn a_greeting_before_the_first_prompt_is_a_note() {
        let shell = Shell::new()
            .print("Welcome back\n")
            .end(0)
            .prompt()
            .send("echo hi")
            .start()
            .print("hi")
            .end(0)
            .prompt();
        assert_eq!(
            shell.seen(),
            [
                ("", "Welcome back".to_string(), None),
                ("echo hi", "hi".to_string(), Some(0))
            ]
        );
        let note = &shell.blocks.list()[0];
        assert!(note.kind == Kind::Note && !note.running && !note.failed());
    }

    #[test]
    fn a_prompt_hook_that_prints_gets_a_note_of_its_own() {
        let shell = Shell::ready()
            .send("cd project")
            .start()
            .end(0)
            .print("direnv: loading\n")
            .prompt();
        assert_eq!(
            shell.seen(),
            [
                ("cd project", String::new(), Some(0)),
                ("", "direnv: loading".to_string(), None)
            ]
        );
    }

    #[test]
    fn a_background_job_that_prints_while_bash_waits_is_one_note() {
        let shell = Shell::ready()
            .send("job &")
            .start()
            .print("[1] 42\n")
            .end(0)
            .prompt()
            .print("late ")
            .print("news\n")
            .send("echo hi")
            .start()
            .print("hi")
            .end(0)
            .prompt()
            .print("more")
            .prompt();
        assert_eq!(
            shell.seen(),
            [
                ("job &", "[1] 42".to_string(), Some(0)),
                ("", "late news".to_string(), None),
                ("echo hi", "hi".to_string(), Some(0)),
                ("", "more".to_string(), None)
            ]
        );
    }

    #[test]
    fn text_typed_too_early_is_handed_back() {
        let mut shell = Shell::ready().send("sleep 1").start();
        // "lx", a backspace, then "s -l": the command never read it.
        shell.blocks.typed("lx\u{7f}s -l");
        let shell = shell.end(0).prompt().print("ls ").print("-l");
        assert_eq!(
            shell.events.last(),
            Some(&Event::TypedAhead("ls -l".to_string()))
        );
        assert_eq!(shell.seen().len(), 1, "it is not output");
    }

    #[test]
    fn a_whole_line_typed_too_early_runs_with_its_own_name() {
        let mut shell = Shell::ready().send("sleep 1").start();
        shell.blocks.typed("make test\r");
        let shell = shell
            .end(0)
            .prompt()
            .print("make te")
            .print("st\n")
            .start()
            .print("ok")
            .end(0)
            .prompt();
        assert_eq!(shell.seen()[1], ("make test", "ok".to_string(), Some(0)));
        assert_eq!(shell.seen().len(), 2, "its echo is not output");
    }

    #[test]
    fn what_was_typed_is_not_kept_for_ever() {
        let mut shell = Shell::ready().send("vim").start();
        for _ in 0..5000 {
            shell.blocks.typed("né ");
        }
        assert!(shell.blocks.typed.len() < 10_000);
        assert!(shell.blocks.typed.ends_with("né "));
        assert!(shell.blocks.has_typed_ahead());
        shell.blocks.typed("\r");
        assert!(!shell.blocks.has_typed_ahead());
    }

    #[test]
    fn no_order_of_markers_panics_or_loses_what_a_command_printed() {
        // Every sequence of six steps out of these five.
        for mut code in 0..5usize.pow(6) {
            let mut shell = Shell::new();
            let mut printed = 0;
            for _ in 0..6 {
                shell = match code % 5 {
                    0 => shell.start(),
                    1 => shell.end(1),
                    2 => shell.prompt(),
                    3 => {
                        let running = shell.blocks.running().is_some();
                        let shell = shell.print("text\n");
                        printed += usize::from(running);
                        shell
                    }
                    _ => {
                        if shell.blocks.is_waiting(shell.now) {
                            shell.send("command")
                        } else {
                            shell
                        }
                    }
                };
                code /= 5;
            }
            let shell = shell.over(0);
            let kept: usize = shell
                .blocks
                .list()
                .iter()
                .filter(|block| block.kind == Kind::Command)
                .map(|block| block.screen.text().matches("text").count())
                .sum();
            assert_eq!(kept, printed);
            assert!(shell.blocks.list().iter().all(|block| !block.running));
            assert!(shell.blocks.is_over());
        }
    }

    #[test]
    fn a_shell_that_sends_no_markers_is_one_running_program() {
        let mut shell = Shell::new().print("welcome to another shell");
        assert!(shell.seen().is_empty(), "it may still be starting");
        let started = shell.blocks.stop_waiting_for_prompt(shell.now);
        assert_eq!(started, Some(Event::Started(1)));
        let mut shell = shell.print(" >");
        let text = "welcome to another shell >".to_string();
        assert_eq!(shell.seen(), [("shell", text.clone(), None)]);
        assert!(shell.blocks.running().is_some());
        assert_eq!(shell.blocks.stop_waiting_for_prompt(shell.now), None);
        // If bash was only slow, its first prompt ends that.
        let mut shell = shell.end(0).prompt();
        assert_eq!(shell.seen(), [("shell", text, Some(0))]);
        assert!(shell.blocks.is_waiting(shell.now));
        assert_eq!(shell.blocks.stop_waiting_for_prompt(shell.now), None);
    }
}
