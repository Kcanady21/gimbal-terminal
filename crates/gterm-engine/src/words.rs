// SPDX-License-Identifier: GPL-3.0-or-later
//! What could come next at the cursor: asking the shell that waits.
//!
//! The question goes into a pipe, and then a key press that no keyboard makes
//! has a copy of the shell read it (`words.bash`). The copy works the answer out
//! and writes it into another pipe, while the shell itself waits for a command
//! again. Both pipes are made for one question, where only the person can open
//! them, and their names are gone as soon as the copy has them.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{FileType, Mode, OFlags};
use rustix::process::{Pid, Signal};

use gterm_core::shell_text::{Here, Place};

/// The key press. It's short because bash keeps a table for each byte of it.
pub(crate) const KEY: &[u8] = b"\x1b[z";

/// How long the shell may take to make the copy, and the copy to answer.
const STARTING: Duration = Duration::from_secs(2);
const ANSWERING: Duration = Duration::from_secs(8);

/// How long a copy that was told to stop may take before it's killed.
const GRACE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    Argument,
    File,
    Variable,
}

/// What to complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub kind: Kind,
    /// The end of the last word, from where bash completes it.
    pub piece: String,
    /// The same without quotes, for names of files.
    pub plain: String,
    /// The command up to there, on one line.
    pub line: String,
    /// Its words, as bash's `COMP_WORDS`.
    pub words: Vec<String>,
}

/// What one possibility is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum What {
    Alias,
    Function,
    Builtin,
    Keyword,
    Command,
    Folder,
    File,
    /// Whatever the command itself has for it: an option, a branch.
    Word,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub found: Vec<(What, String)>,
    /// These are names of files, which may need quotes.
    pub are_files: bool,
    /// No space is to follow.
    pub no_space: bool,
    /// They are in an order of their own.
    pub in_order: bool,
    /// There are more than these.
    pub more: bool,
}

/// A question that is being worked on. Dropping it stops that.
pub struct Asking {
    answer: async_channel::Receiver<Answer>,
    /// Closing this wakes the thread, and so does writing to it.
    _stop: Arc<OwnedFd>,
}

impl Asking {
    /// The answer. None if there is none: it took too long, or went wrong.
    pub async fn answer(&self) -> Option<Answer> {
        self.answer.recv().await.ok()
    }

    /// The answer, if it's there.
    pub fn answer_now(&self) -> Option<Answer> {
        self.answer.try_recv().ok()
    }
}

/// The pipes one shell is asked through.
pub(crate) struct Pipes {
    /// Their names without the ending.
    base: PathBuf,
    /// Which question they were last made for.
    question: Arc<AtomicU64>,
    /// Stops that one.
    stop: Weak<OwnedFd>,
}

impl Pipes {
    pub fn new(base: PathBuf) -> Self {
        Self {
            base,
            question: Arc::default(),
            stop: Weak::new(),
        }
    }

    fn names(base: &Path) -> [PathBuf; 2] {
        ["ask", "say"].map(|end| {
            let mut name = base.as_os_str().to_owned();
            name.push(".");
            name.push(end);
            name.into()
        })
    }

    /// Put a question where the shell finds it when it gets the key. Nobody needs
    /// the answer to the one before any more.
    pub fn ask(&mut self, question: &Question) -> io::Result<Asking> {
        if let Some(stop) = self.stop.upgrade() {
            let _ = rustix::io::write(&*stop, b"x");
        }
        let number = self.question.fetch_add(1, Ordering::SeqCst) + 1;
        let names = Self::names(&self.base);
        for name in &names {
            let _ = fs::remove_file(name);
            let private = Mode::RUSR | Mode::WUSR;
            rustix::fs::mknodat(rustix::fs::CWD, name, FileType::Fifo, private, 0)?;
        }
        // Open for both, so that neither side waits for the other.
        let both = OFlags::RDWR | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut ask = fs::File::from(rustix::fs::open(&names[0], both, Mode::empty())?);
        ask.write_all(question.written().as_bytes())?;
        let reading = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let say = rustix::fs::open(&names[1], reading, Mode::empty())?;

        let (stopped, stop) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
        let (to_window, answer) = async_channel::bounded(1);
        let newest = self.question.clone();
        thread::Builder::new()
            .name("terminal-words".into())
            .spawn(move || {
                let mut copy = Copy::new(say);
                let started = copy.read(&stopped, STARTING, |heard| !heard.is_empty());
                // Whoever has them open keeps them. The names may belong to the
                // next question by now.
                if newest.load(Ordering::SeqCst) == number {
                    for name in &names {
                        let _ = fs::remove_file(name);
                    }
                }
                if started && copy.read(&stopped, ANSWERING, |heard| heard.ends_with(b"\nend\n")) {
                    let _ = to_window.send_blocking(read_answer(&copy.heard));
                } else {
                    copy.stop();
                }
                drop(ask);
            })?;
        let stop = Arc::new(stop);
        self.stop = Arc::downgrade(&stop);
        Ok(Asking {
            answer,
            _stop: stop,
        })
    }
}

impl Drop for Pipes {
    fn drop(&mut self) {
        for name in Self::names(&self.base) {
            let _ = fs::remove_file(name);
        }
    }
}

/// The copy of the shell, as it is heard through its pipe.
struct Copy {
    say: fs::File,
    heard: Vec<u8>,
}

impl Copy {
    fn new(say: OwnedFd) -> Self {
        Self {
            say: say.into(),
            heard: Vec::new(),
        }
    }

    /// Listen until `done`. False if it stops before, or takes too long.
    fn read(&mut self, stopped: &OwnedFd, time: Duration, done: impl Fn(&[u8]) -> bool) -> bool {
        let end = Instant::now() + time;
        let mut chunk = [0; 16 << 10];
        while !done(&self.heard) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // Before it is opened, a pipe has no end to wait for.
            let mut fds = [
                PollFd::new(stopped, PollFlags::IN),
                PollFd::new(&self.say, PollFlags::IN),
            ];
            let _ = poll(&mut fds, Some(&span(left)));
            if !fds[0].revents().is_empty() {
                return false;
            }
            match self.say.read(&mut chunk) {
                Ok(0) if self.heard.is_empty() => thread::sleep(Duration::from_micros(200)),
                Ok(0) => return false,
                Ok(count) => self.heard.extend(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// End it, and whatever it has started.
    fn stop(&mut self) {
        let first = self.heard.split(|byte| *byte == b'\n').next();
        let copy = first
            .and_then(|line| std::str::from_utf8(line).ok()?.strip_prefix("copy "))
            .and_then(|id| Pid::from_raw(id.parse().ok()?));
        // They are a group of their own, which the shell made for them.
        let Some(group) = copy.and_then(|copy| rustix::process::getpgid(Some(copy)).ok()) else {
            return;
        };
        let _ = rustix::process::kill_process_group(group, Signal::TERM);
        let mut fds = [PollFd::new(&self.say, PollFlags::empty())];
        if !matches!(poll(&mut fds, Some(&span(GRACE))), Ok(1..)) {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
}

fn span(time: Duration) -> Timespec {
    Timespec {
        tv_sec: time.as_secs() as i64,
        tv_nsec: i64::from(time.subsec_nanos()),
    }
}

impl Question {
    /// What to ask about this place in `text`.
    pub fn about(text: &str, here: &Here) -> Self {
        let kind = match here.place {
            Place::Command => Kind::Command,
            Place::Argument => Kind::Argument,
            Place::File => Kind::File,
            Place::Variable { .. } => Kind::Variable,
        };
        let end = here.words.last().map_or(0, |word| word.end);
        let written = here.words.iter().map(|word| &text[word.start..word.end]);
        let mut line = written.collect::<Vec<_>>().join(" ");
        let mut words = here.for_bash(text);
        let mut piece = text[here.piece.start.min(end)..end].to_string();
        // Completions make different things of a word with backslashes, or with
        // quotes in the middle. All of them know what to do with one open quote.
        if piece.contains(['\\', '\'', '"']) {
            let quoted = format!("'{}", here.piece.plain.replace('\'', "'\\''"));
            line.truncate(line.len() - piece.len());
            line.push_str(&quoted);
            if let Some(last) = words.last_mut() {
                *last = quoted;
            }
            piece.clone_from(&here.piece.plain);
        }
        Self {
            kind,
            piece,
            plain: here.piece.plain.clone(),
            line,
            words,
        }
    }

    /// As `__gterm_words` reads it: one thing on each line.
    fn written(&self) -> String {
        let kind = match self.kind {
            Kind::Command => "command",
            Kind::Argument => "argument",
            Kind::File => "file",
            Kind::Variable => "variable",
        };
        let count = self.words.len().to_string();
        let mut lines = vec![kind.to_string()];
        lines.extend([&self.piece, &self.plain, &self.line].map(|text| escape(text)));
        lines.push(count);
        lines.extend(self.words.iter().map(|word| escape(word)));
        lines.join("\n") + "\n"
    }
}

/// For `printf %b`.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn read_answer(heard: &[u8]) -> Answer {
    let mut answer = Answer::default();
    let heard = String::from_utf8_lossy(heard);
    // Bash has a name once more for each folder and kind it finds it in. The
    // first is the one that would run.
    let mut seen = HashSet::new();
    for line in heard.lines().skip(1) {
        let Some((what, text)) = line.split_once(' ') else {
            continue;
        };
        let what = match what {
            "how" => {
                let how: Vec<&str> = text.split(' ').collect();
                answer.are_files = how.contains(&"filenames");
                answer.no_space = how.contains(&"nospace");
                answer.in_order = how.contains(&"nosort");
                answer.more = how.contains(&"more");
                continue;
            }
            "alias" => What::Alias,
            "function" => What::Function,
            "builtin" => What::Builtin,
            "keyword" => What::Keyword,
            "command" => What::Command,
            "folder" => What::Folder,
            "file" => What::File,
            "word" => What::Word,
            _ => continue,
        };
        // A name with a control character in it can't be written in the box.
        if !text.is_empty() && !text.contains(char::is_control) && seen.insert(text) {
            answer.found.push((what, text.to_string()));
        }
    }
    answer
}

/// The files that start with `plain`, seen from `folder`. For when the shell can't
/// be asked, because a program runs.
pub fn files(folder: &Path, plain: &str) -> io::Result<Asking> {
    let (stopped, stop) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
    let (to_window, answer) = async_channel::bounded(1);
    let (folder, plain) = (folder.to_path_buf(), plain.to_string());
    thread::Builder::new()
        .name("terminal-files".into())
        .spawn(move || {
            let _ = to_window.send_blocking(list(&folder, &plain, std::env::var_os("HOME")));
            drop(stopped);
        })?;
    Ok(Asking {
        answer,
        _stop: stop.into(),
    })
}

fn list(folder: &Path, plain: &str, home: Option<impl AsRef<OsStr>>) -> Answer {
    let (inside, name) = match plain.rfind('/') {
        Some(slash) => plain.split_at(slash + 1),
        None => ("", plain),
    };
    let place = match (inside.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => folder.join(inside),
    };
    let mut answer = Answer {
        are_files: true,
        ..Answer::default()
    };
    let start = name.to_lowercase();
    for entry in fs::read_dir(place).into_iter().flatten().flatten() {
        let Ok(found) = entry.file_name().into_string() else {
            continue;
        };
        let is_hidden = found.starts_with('.') && !name.starts_with('.');
        if is_hidden
            || !found.to_lowercase().starts_with(&start)
            || found.contains(char::is_control)
        {
            continue;
        }
        // A link to a folder is one, too.
        let what = match fs::metadata(entry.path()) {
            Ok(it) if it.is_dir() => What::Folder,
            _ => What::File,
        };
        answer.found.push((what, format!("{inside}{found}")));
    }
    answer.found.sort_by(|a, b| a.1.cmp(&b.1));
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_a_line_for_each_thing() {
        let question = Question {
            kind: Kind::Argument,
            piece: "a\\ b".into(),
            plain: "a b".into(),
            line: "cat a\\ b".into(),
            words: vec!["cat".into(), "'x\ny'".into(), "a\\ b".into()],
        };
        assert_eq!(
            question.written(),
            "argument\na\\\\ b\na b\ncat a\\\\ b\n3\ncat\n'x\\ny'\na\\\\ b\n"
        );
    }

    #[test]
    fn an_answer_reads_back_and_odd_lines_are_left_out() {
        let answer = read_answer(
            b"copy 12\nhow nospace filenames\nfolder my dir\nfile a b.txt\nword x\n\nodd\nother y\nfile x\n\
              file \xff\nfile a\x07b\nend\n",
        );
        let found: Vec<(What, &str)> = answer
            .found
            .iter()
            .map(|(what, text)| (*what, text.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (What::Folder, "my dir"),
                (What::File, "a b.txt"),
                (What::Word, "x"),
                (What::File, "\u{fffd}")
            ]
        );
        assert!(answer.are_files && answer.no_space && !answer.in_order && !answer.more);
    }

    #[test]
    fn files_are_found_without_a_shell() {
        let home =
            std::env::temp_dir().join(format!("gimbal-terminal-files-{}", std::process::id()));
        fs::create_dir_all(home.join("work/Docs")).expect("folders");
        for name in ["work/docker", "work/.hidden", "work/my file"] {
            fs::write(home.join(name), "").expect("a file");
        }
        let work = home.join("work");
        let names = |plain: &str| -> Vec<(What, String)> { list(&work, plain, Some(&home)).found };
        assert_eq!(
            names("do"),
            [(What::Folder, "Docs".into()), (What::File, "docker".into())]
        );
        assert_eq!(
            names("../work/my"),
            [(What::File, "../work/my file".into())]
        );
        assert_eq!(names("~/wo"), [(What::Folder, "~/work".into())]);
        assert_eq!(names("").len(), 3);
        assert_eq!(names(".h"), [(What::File, ".hidden".into())]);
        assert!(names("nowhere/x").is_empty());
        let _ = fs::remove_dir_all(&home);
    }
}
