// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding what can be opened in a line of output: web addresses, and the names of
//! files as compilers, git, Python and `ls` print them.
//!
//! Nearly any word can be the name of a file. So this only says what it could be, the
//! likeliest first, and whether there is such a file is looked up by whoever asks.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// Something at a place in a line that may be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Where it is in the line, in bytes.
    pub at: Range<usize>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// A web or mail address, whole.
    Address(String),
    File(File),
}

/// A file, as it was written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// From one on, as people count.
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// The kinds of address that are opened. Any other could start anything.
const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// The web address at this place of a line. It can have brackets in it, but a full stop
/// or a bracket at its end belongs to the sentence around it.
pub fn address(line: &str, at: usize) -> Option<Found> {
    let lower = line.to_ascii_lowercase();
    let starts = SCHEMES.iter().flat_map(|scheme| {
        let found = lower.match_indices(scheme);
        found.map(|(start, _)| (start, scheme.len()))
    });
    starts
        .filter(|(start, _)| {
            let before = line[..*start].chars().last();
            before.is_none_or(|it| !it.is_alphanumeric())
        })
        .find_map(|(start, scheme)| {
            let rest = &line[start..];
            let is_part = |letter: char| {
                !letter.is_whitespace() && !letter.is_control() && !"<>\"`{}|\\^".contains(letter)
            };
            let end = rest.find(|letter| !is_part(letter)).unwrap_or(rest.len());
            let text = without_end(&rest[..end]);
            (text.len() > scheme && (start..start + text.len()).contains(&at)).then(|| Found {
                at: start..start + text.len(),
                what: What::Address(text.to_string()),
            })
        })
}

/// A text without what the sentence around it has put behind it.
fn without_end(mut text: &str) -> &str {
    loop {
        let Some(last) = text.chars().last() else {
            return text;
        };
        let opens = match last {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '…' => None,
            _ => return text,
        };
        // `(see https://en.wikipedia.org/wiki/Foo_(bar))`
        if let Some(open) = opens {
            let count = |letter| text.chars().filter(|it| *it == letter).count();
            if count(open) >= count(last) {
                return text;
            }
        }
        text = &text[..text.len() - last.len_utf8()];
    }
}

/// The files that this place of a line could name.
pub fn files(line: &str, at: usize) -> Vec<Found> {
    let mut all: Vec<Found> = Vec::new();
    let mut add = |at: &Range<usize>, file: &File, path: &str| {
        let found = Found {
            at: at.clone(),
            what: What::File(File {
                path: path.to_string(),
                ..file.clone()
            }),
        };
        if is_plausible(path) && !all.contains(&found) {
            all.push(found);
        }
    };
    if let Some((range, path)) = renamed(line, at) {
        add(&range, &File::default(), &path);
    }
    for range in names(line, at) {
        for (range, file) in with_numbers(line, &range) {
            if !range.contains(&at) {
                continue;
            }
            // Node prints its files as addresses.
            let decoded = file.path.strip_prefix("file://").and_then(decoded);
            let path = decoded.as_deref().unwrap_or(&file.path);
            add(&range, &file, path);
            // `a/src/x.rs` and `b/src/x.rs` in what `git diff` prints
            if let Some(("a" | "b", short)) = path.split_once('/') {
                add(&range, &file, short);
            }
        }
    }
    all
}

/// Not only dots, dashes and the like.
fn is_plausible(path: &str) -> bool {
    path == "/" || path == "~" || path.starts_with("..") || path.contains(char::is_alphanumeric)
}

/// `src/{old => new}/x.rs`, as git writes a file that has moved. It's the new one.
fn renamed(line: &str, at: usize) -> Option<(Range<usize>, String)> {
    let open = line.find('{')?;
    let close = open + line[open..].find('}')?;
    let (_, new) = line[open + 1..close].split_once(" => ")?;
    let start = line[..open]
        .rfind(char::is_whitespace)
        .map_or(0, |blank| blank + 1);
    let rest = &line[close + 1..];
    let end = close + 1 + rest.find(char::is_whitespace).unwrap_or(rest.len());
    let path = format!("{}{new}{}", &line[start..open], &line[close + 1..end]);
    (start..end)
        .contains(&at)
        .then(|| (start..end, path.replace("//", "/")))
}

/// The parts of a line around a place that could be a name, the longest first.
fn names(line: &str, at: usize) -> Vec<Range<usize>> {
    let mut all = Vec::new();
    let mut add = |range: Range<usize>| {
        if range.contains(&at) && !all.contains(&range) {
            all.push(range);
        }
    };
    // Between these a name can have blanks in it.
    for (open, close) in [
        ('\'', '\''),
        ('"', '"'),
        ('`', '`'),
        ('‘', '’'),
        ('“', '”'),
        ('(', ')'),
    ] {
        let start = line[..at].rfind(open).map(|start| start + open.len_utf8());
        if let Some(start) = start
            && let Some(len) = line[start..].find(close)
        {
            add(start..start + len);
        }
    }
    // Git and `tree` leave the quotes out, so there it's all up to the next thing that
    // can't be part of one.
    let is_drawn = |letter| ('─'..='╿').contains(&letter);
    let after_drawn = line[..at].rfind(is_drawn).map(|at| at + '─'.len_utf8());
    let after = |end: &str| line[..at].rfind(end).map(|start| start + end.len());
    let start = ["\t", "  ", ": ", "> ", "| ", "+++ ", "--- "]
        .into_iter()
        .filter_map(after);
    let start = start.chain(after_drawn).max().unwrap_or(0);
    let end = ["\t", "  ", ": ", " | ", " -> ", " => "].into_iter();
    let end = end.filter_map(|end| line[at..].find(end)).min();
    let piece = &line[start..end.map_or(line.len(), |end| at + end)];
    let start = start + (piece.len() - piece.trim_start().len());
    let piece = start..start + piece.trim().len();
    let text = &line[piece.clone()];
    if text.contains(' ') && !text.contains("  ") {
        add(piece.clone());
        // `grep` puts what it found right behind the name.
        if let Some(colon) = line[piece.clone()].find(':') {
            add(piece.start..piece.start + colon);
        }
    }
    let blank: &dyn Fn(char) -> bool =
        &|letter| letter.is_whitespace() || is_drawn(letter) || "'\"`‘’“”".contains(letter);
    let more: &dyn Fn(char) -> bool = &|letter| blank(letter) || "<>|()[]{},;=".contains(letter);
    let colon: &dyn Fn(char) -> bool = &|letter| more(letter) || letter == ':';
    for ends in [blank, more, colon] {
        let start = line[..at]
            .char_indices()
            .rev()
            .find(|(_, letter)| ends(*letter))
            .map_or(0, |(start, letter)| start + letter.len_utf8());
        let end = line[at..].find(ends).map_or(line.len(), |end| at + end);
        if start < end {
            let whole = &line[start..end];
            // `ls -F` marks what can be run, and what is a link.
            let bare = without_end(whole).trim_end_matches(['*', '@']);
            add(start..start + bare.len());
            add(start..end);
        }
    }
    all
}

/// A name, with the line that comes behind it as compilers write it, and without.
fn with_numbers(line: &str, range: &Range<usize>) -> Vec<(Range<usize>, File)> {
    let text = &line[range.clone()];
    let rest = &line[range.end..];
    let mut all = Vec::new();
    let mut add = |end: usize, path: &str, line: Option<u32>, column: Option<u32>| {
        if !path.is_empty() {
            let path = path.to_string();
            all.push((range.start..end, File { path, line, column }));
        }
    };
    let number = |text: &str| -> Option<(u32, usize)> {
        let end = text
            .find(|letter: char| !letter.is_ascii_digit())
            .unwrap_or(text.len());
        Some((text[..end].parse().ok().filter(|it| *it > 0)?, end))
    };
    // `x.rs:12:5`, and `x.rs:12-14`, also with more behind it
    for (colon, _) in text.match_indices(':') {
        let after = &text[colon + 1..];
        let Some((first, len)) = number(after) else {
            continue;
        };
        let second = after[len..].strip_prefix(':').and_then(number);
        let end = range.start + colon + 1 + len + second.map_or(0, |(_, len)| 1 + len);
        add(end, &text[..colon], Some(first), second.map(|it| it.0));
        break;
    }
    // `x.ts(12,3)`
    if let Some((path, inside)) = text
        .split_once('(')
        .or_else(|| rest.strip_prefix('(').map(|inside| (text, inside)))
        && let Some((first, len)) = number(inside)
    {
        let second = inside[len..].strip_prefix(',').and_then(number);
        let len = len + second.map_or(0, |(_, len)| 1 + len);
        if inside[len..].starts_with(')') {
            let end = range.start + path.len() + 1 + len + 1;
            add(end, path, Some(first), second.map(|it| it.0));
        }
    }
    // `File "x.py", line 12`, `x.sh: line 12: `, and `x.php on line 12`
    let behind = rest.trim_start_matches(['"', '\'', ',', ':', ' ']);
    let behind = behind.strip_prefix("on ").unwrap_or(behind);
    if let Some((first, _)) = behind.strip_prefix("line ").and_then(number) {
        add(range.end, text, Some(first), None);
    }
    add(range.end, text, None, None);
    all
}

/// Where a file can be that was printed by something that ran in `folder`: there, or,
/// if it's more than a bare name, in one of the folders above. Compilers print names
/// from the top of a project, wherever they were started.
pub fn places(path: &str, folder: &Path, home: &Path) -> Vec<PathBuf> {
    if let Some(rest) = path.strip_prefix('~') {
        return match rest.strip_prefix('/') {
            Some(rest) => vec![home.join(rest)],
            None if rest.is_empty() => vec![home.to_path_buf()],
            None => vec![folder.join(path)],
        };
    }
    if path.starts_with('/') {
        return vec![PathBuf::from(path)];
    }
    let mut all = vec![plain(&folder.join(path))];
    if path.contains('/') && !path.starts_with('.') {
        let above = folder.ancestors().skip(1);
        // Home is the top of no project.
        let above = above.take_while(|it| *it != home && it.parent().is_some());
        all.extend(above.take(8).map(|it| it.join(path)));
    }
    all
}

/// Without the `.` and `..` in it.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// What a link leads to that a program made. A file has to be on this computer, which
/// has this name.
pub fn made(address: &str, computer: &str) -> Option<What> {
    let lower = address.to_ascii_lowercase();
    if SCHEMES.iter().any(|scheme| lower.starts_with(scheme)) {
        let is_plain = !address.contains(|it: char| it.is_whitespace() || it.is_control());
        return is_plain.then(|| What::Address(address.to_string()));
    }
    let rest = address.get("file://".len()..)?;
    if !lower.starts_with("file://") {
        return None;
    }
    let (host, path) = rest.split_at(rest.find('/')?);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost") || host == computer) {
        return None;
    }
    // `file:///x/y.rs#12`
    let (path, line) = match path.split_once('#') {
        Some((path, line)) => (path, line.trim_start_matches(['L', 'l']).parse().ok()),
        None => (path, None),
    };
    Some(What::File(File {
        path: decoded(path)?,
        line,
        column: None,
    }))
}

/// `%20` is a blank.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            byte
        });
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.contains('\0')).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line without the bar, and the letter that was behind it.
    fn at(line: &str) -> (String, usize) {
        let at = line.find('¦').expect("a place");
        (line.replacen('¦', "", 1), at)
    }

    fn found_address(line: &str) -> Option<String> {
        let (line, at) = at(line);
        address(&line, at).map(|found| {
            assert_eq!(found.what, What::Address(line[found.at.clone()].into()));
            line[found.at].to_string()
        })
    }

    #[test]
    fn an_address_ends_where_its_sentence_goes_on() {
        for (line, expected) in [
            (
                "see ht¦tps://example.org/a?b=c&d#e for more",
                "https://example.org/a?b=c&d#e",
            ),
            ("Read https://example¦.org.", "https://example.org"),
            ("(https://example.org/¦x)", "https://example.org/x"),
            (
                "(see https://en.wikipedia.org/wiki/F¦oo_(bar))",
                "https://en.wikipedia.org/wiki/Foo_(bar)",
            ),
            ("<http://localhost:5173¦/>", "http://localhost:5173/"),
            ("\"https://a.b¦/c\", \"https://d\"", "https://a.b/c"),
            ("https://a.b https://c¦.d, e", "https://c.d"),
            ("write to mailto:me@¦example.org!", "mailto:me@example.org"),
            ("HTTPS://EX¦AMPLE.ORG", "HTTPS://EXAMPLE.ORG"),
            ("https://example.org/ü¦ber", "https://example.org/über"),
        ] {
            assert_eq!(found_address(line).as_deref(), Some(expected), "{line}");
        }
        for nothing in [
            "s¦ee https://example.org",
            "https://example.org m¦ore",
            "https://¦",
            "xhttps://ex¦ample.org",
            "javascript:al¦ert(1)",
            "vscode://fi¦le/x",
            "ssh://ho¦st",
        ] {
            assert_eq!(found_address(nothing), None, "{nothing}");
        }
    }

    /// The files this could be, with their numbers.
    fn found_files(line: &str) -> Vec<String> {
        let (line, at) = at(line);
        let all = files(&line, at).into_iter();
        all.map(|found| {
            assert!(found.at.contains(&at));
            let What::File(file) = found.what else {
                panic!("a file");
            };
            let numbers = [file.line, file.column];
            let numbers = numbers.iter().flatten().map(|it| format!(" {it}"));
            file.path + &numbers.collect::<String>()
        })
        .collect()
    }

    #[test]
    fn a_file_is_known_as_programs_print_it() {
        for (line, expected) in [
            ("  --> src/ma¦in.rs:12:5", "src/main.rs 12 5"),
            ("src/main.c:1¦2: error: expected", "src/main.c 12"),
            ("src/x.ts(12,¦3): error TS2304", "src/x.ts 12 3"),
            ("  File \"/tmp/x y.p¦y\", line 12, in f", "/tmp/x y.py 12"),
            ("    at f (/x/y.j¦s:10:5)", "/x/y.js 10 5"),
            ("ls: cannot access 'my fi¦le': No", "my file"),
            ("Mak¦efile:12: *** missing separator.", "Makefile 12"),
            ("drwxr-xr-x 2 me me 4096 Dec 25 Docu¦ments", "Documents"),
            ("see ~/n¦otes.txt.", "~/notes.txt"),
            ("run¦.sh*", "run.sh"),
            ("--file=src/m¦ain.rs", "src/main.rs"),
            ("[src/a¦.rs, src/b.rs]", "src/a.rs"),
            ("x.rs:12-1¦4", "x.rs:12-14"),
            ("+++ b/src/x¦.rs", "src/x.rs"),
            ("..¦/other", "../other"),
            ("wrote ‘a b¦.txt’", "a b.txt"),
        ] {
            let found = found_files(line);
            assert!(found.contains(&expected.to_string()), "{line}: {found:?}");
        }
        // With its numbers comes first, and then as it stands.
        assert_eq!(found_files("a¦.rs:3"), ["a.rs 3", "a.rs:3", "a.rs"]);
        assert_eq!(found_files("a.rs:¦3"), ["a.rs 3", "a.rs:3", "3"]);
        assert_eq!(found_files("b/¦x"), ["b/x", "x"]);
        for nothing in ["a ¦ b", "---¦-", "a -> ¦", "|¦|"] {
            assert_eq!(found_files(nothing), [""; 0], "{nothing}");
        }
    }

    /// What there is in the folder of the test below.
    const THERE: &[&str] = &[
        "src/main.rs",
        "src/other.rs",
        "src/main.c",
        "src/a.h",
        "src",
        "my docs",
        "my docs/",
        "my docs/t.py",
        "/tmp/w/my docs/t.py",
        "/lib/json/decoder.py",
        "run.sh",
        "./run.sh",
        "./src/other.rs",
        "flake.nix",
        "/tmp/w/flake.nix",
        "Makefile",
        "l",
        "tests/test_a.py",
        "/x/y.js",
        "/x/y z.mjs",
        "/home/me/w",
        "/usr/bin",
        "/bin",
        "x.php",
        "a.pl",
        "docs/a.md",
        "docs/b.md",
        "node_modules/@scope/x/index.js",
        "Cargo.toml",
        "index.html",
        "..",
    ];

    /// Lines as programs print them, most of them copied from a run of that program.
    /// The bar is before the letter under the pointer.
    #[test]
    fn what_programs_print_opens_what_they_mean() {
        let mut wrong = Vec::new();
        for (line, expected) in [
            // rustc and cargo
            (" --> src/ot¦her.rs:2:1", "src/other.rs 2 1"),
            ("  ::: src/main¦.rs:3:18", "src/main.rs 3 18"),
            (
                "thread 'main' (12) panicked at src/¦main.rs:4:5:",
                "src/main.rs 4 5",
            ),
            ("             at ./src/oth¦er.rs:4:5", "./src/other.rs 4 5"),
            (
                "     Running unittests src/m¦ain.rs (target/debug/x-1)",
                "src/main.rs",
            ),
            ("   Compiling w v0.1.0 (/home/¦me/w)", "/home/me/w"),
            (
                "error: failed to parse manifest at `Cargo¦.toml`",
                "Cargo.toml",
            ),
            // gcc
            (
                "src/main.c:1¦:10: fatal error: a.h: No such file",
                "src/main.c 1 10",
            ),
            (
                "src/main.c:1:10: fatal error: src/a¦.h: No such file",
                "src/a.h",
            ),
            ("In file included from src/m¦ain.c:1:", "src/main.c 1"),
            ("src/a¦.h: In function ‘f’:", "src/a.h"),
            ("src/a.h:2:2¦2: error: ‘bad’ undeclared", "src/a.h 2 22"),
            (
                "/usr/bin/ld: src/main¦.c:(.text+0x5): undefined",
                "src/main.c",
            ),
            // Python
            (
                "  File \"/tmp/w/my d¦ocs/t.py\", line 4, in <module>",
                "/tmp/w/my docs/t.py 4",
            ),
            (
                "  File \"/lib/json/dec¦oder.py\", line 345, in decode",
                "/lib/json/decoder.py 345",
            ),
            ("tests/test¦_a.py:12: AssertionError", "tests/test_a.py 12"),
            (
                "FAILED tests/test_a¦.py::test_b - assert 1 == 2",
                "tests/test_a.py",
            ),
            ("tests/test_a.py ¦.F.", "none"),
            // bash
            (
                "run¦.sh: line 2: nosuchcommand: command not found",
                "run.sh 2",
            ),
            ("./run¦.sh: line 2: x: command not found", "./run.sh 2"),
            ("bash: ./r¦un.sh: Permission denied", "./run.sh"),
            // others with lines
            ("       at /tmp/w/fl¦ake.nix:3:7:", "/tmp/w/flake.nix 3 7"),
            ("Make¦file:12: *** missing separator.  Stop.", "Makefile 12"),
            ("make: *** [Mak¦efile:3: all] Error 1", "Makefile 3"),
            ("    at f (/x/¦y.js:10:5)", "/x/y.js 10 5"),
            ("    at file:///x/y%20¦z.mjs:3:7", "/x/y z.mjs 3 7"),
            ("    at Object.<anonymous> (/x/y.j¦s:1:7)", "/x/y.js 1 7"),
            (
                "src/main.c(12¦,3): error TS2304: Cannot find name",
                "src/main.c 12 3",
            ),
            ("src/main.c:12:¦3 - error TS2304", "src/main.c 12 3"),
            (
                "node_modules/@scope/x/ind¦ex.js:9",
                "node_modules/@scope/x/index.js 9",
            ),
            (
                "PHP Parse error: syntax error in x.p¦hp on line 3",
                "x.php 3",
            ),
            ("syntax error at a.p¦l line 3, near \"x\"", "a.pl 3"),
            // git
            ("\tmodified:   src/ot¦her.rs", "src/other.rs"),
            ("\tnew file:   my ¦docs/t.py", "my docs/t.py"),
            ("\trenamed:    src/a.h -> src/ma¦in.c", "src/main.c"),
            ("\trenamed:    src/¦a.h -> src/main.c", "src/a.h"),
            ("\tmy do¦cs/", "my docs/"),
            (" M src/oth¦er.rs", "src/other.rs"),
            ("?? \"m¦y docs/\"", "my docs/"),
            ("diff --git a/src/ma¦in.rs b/src/main.rs", "src/main.rs"),
            ("--- a/src/m¦ain.rs", "src/main.rs"),
            ("+++ b/m¦y docs/t.py", "my docs/t.py"),
            (" src/ma¦in.rs  | 5 +++++", "src/main.rs"),
            (" my d¦ocs/t.py | 5 +++++", "my docs/t.py"),
            (" src/{b.h => ¦a.h} | 2 +-", "src/a.h"),
            (" {old => src}/ot¦her.rs | 0", "src/other.rs"),
            (" src/{lib => }/other¦.rs | 0", "src/other.rs"),
            // grep, diff and find
            ("src/main.r¦s:2:fn main() {", "src/main.rs 2"),
            ("src/main.rs:2:fn m¦ain() {", "none"),
            ("src/ot¦her.rs:pub fn f() { let y = 1; }", "src/other.rs"),
            ("my doc¦s/t.py:2:def f():", "my docs/t.py 2"),
            ("my doc¦s/t.py:def f():", "my docs/t.py"),
            (
                "--- src/main¦.rs\t2026-12-25 16:18:46.633510985 -0500",
                "src/main.rs",
            ),
            ("Only in 'my¦ docs': t.py", "my docs"),
            ("./src/o¦ther.rs", "./src/other.rs"),
            // ls and tree
            ("-rwxr-xr-x 1 kyle users 36 Dec 25 16:18 run.s¦h*", "run.sh"),
            (
                "drwxr-xr-x 1 kyle users  8 Dec 25 16:18 'my d¦ocs'/",
                "my docs",
            ),
            (
                "lrwxrwxrwx 1 kyle users 11 Dec 25 16:18 ¦l -> src/main.rs",
                "l",
            ),
            (
                "lrwxrwxrwx 1 kyle users 11 Dec 25 16:18 l -> src/ma¦in.rs",
                "src/main.rs",
            ),
            ("flake.nix  Makefile  'my docs'  run.s¦h  src", "run.sh"),
            ("flake.nix  Makefile  'my docs'  run.sh  s¦rc", "src"),
            ("drwxr-xr-x 1 kyle users  8 Dec 25 16:18 .¦.", ".."),
            ("├── my do¦cs", "my docs"),
            ("│\u{a0}\u{a0} └── Make¦file", "Makefile"),
            // and the rest
            ("src/main¦.c: C source, ASCII text", "src/main.c"),
            ("  5 src/ma¦in.rs", "src/main.rs"),
            ("PATH=/usr/b¦in:/bin", "/usr/bin"),
            ("PATH=/usr/bin:/b¦in", "/bin"),
            ("see [the docs](docs/a¦.md).", "docs/a.md"),
            ("see docs/a.md, and docs/b¦.md.", "docs/b.md"),
            ("Saving to: ‘ind¦ex.html’", "index.html"),
            ("\"run¦.sh\" 3L, 36B written", "run.sh"),
            ("cat: noth¦ing: No such file or directory", "none"),
            ("a.h | sr¦c", "src"),
        ] {
            let (text, at) = at(line);
            let files = files(&text, at).into_iter().map(|found| match found.what {
                What::File(file) => file,
                What::Address(address) => panic!("{address}"),
            });
            let mut there = files.filter(|file| THERE.contains(&file.path.as_str()));
            let found = there.next().map(|file| {
                let numbers = [file.line, file.column];
                let numbers = numbers.iter().flatten().map(|it| format!(" {it}"));
                file.path + &numbers.collect::<String>()
            });
            if found.as_deref().unwrap_or("none") != expected {
                wrong.push(format!("{line}\n    {found:?}, not {expected}"));
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    #[test]
    fn a_file_is_looked_for_where_it_was_printed_and_above() {
        let (folder, home) = (Path::new("/home/me/src/x/sub"), Path::new("/home/me"));
        let places = |path: &str| -> Vec<String> {
            let all = places(path, folder, home).into_iter();
            all.map(|it| it.display().to_string()).collect()
        };
        assert_eq!(places("/etc/hosts"), ["/etc/hosts"]);
        assert_eq!(places("~/a"), ["/home/me/a"]);
        assert_eq!(places("~"), ["/home/me"]);
        assert_eq!(places("notes.txt"), ["/home/me/src/x/sub/notes.txt"]);
        assert_eq!(places("../a/./b"), ["/home/me/src/x/a/b"]);
        assert_eq!(
            places("src/a.rs"),
            [
                "/home/me/src/x/sub/src/a.rs",
                "/home/me/src/x/src/a.rs",
                "/home/me/src/src/a.rs"
            ]
        );
    }

    #[test]
    fn a_link_that_a_program_made_leads_to_the_web_or_to_a_file_here() {
        let file = |path: &str, line| {
            Some(What::File(File {
                path: path.into(),
                line,
                column: None,
            }))
        };
        let web = "https://example.org/a%20b";
        assert_eq!(made(web, "here"), Some(What::Address(web.into())));
        assert_eq!(made("file:///tmp/a%20b", "here"), file("/tmp/a b", None));
        assert_eq!(
            made("file://here/tmp/x#L12", "here"),
            file("/tmp/x", Some(12))
        );
        assert_eq!(made("file://localhost/x", "here"), file("/x", None));
        for other in [
            "file://there/tmp/x",
            "file://",
            "file:///a%zz",
            "file:///a%00",
            "javascript:alert(1)",
            "vscode://file/x",
            "https://a b",
            "",
        ] {
            assert_eq!(made(other, "here"), None, "{other}");
        }
    }
}
