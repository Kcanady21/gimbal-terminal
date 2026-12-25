// SPDX-License-Identifier: GPL-3.0-or-later
//! The commands run before, for every terminal, and going back through them.
//!
//! The file has one line for each command: when it was run, in which folder, and
//! the command, with a tab between them. A line break in a command is written as
//! `\n`, a tab as `\t` and a backslash as `\\`. More may follow after another tab
//! one day, so what this version doesn't know it leaves alone.
//!
//! Only the person can read it: a command can have a password in it. One that
//! starts with a space isn't kept. What a command printed never is.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

/// How many are kept. The file grows to [`MOST`] before it is cut back.
const KEPT: usize = 20_000;
const MOST: usize = 25_000;

/// Longer than this it's a file someone pasted, not a command to come back to.
const LONGEST: usize = 64 << 10;

/// Every command, the newest last.
pub struct History {
    /// None keeps nothing on disk.
    file: Option<PathBuf>,
    /// What it starts with when there is no file yet.
    bash: Option<PathBuf>,
    /// Read when it is first needed.
    commands: Option<Vec<Rc<str>>>,
}

/// `$XDG_STATE_HOME/gimbal-terminal/history`, or under `$HOME/.local/state`.
pub fn default_path() -> Option<PathBuf> {
    let folder = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    folder("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(folder("HOME")?).join(".local/state")))
        .map(|state| state.join("gimbal-terminal/history"))
}

impl History {
    pub fn new(file: Option<PathBuf>, bash: Option<PathBuf>) -> Self {
        Self {
            file,
            bash,
            commands: None,
        }
    }

    /// In memory only.
    pub fn nowhere() -> Self {
        Self::new(None, None)
    }

    /// Keep a command that is about to run in `folder`. Gives it back the way
    /// it is kept, or `None` if it isn't.
    pub fn add(
        &mut self,
        command: &str,
        folder: &Path,
        now: SystemTime,
    ) -> io::Result<Option<Rc<str>>> {
        let command = command.trim_end().trim_start_matches('\n');
        if command.is_empty() || is_private(command) || command.len() > LONGEST {
            return Ok(None);
        }
        // If the file can't be used, the commands can still be found again until
        // the app ends.
        let read = self.commands().map(|_| ());
        let commands = self.commands.get_or_insert_default();
        if let Some(last) = commands.last().filter(|last| ***last == *command) {
            return Ok(Some(last.clone()));
        }
        let kept: Rc<str> = command.into();
        commands.push(kept.clone());
        read?;
        if let Some(file) = &self.file {
            let time = now
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |time| time.as_secs());
            open(file)?.write_all(line(time, &folder.to_string_lossy(), command).as_bytes())?;
        }
        Ok(Some(kept))
    }

    /// Every command, the newest last. The first call reads them.
    pub fn commands(&mut self) -> io::Result<&mut Vec<Rc<str>>> {
        if self.commands.is_none() {
            let commands = self.commands.insert(Vec::new());
            *commands = match &self.file {
                Some(file) => load(file, self.bash.as_deref())?,
                None => Vec::new(),
            };
        }
        Ok(self.commands.get_or_insert_default())
    }
}

fn load(file: &Path, bash: Option<&Path>) -> io::Result<Vec<Rc<str>>> {
    let text = match fs::read(file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let from_bash = bash
                .and_then(|bash| fs::read(bash).ok())
                .map(|bytes| read_bash(&String::from_utf8_lossy(&bytes)))
                .unwrap_or_default();
            let text: String = from_bash
                .iter()
                .map(|(time, command)| line(*time, "", command))
                .collect();
            open(file)?.write_all(text.as_bytes())?;
            text
        }
        Err(error) => return Err(error),
    };
    let lines: Vec<&str> = text.lines().collect();
    let newest = &lines[lines.len().saturating_sub(KEPT)..];
    if lines.len() > MOST {
        // Beside it, and then in its place, so there is always a whole one.
        let mut beside = file.as_os_str().to_owned();
        beside.push(".new");
        let beside = PathBuf::from(beside);
        let mut out = open(&beside)?;
        out.set_len(0)?;
        out.write_all((newest.join("\n") + "\n").as_bytes())?;
        fs::rename(&beside, file)?;
    }
    Ok(newest
        .iter()
        .filter_map(|line| line.split('\t').nth(2))
        .map(|command| unescape(command).into())
        .filter(|command: &Rc<str>| !command.is_empty())
        .collect())
}

/// To add to, and for nobody else to read.
fn open(file: &Path) -> io::Result<File> {
    if let Some(folder) = file.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file)
}

fn line(time: u64, folder: &str, command: &str) -> String {
    format!("{time}\t{}\t{}\n", escape(folder), escape(command))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character => out.push(character),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Bash's own file: a command on each line. If bash was told to note the time,
/// a line `#1700000000` comes before each, and a command can have many lines.
fn read_bash(text: &str) -> Vec<(u64, String)> {
    let mut found: Vec<(u64, String)> = Vec::new();
    let mut time = None;
    for line in text.lines() {
        let stamp = line
            .strip_prefix('#')
            .and_then(|digits| digits.parse::<u64>().ok());
        if stamp.is_some() {
            time = stamp;
            found.push((stamp.unwrap_or(0), String::new()));
            continue;
        }
        match (time, found.last_mut()) {
            (Some(_), Some((_, command))) => {
                if !command.is_empty() {
                    command.push('\n');
                }
                command.push_str(line);
            }
            _ => found.push((0, line.to_string())),
        }
    }
    found.retain(|(_, command)| {
        let command = command.trim_end();
        !command.is_empty() && !command.starts_with([' ', '\t'])
    });
    found
}

/// One trip back through the commands, from what is in the command box and to
/// it again. What the person changes on the way stays changed.
#[derive(Debug)]
pub struct Walk {
    /// What was in the box, and then the commands, the newest first.
    texts: Vec<Rc<str>>,
    at: usize,
}

impl Walk {
    /// `own` are the commands run in this terminal and `all` those of every
    /// terminal, both with the newest last. This one's come first, and each
    /// command once.
    pub fn new(own: &[Rc<str>], all: &[Rc<str>], in_box: &str) -> Self {
        let mut seen: HashSet<&str> = HashSet::from([in_box]);
        let mut texts: Vec<Rc<str>> = vec![in_box.into()];
        for command in own.iter().rev().chain(all.iter().rev()) {
            if seen.insert(command) {
                texts.push(command.clone());
            }
        }
        Self { texts, at: 0 }
    }

    /// One further back, or, not `back`, one nearer. `in_box` is what the box
    /// has now. None at either end.
    pub fn step(&mut self, back: bool, in_box: &str) -> Option<Rc<str>> {
        let to = if back {
            self.at + 1
        } else {
            self.at.checked_sub(1)?
        };
        let text = self.texts.get(to)?.clone();
        if *self.texts[self.at] != *in_box {
            self.texts[self.at] = in_box.into();
        }
        self.at = to;
        Some(text)
    }
}

/// A command that starts with a space isn't kept. Bash leaves it out as well.
fn is_private(command: &str) -> bool {
    command.starts_with([' ', '\t'])
}

/// What to keep of a text that is made of these commands: all of it, as it was
/// written, unless one of them isn't to be kept. Then it's the others.
pub fn to_keep(text: &str, commands: &[String]) -> String {
    if !commands.iter().any(|command| is_private(command)) {
        return text.trim().to_string();
    }
    let others = commands.iter().map(String::as_str);
    let others: Vec<&str> = others.filter(|command| !is_private(command)).collect();
    others.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    /// A folder of its own, that goes with it.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "gimbal-terminal-history-{name}-{}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("a new folder");
            Self(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join("state/history")
        }

        fn open(&self) -> History {
            History::new(Some(self.file()), Some(self.0.join("bash_history")))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn texts(history: &mut History) -> Vec<String> {
        let commands = history.commands().expect("readable");
        commands.iter().map(|command| command.to_string()).collect()
    }

    #[test]
    fn a_private_command_is_kept_out_wherever_it_is_in_a_list() {
        let kept = |text: &str, commands: &[&str]| {
            let commands: Vec<String> = commands.iter().map(|it| it.to_string()).collect();
            to_keep(text, &commands)
        };
        // Comments stay, and blank lines around it go.
        let text = "# build\nmake\n\nfor i in 1; do\n  ls\ndone";
        let commands = ["make", "for i in 1; do\n  ls\ndone"];
        assert_eq!(kept(&format!("  \n{text}\n"), &commands), text);
        let list = ["ls", " export KEY=1", "make", "\tpwd"];
        assert_eq!(kept(&list.join("\n"), &list), "ls\nmake");
        assert_eq!(kept(" export KEY=1", &[" export KEY=1"]), "");
    }

    fn add(history: &mut History, command: &str) -> Option<Rc<str>> {
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_000_000);
        history
            .add(command, Path::new("/home/x"), when)
            .expect("written")
    }

    #[test]
    fn a_command_is_there_the_next_time_whatever_is_in_it() {
        let scratch = Scratch::new("again");
        let odd = "printf 'a\\tb'\nfor i in 1; do\n\techo \"$i\\n\"; done";
        let mut history = scratch.open();
        for command in ["ls -l", odd, "ls -l", "ls -l"] {
            add(&mut history, command);
        }
        let expected = ["ls -l", odd, "ls -l"];
        assert_eq!(texts(&mut history), expected);
        assert_eq!(texts(&mut scratch.open()), expected);
        let file = fs::read_to_string(scratch.file()).expect("the file");
        assert_eq!(file.lines().count(), 3);
        assert!(file.starts_with("1798000000\t/home/x\tls -l\n"));
    }

    #[test]
    fn only_the_person_can_read_it() {
        let scratch = Scratch::new("private");
        add(&mut scratch.open(), "ls");
        let mode = |path: &Path| fs::metadata(path).expect("there").permissions().mode() & 0o777;
        assert_eq!(mode(&scratch.file()), 0o600);
        assert_eq!(mode(scratch.file().parent().expect("a folder")), 0o700);
    }

    #[test]
    fn a_space_in_front_keeps_a_command_out_of_it() {
        let scratch = Scratch::new("space");
        let mut history = scratch.open();
        for command in [" export TOKEN=x", "\n export TOKEN=x", "\tls", "", "\n\n"] {
            assert_eq!(add(&mut history, command), None, "{command:?}");
        }
        assert_eq!(add(&mut history, "\nls \n").as_deref(), Some("ls"));
        assert_eq!(add(&mut history, &"x".repeat(LONGEST + 1)), None);
        assert_eq!(texts(&mut history), ["ls"]);
        let file = fs::read_to_string(scratch.file()).expect("the file");
        assert!(!file.contains("TOKEN"));
    }

    #[test]
    fn it_starts_with_what_bash_had_and_never_looks_there_again() {
        let scratch = Scratch::new("bash");
        let bash = scratch.0.join("bash_history");
        fs::write(&bash, "one\n secret\ntwo\n").expect("written");
        let mut history = scratch.open();
        assert_eq!(texts(&mut history), ["one", "two"]);
        add(&mut history, "three");
        fs::write(&bash, "other\n").expect("written");
        assert_eq!(texts(&mut scratch.open()), ["one", "two", "three"]);
        assert_eq!(fs::read(&bash).expect("still there"), b"other\n");
    }

    #[test]
    fn bash_can_have_noted_the_time_and_then_a_command_has_all_its_lines() {
        let text = "#1700000000\nfor i in 1; do\n echo $i\ndone\n#1700000005\nls\n#comment\n";
        assert_eq!(
            read_bash(text),
            [
                (1_700_000_000, "for i in 1; do\n echo $i\ndone".to_string()),
                (1_700_000_005, "ls\n#comment".to_string()),
            ]
        );
        assert_eq!(
            read_bash("ls\n\n#not a time\n"),
            [(0, "ls".to_string()), (0, "#not a time".to_string())]
        );
    }

    #[test]
    fn a_long_one_is_cut_back_to_its_newest() {
        let scratch = Scratch::new("long");
        let text: String = (0..=MOST).map(|n| line(1, "/", &format!("c{n}"))).collect();
        fs::create_dir(scratch.file().parent().expect("a folder")).expect("made");
        fs::write(scratch.file(), text).expect("written");
        let mut history = scratch.open();
        let last = format!("c{MOST}");
        let found = texts(&mut history);
        assert_eq!((found.len(), found.last()), (KEPT, Some(&last)));
        let file = fs::read_to_string(scratch.file()).expect("the file");
        assert_eq!(file.lines().count(), KEPT);
        assert!(file.ends_with(&format!("\t{last}\n")));
        add(&mut history, "next");
        assert_eq!(texts(&mut scratch.open()).last().unwrap(), "next");
    }

    #[test]
    fn a_line_from_another_version_or_a_broken_one_does_no_harm() {
        let scratch = Scratch::new("odd");
        fs::create_dir(scratch.file().parent().expect("a folder")).expect("made");
        fs::write(
            scratch.file(),
            b"1\t/\tls\t0\t12\nnonsense\n\n2\t/\t\xff\\\n",
        )
        .expect("written");
        assert_eq!(texts(&mut scratch.open()), ["ls", "\u{fffd}\\"]);
    }

    #[test]
    fn a_file_that_cannot_be_written_still_leaves_a_history() {
        let scratch = Scratch::new("stuck");
        // A folder where the file should be.
        fs::create_dir_all(scratch.file()).expect("made");
        let mut history = scratch.open();
        let now = SystemTime::now();
        assert!(history.add("one", Path::new("/"), now).is_err());
        assert!(history.add("two", Path::new("/"), now).is_err());
        assert_eq!(texts(&mut history), ["one", "two"]);
    }

    fn list(commands: &[&str]) -> Vec<Rc<str>> {
        commands.iter().map(|command| (*command).into()).collect()
    }

    #[test]
    fn this_terminals_commands_come_first_and_each_one_once() {
        let own = list(&["make", "vim a", "make"]);
        let all = list(&[
            "old",
            "make",
            "elsewhere",
            "vim a",
            "make",
            "newest elsewhere",
        ]);
        let mut walk = Walk::new(&own, &all, "");
        let mut found = Vec::new();
        while let Some(text) = walk.step(true, found.last().map_or("", |text: &Rc<str>| text)) {
            found.push(text);
        }
        let expected = ["make", "vim a", "newest elsewhere", "elsewhere", "old"];
        assert_eq!(found, list(&expected));
    }

    #[test]
    fn what_was_being_written_comes_back_and_changes_stay() {
        let all = list(&["one", "two"]);
        let mut walk = Walk::new(&[], &all, "half a comm");
        assert_eq!(walk.step(false, "half a comm"), None, "the near end");
        assert_eq!(walk.step(true, "half a comm").as_deref(), Some("two"));
        assert_eq!(walk.step(true, "two --changed").as_deref(), Some("one"));
        assert_eq!(walk.step(true, "one"), None, "the far end");
        assert_eq!(walk.step(false, "one").as_deref(), Some("two --changed"));
        assert_eq!(
            walk.step(false, "two --changed").as_deref(),
            Some("half a comm")
        );
        assert_eq!(walk.step(false, "half a comm"), None);
    }

    #[test]
    fn the_command_that_is_in_the_box_already_is_not_a_step() {
        let mut walk = Walk::new(&list(&["one", "two"]), &[], "two");
        assert_eq!(walk.step(true, "two").as_deref(), Some("one"));
    }
}
