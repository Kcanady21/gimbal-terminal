// SPDX-License-Identifier: GPL-3.0-or-later
//! Commands the person has saved, and the places in a command that are to be
//! filled in.
//!
//! A place is written `{{like this}}`, as in the tldr pages. Two brackets that are
//! part of the command itself are written `\{\{` and `\}\}`.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, Item, Table, value};

use crate::config::read_document;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub command: String,
}

/// A piece of a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// To be filled in. This says with what.
    Blank(String),
}

/// Take a command apart at the places to fill in. Of an option with two names,
/// `{{[-a|--all]}}`, it's the long one, which says more.
pub fn parts(command: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = command;
    while let Some(next) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("\\{\\{") {
            text.push_str("{{");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("\\}\\}") {
            text.push_str("}}");
            rest = after;
        // Of three in a row, the first is the command's.
        } else if let Some((inside, after)) = rest
            .strip_prefix("{{")
            .filter(|after| !after.starts_with('{'))
            .and_then(blank)
        {
            let names = inside.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
            if let Some((_, long)) = names.and_then(|names| names.split_once('|')) {
                text.push_str(long);
            } else {
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(Part::Blank(inside.trim().to_string()));
            }
            rest = after;
        } else {
            text.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// What is inside, up to the two brackets that end it, and what comes after them.
/// It can have brackets of its own, in pairs.
fn blank(text: &str) -> Option<(&str, &str)> {
    let mut open = 0;
    for (at, character) in text.char_indices() {
        match character {
            '{' => open += 1,
            '}' if open > 0 => open -= 1,
            '}' => {
                let after = text[at..].strip_prefix("}}")?;
                return (at > 0).then(|| (&text[..at], after));
            }
            '\n' => return None,
            _ => {}
        }
    }
    None
}

/// The command as it would be run, with the names of what is to be filled in.
pub fn plain(command: &str) -> String {
    parts(command)
        .into_iter()
        .map(|part| match part {
            Part::Text(text) | Part::Blank(text) => text,
        })
        .collect()
}

/// A command that was run, as a snippet with nothing to fill in.
pub fn from_command(command: &str) -> String {
    command.replace("{{", "\\{\\{").replace("}}", "\\}\\}")
}

/// `$XDG_CONFIG_HOME/gimbal-terminal/snippets.toml`, beside the settings.
pub fn path_beside(config: &Path) -> PathBuf {
    config.with_file_name("snippets.toml")
}

/// All of them, in the order of the file. A file that isn't there has none.
pub fn load(path: &Path) -> io::Result<Vec<Snippet>> {
    let document = read_document(path)?;
    let Some(tables) = document.get("snippet").and_then(Item::as_array_of_tables) else {
        return Ok(Vec::new());
    };
    let text = |table: &Table, key: &str| {
        let text = table.get(key)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    Ok(tables
        .iter()
        .filter_map(|table| {
            let command = text(table, "command")?;
            let name = text(table, "name").unwrap_or_else(|| plain(&command));
            Some(Snippet { name, command })
        })
        .collect())
}

/// Change the file, and leave all else in it as it was. Only the person can read
/// it: like any command, one of these can have a password in it.
fn change(path: &Path, change: impl FnOnce(&mut ArrayOfTables)) -> io::Result<()> {
    // It can be a link to where the person keeps such files.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut document = read_document(path)?;
    let all = document
        .entry("snippet")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
    let Some(tables) = all.as_array_of_tables_mut() else {
        return Err(io::Error::other("`snippet` is something else in this file"));
    };
    change(tables);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // Beside it, and then in its place, so there is always a whole one.
    let beside = path.with_extension("toml.new");
    let _ = fs::remove_file(&beside);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&beside)?
        .write_all(document.to_string().as_bytes())?;
    fs::rename(&beside, path)
}

/// Add one, or put it in place of `old`, which has to be there still.
pub fn save(path: &Path, old: Option<&Snippet>, new: &Snippet) -> io::Result<()> {
    change(path, |tables| {
        if let Some(table) = old.and_then(|old| find(tables, old)) {
            table["name"] = value(&new.name);
            table["command"] = value(&new.command);
            return;
        }
        let mut table = Table::new();
        table["name"] = value(&new.name);
        table["command"] = value(&new.command);
        tables.push(table);
    })
}

pub fn remove(path: &Path, snippet: &Snippet) -> io::Result<()> {
    change(path, |tables| {
        let at = tables.iter().position(|table| is(table, snippet));
        if let Some(at) = at {
            tables.remove(at);
        }
    })
}

fn find<'a>(tables: &'a mut ArrayOfTables, snippet: &Snippet) -> Option<&'a mut Table> {
    tables.iter_mut().find(|table| is(table, snippet))
}

fn is(table: &Table, snippet: &Snippet) -> bool {
    let text = |key: &str| table.get(key).and_then(Item::as_str).map(str::trim);
    let name = text("name").filter(|name| !name.is_empty());
    text("command") == Some(&snippet.command) && name.is_none_or(|name| name == snippet.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Part {
        Part::Text(text.to_string())
    }
    fn to_fill(text: &str) -> Part {
        Part::Blank(text.to_string())
    }

    #[test]
    fn a_command_has_places_to_fill_in() {
        assert_eq!(
            parts("tar xf {{path/to/a.tar}} -C {{folder}}"),
            [
                text("tar xf "),
                to_fill("path/to/a.tar"),
                text(" -C "),
                to_fill("folder")
            ]
        );
        assert_eq!(parts("ls"), [text("ls")]);
        assert_eq!(parts(""), []);
        assert_eq!(parts("git add {{[-A|--all]}}"), [text("git add --all")]);
    }

    #[test]
    fn brackets_that_belong_to_the_command_stay() {
        assert_eq!(
            parts(r#"docker ps --format "\{\{.ID\}\}""#),
            [text(r#"docker ps --format "{{.ID}}""#)]
        );
        assert_eq!(
            parts("git show {{stash@{0}}}"),
            [text("git show "), to_fill("stash@{0}")]
        );
        assert_eq!(
            parts("echo ${{{name[@]}}}"),
            [text("echo ${"), to_fill("name[@]"), text("}")]
        );
        for as_it_is in [
            "echo {{",
            "echo {a,b}",
            "awk '{ print }'",
            "echo {{}}",
            "a {{b\n}}",
            "x }}",
        ] {
            assert_eq!(parts(as_it_is), [text(as_it_is)]);
        }
        let run = "docker ps --format '{{.Names}}'";
        assert_eq!(parts(&from_command(run)), [text(run)]);
        assert_eq!(plain("cp {{from}} {{to}}"), "cp from to");
    }

    #[test]
    fn saving_changes_one_and_leaves_the_rest_of_the_file() {
        let folder =
            std::env::temp_dir().join(format!("gimbal-terminal-snippets-{}", std::process::id()));
        fs::create_dir(&folder).expect("a new folder");
        let path = folder.join("snippets.toml");
        let snippet = |name: &str, command: &str| Snippet {
            name: name.to_string(),
            command: command.to_string(),
        };
        assert_eq!(load(&path).expect("none yet"), []);
        let one = snippet("One", "echo {{a}}");
        let two = snippet("Two", "for i in 1; do\n  echo \"$i\"\ndone");
        save(&path, None, &one).expect("saved");
        save(&path, None, &two).expect("saved");
        assert_eq!(load(&path).expect("both"), [one.clone(), two.clone()]);
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).expect("the file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let by_hand = fs::read_to_string(&path).expect("the file");
        let by_hand = format!(
            "# mine\n{by_hand}\n[[snippet]]\ncommand = 'du -sh *' # no name\n\n[[snippet]]\nname = 'empty'\n"
        );
        fs::write(&path, by_hand).expect("the file");
        let du = snippet("du -sh *", "du -sh *");
        assert_eq!(
            load(&path).expect("three"),
            [one.clone(), two.clone(), du.clone()]
        );
        let better = snippet("Better", "echo {{b}}");
        save(&path, Some(&one), &better).expect("changed");
        remove(&path, &two).expect("removed");
        assert_eq!(load(&path).expect("two"), [better.clone(), du.clone()]);
        remove(&path, &two).expect("it's gone already");
        // One that somebody else took away in the meantime is added again.
        save(&path, Some(&two), &two).expect("added");
        assert_eq!(load(&path).expect("three"), [better, du, two]);
        let text = fs::read_to_string(&path).expect("the file");
        assert!(
            text.starts_with("# mine\n") && text.contains("# no name"),
            "{text}"
        );

        let link = folder.join("link.toml");
        std::os::unix::fs::symlink(&path, &link).expect("a link");
        save(&link, None, &one).expect("added");
        assert!(link.is_symlink() && load(&path).expect("four").contains(&one));

        fs::write(&path, "[[snippet]\nbroken").expect("the file");
        assert!(load(&path).is_err());
        assert!(save(&path, None, &one).is_err(), "it isn't written over");
        fs::write(&path, "snippet = 1\n").expect("the file");
        assert!(save(&path, None, &one).is_err());
        let _ = fs::remove_dir_all(&folder);
    }
}
