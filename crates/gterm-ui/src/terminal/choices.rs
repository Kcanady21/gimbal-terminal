// SPDX-License-Identifier: GPL-3.0-or-later
//! What Tab does with an answer: which possibilities fit, what they have in
//! common, and what to write for one. No widget in here.

use gterm_core::shell_text::{Here, Place, Quote};
use gterm_core::snippets::Snippet;
use gterm_engine::words::{Answer, What};

/// One possibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub kind: Kind,
    /// As the list shows it, and as what is typed is compared with.
    pub name: String,
    /// What it is, when bash or its completion said so.
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    /// An option, a branch, or whatever the command has. It's written as it is,
    /// with this behind it.
    Word {
        after: &'static str,
    },
    File,
    Folder,
    Variable,
    /// This command goes in the place of the word.
    Snippet(String),
}

/// What to write, in place of the text from here to the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub from: usize,
    pub text: String,
    /// Behind it, unless it's there already.
    pub after: &'static str,
}

/// The possibilities in this answer, in the order they are shown.
pub fn choices(here: &Here, answer: Answer, snippets: &[Snippet]) -> Vec<Choice> {
    let after = if answer.no_space { "" } else { " " };
    let mut all: Vec<Choice> = answer
        .found
        .into_iter()
        .map(|(what, text)| {
            let (name, about) = match what {
                What::Folder | What::File => (last_name(&text), ""),
                What::Alias => (text.as_str(), "an alias"),
                What::Function => (text.as_str(), "a function"),
                What::Builtin => (text.as_str(), "part of bash"),
                What::Keyword | What::Command => (text.as_str(), ""),
                What::Word if answer.are_files => (last_name(&text), ""),
                What::Word => described(&text),
            };
            let kind = match what {
                What::Folder => Kind::Folder,
                What::File => Kind::File,
                What::Word if answer.are_files => Kind::File,
                What::Word if matches!(here.place, Place::Variable { .. }) => Kind::Variable,
                What::Word if name.ends_with(' ') => Kind::Word { after: " " },
                What::Word => Kind::Word { after },
                _ => Kind::Command,
            };
            Choice {
                kind,
                name: name.trim_end().to_string(),
                about: about.to_string(),
            }
        })
        .filter(|choice| !choice.name.is_empty())
        .collect();
    if !answer.in_order {
        all.sort_by_cached_key(|choice| (choice.name.to_lowercase(), choice.name.clone()));
    }
    if here.place == Place::Command && here.words.len() == 1 {
        let typed = here.piece.plain.to_lowercase();
        let fitting = snippets
            .iter()
            .filter(|snippet| !typed.is_empty() && snippet.name.to_lowercase().starts_with(&typed))
            .map(|snippet| Choice {
                kind: Kind::Snippet(snippet.command.clone()),
                name: snippet.name.clone(),
                about: "a snippet".to_string(),
            });
        all.splice(0..0, fitting);
    }
    all.dedup();
    all
}

/// What comes after the folder, without the slash that ends one.
fn last_name(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Programs written with Go's Cobra put what a word does behind it, as
/// `commit   (Create an image)`. Nobody would want that in the box.
fn described(text: &str) -> (&str, &str) {
    text.split_once("  ")
        .and_then(|(name, rest)| {
            let about = rest.trim_start().strip_prefix('(')?.strip_suffix(')')?;
            Some((name, about))
        })
        .unwrap_or((text, ""))
}

/// The part of the word at the cursor that a choice is compared with.
pub fn typed(here: &Here, choices: &[Choice]) -> String {
    let are_files = choices.iter().any(|choice| choice.kind.is_file());
    if are_files {
        here.piece.name().to_string()
    } else {
        here.piece.plain.clone()
    }
}

/// Those that start with what is typed. Capitals only don't matter if nothing fits
/// with them.
pub fn fitting(all: &[Choice], typed: &str) -> Vec<usize> {
    let small = typed.to_lowercase();
    let with = |fits: &dyn Fn(&Choice) -> bool| -> Vec<usize> {
        let all = all.iter().enumerate();
        all.filter(|(_, choice)| fits(choice))
            .map(|(at, _)| at)
            .collect()
    };
    let exactly = with(&|choice| {
        choice.name.starts_with(typed)
            || matches!(choice.kind, Kind::Snippet(_)) && choice.starts(&small)
    });
    if exactly.is_empty() {
        with(&|choice| choice.starts(&small))
    } else {
        exactly
    }
}

impl Choice {
    fn starts(&self, small: &str) -> bool {
        self.name.to_lowercase().starts_with(small)
    }

    /// What to write if it's this one.
    pub fn edit(&self, here: &Here) -> Option<Edit> {
        let piece = &here.piece;
        let quote = match piece.quote {
            Quote::None => "",
            Quote::Single => "'",
            Quote::Double => "\"",
        };
        let word = |name: &str, after| Edit {
            from: piece.for_bash(),
            // The quote is closed only when the word is finished.
            text: if after == " " {
                format!("{name}{quote}")
            } else {
                name.to_string()
            },
            after,
        };
        Some(match &self.kind {
            Kind::Command => word(&self.name, " "),
            Kind::Word { after } => word(&self.name, *after),
            Kind::File => {
                let (from, text) = piece.with_name(&self.name, true)?;
                Edit {
                    from,
                    text,
                    after: " ",
                }
            }
            Kind::Folder => {
                let (from, text) = piece.with_name(&self.name, false)?;
                Edit {
                    from,
                    text,
                    after: "/",
                }
            }
            Kind::Variable => Edit {
                from: piece.start,
                text: self.name.clone(),
                after: match here.place {
                    Place::Variable { braces: true } => "}",
                    _ => "",
                },
            },
            Kind::Snippet(_) => return None,
        })
    }
}

impl Kind {
    pub fn is_file(&self) -> bool {
        matches!(self, Self::File | Self::Folder)
    }
}

/// What all of these start with, written out, if that is more than what is typed
/// or typed differently.
pub fn common(here: &Here, all: &[Choice], fitting: &[usize], typed: &str) -> Option<Edit> {
    let mut names = fitting.iter().map(|at| &all[*at]);
    let first = names.next()?;
    let mut common = first.name.as_str();
    for choice in names {
        let same = common
            .char_indices()
            .zip(choice.name.chars())
            .find(|((_, a), b)| a != b)
            .map_or(common.len().min(choice.name.len()), |((at, _), _)| at);
        common = &common[..same];
    }
    let is_snippet = |at: &usize| matches!(all[*at].kind, Kind::Snippet(_));
    if common == typed
        || common.chars().count() < typed.chars().count()
        || fitting.iter().any(is_snippet)
    {
        return None;
    }
    let edit = if first.kind.is_file() {
        let (from, text) = here.piece.with_name(common, false)?;
        Edit {
            from,
            text,
            after: "",
        }
    } else {
        Edit {
            from: match first.kind {
                Kind::Variable => here.piece.start,
                _ => here.piece.for_bash(),
            },
            text: common.to_string(),
            after: "",
        }
    };
    Some(edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gterm_core::shell_text::here;

    fn answer(found: &[(What, &str)]) -> Answer {
        Answer {
            are_files: found
                .iter()
                .any(|(what, _)| matches!(what, What::File | What::Folder)),
            found: found
                .iter()
                .map(|(what, text)| (*what, text.to_string()))
                .collect(),
            ..Answer::default()
        }
    }

    /// The text with the edit made, at its end.
    fn written(text: &str, edit: &Edit) -> String {
        format!("{}{}{}", &text[..edit.from], edit.text, edit.after)
    }

    /// What Tab makes of the text with these possibilities: with the first one
    /// taken, and with what they all have.
    fn tab(text: &str, found: &[(What, &str)]) -> (Option<String>, Option<String>, Vec<String>) {
        let here = here(text, text.len()).expect("a command");
        let all = choices(&here, answer(found), &[]);
        let typed = typed(&here, &all);
        let fits = fitting(&all, &typed);
        let first = fits.first().and_then(|at| all[*at].edit(&here));
        let common = common(&here, &all, &fits, &typed);
        (
            first.map(|edit| written(text, &edit)),
            common.map(|edit| written(text, &edit)),
            fits.iter().map(|at| all[*at].name.clone()).collect(),
        )
    }

    use What::{Command, File, Folder, Word};

    #[test]
    fn the_only_one_is_written_out() {
        for (text, what, found, expected) in [
            ("gi", Command, "git", "git "),
            ("git che", Word, "checkout ", "git checkout "),
            ("ls --col", Word, "--color=", "ls --color= "),
            ("cat no", File, "notes.txt", "cat notes.txt "),
            ("cat my", File, "my file", r"cat my\ file "),
            ("cat 'my", File, "my file", "cat 'my file' "),
            (
                "cat \"$HOME/my",
                File,
                "$HOME/my file",
                "cat \"$HOME/my file\" ",
            ),
            ("cd ~/Do", Folder, "~/Documents", "cd ~/Documents/"),
            ("cd 'my", Folder, "my dir", "cd 'my dir/"),
            ("cd doc", Folder, "Documents", "cd Documents/"),
            ("echo $HO", Word, "HOME", "echo $HOME"),
            ("echo ${HO", Word, "HOME", "echo ${HOME}"),
            ("tar --file=a", File, "a.tar", "tar --file=a.tar "),
            ("git log 'x", Word, "xyz", "git log 'xyz' "),
        ] {
            assert_eq!(
                tab(text, &[(what, found)]).0.as_deref(),
                Some(expected),
                "{text}"
            );
        }
    }

    #[test]
    fn several_leave_what_they_have_in_common() {
        let files = [
            (File, "my file 1"),
            (Folder, "my file 2"),
            (File, "my other"),
        ];
        let (_, common, names) = tab("cat m", &files);
        assert_eq!(common.as_deref(), Some(r"cat my\ "));
        assert_eq!(names, ["my file 1", "my file 2", "my other"]);
        let (_, common, _) = tab(r"cat my\ f", &files);
        assert_eq!(common.as_deref(), Some(r"cat my\ file\ "));
        assert_eq!(tab("cat my\\ file\\ ", &files).1, None, "it's all there");
        let branches = [(Word, "feature/one"), (Word, "feature/two")];
        assert_eq!(
            tab("git checkout f", &branches).1.as_deref(),
            Some("git checkout feature/")
        );
        assert_eq!(
            tab("cat ü", &[(File, "übel"), (File, "über")]).1.as_deref(),
            Some("cat übe")
        );
    }

    #[test]
    fn capitals_matter_only_if_something_fits_with_them() {
        let both = [(Folder, "Docs"), (File, "docker")];
        assert_eq!(tab("cat do", &both).2, ["docker"]);
        assert_eq!(tab("cat Do", &both).2, ["Docs"]);
        assert_eq!(tab("cat DO", &both).2, ["docker", "Docs"]);
        assert_eq!(tab("cat DO", &both).1, None, "they start differently");
        let one = [(Folder, "Documents"), (Folder, "Documentation")];
        assert_eq!(tab("cd doc", &one).1.as_deref(), Some("cd Document"));
    }

    #[test]
    fn what_a_program_says_about_its_words_is_beside_them() {
        let here = here("docker ", 7).expect("a command");
        let found = [
            (Word, "commit     (Create a new image (from a container))"),
            (Word, "run        (Run it)"),
            (Word, "a (b)"),
        ];
        let all = choices(&here, answer(&found), &[]);
        let shown: Vec<(&str, &str)> = all
            .iter()
            .map(|choice| (choice.name.as_str(), choice.about.as_str()))
            .collect();
        let expected = [
            ("a (b)", ""),
            ("commit", "Create a new image (from a container)"),
            ("run", "Run it"),
        ];
        assert_eq!(shown, expected);
        let alias = choices(&here, answer(&[(What::Alias, "ll")]), &[]);
        assert_eq!(alias[0].about, "an alias");
    }

    #[test]
    fn a_snippet_is_offered_by_the_start_of_its_name() {
        let snippets = [Snippet {
            name: "Deploy it".into(),
            command: "rsync {{a}}".into(),
        }];
        let offered = |text: &str| {
            let here = here(text, text.len()).expect("a command");
            choices(&here, answer(&[(Command, "depmod")]), &snippets)
        };
        let all = offered("dep");
        assert_eq!(all[0].kind, Kind::Snippet("rsync {{a}}".into()));
        assert_eq!(fitting(&all, "dep").len(), 2);
        assert_eq!(all.len(), 2);
        assert_eq!(offered("").len(), 1);
        assert_eq!(offered("ls dep").len(), 1);
        assert_eq!(offered("x").len(), 1);
    }
}
