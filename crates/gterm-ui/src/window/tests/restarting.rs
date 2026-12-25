// SPDX-License-Identifier: GPL-3.0-or-later
//! What comes back at the next start, and what stays closed.

use std::path::Path;

use gterm_core::history::History;
use gterm_core::tabs::{Open, path_beside};

use super::*;

/// Where these tests keep the commands and the tabs.
fn history(folder: &Path) -> PathBuf {
    folder.join("state/history")
}

/// An app that keeps its tabs in this folder.
fn app(folder: &Path) -> Rc<State> {
    let state = State::new(&application());
    keep(&state, folder);
    state
}

fn keep(state: &State, folder: &Path) {
    state.keeping.use_file(&path_beside(&history(folder)));
    *state.shared.history.borrow_mut() = History::new(Some(history(folder)), None);
}

/// What the file says.
fn kept(folder: &Path) -> Option<Open> {
    let text = std::fs::read_to_string(path_beside(&history(folder))).ok()?;
    Some(Open::from_text(&text).expect("a whole file"))
}

/// How many terminals the file has in each window.
fn count(folder: &Path) -> Option<Vec<usize>> {
    let windows = kept(folder)?.windows;
    let count = |window: &OpenWindow| window.groups.iter().map(|it| it.tabs.len()).sum();
    Some(windows.iter().map(count).collect())
}

impl Rig {
    fn keeping() -> Self {
        let rig = Self::new();
        keep(rig.ui.state(), &rig.folder);
        rig
    }
}

#[gtk::test]
fn everything_comes_back_after_a_crash() {
    let rig = Rig::keeping();
    let first = rig.ready();
    first.run("cd src");
    wait("the folder", || first.title() == "src");
    rig.command("split.new-tile");
    rig.start("sleep 1000");
    rig.command("split.new-tile");
    rig.ready();
    rig.settled();
    rig.ui.group_rename("Build");
    let group = rig.ui.group_views()[0].id;
    let mut layout = rig.ui.model.borrow().groups[&group].layout.clone();
    layout.widths[1] = workspace::Width::Hand(500);
    let count_of_first = layout.columns[0].len();
    layout.heights[0] = workspace::Heights::Hand(vec![150; count_of_first]);
    rig.ui.split_sizes(group, layout);
    rig.command("split.focus-previous");
    rig.command("tab.new");
    rig.ready().run("cd ..");
    wait("the folder", || {
        rig.ui.focused_terminal().current_folder() == rig.folder
    });
    let state = rig.ui.state().clone();
    let other = state.new_window(Start::shell(&rig.folder));
    state.note_focused(&rig.ui);

    let is_whole = |open: Open| {
        let running = open.windows.iter().flat_map(|it| &it.groups);
        let running = running
            .flat_map(|it| &it.tabs)
            .filter(|it| !it.running.is_empty());
        open.windows.len() == 2 && running.count() == 1
    };
    wait("the file", || kept(&rig.folder).is_some_and(is_whole));
    let before = kept(&rig.folder).expect("the file");
    assert_eq!(count(&rig.folder), Some(vec![4, 1]));
    let text = std::fs::read_to_string(path_beside(&history(&rig.folder))).unwrap();
    assert!(
        !text.contains("sleep"),
        "a command has no place in it: {text}"
    );

    // This app has gone down. Another one starts, from the desktop.
    state
        .keeping
        .use_file(&rig.folder.join("nowhere/tabs.toml"));
    let again = app(&rig.folder);
    again.start(&glib::home_dir(), false);
    assert!(kept(&rig.folder).is_none(), "it can only go wrong once");
    let windows = again.window_list();
    assert_eq!(windows.len(), 2);
    let window = &windows[0];
    let titles: Vec<String> = window
        .group_views()
        .into_iter()
        .map(|it| it.title)
        .collect();
    let name = rig.folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(titles, ["Build", name]);
    assert!(window.group_views()[1].active);
    let last = again.active_window().expect("a window");
    assert!(Rc::ptr_eq(&last, window));
    // Only what shows has a shell so far.
    wait("a prompt", || window.focused_terminal().is_ready());
    let shells = |window: &TerminalWindow| {
        let terminals = window.terminals.borrow();
        terminals.iter().filter(|it| it.is_ready()).count()
    };
    assert_eq!(shells(window), 1);
    let id = window.group_views()[0].id;
    window.pill_clicked(id, false, false);
    wait("the panes", || shells(window) == 4);
    assert_eq!(
        window.focused_terminal().current_folder(),
        rig.folder.join("src")
    );

    // And it's written again as it was, with what waits in the box.
    let pill = window.group_views()[1].id;
    window.pill_clicked(pill, false, false);
    wait("the file", || kept(&rig.folder).as_ref() == Some(&before));
    for window in windows {
        window.gtk_window().destroy();
    }
    other.gtk_window().destroy();
}

/// The folders of the panes that show, column by column.
fn panes(window: &TerminalWindow) -> Vec<Vec<PathBuf>> {
    let columns = window.columns().into_iter();
    let folder = |id| window.terminal(id).expect("a pane").current_folder();
    columns
        .map(|column| column.into_iter().map(folder).collect())
        .collect()
}

#[gtk::test]
fn the_panes_that_are_left_come_back_where_they_were() {
    let application = application();
    let state = State::new(&application);
    let tab = |name: &str| OpenTab {
        folder: Path::new("/nowhere").join(name),
        ..OpenTab::default()
    };
    let group = workspace::SavedGroup {
        name: None,
        number: 1,
        tabs: ["a", "b", "c", "d", "e", "f"].map(tab).to_vec(),
        columns: vec![3, 3],
        heights: Vec::new(),
        widths: Vec::new(),
        focused: 0,
    };
    let saved = OpenWindow {
        groups: vec![group],
        focused: 0,
    };
    let again = |saved| TerminalWindow::again(&state, &application, saved).expect("a window");
    // It isn't shown, so nothing starts in it.
    let window = again(saved);
    let ids = window.columns()[1].clone();
    window.close_now(&ids[..2]);
    let names = |all: &[&[&str]]| -> Vec<Vec<PathBuf>> {
        let column = |names: &&[&str]| names.iter().map(|name| tab(name).folder).collect();
        all.iter().map(column).collect()
    };
    assert_eq!(panes(&window), names(&[&["a", "b"], &["f", "c"]]));
    assert_eq!(panes(&again(window.to_keep())), panes(&window));
}

#[gtk::test]
fn quitting_keeps_what_is_open_and_closing_does_not() {
    let rig = Rig::keeping();
    let folder = rig.folder.clone();
    // A tab that is closed is gone, and so is a window, if another one is left.
    rig.command("tab.new");
    rig.ready();
    let state = rig.ui.state().clone();
    let open = || state.new_window(Start::shell(&folder));
    let other = open();
    other.new_tab();
    wait("the file", || count(&folder) == Some(vec![2, 2]));
    other.close_focused();
    wait("the file", || count(&folder) == Some(vec![2, 1]));
    rig.ui.close_focused();
    other.new_tab();
    other.gtk_window().close();
    wait("the file", || count(&folder) == Some(vec![1]));

    // The last window with one terminal was only closed.
    rig.ui.gtk_window().close();
    assert_eq!(count(&folder), Some(vec![]));
    // With several, that is how most people quit.
    let window = open();
    window.new_tab();
    window.gtk_window().close();
    assert_eq!(count(&folder), Some(vec![2]));
    // Unless it closed because all its terminals were.
    let window = open();
    window.new_pane();
    let both = window.tab_ids();
    window.close_now(&both);
    assert_eq!(count(&folder), Some(vec![]));
    let window = open();
    window.new_tab();
    let ids = window.tab_ids();
    window.close_now(&ids[..1]);
    window.close_now(&ids[1..]);
    assert_eq!(count(&folder), Some(vec![]));

    // Quitting keeps every window, also those with one terminal.
    let (one, two) = (open(), open());
    two.new_tab();
    state.dispatch(Caller::Ui, Invocation::new("app.quit"));
    assert!(one.is_gone() && two.is_gone());
    assert_eq!(count(&folder), Some(vec![1, 2]));
    pass(Duration::from_millis(1200));
    assert_eq!(
        count(&folder),
        Some(vec![1, 2]),
        "and nothing comes after it"
    );
}

#[gtk::test]
fn a_start_for_a_folder_opens_one_more_window() {
    let rig = Rig::keeping();
    let folder = rig.folder.clone();
    let first = app(&folder);
    first.start(&folder, false);
    assert_eq!(
        first.window_list().len(),
        1,
        "there was nothing to bring back"
    );
    first.start(&folder, false);
    assert_eq!(
        first.window_list().len(),
        2,
        "every further start is a new one"
    );
    first.dispatch(Caller::Ui, Invocation::new("app.quit"));

    let second = app(&folder);
    second.start(&folder.join("src"), true);
    assert_eq!(second.window_list().len(), 3);
    let front = second.active_window().expect("a window");
    assert_eq!(front.focused_terminal().title(), "src");
    second.start(&folder, true);
    assert_eq!(second.window_list().len(), 4);

    // Switched off, nothing is kept, and what was is forgotten.
    let file = path_beside(&history(&folder));
    wait("the file", || file.exists());
    let off = Invocation::new("tab.bring-back").arg("value", "off");
    second.dispatch(Caller::Ui, off);
    assert!(!file.exists());
    second.dispatch(Caller::Ui, Invocation::new("app.quit"));
    assert!(!file.exists());

    // A file that makes no sense is no reason not to start. It's put aside.
    std::fs::write(&file, "version = 1\n[[window").expect("written");
    let third = app(&folder);
    third.start(&folder, false);
    assert_eq!(third.window_list().len(), 1);
    assert!(!file.exists() && file.with_extension("last.toml").exists());
    third.dispatch(Caller::Ui, Invocation::new("app.quit"));
}
