// SPDX-License-Identifier: GPL-3.0-or-later
//! What there is to say about a command: the tldr pages that come with the app, and
//! the manuals on this computer. One place for all terminals, so that each manual is
//! read once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::{gio, glib};

use gterm_core::manual::Manual;
use gterm_core::news::is_name;
use gterm_core::pages::{All, Pages};
use gterm_engine::help::Manuals;

/// How many words after a command are tried as a subcommand of it: `commit` in
/// `git -C folder commit`.
const TRIED: usize = 3;

/// How long it's true which manuals there are. A terminal stays open for days, and
/// programs are installed meanwhile.
const LOOK_AGAIN: Duration = Duration::from_secs(300);

pub struct Help {
    /// The file with the tldr pages.
    file: Option<PathBuf>,
    man: PathBuf,
    /// Read when first needed. None in it if they can't be.
    pages: RefCell<Option<Option<Arc<Pages>>>>,
    /// All of them, once somebody has searched. They stay: they take 4 MB, and
    /// reading them each time would leave more than that behind.
    all: RefCell<Option<Arc<All>>>,
    /// What there are manuals for, and when somebody last looked.
    there: RefCell<Option<(Instant, Arc<Manuals>)>>,
    /// Those that were read.
    manuals: RefCell<HashMap<String, Option<Rc<Manual>>>>,
}

/// Something, and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    pub what: String,
    pub about: String,
}

/// Where the examples were installed: beside the program, or in one of the system's
/// folders for data.
pub fn examples_file() -> Option<PathBuf> {
    const NAME: &str = "gimbal-terminal/examples.txt";
    let beside = std::env::current_exe()
        .ok()
        .and_then(|program| Some(program.parent()?.parent()?.join("share").join(NAME)));
    let elsewhere = glib::system_data_dirs();
    let elsewhere = elsewhere.into_iter().map(|folder| folder.join(NAME));
    beside
        .into_iter()
        .chain(elsewhere)
        .find(|file| file.exists())
}

impl Help {
    pub fn new(file: Option<PathBuf>, man: PathBuf) -> Self {
        Self {
            file,
            man,
            pages: RefCell::default(),
            all: RefCell::default(),
            there: RefCell::default(),
            manuals: RefCell::default(),
        }
    }

    /// The tldr pages.
    pub async fn pages(&self) -> Option<Arc<Pages>> {
        if let Some(pages) = self.pages.borrow().as_ref() {
            return pages.clone();
        }
        let file = self.file.clone();
        let read = gio::spawn_blocking(move || Pages::open(&file?).ok()).await;
        let pages = read.ok().flatten().map(Arc::new);
        crate::log!(
            "help",
            "{} pages of examples",
            pages.as_ref().map_or(0, |pages| pages.len())
        );
        self.pages.borrow_mut().get_or_insert(pages).clone()
    }

    /// All of them, to search through.
    pub async fn all_pages(&self) -> Arc<All> {
        if let Some(all) = self.all.borrow().as_ref() {
            return all.clone();
        }
        let pages = self.pages().await;
        let read = gio::spawn_blocking(move || Some(pages?.all().unwrap_or_default()));
        let all = Arc::new(read.await.ok().flatten().unwrap_or_default());
        self.all.borrow_mut().get_or_insert(all).clone()
    }

    /// What there are manuals for.
    async fn there(&self) -> Arc<Manuals> {
        if let Some((looked, there)) = self.there.borrow().as_ref()
            && looked.elapsed() < LOOK_AGAIN
        {
            return there.clone();
        }
        let man = self.man.clone();
        let found = gio::spawn_blocking(move || {
            let bash = gterm_engine::shell::program(std::env::var_os("SHELL"));
            Manuals::find(&bash, &man)
        });
        let found = Arc::new(found.await.unwrap_or_default());
        let old = self
            .there
            .borrow_mut()
            .replace((Instant::now(), found.clone()));
        if old.is_some_and(|(_, old)| old != found) {
            // Some of those that were read may be of another version now.
            self.manuals.borrow_mut().clear();
        }
        found
    }

    /// As if the last look was long ago.
    #[cfg(test)]
    fn forget_when(&self) {
        if let Some((looked, _)) = self.there.borrow_mut().as_mut() {
            *looked = looked.checked_sub(LOOK_AGAIN).unwrap_or(*looked);
        }
    }

    /// The manual with this name, if there is one.
    pub async fn manual(&self, name: &str) -> Option<Rc<Manual>> {
        let there = self.there().await;
        if !there.has(name) {
            return None;
        }
        if let Some(manual) = self.manuals.borrow().get(name) {
            return manual.clone();
        }
        let asked = name.to_string();
        let read = gio::spawn_blocking(move || Some(Manual::read(&there.read(&asked)?)));
        let manual = read.await.ok().flatten().map(Rc::new);
        let mut manuals = self.manuals.borrow_mut();
        manuals.insert(name.to_string(), manual.clone());
        manual
    }

    /// The names under which a command can be found, the closest first: for
    /// `git commit -m` that is `git-commit`, and then `git`. `words` has the command
    /// first.
    async fn names(&self, words: &[String]) -> Vec<String> {
        let Some(command) = words.first().and_then(|word| program(word)) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        let pages = self.pages().await;
        let tried = words[1..]
            .iter()
            .filter(|word| !word.is_empty() && !word.starts_with('-'))
            .take(TRIED);
        for word in tried {
            let name = joined(command, word);
            let has_page = pages.as_ref().is_some_and(|pages| pages.has(&name));
            if has_page || self.there().await.has(&name) {
                names.push(name);
                break;
            }
        }
        names.push(command.to_string());
        names
    }

    /// What the last of these words does, if it is an option, or else the command.
    /// The last one is still being written.
    pub async fn explain(&self, words: &[String]) -> Option<Explained> {
        let (last, before) = words.split_last()?;
        // A name isn't one before it's finished.
        let known = if before.is_empty() { words } else { before };
        let names = self.names(known).await;
        if !before.is_empty() && last.starts_with('-') && last.len() > 1 {
            for name in &names {
                if let Some(manual) = self.manual(name).await
                    && let Some(option) = manual.option(last)
                {
                    return Some(Explained {
                        what: option.names.join(", "),
                        about: option.about.clone(),
                    });
                }
            }
        }
        let name = names.first()?;
        let about = self.about(name).await?;
        Some(Explained {
            what: String::new(),
            about,
        })
    }

    /// What a command is called, for others to see: `git commit`. Only words that are
    /// known to be names: the rest of them can be anything.
    pub async fn short_name(&self, words: &[String]) -> Option<String> {
        let first = words.first()?;
        let own = first.rsplit('/').next().filter(|own| is_name(own))?;
        let Some(command) = program(first) else {
            return Some(own.to_string());
        };
        let names = self.names(words).await;
        let closest = names.first()?;
        let sub = words[1..]
            .iter()
            .find(|word| joined(command, word) == *closest);
        Some(sub.map_or(own.to_string(), |sub| format!("{own} {sub}")))
    }

    /// Whether bash has this one built in.
    pub async fn is_builtin(&self, name: &str) -> bool {
        self.there().await.is_builtin(name)
    }

    /// One line about a command.
    pub async fn about(&self, name: &str) -> Option<String> {
        let pages = self.pages().await;
        let page = pages.and_then(|pages| pages.page(name));
        if let Some(page) = page.filter(|page| !page.about.is_empty()) {
            return Some(page.about);
        }
        let manual = self.manual(name).await?;
        (!manual.about.is_empty()).then(|| manual.about.clone())
    }

    /// For what can come next in this command: what each word would do.
    pub async fn about_words(&self, words: &[String]) -> Option<AboutWords> {
        let (_, before) = words.split_last()?;
        let names = self.names(before).await;
        let mut manuals = Vec::new();
        for name in &names {
            manuals.extend(self.manual(name).await);
        }
        Some(AboutWords {
            command: names.first().cloned(),
            pages: self.pages().await,
            manuals,
        })
    }

    /// The closest name for these words that has examples, or a manual.
    pub async fn name_for(&self, words: &[String]) -> Option<String> {
        for name in self.names(words).await {
            let has_page = self.pages().await.is_some_and(|pages| pages.has(&name));
            if has_page || self.there().await.has(&name) {
                return Some(name);
            }
        }
        None
    }
}

/// The name of the program, without its folder. Not for something that is no name,
/// such as `./run` in the person's own folder, whose namesake may be another thing.
fn program(word: &str) -> Option<&str> {
    let name = match word.rsplit_once('/') {
        Some((folder, name)) if folder.starts_with('/') => name,
        Some(_) => return None,
        None => word,
    };
    (!name.is_empty()).then_some(name)
}

/// `git-commit`. The manuals of `nix build` and the like have a 3 in their name.
fn joined(command: &str, word: &str) -> String {
    match command {
        "nix" => format!("nix3-{word}"),
        _ => format!("{command}-{word}"),
    }
}

/// See [`Help::about_words`].
pub struct AboutWords {
    /// None if the command itself is still to come.
    command: Option<String>,
    pages: Option<Arc<Pages>>,
    manuals: Vec<Rc<Manual>>,
}

impl AboutWords {
    pub fn word(&self, word: &str) -> Option<String> {
        let name = word.trim_end_matches('=');
        let from_manual = || {
            let mut entries = self.manuals.iter().filter_map(|manual| manual.entry(name));
            entries.next().map(|entry| entry.about.clone())
        };
        if name.starts_with('-') {
            return from_manual();
        }
        let command = self.command.as_ref();
        let page_name = command.map_or(name.to_string(), |command| joined(command, name));
        let page = self
            .pages
            .as_ref()
            .and_then(|pages| pages.page(&page_name))
            .filter(|page| !page.about.is_empty());
        page.map(|page| page.about).or_else(from_manual)
    }
}

/// What stands in for `man` and the pages in tests.
#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::terminal::tests::wait;
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const PAGES: &str = "\
=tar
# tar

> Archiving utility.

- E[x]tract an archive:

`tar xf {{path/to/a.tar}} {{[-C|--directory]}} {{folder}}`

- List what is in it:

`tar tf {{path/to/a.tar}}`
=git
# git

> Version control.
=git-commit
# git commit

> Commit files to the repository.

- Commit with a message:

`git commit {{[-m|--message]}} \"{{message}}\"`
";

    const MAN: &str = r#"#!/usr/bin/env bash
case "${@: -1}" in
  -w) echo "${0%/*}/manuals" ;;
  tar) printf 'TAR(1)\n\nNAME\n     tar - an archiving utility\n\nOPTIONS\n     -x, --extract\n            Extract files from an archive.\n\n     -f, --file=ARCHIVE\n            Use this archive.\n' ;;
  git-commit) printf 'NAME\n     git-commit - Record changes\n\nOPTIONS\n     -m <msg>, --message=<msg>\n         Use <msg> as the message.\n\n     --amend\n         Replace the last commit.\n' ;;
  ctl) printf 'NAME\n     ctl - Control things\n\nCOMMANDS\n     start UNIT\n         Start it.\n\n     stop UNIT\n         Stop it.\n' ;;
  *) exit 16 ;;
esac
"#;

    /// Help from a folder of the test's own.
    pub fn help_in(folder: &Path) -> Help {
        let (pages, man) = (folder.join("examples.txt"), folder.join("man.sh"));
        std::fs::write(&pages, PAGES).expect("pages");
        std::fs::write(&man, MAN).expect("a script");
        let there = folder.join("manuals/man1");
        std::fs::create_dir_all(&there).expect("a folder");
        for name in ["tar", "git-commit", "ctl"] {
            std::fs::write(there.join(format!("{name}.1.gz")), "").expect("a manual");
        }
        let all = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&man, all).expect("a script");
        Help::new(Some(pages), man)
    }

    fn with_help(test: impl AsyncFnOnce(Help) + 'static) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!(
            "gimbal-terminal-help-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&folder).expect("a folder");
        let done = Rc::new(Cell::new(false));
        let (is_done, help) = (done.clone(), help_in(&folder));
        glib::spawn_future_local(async move {
            test(help).await;
            is_done.set(true);
        });
        wait("the test", || done.get());
        let _ = std::fs::remove_dir_all(&folder);
    }

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(String::from).collect()
    }

    #[gtk::test]
    fn a_command_and_its_options_are_explained() {
        with_help(async |help: Help| {
            let mut found = Vec::new();
            for text in [
                "tar",
                "ta",
                "tar ",
                "tar -x",
                "tar -xf",
                "tar --fi",
                "tar x -",
                "tar -q",
                "git com",
                "git commit",
                "git commit ",
                "git commit --am",
                "git -C x commit -m",
                "/usr/bin/tar",
                "./tar",
                "cd",
                "cd -P",
                "ctl start x",
                "nothing -x",
                "",
            ] {
                let it = help.explain(&words(text)).await;
                found.push((text, it.map(|it| (it.what, it.about))));
            }
            let expected = [
                ("tar", "", "Archiving utility"),
                ("ta", "-", ""),
                ("tar ", "", "Archiving utility"),
                ("tar -x", "-x, --extract", "Extract files from an archive"),
                ("tar -xf", "-f, --file", "Use this archive"),
                ("tar --fi", "-f, --file", "Use this archive"),
                ("tar x -", "", "Archiving utility"),
                ("tar -q", "", "Archiving utility"),
                ("git com", "", "Version control"),
                ("git commit", "", "Version control"),
                ("git commit ", "", "Commit files to the repository"),
                ("git commit --am", "--amend", "Replace the last commit"),
                (
                    "git -C x commit -m",
                    "-m, --message",
                    "Use <msg> as the message",
                ),
                ("/usr/bin/tar", "", "Archiving utility"),
                ("./tar", "-", ""),
                ("cd", "", "Change the shell working directory"),
                (
                    "cd -P",
                    "-P",
                    "use the physical directory structure without following symbolic links: resolve symbolic links in DIR before processing instances of `..'",
                ),
                ("ctl start x", "", "Control things"),
                ("nothing -x", "-", ""),
                ("", "-", ""),
            ];
            for ((text, found), (_, what, about)) in found.into_iter().zip(expected) {
                let expected = (what != "-").then(|| (what.to_string(), about.to_string()));
                assert_eq!(found, expected, "{text:?}");
            }
        });
    }

    #[gtk::test]
    fn what_can_come_next_is_explained_too() {
        with_help(async |help: Help| {
            let git = help.about_words(&words("git ")).await.expect("about it");
            assert_eq!(
                git.word("commit").as_deref(),
                Some("Commit files to the repository")
            );
            assert_eq!(git.word("push"), None);
            let commit = help
                .about_words(&words("git commit --"))
                .await
                .expect("about it");
            assert_eq!(
                commit.word("--message=").as_deref(),
                Some("Use <msg> as the message")
            );
            let first = help.about_words(&words("ta")).await.expect("about it");
            assert_eq!(first.word("tar").as_deref(), Some("Archiving utility"));
            assert_eq!(first.word("table"), None);
            let ctl = help.about_words(&words("ctl st")).await.expect("about it");
            assert_eq!(ctl.word("stop").as_deref(), Some("Stop it"));
            assert_eq!(
                help.name_for(&words("git commit -m")).await.as_deref(),
                Some("git-commit")
            );
            assert_eq!(
                help.name_for(&words("git push")).await.as_deref(),
                Some("git")
            );
            assert_eq!(help.name_for(&words("ctl")).await.as_deref(), Some("ctl"));
            assert_eq!(help.name_for(&words("nothing")).await, None);
        });
    }

    #[gtk::test]
    fn a_command_is_named_without_what_it_was_given() {
        with_help(async |help: Help| {
            for (text, expected) in [
                ("git commit -m secret", Some("git commit")),
                ("git push origin secret", Some("git")),
                ("/usr/bin/tar xf secret", Some("tar")),
                ("./build.sh secret", Some("build.sh")),
                ("unknown secret", Some("unknown")),
                ("$x", None),
                ("", None),
            ] {
                let name = help.short_name(&words(text)).await;
                assert_eq!(name.as_deref(), expected, "{text}");
            }
        });
    }

    #[gtk::test]
    fn a_program_that_is_installed_later_is_found_too() {
        with_help(async |help: Help| {
            let new = async || help.name_for(&words("new")).await;
            assert_eq!(new().await, None);
            let folder = help.man.with_file_name("manuals/man1");
            std::fs::write(folder.join("new.1"), "").expect("a manual");
            assert_eq!(new().await, None, "it isn't looked up with every key");
            help.forget_when();
            assert_eq!(new().await.as_deref(), Some("new"));
        });
    }
}
