// SPDX-License-Identifier: GPL-3.0-or-later
//! Examples of how commands are used: the tldr pages, which come with the app.
//!
//! They are one file (`flake.nix` makes it): before each page a line with `=` and
//! its name, then the page as the project has it. The file is read when help is
//! first asked for. After that only where each page starts is kept, and one page is
//! read again when it's needed. To search through all of them there is [`All`].
//!
//! The pages are by the tldr-pages team and contributors, CC BY 4.0.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub struct Pages {
    file: File,
    /// Where each page is, and how long it is.
    places: HashMap<String, (u64, usize)>,
}

/// How one command is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// As in a manual's name: `git-commit`.
    pub name: String,
    /// As a person writes it: `git commit`.
    pub title: String,
    pub about: String,
    pub examples: Vec<Example>,
    /// The pages it sends its readers to: it can be another name for a command, or
    /// one that several commands have.
    pub see: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Example {
    pub about: String,
    /// With `{{…}}` around what is to be filled in.
    pub command: String,
}

impl Pages {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let text = whole(&file)?;
        let mut places = HashMap::new();
        for (name, page, at) in split(&text) {
            // The ones for Linux come last, and count.
            places.insert(name.to_string(), (at as u64, page.len()));
        }
        Ok(Self { file, places })
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    pub fn has(&self, name: &str) -> bool {
        self.places.contains_key(name)
    }

    /// The page with this name. If it has no examples of its own, it gets those of
    /// the pages it sends its readers to.
    pub fn page(&self, name: &str) -> Option<Page> {
        let mut page = self.read(name)?;
        if page.examples.is_empty() {
            let others: Vec<Page> = page.see.iter().filter_map(|it| self.read(it)).collect();
            if let Some(first) = others.first()
                && page.about.ends_with(SEVERAL)
            {
                page.about.clone_from(&first.about);
            }
            page.examples = others.into_iter().flat_map(|it| it.examples).collect();
        }
        Some(page)
    }

    fn read(&self, name: &str) -> Option<Page> {
        let (at, len) = *self.places.get(name)?;
        let mut bytes = vec![0; len];
        self.file.read_exact_at(&mut bytes, at).ok()?;
        Some(Page::read(name, &String::from_utf8_lossy(&bytes)))
    }

    /// Every page, to search through.
    pub fn all(&self) -> io::Result<All> {
        let text = whole(&self.file)?;
        let pages = split(&text).filter(|(name, _, at)| {
            let place = self.places.get(*name);
            place.is_some_and(|(counts, _)| *counts == *at as u64)
        });
        Ok(All::new(
            pages.map(|(name, page, _)| Page::read(name, page)),
        ))
    }
}

/// Many pages in one text. A string for each part of each example would take three
/// times as much memory.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct All {
    text: String,
    pages: Vec<Places>,
    /// What each example does, and its command.
    examples: Vec<[Span; 2]>,
}

/// Where something is in the text.
type Span = (u32, u32);

#[derive(Debug, PartialEq, Eq)]
struct Places {
    name: Span,
    title: Span,
    about: Span,
    /// The first of its examples, and the one after its last.
    examples: Span,
}

/// One page of [`All`].
#[derive(Clone, Copy)]
pub struct OnePage<'a> {
    all: &'a All,
    places: &'a Places,
}

impl All {
    pub fn new(pages: impl IntoIterator<Item = Page>) -> Self {
        let mut all = Self::default();
        for page in pages {
            let name = all.add(&page.name);
            let title = all.add(&page.title);
            let about = all.add(&page.about);
            let first = all.examples.len() as u32;
            for example in &page.examples {
                let example = [all.add(&example.about), all.add(&example.command)];
                all.examples.push(example);
            }
            all.pages.push(Places {
                name,
                title,
                about,
                examples: (first, all.examples.len() as u32),
            });
        }
        all.text.shrink_to_fit();
        all.pages.shrink_to_fit();
        all.examples.shrink_to_fit();
        all
    }

    fn add(&mut self, text: &str) -> Span {
        let start = self.text.len() as u32;
        self.text.push_str(text);
        (start, self.text.len() as u32)
    }

    fn at(&self, (start, end): Span) -> &str {
        &self.text[start as usize..end as usize]
    }

    pub fn page(&self, at: usize) -> Option<OnePage<'_>> {
        let places = self.pages.get(at)?;
        Some(OnePage { all: self, places })
    }

    pub fn pages(&self) -> impl Iterator<Item = OnePage<'_>> {
        self.pages
            .iter()
            .map(|places| OnePage { all: self, places })
    }
}

impl<'a> OnePage<'a> {
    pub fn name(&self) -> &'a str {
        self.all.at(self.places.name)
    }

    pub fn about(&self) -> &'a str {
        self.all.at(self.places.about)
    }

    /// The program that has to be there for it: `git`.
    pub fn program(&self) -> &'a str {
        let title = self.all.at(self.places.title);
        title.split(' ').next().unwrap_or(title)
    }

    /// What each example does, and its command.
    pub fn examples(&self) -> impl Iterator<Item = (&'a str, &'a str)> + use<'a> {
        let all = self.all;
        let (first, end) = self.places.examples;
        let places = &all.examples[first as usize..end as usize];
        places
            .iter()
            .map(|[about, command]| (all.at(*about), all.at(*command)))
    }

    pub fn example(&self, number: usize) -> Option<(&'a str, &'a str)> {
        self.examples().nth(number)
    }
}

fn whole(file: &File) -> io::Result<String> {
    let len = file.metadata()?.len() as usize;
    let mut bytes = vec![0; len];
    file.read_exact_at(&mut bytes, 0)?;
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Each page's name and text, and where the text starts.
fn split(text: &str) -> impl Iterator<Item = (&str, &str, usize)> {
    let mut rest = text.strip_prefix('=').map_or("", |_| text);
    let mut at = text.len() - rest.len();
    std::iter::from_fn(move || {
        let (name, _) = rest.strip_prefix('=')?.split_once('\n')?;
        let start = name.len() + 2;
        let end = rest[start..]
            .find("\n=")
            .map_or(rest.len(), |end| start + end + 1);
        let found = (name, &rest[start..end], at + start);
        at += end;
        rest = &rest[end..];
        Some(found)
    })
}

impl Page {
    fn read(name: &str, text: &str) -> Self {
        let mut page = Self {
            name: name.to_string(),
            title: name.to_string(),
            about: String::new(),
            examples: Vec::new(),
            see: Vec::new(),
        };
        let mut about = String::new();
        for line in text.lines() {
            if let Some(title) = line.strip_prefix("# ") {
                page.title = title.trim().to_string();
            } else if let Some(more) = line.strip_prefix("> ") {
                // The first line says what it is. The others are links and such.
                if page.about.is_empty() {
                    page.about = more.trim_end_matches('.').replace('`', "");
                }
            } else if let Some(use_for) = line.strip_prefix("- ") {
                about = without_marks(use_for.trim_end_matches(':'));
            } else if let Some(command) = line
                .strip_prefix('`')
                .and_then(|line| line.strip_suffix('`'))
            {
                let about = std::mem::take(&mut about);
                match other_page(command).filter(|_| name != "tldr") {
                    Some(other) => page.see.push(other),
                    None => page.examples.push(Example {
                        about,
                        command: command.to_string(),
                    }),
                }
            }
        }
        page
    }
}

/// How a page starts that is only there to tell apart several with its name.
const SEVERAL: &str = "can refer to multiple commands with the same name";

/// `tldr git add` stands on a page to send its readers to another one. Nobody could
/// run that here.
fn other_page(command: &str) -> Option<String> {
    let mut words = command.strip_prefix("tldr ")?.split(' ');
    let mut name = Vec::new();
    while let Some(word) = words.next() {
        if word.starts_with("{{") {
            // `{{[-p|--platform]}} common`: what comes behind belongs to it.
            words.next();
        } else {
            name.push(word);
        }
    }
    Some(name.join("-"))
}

/// `E[x]tract` is how the pages show where an option's letter comes from.
fn without_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        out.push_str(before);
        let Some(close) = after.find(']') else {
            rest = after;
            break;
        };
        let inside = &after[1..close];
        let is_letter = |it: Option<char>| it.is_some_and(char::is_alphabetic);
        let in_a_word =
            is_letter(before.chars().last()) || is_letter(after[close + 1..].chars().next());
        if in_a_word && !inside.is_empty() && inside.chars().all(char::is_alphabetic) {
            out.push_str(inside);
        } else {
            out.push_str(&after[..=close]);
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    let out = out.replace('`', "");
    let mut letters = out.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
=tar
# tar

> Archiving utility.
> Often combined with a compression method, such as `gzip`.
> More information: <https://www.gnu.org/software/tar>.

- [c]reate an archive and write it to a [f]ile:

`tar cf {{path/to/target.tar}} {{path/to/file}}`

- E[x]tract a (compressed) archive [f]ile [v]erbosely:

`tar xvf {{path/to/source.tar}}`
=ls
# ls for others

> The other `ls`.
=ls
# ls

> List directory contents.

- List all [y/n] files `now` [a:

`ls {{[-a|--all]}}`
";

    fn file(text: &str) -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "gimbal-terminal-pages-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&path, text).expect("a file");
        path
    }

    #[test]
    fn a_page_has_a_line_about_the_command_and_examples() {
        let path = file(TEXT);
        let pages = Pages::open(&path).expect("pages");
        assert_eq!(pages.len(), 2);
        assert!(pages.has("tar") && !pages.has("ta"));
        let tar = pages.page("tar").expect("a page");
        let commit = Page::read("git-commit", "# git commit\n\n> Commit.\n");
        assert_eq!(commit.title, "git commit");
        assert_eq!(
            (tar.name.as_str(), tar.about.as_str()),
            ("tar", "Archiving utility")
        );
        let examples: Vec<(&str, &str)> = tar
            .examples
            .iter()
            .map(|it| (it.about.as_str(), it.command.as_str()))
            .collect();
        assert_eq!(
            examples,
            [
                (
                    "Create an archive and write it to a file",
                    "tar cf {{path/to/target.tar}} {{path/to/file}}"
                ),
                (
                    "Extract a (compressed) archive file verbosely",
                    "tar xvf {{path/to/source.tar}}"
                )
            ]
        );
        // The later one counts.
        let ls = pages.page("ls").expect("a page");
        assert_eq!(ls.about, "List directory contents");
        assert_eq!(ls.examples[0].about, "List all [y/n] files now [a");
        let all = pages.all().expect("all");
        let tar_example = tar.examples[1].clone();
        assert_eq!(all, All::new([tar, ls]));
        let first = all.page(0).expect("tar");
        assert_eq!((first.name(), first.about()), ("tar", "Archiving utility"));
        assert_eq!((first.program(), first.examples().count()), ("tar", 2));
        assert_eq!(
            first.example(1),
            Some((&*tar_example.about, &*tar_example.command))
        );
        assert!(first.example(2).is_none() && all.page(2).is_none());
        assert_eq!(all.page(1).map(|ls| ls.examples().count()), Some(1));
        let commit = All::new([commit]);
        assert_eq!(commit.page(0).map(|page| page.program()), Some("git"));
        assert!(pages.page("none").is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_page_that_sends_its_readers_on_has_the_examples_from_there() {
        let to = |name: &str| format!("- View documentation for it:\n\n`tldr {name}`\n");
        let more = [
            TEXT.to_string(),
            "=gtar\n# gtar\n\n> This command is an alias of GNU `tar`.\n\n".to_string(),
            to("{{[-p|--platform]}} common tar"),
            "=both\n# both\n\n> `both` can refer to multiple commands with the same name.\n\n"
                .to_string(),
            to("ls") + &to("tar") + &to("gone"),
            "=own\n# own\n\n> Its own.\n\n- Use it:\n\n`own`\n".to_string(),
            to("tar"),
            "=gone-too\n# gone too\n\n> It has moved.\n\n".to_string(),
            to("gone"),
        ];
        let path = file(&more.concat());
        let pages = Pages::open(&path).expect("pages");
        let page = |name: &str| pages.page(name).expect("a page");
        let (tar, ls) = (page("tar"), page("ls"));
        assert_eq!(page("gtar").about, "This command is an alias of GNU tar");
        assert_eq!(page("gtar").examples, tar.examples);
        assert_eq!(page("both").about, ls.about);
        let both = [ls.examples, tar.examples].concat();
        assert_eq!(page("both").examples, both);
        assert_eq!(page("own").examples.len(), 1);
        assert_eq!(page("gone-too").examples, []);
        // When all are searched, each example is there once.
        let all = pages.all().expect("all");
        let count = all.pages().map(|page| page.examples().count());
        assert_eq!(count.sum::<usize>(), 4);
        assert_eq!(other_page("tldr git add").as_deref(), Some("git-add"));
        assert_eq!(other_page("tldrs"), None);
        let itself = Page::read("tldr", "# tldr\n\n- Show a page:\n\n`tldr {{tar}}`\n");
        assert_eq!(itself.examples.len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_file_that_is_something_else_has_no_pages() {
        for text in ["", "hello\n=tar\n", "="] {
            let path = file(text);
            assert!(Pages::open(&path).expect("a file").is_empty(), "{text:?}");
            let _ = std::fs::remove_file(path);
        }
        assert!(Pages::open(Path::new("/no/such/file")).is_err());
    }
}
