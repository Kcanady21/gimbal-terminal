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

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::files;

/// How many are kept. The file grows to [`MOST`] before it is cut back.
const KEPT: usize = 20_000;
const MOST: usize = 25_000;

/// Commands that were run in the same second get times one after the other. Further
/// apart than this, in seconds, somebody has set the clock back.
const SAME_TIME: u64 = 60;

/// Longer than this it's a file someone pasted, not a command to come back to.
const LONGEST: usize = 64 << 10;

/// A command that was run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    pub command: Arc<str>,
    /// Where. Empty if nobody knows.
    pub folder: Arc<str>,
    /// When, in seconds since 1970, or 0.
    pub time: u64,
}

/// Every command, the newest last.
pub struct History {
    /// None keeps nothing on disk.
    file: Option<PathBuf>,
    /// What it starts with when there is no file yet.
    bash: Option<PathBuf>,
    /// Read when it is first needed.
    commands: Option<Vec<Earlier>>,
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
    /// it is kept, or `None` if it isn't. No two have the same time.
    pub fn add(
        &mut self,
        command: &str,
        folder: &Path,
        now: SystemTime,
    ) -> io::Result<Option<Earlier>> {
        let command = command.trim_end().trim_start_matches('\n');
        if command.is_empty() || is_private(command) || command.len() > LONGEST {
            return Ok(None);
        }
        // If the file can't be used, the commands can still be found again until
        // the app ends.
        let read = self.commands().map(|_| ());
        let commands = self.commands.get_or_insert_default();
        let folder = folder.to_string_lossy();
        // The same again in the same place is only one to come back to.
        if let Some(last) = commands
            .last()
            .filter(|last| *last.command == *command && *last.folder == *folder)
        {
            return Ok(Some(last.clone()));
        }
        let mut time = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        let last = commands.last().map_or(0, |last| last.time);
        if (time..time + SAME_TIME).contains(&last) {
            time = last + 1;
        }
        let kept = Earlier {
            command: command.into(),
            folder: (*folder).into(),
            time,
        };
        commands.push(kept.clone());
        read?;
        if let Some(file) = &self.file {
            open(file)?.write_all(line(time, &folder, command).as_bytes())?;
        }
        Ok(Some(kept))
    }

    /// The command with this time, if it's still there.
    pub fn at(&mut self, time: u64) -> Option<Arc<str>> {
        let commands = self.commands().ok()?;
        let found = commands.iter().rev().find(|one| one.time == time);
        found
            .filter(|_| time != 0)
            .map(|found| found.command.clone())
    }

    /// The newest command that starts with this and goes on, one that ran in this
    /// folder before any other. `is_folder` says whether there is such a folder
    /// here: `cd` to one that isn't there is of no use.
    pub fn suggest(
        &mut self,
        start: &str,
        folder: &str,
        mut is_folder: impl FnMut(&str) -> bool,
    ) -> Option<Arc<str>> {
        if start.trim().is_empty() || is_private(start) {
            return None;
        }
        let mut elsewhere = None;
        for one in self.commands().ok()?.iter().rev() {
            if one.command.len() <= start.len() || !one.command.starts_with(start) {
                continue;
            }
            let mut fits = || {
                let place = one.command.strip_prefix("cd ").map(str::trim);
                place.is_none_or(|place| {
                    place.contains(['\'', '"', '$', '\\', ';', '&']) || is_folder(place)
                })
            };
            if *one.folder == *folder {
                if fits() {
                    return Some(one.command.clone());
                }
            } else if elsewhere.is_none() && fits() {
                elsewhere = Some(one.command.clone());
            }
        }
        elsewhere
    }

    /// Every command, the newest last. The first call reads them.
    pub fn commands(&mut self) -> io::Result<&mut Vec<Earlier>> {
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

fn load(file: &Path, bash: Option<&Path>) -> io::Result<Vec<Earlier>> {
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
    // Many commands run in few folders.
    let mut folders: HashMap<&str, Arc<str>> = HashMap::new();
    Ok(newest
        .iter()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let (time, folder) = (parts.next()?, parts.next()?);
            let command = unescape(parts.next()?);
            let folder = folders
                .entry(folder)
                .or_insert_with(|| unescape(folder).into());
            (!command.is_empty()).then(|| Earlier {
                command: command.into(),
                folder: folder.clone(),
                time: time.parse().unwrap_or(0),
            })
        })
        .collect())
}

/// To add to, and for nobody else to read.
fn open(file: &Path) -> io::Result<File> {
    files::make_folder_for(file)?;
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
    texts: Vec<Arc<str>>,
    at: usize,
}

impl Walk {
    /// `own` are the commands run in this terminal and `all` those of every
    /// terminal, both with the newest last. This one's come first, and each
    /// command once.
    pub fn new(own: &[Arc<str>], all: &[Earlier], in_box: &str) -> Self {
        let mut seen: HashSet<&str> = HashSet::from([in_box]);
        let mut texts: Vec<Arc<str>> = vec![in_box.into()];
        let all = all.iter().map(|one| &one.command);
        for command in own.iter().rev().chain(all.rev()) {
            if seen.insert(command) {
                texts.push(command.clone());
            }
        }
        Self { texts, at: 0 }
    }

    /// One further back, or, not `back`, one nearer. `in_box` is what the box
    /// has now. None at either end.
    pub fn step(&mut self, back: bool, in_box: &str) -> Option<Arc<str>> {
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

/// Where in a text that was kept the last of its commands start, these ones. None if
/// they weren't kept.
pub fn rest_of(text: &str, left: &[&str]) -> Option<usize> {
    let mut start = None;
    for command in left.iter().rev().filter(|command| !is_private(command)) {
        let before = &text[..start.unwrap_or(text.len())];
        // If bash sees it differently, it's better to have too much than too little.
        start = Some(before.rfind(command.trim()).unwrap_or(0));
    }
    start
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
        let commands = commands.iter().map(|one| one.command.to_string());
        commands.collect()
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

    #[test]
    fn what_is_left_of_a_text_is_found_in_it() {
        let rest = |text: &str, left: &[&str]| rest_of(text, left).map(|at| text[at..].to_string());
        let rest = |text: &str, left: &[&str]| rest(text, left).unwrap_or("none".into());
        assert_eq!(rest("ls\nls -l\nls", &["ls -l", "ls"]), "ls -l\nls");
        assert_eq!(rest("ls\nls -l\nls", &["ls"]), "ls");
        assert_eq!(rest("make # it\n\n./x  ", &["./x "]), "./x  ");
        assert_eq!(rest("make\n./x", &["make", " KEY=1 y", "./x"]), "make\n./x");
        assert_eq!(rest("make\n./x", &[" KEY=1 y"]), "none");
        assert_eq!(rest("make\n./x", &["something", "./x"]), "make\n./x");
        assert_eq!(rest("é", &["é"]), "é");
    }

    const WHEN: u64 = 1_798_000_000;

    fn add_at(history: &mut History, command: &str, time: u64) -> Option<Earlier> {
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(time);
        let kept = history.add(command, Path::new("/home/x"), when);
        kept.expect("written")
    }

    fn add(history: &mut History, command: &str) -> Option<Arc<str>> {
        add_at(history, command, WHEN).map(|kept| kept.command)
    }

    #[test]
    fn a_command_is_found_by_its_time() {
        let mut history = History::nowhere();
        let mut times = Vec::new();
        // Three in the same second, one a second later, and then the clock is set back.
        for (command, time) in [("a", 0), ("b", 0), ("b", 0), ("c", 0), ("d", 1)] {
            let kept = add_at(&mut history, command, WHEN + time).expect("kept");
            assert_eq!(history.at(kept.time).as_deref(), Some(command));
            times.push(kept.time - WHEN);
        }
        assert_eq!(times, [0, 1, 1, 2, 3]);
        assert_eq!(add_at(&mut history, "e", 5).map(|it| it.time), Some(5));
        assert_eq!(history.at(WHEN + 1).as_deref(), Some("b"));
        assert_eq!((history.at(0), history.at(WHEN + 9)), (None, None));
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

    /// Run in these folders.
    fn ran(commands: &[(&str, &str)]) -> Vec<Earlier> {
        let one = |(folder, command): &(&str, &str)| Earlier {
            command: (*command).into(),
            folder: (*folder).into(),
            time: 0,
        };
        commands.iter().map(one).collect()
    }

    #[test]
    fn where_and_when_a_command_ran_is_known_the_next_time() {
        let scratch = Scratch::new("where");
        let mut history = scratch.open();
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        for (command, folder, time) in [("ls", "/a\tb", 5), ("make", "/src", 7), ("make", "/x", 9)]
        {
            history
                .add(command, Path::new(folder), at(time))
                .expect("kept");
        }
        let expected = history.commands().expect("readable").clone();
        let read = scratch.open().commands().expect("readable").clone();
        assert_eq!(read, expected);
        assert_eq!((&*read[0].folder, read[0].time), ("/a\tb", 5));
        assert_eq!(read.len(), 3, "the same in another place counts");
    }

    #[test]
    fn the_newest_that_starts_so_is_suggested_and_one_from_here_first() {
        let mut history = History::nowhere();
        *history.commands().expect("nothing") = ran(&[
            ("/src", "git push origin main"),
            ("/src", "cd target"),
            ("/home", "git pull"),
            ("/home", "cd src"),
            ("/home", "cd 'a b'"),
            ("/home", "git"),
        ]);
        let mut suggest = |start: &str, folder: &str| {
            let is_folder = |name: &str| name == "target";
            history
                .suggest(start, folder, is_folder)
                .map(|it| it.to_string())
        };
        assert_eq!(
            suggest("git", "/src").as_deref(),
            Some("git push origin main")
        );
        assert_eq!(suggest("git", "/home").as_deref(), Some("git pull"));
        assert_eq!(suggest("git", "/else").as_deref(), Some("git pull"));
        assert_eq!(
            suggest("git pu", "/src").as_deref(),
            Some("git push origin main")
        );
        assert_eq!(suggest("git pull", "/home"), None, "it's all there");
        // There is no such folder, or nobody can tell.
        assert_eq!(suggest("cd s", "/home"), None);
        assert_eq!(suggest("cd t", "/src").as_deref(), Some("cd target"));
        assert_eq!(suggest("cd 'a", "/home").as_deref(), Some("cd 'a b'"));
        for nothing in ["", " ", " git", "x"] {
            assert_eq!(suggest(nothing, "/home"), None, "{nothing:?}");
        }
    }

    fn list(commands: &[&str]) -> Vec<Arc<str>> {
        commands.iter().map(|command| (*command).into()).collect()
    }

    #[test]
    fn this_terminals_commands_come_first_and_each_one_once() {
        let own = list(&["make", "vim a", "make"]);
        let all = ran(&[
            ("", "old"),
            ("", "make"),
            ("", "elsewhere"),
            ("", "vim a"),
            ("", "make"),
            ("", "newest elsewhere"),
        ]);
        let mut walk = Walk::new(&own, &all, "");
        let mut found = Vec::new();
        while let Some(text) = walk.step(true, found.last().map_or("", |text: &Arc<str>| text)) {
            found.push(text);
        }
        let expected = ["make", "vim a", "newest elsewhere", "elsewhere", "old"];
        assert_eq!(found, list(&expected));
    }

    #[test]
    fn what_was_being_written_comes_back_and_changes_stay() {
        let all = ran(&[("", "one"), ("", "two")]);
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
