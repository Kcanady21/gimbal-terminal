// SPDX-License-Identifier: GPL-3.0-or-later
//! What a person wrote in the command box, as the commands in it.
//!
//! Bash itself says where a command ends: `bash -n` reads its input and runs
//! nothing of it. A piece of the text grows by a line until bash finds it whole,
//! and that is a command. It takes half a millisecond each time. The text goes in
//! through the input: anyone on the machine can read a program's arguments.
//!
//! What bash 5.3.20 says was tried with 50 forms. In two of them it says a piece
//! is whole that isn't: after a backslash at the end of a line, and in a
//! here-document that never ends, for which it only has a warning.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Written {
    /// Whole commands, in their order. None at all if there were only blank
    /// lines and comments.
    Commands(Vec<String>),
    /// The last one isn't finished: this quote or bracket is still open, or
    /// something else is.
    Unfinished(Option<char>),
    /// Bash can't read this line, counted from 1. The word is where it stopped,
    /// if it says so.
    Wrong { line: usize, near: Option<String> },
}

/// What bash says about a piece.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Whole,
    Open(Open),
    Wrong { line: usize, near: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    Something,
    /// This quote or bracket.
    With(char),
    /// A here-document, up to a line with this in it.
    Until(String),
}

/// The commands in `text`, as this bash would read them. It takes as many
/// moments as there are lines, so call it from a thread. If bash can't be
/// asked, the text is one command.
pub fn split(bash: &Path, text: &str) -> Written {
    read(text, |piece| ask(bash, piece))
}

fn read(text: &str, ask: impl Fn(&str) -> io::Result<Answer>) -> Written {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut commands = Vec::new();
    let mut from = 0;
    while from < lines.len() {
        let line = lines[from].trim_start();
        if line.is_empty() || line.starts_with('#') {
            from += 1;
            continue;
        }
        let mut to = from;
        let piece = loop {
            let piece = lines[from..=to].join("\n");
            let open = match ask(&piece) {
                Ok(Answer::Whole) if goes_on(&piece, &ask) => Open::Something,
                Ok(Answer::Whole) => break piece,
                Ok(Answer::Open(open)) => open,
                Ok(Answer::Wrong { line, near }) => {
                    return Written::Wrong {
                        line: from + line,
                        near,
                    };
                }
                Err(_) => return Written::Commands(vec![text.trim_end().to_string()]),
            };
            // Nothing before its last line can end a here-document.
            let next = (to + 1..lines.len()).find(|next| match &open {
                Open::Until(end) => lines[*next].trim_start_matches('\t') == end,
                _ => true,
            });
            match (next, open) {
                (Some(next), _) => to = next,
                (None, Open::With(character)) => return Written::Unfinished(Some(character)),
                (None, _) => return Written::Unfinished(None),
            }
        };
        commands.push(piece.trim_end().to_string());
        from = to + 1;
    }
    Written::Commands(commands)
}

/// Whether a backslash at the end takes the next line in. Bash drops one that
/// has nothing after it.
fn goes_on(piece: &str, ask: impl Fn(&str) -> io::Result<Answer>) -> bool {
    let slashes = piece
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count();
    if slashes % 2 == 0 {
        return false;
    }
    let last = piece.rsplit('\n').next().unwrap_or_default();
    if !last.contains('#') {
        return true;
    }
    // In a comment it means nothing. With a bracket after it, bash then sees the
    // start of a new command, and otherwise something it can't read.
    !matches!(ask(&format!("{piece}\n(")), Ok(Answer::Open(_)))
}

fn ask(bash: &Path, text: &str) -> io::Result<Answer> {
    let mut bash = Command::new(bash)
        // Bash completion turns this on in most people's shells. It only adds
        // forms that can be read.
        .args(["-O", "extglob", "-n"])
        // What it says is read below.
        .env("LC_ALL", "C")
        // Start-up files of a bash that isn't for a person, and set options.
        .env_remove("BASH_ENV")
        .env_remove("SHELLOPTS")
        .env_remove("BASHOPTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = bash.stdin.take() {
        // It stops reading at the first mistake.
        let _ = input.write_all(text.as_bytes());
    }
    let ended = bash.wait_with_output()?;
    Ok(answer(
        ended.status.success(),
        &String::from_utf8_lossy(&ended.stderr),
    ))
}

/// Read bash's messages, such as `bash: line 2: syntax error near unexpected
/// token `fi'`.
fn answer(fine: bool, said: &str) -> Answer {
    let quoted = |text: &str| {
        let (_, rest) = text.split_once('`')?;
        Some(rest.rsplit_once('\'')?.0.to_string())
    };
    let mut wrong = None;
    for message in said.lines() {
        let Some((line, message)) = message
            .split_once(": line ")
            .and_then(|(_, rest)| rest.split_once(": "))
        else {
            continue;
        };
        if message.starts_with('`') {
            continue; // the line itself, which can say anything
        }
        if let Some(looking) = message.strip_prefix("unexpected EOF while looking for matching `") {
            let closing = looking.chars().next().unwrap_or(' ');
            return Answer::Open(Open::With(match closing {
                ')' => '(',
                '}' => '{',
                ']' => '[',
                quote => quote,
            }));
        }
        if message.contains("delimited by end-of-file") {
            let end = message
                .split_once("(wanted ")
                .and_then(|(_, wanted)| quoted(wanted));
            return Answer::Open(end.map_or(Open::Something, Open::Until));
        }
        if message.contains("unexpected end of file")
            || message.starts_with("unexpected token `EOF'")
        {
            return Answer::Open(Open::Something);
        }
        let (_, near) = wrong.get_or_insert((line.parse().unwrap_or(1), None));
        if near.is_none() && message.contains("near ") {
            *near = quoted(message).filter(|word| word != "newline");
        }
    }
    match wrong {
        Some((line, near)) => Answer::Wrong { line, near },
        None if fine => Answer::Whole,
        None => Answer::Wrong {
            line: 1,
            near: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn split(text: &str) -> Written {
        super::split(&crate::shell::program(None), text)
    }

    fn commands(text: &str) -> Vec<String> {
        match split(text) {
            Written::Commands(commands) => commands,
            other => panic!("{text:?}: {other:?}"),
        }
    }

    #[test]
    fn each_whole_command_is_one_whatever_it_is_made_of() {
        for command in [
            "ls -l",
            "cd x; make && make install",
            "for i in 1 2; do\n  echo $i\ndone",
            "if true\nthen echo a\nfi",
            "case x in\n  a) echo;;\n  *) ;;\nesac",
            "foo()\n{\n  echo hi\n}",
            "echo 'a\n\nb'",
            "echo \"$(date\n)\"",
            "arr=(1\n2)",
            "[[ a &&\n b ]]",
            "((1 +\n 2))",
            "make |\n  tee log",
            "make &&\n  make install",
            "cat <<EOF\nfor i in\n# not a comment\nEOF",
            "cat <<A <<B\nx\nA\ny\nB",
            "echo \"$(cat <<EOF\n) \"\nEOF\n)\"",
            "docker run \\\n  --rm \\\n  image",
            "ls !(a)",
            "echo {a,b}",
        ] {
            assert_eq!(commands(command), [command]);
            // And among others.
            let list = format!("echo before\n{command}\n\necho after\n");
            assert_eq!(commands(&list), ["echo before", command, "echo after"]);
        }
    }

    #[test]
    fn a_here_document_can_be_indented_with_tabs() {
        let command = "cat <<-'E F'\n\tx\nE\n\tE F";
        assert_eq!(commands(&format!("{command}\nls")), [command, "ls"]);
        // Without the dash, a line with a tab in front doesn't end it.
        let command = "cat <<EOF\n\tEOF\nEOF";
        assert_eq!(commands(&format!("{command}\nls")), [command, "ls"]);
    }

    #[test]
    fn blank_lines_and_comments_between_commands_are_not_run() {
        let text = "\n# build it\nmake\n\n   # and try it\n./run # now\n\n";
        assert_eq!(commands(text), ["make", "./run # now"]);
        assert_eq!(commands("# only this\n\n"), [""; 0]);
        // Inside a command they belong to it.
        let command = "for i in 1; do\n  # each\n\n  echo $i\ndone";
        assert_eq!(commands(command), [command]);
    }

    #[test]
    fn a_backslash_takes_the_next_line_in_unless_it_is_in_a_comment() {
        assert_eq!(commands("echo a \\\nb\nls"), ["echo a \\\nb", "ls"]);
        assert_eq!(commands("echo a\\\\\nls"), ["echo a\\\\", "ls"]);
        assert_eq!(commands("echo a # b \\\nls"), ["echo a # b \\", "ls"]);
        assert_eq!(commands("echo a#b \\\nc"), ["echo a#b \\\nc"]);
        assert_eq!(split("echo a \\"), Written::Unfinished(None));
    }

    #[test]
    fn what_is_not_finished_says_what_is_open() {
        for (text, open) in [
            ("echo it's", Some('\'')),
            ("echo \"a", Some('"')),
            ("echo `a", Some('`')),
            ("echo $(a", Some('(')),
            ("echo ${a", Some('{')),
            ("arr=(1 2", Some('(')),
            ("for i in 1 2", None),
            ("for i in 1 2; do\necho $i", None),
            ("make |", None),
            ("make &&", None),
            ("foo()", None),
            ("{ echo", None),
            ("[[ a &&", None),
            ("cat <<EOF\nx", None),
            ("if true; then # it's fine\necho", None),
        ] {
            assert_eq!(split(text), Written::Unfinished(open), "{text:?}");
            let after = format!("ls\n{text}");
            assert_eq!(split(&after), Written::Unfinished(open), "{after:?}");
        }
    }

    #[test]
    fn what_bash_cannot_read_has_its_line_and_the_word() {
        let wrong = |line, near: Option<&str>| Written::Wrong {
            line,
            near: near.map(String::from),
        };
        assert_eq!(split("echo )"), wrong(1, Some(")")));
        assert_eq!(split("ls\n\nfi\nls"), wrong(3, Some("fi")));
        assert_eq!(
            split("ls\nfor i in 1 2\n  echo $i\ndone"),
            wrong(3, Some("echo"))
        );
        assert_eq!(split("echo a; ; b"), wrong(1, Some(";")));
        assert_eq!(split("coproc"), wrong(1, None));
        assert_eq!(split("[[ -f"), wrong(1, Some("-f")));
        // The person's own text comes back in the message, and is no message.
        let text = "echo 'unexpected end of file' )";
        assert_eq!(split(text), wrong(1, Some(")")));
    }

    #[test]
    fn windows_line_ends_are_line_ends() {
        let text = "for i in 1; do\r\n  echo $i\r\ndone\r\nls\r\n";
        assert_eq!(commands(text), ["for i in 1; do\n  echo $i\ndone", "ls"]);
    }

    #[test]
    fn nothing_is_run_and_nothing_is_started_for_it() {
        let marker =
            std::env::temp_dir().join(format!("gimbal-terminal-split-{}", std::process::id()));
        let text = format!("touch {0}\necho $(touch {0})\n: > {0}", marker.display());
        assert_eq!(commands(&text).len(), 3);
        assert!(!marker.exists());
    }

    #[test]
    fn a_long_list_takes_a_moment_and_a_long_text_is_asked_about_once() {
        let list: Vec<String> = (0..300).map(|n| format!("echo {n}")).collect();
        let start = Instant::now();
        assert_eq!(commands(&list.join("\n")), list);
        // Generous, for a busy machine.
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());

        let asked = std::cell::Cell::new(0);
        let text = format!("cat <<EOF\n{}EOF\n", "a line\n".repeat(5000));
        let bash = crate::shell::program(None);
        let written = read(&text, |piece| {
            asked.set(asked.get() + 1);
            ask(&bash, piece)
        });
        assert_eq!(
            written,
            Written::Commands(vec![text.trim_end().to_string()])
        );
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn without_bash_the_text_is_one_command() {
        let written = super::split(Path::new("/no/such/bash"), "one\ntwo\n");
        assert_eq!(written, Written::Commands(vec!["one\ntwo".to_string()]));
    }
}
