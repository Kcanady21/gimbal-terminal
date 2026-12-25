// SPDX-License-Identifier: GPL-3.0-or-later
//! What a command's manual says about it and its options, read from the text that
//! `man` prints.
//!
//! A manual is written for people. But nearly all of them show an option the same
//! way: its names at the start of a line, and what it does beside them or further
//! in on the next lines. What doesn't look like that is left out.

use std::collections::HashMap;

/// Parts of bash's own manual that aren't about how it is started. `-x` is a
/// question about a file there.
const LANGUAGE: [&str; 2] = ["CONDITIONAL EXPRESSIONS", "SHELL BUILTIN COMMANDS"];

/// The longest a description gets.
const LONGEST: usize = 240;

/// One option, or one word such as `start` in `systemctl start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub names: Vec<String>,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manual {
    /// What the command does, from the line under NAME.
    pub about: String,
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
}

impl Manual {
    pub fn read(text: &str) -> Self {
        let mut manual = Self::default();
        // Names, what has been said about them so far, and how far in they are.
        let mut names: Vec<String> = Vec::new();
        let mut about = String::new();
        let mut depth = 0;
        let mut sections = 0;
        let mut is_language = false;
        // The line right above is part of a paragraph, this far in.
        let mut paragraph = None;
        for line in text.lines() {
            let line = line.replace('\t', "        ");
            let body = line.trim();
            let indent = line.len() - line.trim_start().len();
            let goes_on = paragraph.take() == Some(indent);
            let heading = heading(body).filter(|(_, beside)| !goes_on || !beside.is_empty());
            // It ends with an empty line, the next one of its kind, or further out.
            let is_more = !body.is_empty() && indent > depth && heading.is_none();
            if !about.is_empty() && !is_more {
                manual.add(std::mem::take(&mut names), &about);
                about.clear();
            }
            if body.is_empty() || indent > 0 && is_language {
                continue;
            }
            if indent == 0 {
                is_language = LANGUAGE.contains(&body);
                // The first line of all has the page's name and number.
                sections += usize::from(!body.contains('('));
                names.clear();
                continue;
            }
            if sections == 1 && manual.about.is_empty() {
                manual.about = after_dash(body).map(sentence).unwrap_or_default();
                continue;
            }
            if let Some((found, beside)) = heading {
                if indent != depth {
                    names.clear();
                }
                depth = indent;
                for name in found {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                about.push_str(beside);
            } else if !names.is_empty() && is_more {
                if !about.is_empty() {
                    about.push(' ');
                }
                if about.len() < 2 * LONGEST {
                    about.push_str(body);
                }
                paragraph = Some(indent);
            } else {
                names.clear();
                paragraph = (!body.ends_with(':')).then_some(indent);
                // `start PATTERN...` may be one, if its description follows.
                if let Some(word) = first_word(body) {
                    depth = indent;
                    names.push(word.to_string());
                }
            }
        }
        manual.add(names, &about);
        manual
    }

    fn add(&mut self, names: Vec<String>, about: &str) {
        let about = sentence(about);
        // The first time an option is described is the short one, in manuals that
        // have a list of them all before the details.
        let new = names.iter().any(|name| !self.by_name.contains_key(name));
        if !new || about.is_empty() {
            return;
        }
        let at = self.entries.len();
        for name in &names {
            self.by_name.entry(name.clone()).or_insert(at);
        }
        self.entries.push(Entry { names, about });
    }

    /// The option or word with exactly this name.
    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.by_name.get(name).map(|at| &self.entries[*at])
    }

    /// What an option is that has been written up to here: `--file=x`, the `f` of
    /// `-xzf`, or as much of a long one as only one can be.
    pub fn option(&self, written: &str) -> Option<&Entry> {
        let name = written.split_once('=').map_or(written, |(name, _)| name);
        if let Some(entry) = self.entry(name) {
            return Some(entry);
        }
        if name.len() > 3 && name.starts_with("--") {
            let mut fitting: Vec<usize> = self
                .by_name
                .iter()
                .filter(|(option, _)| option.starts_with(name))
                .map(|(_, at)| *at)
                .collect();
            fitting.sort_unstable();
            fitting.dedup();
            return match fitting[..] {
                [only] => Some(&self.entries[only]),
                _ => None,
            };
        }
        let letters = name.strip_prefix('-')?;
        if letters.starts_with('-') {
            return None;
        }
        let one = |letter: char| self.entry(&format!("-{letter}"));
        one(letters.chars().last()?).or_else(|| {
            // `-j8`, with the cursor behind the number
            let mut all = letters.chars();
            let first = all.next()?;
            all.all(|it| it.is_ascii_digit()).then(|| one(first))?
        })
    }
}

/// What comes after the dash in `ls - list directory contents`.
fn after_dash(line: &str) -> Option<&str> {
    [" - ", " — ", " —— ", " – ", " -- "]
        .iter()
        .find_map(|dash| line.split_once(dash))
        .map(|(_, about)| about.trim())
}

/// The names of an option, and what is beside them. None if the line is no such
/// heading.
fn heading(line: &str) -> Option<(Vec<String>, &str)> {
    let line = line.trim_start_matches(['•', '·', ' ']);
    if !line.starts_with('-') {
        return None;
    }
    let (names, beside) = line.split_once("  ").unwrap_or((line, ""));
    let mut found = Vec::new();
    for word in names.split([',', ' ', '|', '/']) {
        // `--[no-]edit` is two.
        let both = word.contains("[no-]");
        let word = word.replace("[no-]", "");
        let Some(name) = option_name(&word) else {
            continue;
        };
        if both {
            found.push(name.replacen("--", "--no-", 1));
        }
        if !found.iter().any(|known| known == name) {
            found.push(name.to_string());
        }
    }
    (!found.is_empty()).then(|| (found, beside.trim()))
}

/// `--file` of `--file=ARCHIVE`.
fn option_name(word: &str) -> Option<&str> {
    let letters = word.trim_start_matches('-');
    let dashes = word.len() - letters.len();
    if !(1..=2).contains(&dashes) {
        return None;
    }
    let end = letters
        .find(|letter: char| !letter.is_alphanumeric() && !"-_?@#".contains(letter))
        .unwrap_or(letters.len());
    let first = letters[..end].chars().next()?;
    (first != '-').then(|| &word[..dashes + end])
}

fn first_word(line: &str) -> Option<&str> {
    let word = line.split(' ').next()?;
    let is_one = word.starts_with(|letter: char| letter.is_ascii_lowercase())
        && word
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-_".contains(letter));
    // A long line is a paragraph.
    (is_one && line.len() < 80).then_some(word)
}

/// The first sentence, without the full stop.
fn sentence(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = String::new();
    for (at, word) in words.iter().enumerate() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        let goes_on = words.get(at + 1).is_none_or(|next| {
            next.starts_with(|letter: char| letter.is_lowercase() || letter == '(')
        });
        if word.ends_with('.') && !goes_on && !matches!(*word, "e.g." | "i.e." | "etc." | "vs.") {
            break;
        }
        if out.chars().count() > LONGEST {
            let cut: String = out.chars().take(LONGEST).collect();
            return format!("{}…", cut.trim_end());
        }
    }
    // `...` stays, and so does a dot that is a word.
    if !out.ends_with("..") && !out.ends_with(" .") {
        out.truncate(out.trim_end_matches(['.', ':', ';']).len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
PACK(1)                        User Commands                        PACK(1)

NAME
     pack, unpack - put files together, e.g. for a trip.  Or take them apart.

SYNOPSIS
     pack [-xv] [--file=ARCHIVE] NAME...

DESCRIPTION
     Pack does this and that.  See -x and
     --verbose for more.

     -x, --extract, --get
            Take files out of an archive.  Arguments are optional.

            More about it.

     -f, --file=ARCHIVE
            Use this archive.  The default is what the environment says.

     -v     with -x: say what is done

     -q
     --quiet
            Say nothing...

     --[no-]color[=WHEN]
            Paint names (or don't).

     -j [N], --jobs[=N]      how many at a time

     -name pattern
            Base of the file name.

     --exclude=PATTERN
            Leave these out.

     -S port:host:port, -S socket
     -S other
            Files that start with .

     --exclude-from=FILE
            Leave out what this file names.

     •  --dry-run

        Show what would be done.

     -.mount                      loaded active
     -                            nothing

     Options:
       -L\tfollow links: go where they
     \t\tpoint to
       -@\tthe rest

COMMANDS
     start PATTERN...
         Start (activate) one or more.  They must be loaded.

     This paragraph isn't a command, and it is a good deal longer than eighty characters.
         And this is further in.

CONDITIONAL EXPRESSIONS
     -e file
            True if file exists.

EXAMPLES
     --example 'nothing here'
     The end.
";

    #[test]
    fn a_manual_says_what_the_command_and_its_options_do() {
        let manual = Manual::read(TEXT);
        assert_eq!(manual.about, "put files together, e.g. for a trip");
        let about = |name: &str| manual.entry(name).map(|entry| entry.about.as_str());
        for (name, expected) in [
            ("-x", "Take files out of an archive"),
            ("--get", "Take files out of an archive"),
            ("--file", "Use this archive"),
            ("-v", "with -x: say what is done"),
            ("-q", "Say nothing..."),
            ("--quiet", "Say nothing..."),
            ("--color", "Paint names (or don't)"),
            ("--no-color", "Paint names (or don't)"),
            ("-j", "how many at a time"),
            ("--jobs", "how many at a time"),
            ("-name", "Base of the file name"),
            ("--dry-run", "Show what would be done"),
            ("-S", "Files that start with ."),
            ("-L", "follow links: go where they point to"),
            ("-@", "the rest"),
            ("start", "Start (activate) one or more"),
        ] {
            assert_eq!(about(name), Some(expected), "{name}");
        }
        for name in [
            "--verbose",
            "-.mount",
            "-",
            "-e",
            "--example",
            "This",
            "file",
            "nothing",
        ] {
            assert_eq!(about(name), None, "{name}");
        }
        let entry = manual.entry("--extract").expect("an entry");
        assert_eq!(entry.names, ["-x", "--extract", "--get"]);
        assert_eq!(manual.entry("-S").expect("an entry").names, ["-S"]);
    }

    #[test]
    fn an_option_is_known_before_it_is_finished() {
        let manual = Manual::read(TEXT);
        let first = |written: &str| manual.option(written).map(|entry| entry.names[0].as_str());
        assert_eq!(first("--file=a.tar"), Some("-f"));
        assert_eq!(first("-xvf"), Some("-f"), "the letter at the cursor");
        assert_eq!(first("-xv"), Some("-v"));
        assert_eq!(first("-j8"), Some("-j"));
        assert_eq!(first("-name"), Some("-name"), "a word, not four letters");
        assert_eq!(first("--extr"), Some("-x"));
        assert_eq!(first("--exclude"), Some("--exclude"));
        assert_eq!(first("--excl"), None, "it could be two");
        assert_eq!(first("--"), None);
        assert_eq!(first("-"), None);
        assert_eq!(first("-z"), None);
        assert_eq!(first("--nonsense"), None);
    }

    #[test]
    fn a_text_that_is_no_manual_says_nothing() {
        assert_eq!(Manual::read(""), Manual::default());
        let manual = Manual::read("No manual entry for this\n");
        assert_eq!(manual.about, "");
        let mdoc = Manual::read("SSH(1)\n\nNAME\n     ssh —— remote login client\n");
        assert_eq!(mdoc.about, "remote login client");
        let long = format!("NAME\n     a - {}\n", "word ".repeat(100));
        assert!(Manual::read(&long).about.ends_with("word…"));
    }
}
