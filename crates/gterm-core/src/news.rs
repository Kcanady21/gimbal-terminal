// SPDX-License-Identifier: GPL-3.0-or-later
//! What is told about a terminal that nobody is looking at: a mark on its tab, and
//! the words of a notification.
//!
//! A command itself is never shown there. It can have a password in it, and the
//! desktop keeps a list of what it was told.

use std::time::Duration;

/// What a tab shows until somebody looks. A later one matters more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Done,
    Failed,
    /// A program asks for the person.
    Wants,
}

impl Mark {
    pub fn says(self) -> &'static str {
        match self {
            Self::Done => "Finished",
            Self::Failed => "Failed",
            Self::Wants => "Asks for you",
        }
    }
}

/// The two texts of a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub title: String,
    pub body: String,
}

/// A command that is over, or several that were sent at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// What the last one is called, if it has a name that can be shown.
    pub name: Option<String>,
    pub commands: usize,
    pub failed: bool,
    pub exit: Option<i32>,
    /// So many more didn't run, because this one failed.
    pub left: usize,
    pub took: Duration,
    /// Where, as a person writes it.
    pub folder: String,
}

impl Run {
    pub fn told(&self) -> Told {
        let name = self.name.as_deref().unwrap_or("A command");
        let title = if self.failed {
            format!("{name} has failed")
        } else if self.commands > 1 {
            format!("{} commands have finished", self.commands)
        } else {
            format!("{name} has finished")
        };
        let after = duration(self.took);
        let mut body = match self.exit.filter(|_| self.failed) {
            Some(exit) => format!("Exit {exit} after {after}"),
            None => format!("After {after}"),
        };
        body += &format!(", in {}.", self.folder);
        match self.left {
            0 => {}
            1 => body += " One more command didn't run.",
            left => body += &format!(" {left} more commands didn't run."),
        }
        Told { title, body }
    }
}

/// What a program has to say, if it said anything.
pub fn call(name: Option<&str>, message: Option<(&str, &str)>, folder: &str) -> Told {
    let name = name.unwrap_or("A program");
    let said = message.map(|(title, body)| match (title, body) {
        ("", text) | (text, "") => text.to_string(),
        (title, body) => format!("{title}: {body}"),
    });
    Told {
        title: match &said {
            // Whoever reads this has to know whose words they are.
            Some(_) => format!("{name} says"),
            None => format!("{name} asks for you"),
        },
        body: said.unwrap_or_else(|| format!("In {folder}.")),
    }
}

/// Whether this is the name of a program, and no more than that.
pub fn is_name(word: &str) -> bool {
    const LONGEST: usize = 32;
    (1..=LONGEST).contains(&word.chars().count())
        && word
            .chars()
            .all(|letter| letter.is_alphanumeric() || "._+-@".contains(letter))
}

/// A time as a person would say it.
pub fn duration(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0 => format!("{} ms", time.as_millis()),
        1..60 if time.subsec_millis() >= 50 => format!("{:.1} s", time.as_secs_f64()),
        1..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: Option<&str>) -> Run {
        Run {
            name: name.map(String::from),
            commands: 1,
            failed: false,
            exit: Some(0),
            left: 0,
            took: Duration::from_secs(125),
            folder: "~/src/x".to_string(),
        }
    }

    fn told(run: &Run) -> String {
        let Told { title, body } = run.told();
        format!("{title} | {body}")
    }

    #[test]
    fn a_notification_says_what_how_long_and_where() {
        let mut build = run(Some("cargo build"));
        assert_eq!(
            told(&build),
            "cargo build has finished | After 2 min 5 s, in ~/src/x."
        );
        (build.failed, build.exit) = (true, Some(101));
        assert_eq!(
            told(&build),
            "cargo build has failed | Exit 101 after 2 min 5 s, in ~/src/x."
        );
        build.commands = 3;
        build.left = 1;
        assert!(told(&build).ends_with("in ~/src/x. One more command didn't run."));
        build.left = 4;
        assert!(told(&build).starts_with("cargo build has failed | "));
        assert!(told(&build).ends_with(" 4 more commands didn't run."));
        build.exit = None;
        assert!(told(&build).contains("| After 2 min 5 s"));
        let several = Run {
            commands: 5,
            ..run(Some("make"))
        };
        assert!(told(&several).starts_with("5 commands have finished | "));
        assert!(told(&run(None)).starts_with("A command has finished | "));
    }

    #[test]
    fn what_a_program_says_is_told_with_its_name() {
        let told = |name, message| {
            let Told { title, body } = call(name, message, "~");
            format!("{title} | {body}")
        };
        assert_eq!(told(Some("claude"), None), "claude asks for you | In ~.");
        assert_eq!(told(None, None), "A program asks for you | In ~.");
        assert_eq!(
            told(Some("claude"), Some(("", "Your turn"))),
            "claude says | Your turn"
        );
        assert_eq!(told(None, Some(("Hey", ""))), "A program says | Hey");
        assert_eq!(
            told(None, Some(("Hey", "you"))),
            "A program says | Hey: you"
        );
    }

    #[test]
    fn only_a_name_is_a_name() {
        for name in ["ls", "g++", "build.sh", "python3.13", "foo-bar_baz", "[x]"] {
            assert_eq!(is_name(name), name != "[x]", "{name}");
        }
        for other in ["", "a b", "$x", "a/b", &"x".repeat(33), "tok=1"] {
            assert!(!is_name(other), "{other}");
        }
    }

    #[test]
    fn what_matters_more_comes_later() {
        assert!(Mark::Done < Mark::Failed && Mark::Failed < Mark::Wants);
    }

    #[test]
    fn times_read_as_a_person_would_say_them() {
        let ms = |ms: u64| duration(Duration::from_millis(ms));
        assert_eq!(ms(0), "0 ms");
        assert_eq!(ms(340), "340 ms");
        assert_eq!(ms(1000), "1 s");
        assert_eq!(ms(3420), "3.4 s");
        assert_eq!(ms(125_000), "2 min 5 s");
        assert_eq!(ms(3_780_000), "1 h 3 min");
    }
}
