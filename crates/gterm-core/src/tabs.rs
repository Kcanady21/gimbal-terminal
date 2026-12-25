// SPDX-License-Identifier: GPL-3.0-or-later
//! What is open, kept for the next start: the windows, their tabs and panes, and the
//! folder of each terminal.
//!
//! The file, `$XDG_STATE_HOME/gimbal-terminal/tabs.toml`, says nothing of what was run
//! or printed. Of a command that hasn't ended it says when that was started, and the
//! history knows the rest.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value, value};

use crate::files;
use crate::workspace::{Heights, SavedGroup, Width};

const VERSION: i64 = 1;

const HEAD: &str = "\
# What is open in Gimbal Terminal, so that it comes back. The app writes this file
# itself, whenever something changes.
";

/// No column is larger, in design pixels.
const LARGEST: i64 = 20_000;

/// All that is open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Open {
    pub windows: Vec<OpenWindow>,
    /// The one that was used last.
    pub focused: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenWindow {
    pub groups: Vec<SavedGroup<OpenTab>>,
    /// The one that shows.
    pub focused: usize,
}

/// One terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenTab {
    pub folder: PathBuf,
    /// When the texts were run that haven't ended. The history has each of them.
    pub running: Vec<u64>,
    /// Where in the first of them the commands start that haven't ended.
    pub from: usize,
}

impl Open {
    pub fn to_text(&self) -> String {
        let mut document = DocumentMut::new();
        document["version"] = value(VERSION);
        document["focused"] = number(self.focused);
        document["window"] = tables(&self.windows, |window| {
            let mut table = Table::new();
            table["focused"] = number(window.focused);
            table["group"] = tables(&window.groups, group_table);
            table
        });
        format!("{HEAD}{document}")
    }

    /// Read it again. What doesn't make sense in it is left out.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let document: DocumentMut = text
            .parse()
            .map_err(|error: toml_edit::TomlError| error.message().to_string())?;
        let version = document.get("version").and_then(Item::as_integer);
        if version != Some(VERSION) {
            return Err(format!("it is of another version ({version:?})"));
        }
        let windows = all_in(&document, "window").map(|window| OpenWindow {
            focused: count(window.get("focused")),
            groups: all_in(window, "group").map(read_group).collect(),
        });
        Ok(Self {
            windows: windows.collect(),
            focused: count(document.get("focused")),
        })
    }
}

fn tables<T>(all: &[T], table: impl Fn(&T) -> Table) -> Item {
    Item::ArrayOfTables(all.iter().map(table).collect())
}

fn number(count: usize) -> Item {
    value(count as i64)
}

fn group_table(group: &SavedGroup<OpenTab>) -> Table {
    let mut table = Table::new();
    if let Some(name) = &group.name {
        table["name"] = value(name);
    }
    table["number"] = value(i64::from(group.number));
    table["focused"] = number(group.focused);
    if group.tabs.len() > 1 {
        let columns = group.columns.iter().map(|count| *count as i64);
        table["columns"] = value(columns.collect::<Array>());
        // Without numbers, or 0: as large as the others.
        let heights = group.heights.iter().map(|heights| match heights {
            Heights::Default => Array::new(),
            Heights::Hand(all) => all.iter().map(|it| i64::from(*it)).collect(),
        });
        table["heights"] = value(heights.collect::<Array>());
        let widths = group.widths.iter().map(|width| match width {
            Width::Default => 0,
            Width::Hand(width) => i64::from(*width),
        });
        table["widths"] = value(widths.collect::<Array>());
    }
    table["tab"] = tables(&group.tabs, |tab| {
        let mut table = Table::new();
        table["folder"] = match tab.folder.to_str() {
            Some(folder) => value(folder),
            // A name can be any bytes.
            None => {
                let bytes = tab.folder.as_os_str().as_bytes().iter();
                value(bytes.map(|byte| i64::from(*byte)).collect::<Array>())
            }
        };
        if !tab.running.is_empty() {
            let times = tab.running.iter().map(|time| *time as i64);
            table["running"] = value(times.collect::<Array>());
            table["from"] = number(tab.from);
        }
        table
    });
    table
}

fn all_in<'a>(table: &'a Table, key: &str) -> impl Iterator<Item = &'a Table> {
    let all = table.get(key).and_then(Item::as_array_of_tables);
    all.into_iter().flat_map(ArrayOfTables::iter)
}

fn count(item: Option<&Item>) -> usize {
    let count = item.and_then(Item::as_integer);
    count.and_then(|it| u32::try_from(it).ok()).unwrap_or(0) as usize
}

/// The numbers in a list. What isn't one is 0.
fn numbers(list: Option<&Array>) -> impl Iterator<Item = i64> {
    let all = list.into_iter().flat_map(Array::iter);
    all.map(|it| it.as_integer().unwrap_or(0))
}

fn read_group(table: &Table) -> SavedGroup<OpenTab> {
    let list = |key: &str| table.get(key).and_then(Item::as_array);
    let size = |it: i64| it.clamp(0, LARGEST) as i32;
    let heights = list("heights").into_iter().flat_map(Array::iter);
    let name = table.get("name").and_then(Item::as_str).map(str::trim);
    SavedGroup {
        name: name.filter(|name| !name.is_empty()).map(str::to_string),
        number: count(table.get("number")) as u32,
        tabs: all_in(table, "tab").filter_map(read_tab).collect(),
        columns: numbers(list("columns"))
            .map(|it| size(it) as usize)
            .collect(),
        heights: heights
            .map(|all| Heights::Hand(numbers(all.as_array()).map(size).collect()))
            .collect(),
        widths: numbers(list("widths"))
            .map(|it| Width::Hand(size(it)))
            .collect(),
        focused: count(table.get("focused")),
    }
}

fn read_tab(table: &Table) -> Option<OpenTab> {
    let folder = match table.get("folder")?.as_value()? {
        Value::String(folder) => OsString::from(folder.value()),
        Value::Array(bytes) => {
            let bytes = numbers(Some(bytes)).map(|it| u8::try_from(it).ok());
            OsString::from_vec(bytes.collect::<Option<_>>()?)
        }
        _ => return None,
    };
    let folder = PathBuf::from(folder);
    let running = numbers(table.get("running").and_then(Item::as_array));
    folder.is_absolute().then(|| OpenTab {
        folder,
        running: running.filter_map(|it| u64::try_from(it).ok()).collect(),
        from: count(table.get("from")),
    })
}

/// `$XDG_STATE_HOME/gimbal-terminal/tabs.toml`, beside the history.
pub fn path_beside(history: &Path) -> PathBuf {
    history.with_file_name("tabs.toml")
}

/// The file. A thread writes it, and at the end the window does.
pub struct TabsFile {
    path: PathBuf,
    /// The number of the last text in it.
    last: Mutex<u64>,
}

impl TabsFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            last: Mutex::default(),
        }
    }

    /// Put this text in it, unless it has a later one. Each has a higher number than
    /// the one before.
    pub fn write(&self, number: u64, text: &str) -> io::Result<()> {
        let mut last = self.last.lock().unwrap_or_else(|it| it.into_inner());
        if number <= *last {
            return Ok(());
        }
        *last = number;
        files::replace(&self.path, text)
    }

    /// The same for having no file at all.
    pub fn remove(&self, number: u64) -> io::Result<()> {
        let mut last = self.last.lock().unwrap_or_else(|it| it.into_inner());
        *last = number.max(*last);
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Take out what was open. The file is put aside first: if the app can't cope with
    /// something in it, that happens only once.
    pub fn take(&self) -> io::Result<Option<String>> {
        let aside = self.path.with_extension("last.toml");
        match fs::rename(&self.path, &aside) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            renamed => renamed?,
        }
        fs::read_to_string(aside).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tab(folder: &str) -> OpenTab {
        OpenTab {
            folder: folder.into(),
            ..OpenTab::default()
        }
    }

    fn single(tab: OpenTab) -> SavedGroup<OpenTab> {
        SavedGroup {
            name: None,
            number: 1,
            tabs: vec![tab],
            columns: Vec::new(),
            heights: Vec::new(),
            widths: Vec::new(),
            focused: 0,
        }
    }

    #[test]
    fn everything_open_is_the_same_after_it_was_written() {
        let odd = OsString::from_vec(b"/tmp/\xff \"x\"".to_vec());
        let running = OpenTab {
            running: vec![1_798_000_000, 1_798_000_007],
            from: 17,
            ..tab("/home/me/a b/ü")
        };
        let split = SavedGroup {
            name: Some("Build \"it\"".into()),
            number: 3,
            tabs: vec![tab("/a"), running, tab("/b\nc")],
            columns: vec![2, 1],
            heights: vec![Heights::Hand(vec![300, 200]), Heights::Hand(vec![])],
            widths: vec![Width::Hand(500), Width::Hand(0)],
            focused: 1,
        };
        let odd = OpenTab {
            folder: odd.into(),
            ..OpenTab::default()
        };
        let open = Open {
            windows: vec![
                OpenWindow {
                    groups: vec![single(tab("/")), split],
                    focused: 1,
                },
                OpenWindow {
                    groups: vec![single(odd)],
                    focused: 0,
                },
            ],
            focused: 1,
        };
        let text = open.to_text();
        assert_eq!(Open::from_text(&text), Ok(open), "{text}");
        let none = Open::default();
        assert_eq!(Open::from_text(&none.to_text()), Ok(none));
    }

    #[test]
    fn a_file_that_makes_no_sense_gives_what_does() {
        for text in ["", "version = 2", "version = \"1\"", "[[window", "\u{0}"] {
            assert!(Open::from_text(text).is_err(), "{text}");
        }
        let text = "\
version = 1
focused = -3
other = true
[[window]]
focused = \"x\"
[[window.group]]
number = 99999999999
columns = [1, \"x\", -1, 9999999999]
heights = [3, [1, \"x\", -7]]
widths = \"no\"
[[window.group.tab]]
folder = \"not/from/the/top\"
[[window.group.tab]]
folder = [1, 256]
[[window.group.tab]]
folder = 7
[[window.group.tab]]
folder = \"/there\"
running = [-1, 5, \"x\"]
[[window.group.tab]]
[[window]]
group = 1
";
        let open = Open::from_text(text).expect("something");
        assert_eq!((open.focused, open.windows.len()), (0, 2));
        assert!(open.windows[1].groups.is_empty());
        let group = &open.windows[0].groups[0];
        assert_eq!((group.number, group.name.as_deref()), (0, None));
        assert_eq!(group.columns, [1, 0, 0, LARGEST as usize]);
        let heights = [Heights::Hand(vec![]), Heights::Hand(vec![1, 0, 0])];
        assert_eq!((&group.heights[..], group.widths.len()), (&heights[..], 0));
        let there = OpenTab {
            running: vec![5, 0],
            ..tab("/there")
        };
        assert_eq!(group.tabs, [there]);
    }

    #[test]
    fn the_file_is_the_persons_own_and_the_last_text_stays() {
        let folder = format!("gimbal-terminal-tabs-{}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        let file = TabsFile::new(path_beside(&folder.join("state/history")));
        let path = folder.join("state/tabs.toml");
        assert_eq!(file.take().expect("no file"), None);
        file.write(1, "one").expect("written");
        file.write(3, "three").expect("written");
        file.write(2, "two").expect("too late, and no error");
        let mode = |path: &Path| fs::metadata(path).expect("it").permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
        assert_eq!(file.take().expect("a file").as_deref(), Some("three"));
        assert_eq!(file.take().expect("no file"), None);
        assert!(folder.join("state/tabs.last.toml").exists());
        file.write(4, "four").expect("written");
        file.remove(5).expect("removed");
        file.write(5, "late").expect("too late, and no error");
        assert!(!path.exists());
        file.remove(6).expect("nothing to do");
        let _ = fs::remove_dir_all(&folder);
    }
}
