// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding a command by a few letters or words: among the snippets, in the
//! history, and among the examples.

use std::collections::HashSet;

use crate::history::Earlier;
use crate::pages::All;
use crate::snippets::{Snippet, plain};

/// What is looked for: words, in any order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    text: String,
    words: Vec<String>,
}

/// One thing that was found: where it's from, and its place there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Snippet(usize),
    Earlier(usize),
    /// The page, and the example on it.
    Example(usize, usize),
}

/// The most of each kind.
const SNIPPETS: usize = 50;
const EARLIER: usize = 100;
const EXAMPLES: usize = 60;

impl Query {
    pub fn new(text: &str) -> Self {
        let text = text.trim().to_lowercase();
        let words = text.split_whitespace().map(String::from).collect();
        Self { text, words }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Whether all of it is in here. `text` is in lower case.
    fn is_in(&self, text: &str) -> bool {
        self.words.iter().all(|word| text.contains(word.as_str()))
    }

    /// Whether each of its words begins a word in here. `text` is in lower case.
    fn begins_words_in(&self, text: &str) -> bool {
        self.words.iter().all(|word| {
            text.match_indices(word.as_str())
                .any(|(at, _)| !text[..at].ends_with(char::is_alphanumeric))
        })
    }

    /// How well it fits, better first: the text starts with it, a word does, it's
    /// in there as it was typed, or its words are, somewhere.
    fn rank(&self, text: &str) -> Option<u8> {
        if !self.is_in(text) {
            return None;
        }
        Some(match text.find(&self.text) {
            Some(0) => 0,
            Some(at) if !text[..at].ends_with(char::is_alphanumeric) => 1,
            Some(_) => 2,
            None => 3,
        })
    }
}

/// The snippets that fit, the best first.
pub fn snippets(query: &Query, all: &[Snippet]) -> Vec<Hit> {
    let mut found: Vec<(u8, usize)> = all
        .iter()
        .enumerate()
        .filter_map(|(at, snippet)| {
            let name = query.rank(&snippet.name.to_lowercase());
            let command = query.rank(&plain(&snippet.command).to_lowercase());
            let rank = name.or(command.map(|rank| rank + 4));
            // Words from both
            let both = || {
                let both = format!("{} {}", snippet.name, plain(&snippet.command));
                query.is_in(&both.to_lowercase()).then_some(8)
            };
            Some((rank.or_else(both)?, at))
        })
        .collect();
    found.sort();
    let found = found.into_iter().take(SNIPPETS);
    found.map(|(_, at)| Hit::Snippet(at)).collect()
}

/// The commands from the history that fit, the newest first, each once. `all` has
/// the newest last.
pub fn earlier(query: &Query, all: &[Earlier]) -> Vec<Hit> {
    let mut seen = HashSet::new();
    let mut found: Vec<(u8, usize)> = Vec::new();
    for (at, one) in all.iter().enumerate().rev() {
        if found.len() >= 4 * EARLIER {
            break;
        }
        let Some(rank) = query.rank(&one.command.to_lowercase()) else {
            continue;
        };
        if seen.insert(&*one.command) {
            found.push((rank.min(2), at));
        }
    }
    // Among the newest, what starts with it comes first. It's a stable sort.
    if !query.is_empty() {
        found.sort_by_key(|(rank, _)| u8::from(*rank > 0));
    }
    let found = found.into_iter().take(EARLIER);
    found.map(|(_, at)| Hit::Earlier(at)).collect()
}

/// The examples that fit, those of programs that are there before the others: first
/// the ones of the command that is named, then the ones that say so.
pub fn examples(query: &Query, all: &All, there: &HashSet<String>) -> Vec<Hit> {
    let Some(first) = query.words.first() else {
        return Vec::new();
    };
    let rest = Query {
        text: String::new(),
        words: query.words[1..].to_vec(),
    };
    let mut found = Vec::new();
    for (at, page) in all.pages().enumerate() {
        let name = page.name().to_lowercase();
        let page_about = page.about().to_lowercase();
        let is_missing = !there.contains(page.program());
        for (number, (about, command)) in page.examples().enumerate() {
            let about = about.to_lowercase();
            let command = plain(command).to_lowercase();
            let all = format!("{about} {command} {page_about}");
            let named = name.starts_with(first.as_str()) && rest.is_in(&all);
            // What it does counts for more than how it is written, and that for
            // more than letters in the middle of a word. What starts with the first
            // word is about that.
            let rank = if named && name == *first {
                0
            } else if named {
                1
            } else if query.begins_words_in(&about) {
                2 + u8::from(!about.starts_with(first.as_str()))
            } else if query.begins_words_in(&all) {
                4
            } else if query.is_in(&all) {
                5
            } else {
                continue;
            };
            // The shorter a name, the more common the command. The shorter a
            // description, the more to the point.
            let length = if named { name.len() } else { about.len() };
            let order = if named { 0 } else { about.len() };
            found.push(((is_missing, rank, length, at), order, number));
        }
    }
    found.sort();
    let found = found.into_iter().take(EXAMPLES);
    found
        .map(|((_, _, _, at), _, number)| Hit::Example(at, number))
        .collect()
}

/// The examples of the first page that fit, in its own order: the most common first.
pub fn on_page(query: &Query, all: &All) -> Vec<Hit> {
    let page = all.page(0);
    let examples = page.iter().flat_map(|page| page.examples()).enumerate();
    let fits = |(_, (about, command)): &(usize, (&str, &str))| {
        query.is_in(&format!("{about} {}", plain(command)).to_lowercase())
    };
    let found = examples.filter(fits);
    found.map(|(number, _)| Hit::Example(0, number)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::{Example, Page};

    fn earlier_ones(commands: &[&str]) -> Vec<Earlier> {
        let one = |command: &&str| Earlier {
            command: (*command).into(),
            folder: "".into(),
            time: 0,
        };
        commands.iter().map(one).collect()
    }

    fn found<'a>(query: &str, all: &'a [Earlier]) -> Vec<&'a str> {
        let hits = earlier(&Query::new(query), all);
        let command = |hit: &Hit| match hit {
            Hit::Earlier(at) => &*all[*at].command,
            _ => panic!("something else"),
        };
        hits.iter().map(command).collect()
    }

    #[test]
    fn the_newest_that_fits_comes_first_and_each_only_once() {
        let all = earlier_ones(&[
            "git push",
            "ls",
            "cd src; git push",
            "make",
            "git push -f",
            "ls",
            "Git log",
        ]);
        assert_eq!(
            found("", &all),
            [
                "Git log",
                "ls",
                "git push -f",
                "make",
                "cd src; git push",
                "git push"
            ]
        );
        assert_eq!(
            found("git push", &all),
            ["git push -f", "git push", "cd src; git push"]
        );
        assert_eq!(
            found("push git", &all),
            ["git push -f", "cd src; git push", "git push"]
        );
        assert_eq!(
            found("GIT", &all),
            ["Git log", "git push -f", "git push", "cd src; git push"]
        );
        assert_eq!(found("nothing", &all), [""; 0]);
    }

    #[test]
    fn a_snippet_is_found_by_its_name_and_by_its_command() {
        let snippet = |name: &str, command: &str| Snippet {
            name: name.to_string(),
            command: command.to_string(),
        };
        let all = [
            snippet("Copy to the server", "rsync -av {{folder}} me@host:"),
            snippet("Server log", "ssh host journalctl -f"),
            snippet("Disk use", "du -sh * | sort -h"),
        ];
        let find = |query: &str| snippets(&Query::new(query), &all);
        assert_eq!(find("server"), [Hit::Snippet(1), Hit::Snippet(0)]);
        assert_eq!(find("rsync"), [Hit::Snippet(0)]);
        assert_eq!(find("folder"), [Hit::Snippet(0)]);
        assert_eq!(find("disk sort"), [Hit::Snippet(2)]);
        assert_eq!(find("").len(), 3);
        assert_eq!(find("xyz"), []);
    }

    #[test]
    fn an_example_is_found_by_what_it_does() {
        let page = |name: &str, about: &str, examples: &[(&str, &str)]| Page {
            name: name.to_string(),
            title: name.to_string(),
            about: about.to_string(),
            examples: examples
                .iter()
                .map(|(about, command)| Example {
                    about: about.to_string(),
                    command: command.to_string(),
                })
                .collect(),
            see: Vec::new(),
        };
        let pages = All::new([
            page(
                "tar",
                "Archiving utility",
                &[
                    ("Create an archive", "tar cf {{a.tar}}"),
                    ("Extract an archive", "tar xf {{a.tar}}"),
                ],
            ),
            page("target", "Something else", &[("Run it", "target")]),
            page(
                "unzip",
                "Extract files",
                &[("Extract an archive here", "unzip {{a.zip}}")],
            ),
            page("7z", "Archiver", &[("Pack", "7z a {{a.7z}}")]),
        ]);
        let there = HashSet::from(["tar", "target", "unzip"].map(String::from));
        let find = |query: &str| {
            let hits = examples(&Query::new(query), &pages, &there);
            let command = |hit: &Hit| match hit {
                Hit::Example(page, number) => pages
                    .page(*page)
                    .and_then(|page| page.example(*number))
                    .map(|(_, command)| plain(command))
                    .expect("an example"),
                _ => panic!("something else"),
            };
            hits.iter().map(command).collect::<Vec<_>>()
        };
        assert_eq!(find("tar"), ["tar cf a.tar", "tar xf a.tar", "target"]);
        assert_eq!(find("tar extract"), ["tar xf a.tar"]);
        assert_eq!(find("extract archive"), ["tar xf a.tar", "unzip a.zip"]);
        assert_eq!(find("archive extract"), ["tar xf a.tar", "unzip a.zip"]);
        assert_eq!(find("a.7z"), ["7z a a.7z"]);
        assert_eq!(find("7z"), ["7z a a.7z"]);
        assert_eq!(
            find("ar"),
            [
                "tar cf a.tar",
                "tar xf a.tar",
                "unzip a.zip",
                "target",
                "7z a a.7z"
            ],
            "the one that isn't installed comes last"
        );
        assert_eq!(find(""), [""; 0]);
        let tar = |query: &str| on_page(&Query::new(query), &pages).len();
        assert_eq!(
            (tar(""), tar("extract"), tar("cf"), tar("zip")),
            (2, 1, 1, 0)
        );
    }
}
