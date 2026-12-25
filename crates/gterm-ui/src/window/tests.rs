// SPDX-License-Identifier: GPL-3.0-or-later
//! Whole windows, with real shells in them.

use std::time::Duration;

use super::*;
use crate::terminal::tests::{pass, processes, wait};
use gterm_core::command::{Caller, Invocation};

mod finding;
mod noticing;
mod restarting;

/// Numbers for the tests' applications and folders.
fn next() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// An application of its own for each test, so that no window is in its way.
fn application() -> adw::Application {
    let application = adw::Application::builder()
        .application_id(format!("{}.Test{}", gterm_core::APP_ID, next()))
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    application
        .register(gio::Cancellable::NONE)
        .expect("register the test application");
    application
}

/// A window that isn't shown, so its shell never starts.
pub fn hidden_window() -> Rc<TerminalWindow> {
    let application = application();
    let state = State::new(&application);
    let ui = TerminalWindow::new(&state, &application, Start::shell(&std::env::temp_dir()));
    state.register_window(&ui);
    ui
}

impl TerminalWindow {
    /// The columns of the group that shows.
    pub fn columns(&self) -> Vec<Vec<TabId>> {
        let model = self.model.borrow();
        let group = model.focused_group().expect("a group shows");
        group.layout.columns.clone()
    }

    /// Whether a split is still on the move.
    pub fn is_settling(&self) -> bool {
        self.dissolving.borrow().is_some()
            || self
                .split_view
                .borrow()
                .as_ref()
                .is_some_and(|view| view.settling())
    }
}

/// A window on the private display, with its shells in a scratch folder.
struct Rig {
    ui: Rc<TerminalWindow>,
    folder: PathBuf,
}

impl std::ops::Drop for Rig {
    fn drop(&mut self) {
        self.ui.gtk_window().destroy();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Rig {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!(
            "gimbal-terminal-window-{}-{}",
            std::process::id(),
            next()
        ));
        std::fs::create_dir_all(folder.join("src")).expect("a scratch folder");
        let application = application();
        let state = State::new(&application);
        let ui = state.new_window(Start::shell(&folder));
        let rig = Self { ui, folder };
        rig.ready();
        rig
    }

    fn command(&self, name: &str) {
        self.ui.state.dispatch(Caller::Ui, Invocation::new(name));
    }

    /// The focused terminal, once its shell waits for a command.
    #[track_caller]
    fn ready(&self) -> Rc<TerminalTile> {
        let terminal = self.ui.focused_terminal();
        wait("a prompt", || terminal.is_ready());
        terminal
    }

    /// Run a command here that goes on until it is stopped.
    #[track_caller]
    fn start(&self, command: &str) -> Rc<TerminalTile> {
        let terminal = self.ready();
        terminal.run(command);
        wait("its name", || terminal.title() == command);
        terminal
    }

    fn titles(&self) -> Vec<String> {
        let views = self.ui.group_views();
        views.into_iter().map(|view| view.title).collect()
    }

    fn click(&self, pill: usize, ctrl: bool) {
        let id = self.ui.group_views()[pill].id;
        self.ui.pill_clicked(id, ctrl, false);
    }

    #[track_caller]
    fn settled(&self) {
        wait("the motion to end", || !self.ui.is_settling());
    }

    fn dialog(&self) -> Option<adw::Dialog> {
        self.ui
            .gtk_window()
            .downcast_ref::<adw::ApplicationWindow>()?
            .visible_dialog()
    }

    /// The question that is up, answered.
    #[track_caller]
    fn answer(&self, response: &str) -> String {
        wait("a question", || self.dialog().is_some());
        let dialog = self.dialog().and_downcast::<adw::AlertDialog>().unwrap();
        let body = dialog.body().to_string();
        dialog.emit_by_name::<()>("response", &[&response]);
        dialog.force_close();
        wait("no question", || !self.ui.asking.get());
        body
    }
}

fn shells(rig: &Rig) -> Vec<i32> {
    rig.ui
        .terminals
        .borrow()
        .iter()
        .filter_map(|terminal| terminal.shell())
        .collect()
}

#[gtk::test]
fn a_new_tab_opens_in_the_same_folder_next_to_the_current_one() {
    let rig = Rig::new();
    let first = rig.ready();
    assert_eq!(first.current_folder(), rig.folder);
    assert!(first.has_keyboard());
    first.run("cd src");
    wait("the folder", || first.title() == "src");
    rig.command("tab.new");
    let second = rig.ready();
    assert_eq!(second.current_folder(), rig.folder.join("src"));
    assert!(second.has_keyboard());
    assert_eq!(rig.titles(), ["src", "src"]);
    let title = rig.ui.gtk_window().title().unwrap();
    assert_eq!(title, "src — Gimbal Terminal");

    // From the first again, the next one goes between them.
    rig.command("tab.previous");
    assert_eq!(rig.ui.focused_id(), id_of(&first));
    assert!(first.has_keyboard());
    rig.command("tab.new");
    let third = rig.ready();
    let order = [&first, &third, &second].map(|terminal| id_of(terminal));
    assert_eq!(rig.ui.tab_ids(), order);

    // A folder that is gone by now is no place to start.
    third.run("mkdir gone && cd gone && rmdir ../gone");
    wait("the folder", || third.title() == "gone");
    rig.command("tab.new");
    assert_eq!(rig.ready().current_folder(), std::env::temp_dir());
}

#[gtk::test]
fn a_snippet_is_saved_changed_and_deleted() {
    let rig = Rig::new();
    let state = rig.ui.state().clone();
    let all = || state.shared.snippets.borrow().clone();
    let page = crate::snippets::page(&rig.ui);
    let rows = || {
        let list = page.last_child().expect("the list");
        list.observe_children().n_items()
    };
    assert_eq!(rows(), 1, "a line that says there are none");

    let can_save = |form: &crate::snippets::Form| form.dialog.is_response_enabled("save");
    let answer = |form: &crate::snippets::Form, response: &str| {
        form.dialog.emit_by_name::<()>("response", &[&response]);
        form.dialog.force_close();
    };
    let form = crate::snippets::ask(&rig.ui, None, "echo {{what}}");
    assert!(!can_save(&form), "it has no name yet");
    form.name.set_text(" Say it ");
    assert!(can_save(&form));
    form.command.set_text(" ");
    assert!(!can_save(&form));
    form.command.set_text("echo {{what}}");
    answer(&form, "save");
    form.name.set_text("Another");
    let form = crate::snippets::ask(&rig.ui, None, "ls");
    form.name.set_text("Say it");
    assert!(!can_save(&form), "there is one with this name");
    form.name.set_text("List");
    answer(&form, "save");
    let names: Vec<String> = all().into_iter().map(|it| it.name).collect();
    assert_eq!(names, ["Say it", "List"]);
    assert_eq!(rows(), 2, "the page goes along");

    let old = all()[0].clone();
    let form = crate::snippets::ask(&rig.ui, Some(old), "");
    assert_eq!(form.name.text(), "Say it");
    assert!(can_save(&form), "its own name isn't taken");
    form.name.set_text("Say more");
    answer(&form, "cancel");
    assert_eq!(all()[0].name, "Say it");
    let form = crate::snippets::ask(&rig.ui, Some(all()[0].clone()), "");
    form.name.set_text("Say more");
    answer(&form, "save");
    assert_eq!((all()[0].name.as_str(), all().len()), ("Say more", 2));

    let delete = || Invocation::new("snippet.delete").arg("name", "Say more".to_string());
    state.dispatch(Caller::Ui, delete());
    assert_eq!(rig.answer("cancel"), "echo what");
    assert_eq!(all().len(), 2);
    state.dispatch(Caller::Ui, delete());
    rig.answer("close");
    assert_eq!((all().len(), rows()), (1, 1));
    state.dispatch(Caller::Ui, delete());
    assert!(rig.dialog().is_none(), "it's gone");
}

#[gtk::test]
fn the_panel_opens_for_the_focused_terminal_and_closes_with_the_keyboard() {
    let rig = Rig::new();
    let first = rig.ready();
    rig.command("terminal.find-command");
    assert!(first.is_finding() && first.has_keyboard());
    // Another pane gets the keyboard, and the panel goes.
    rig.command("split.new-tile");
    let second = rig.ready();
    wait("the keyboard", || second.has_keyboard());
    assert!(!second.is_finding());
    rig.command("terminal.find-command");
    assert!(second.is_finding());
    // A program that takes the whole terminal takes it from the panel, too.
    second.run("printf '\\e[?1049h'; read x");
    wait("the program", || second.is_full_screen());
    assert!(!second.is_finding());
}

/// Kyle, Dec 25: the + button must make a tab, not a pane of the group.
#[gtk::test]
fn a_new_tab_is_a_tab_even_while_a_split_shows() {
    let rig = Rig::new();
    rig.command("split.new-tile");
    rig.ready();
    assert_eq!(rig.ui.columns().len(), 2);
    rig.command("tab.new");
    rig.ready();
    let views = rig.ui.group_views();
    assert_eq!(views.len(), 2);
    assert!(views[0].split && !views[0].active);
    assert!(views[1].active && !views[1].split);
    assert!(rig.ui.split_view.borrow().is_none());
}

/// Moving a terminal about must not disturb what runs in it.
#[gtk::test]
fn programs_run_on_while_their_panes_move() {
    let rig = Rig::new();
    let first = rig.start("sleep 1001");
    rig.command("split.new-tile");
    let second = rig.start("sleep 1002");
    rig.command("split.new-tile");
    let third = rig.start("sleep 1003");
    rig.settled();
    let before = shells(&rig);
    let id = |terminal: &Rc<TerminalTile>| id_of(terminal);
    assert_eq!(
        rig.ui.columns(),
        [vec![id(&first), id(&third)], vec![id(&second)]]
    );

    rig.command("split.add-column");
    assert_eq!(rig.ui.columns().len(), 3);
    rig.command("split.move-tile-left");
    rig.command("split.move-to-own-tab");
    rig.settled();
    assert_eq!(rig.titles(), ["Group 1", "sleep 1003"]);
    assert!(third.has_keyboard(), "it takes the keyboard along");
    rig.command("tab.previous");
    assert!(rig.ui.focused_terminal().has_keyboard());
    rig.command("split.move-to-own-tab");
    rig.settled();
    assert_eq!(rig.ui.group_views().len(), 3);

    // And together again, by their pills.
    for pill in 0..3 {
        rig.click(pill, true);
    }
    rig.command("group.split");
    rig.settled();
    assert_eq!(rig.titles(), ["Group 1"]);
    assert_eq!(rig.ui.tab_count(), 3);
    for terminal in [&first, &second, &third] {
        let command = terminal.running_command().unwrap();
        assert!(command.starts_with("sleep 100"), "{command}");
    }
    assert_eq!(shells(&rig).len(), before.len());
    assert!(shells(&rig).iter().all(|shell| before.contains(shell)));
}

#[gtk::test]
fn a_dropped_pane_and_a_pushed_border_change_the_columns() {
    let rig = Rig::new();
    for _ in 0..2 {
        rig.command("split.new-tile");
        rig.ready();
    }
    let [left, right] = &rig.ui.columns()[..] else {
        panic!("two columns");
    };
    let (moved, group) = (left[1], rig.ui.group_views()[0].id);
    assert!(
        rig.ui.split_drop(group, moved, Drop::NewColumn { at: 0 }),
        "it fits"
    );
    assert_eq!(
        rig.ui.columns(),
        [vec![moved], vec![left[0]], right.clone()]
    );
    assert_eq!(rig.ui.focused_id(), moved);

    let mut layout = rig.ui.model.borrow().groups[&group].layout.clone();
    layout.widths[0] = workspace::Width::Hand(700);
    rig.ui.split_sizes(group, layout.clone());
    assert_eq!(rig.ui.model.borrow().groups[&group].layout, layout);
    // Not for a layout it no longer has.
    rig.command("split.move-tile-right");
    rig.ui.split_sizes(group, layout.clone());
    assert_ne!(rig.ui.model.borrow().groups[&group].layout, layout);
}

#[gtk::test]
fn a_program_is_not_ended_without_a_question() {
    let rig = Rig::new();
    rig.command("tab.new");
    let terminal = rig.start("sleep 1000");
    rig.command("tab.close");
    assert_eq!(
        rig.answer("cancel"),
        "“sleep 1000” is still running. Closing ends it."
    );
    assert_eq!(rig.ui.tab_count(), 2);
    // The window asks too, and so does Quit. One question at a time.
    rig.ui.gtk_window().close();
    rig.command("tab.close");
    let body = rig.answer("cancel");
    assert!(body.contains("sleep 1000"), "{body}");
    assert!(rig.dialog().is_none() && !rig.ui.closing.get());
    rig.command("app.quit");
    rig.answer("cancel");
    assert_eq!(rig.ui.tab_count(), 2);

    let shell = terminal.shell().unwrap();
    drop(terminal);
    rig.command("tab.close");
    rig.answer("close");
    wait("the tab to go", || rig.ui.tab_count() == 1);
    wait("its programs to end", || processes(shell).is_empty());
    assert!(rig.ui.focused_terminal().has_keyboard());
    // Nothing runs in the other one, so it needs no question.
    rig.command("tab.close");
    wait("the window to go", || !rig.ui.gtk_window().is_visible());
    assert!(rig.dialog().is_none());
}

#[gtk::test]
fn closing_a_group_always_asks_and_names_what_runs() {
    let rig = Rig::new();
    rig.command("tab.new");
    rig.ready();
    rig.command("split.new-tile");
    rig.ready();
    rig.command("group.close");
    assert_eq!(rig.answer("cancel"), "This closes its 2 panes.");
    rig.start("sleep 1000");
    // Its ✕ works from another tab, and leaves that one alone.
    rig.click(0, false);
    let here = rig.ui.focused_id();
    let group = rig.ui.group_views()[1].id;
    rig.ui.close_pill(group);
    let body = rig.answer("close");
    assert!(body.starts_with("This closes its 2 panes."), "{body}");
    assert!(body.contains("“sleep 1000” is still running"), "{body}");
    wait("the group to go", || rig.ui.tab_count() == 1);
    assert_eq!(rig.ui.focused_id(), here);

    rig.command("split.new-tile");
    rig.ready();
    rig.command("group.close");
    let body = rig.answer("close");
    assert_eq!(body, "This closes the window and its 2 panes.");
    wait("the window to go", || !rig.ui.gtk_window().is_visible());
}

#[gtk::test]
fn a_shell_that_ends_takes_only_its_own_place() {
    let rig = Rig::new();
    let first = rig.ready();
    rig.command("split.new-tile");
    let second = rig.ready();
    rig.settled();
    rig.command("tab.new");
    let third = rig.ready();

    // Behind another tab.
    second.run("exit");
    wait("the pane to go", || rig.ui.tab_count() == 2);
    assert_eq!(rig.ui.focused_id(), id_of(&third));
    assert!(third.has_keyboard());
    // In front, beside the one with the keyboard.
    rig.click(0, false);
    rig.command("split.new-tile");
    let fourth = rig.ready();
    rig.settled();
    rig.command("split.focus-left");
    assert!(first.has_keyboard());
    fourth.run("exit");
    wait("the split to end", || {
        rig.ui.group_views().iter().all(|view| !view.split)
    });
    rig.settled();
    assert_eq!(rig.ui.area.first_child(), Some(first.widget()));
    assert!(first.has_keyboard());
    // The last ones, and the window with them.
    first.run("exit");
    wait("the tab to go", || rig.ui.tab_count() == 1);
    assert!(third.has_keyboard());
    let state = rig.ui.state.clone();
    third.run("exit");
    wait("the window to go", || !rig.ui.gtk_window().is_visible());
    drop(state);
}

#[gtk::test]
fn closing_the_window_leaves_no_process_behind() {
    let rig = Rig::new();
    rig.start("sleep 1000");
    rig.command("split.new-tile");
    rig.start("sleep 1000 | sleep 1000");
    let shells = shells(&rig);
    assert_eq!(shells.len(), 2);
    wait("them all", || processes(shells[1]).len() == 3);
    rig.command("app.quit");
    let body = rig.answer("close");
    assert!(body.starts_with("2 programs are still running."), "{body}");
    wait("the end of them all", || {
        shells.iter().all(|shell| processes(*shell).is_empty())
    });
}

/// One question for all windows. A Cancel closes none of them.
#[gtk::test]
fn quitting_asks_once_for_every_window() {
    let rig = Rig::new();
    rig.start("sleep 1000");
    let state = rig.ui.state.clone();
    let idle = state.new_window(Start::shell(&rig.folder));
    let other = state.new_window(Start::shell(&rig.folder));
    let terminal = other.focused_terminal();
    wait("a prompt", || terminal.is_ready());
    terminal.run("sleep 2000");
    wait("its name", || terminal.title() == "sleep 2000");
    drop(terminal);

    // The window used last asks.
    state.note_focused(&rig.ui);
    rig.command("app.quit");
    let body = rig.answer("cancel");
    assert!(body.starts_with("2 programs are still running."), "{body}");
    let open = || [&rig.ui, &idle, &other].map(|ui| ui.gtk_window().is_visible());
    assert_eq!(open(), [true, true, true]);
    rig.command("app.quit");
    rig.answer("close");
    wait("all windows to go", || open() == [false, false, false]);
}

/// A name can change at any time. What the person is doing goes on.
#[gtk::test]
fn a_new_name_leaves_the_pills_and_an_open_menu_alone() {
    let rig = Rig::new();
    let terminal = rig.ready();
    rig.command("tab.new");
    rig.ready();
    let pill = |index| rig.ui.header.pill(index);
    let before = pill(0);
    let group = rig.ui.group_views()[0].id;
    rig.ui.pill_menu(group, &before, 1.0, 1.0);
    let menu = before
        .last_child()
        .and_downcast::<gtk::Popover>()
        .expect("the menu hangs on the pill");
    wait("the menu", || menu.is_mapped());
    let strip = rig.ui.header.strip_width();
    let command = "sleep 1000; echo MWMWMWMWMWMWMWMWMWMWMW";
    terminal.run(command);
    wait("its name", || rig.titles()[0] == command);
    assert_eq!(pill(0), before, "the same pill");
    assert_eq!(rig.ui.header.strip_width(), strip, "the + button stays");
    assert_eq!(before.tooltip_text().unwrap(), terminal.tooltip());
    assert!(menu.is_mapped());
}

/// The buttons in a widget, by what they say.
fn buttons(widget: &gtk::Widget) -> Vec<(String, gtk::Button)> {
    let mut found = Vec::new();
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && let Some(label) = button.child().and_downcast::<gtk::Label>()
    {
        found.push((label.text().to_string(), button.clone()));
    }
    let mut child = widget.first_child();
    while let Some(it) = child {
        found.extend(buttons(&it));
        child = it.next_sibling();
    }
    found
}

#[gtk::test]
fn the_menu_of_the_output_has_the_link_under_it() {
    use crate::terminal::links::Leads;

    let rig = Rig::new();
    let terminal = rig.ready();
    terminal.run("echo src https://example.org");
    wait("it", || {
        terminal.block_ids().len() == 1 && terminal.is_ready()
    });
    let output = terminal.output_widget();
    let menu_at = |column: usize| {
        let (x, y) = terminal.point_on(0, 0, column);
        rig.ui
            .terminal_menu(rig.ui.focused_id(), x as i32, y as i32);
        let menu = || output.last_child().and_downcast::<gtk::Popover>();
        wait("the menu", || menu().is_some_and(|menu| menu.is_mapped()));
        menu().expect("a menu")
    };
    let labels = |menu: &gtk::Popover| -> Vec<String> {
        let all = buttons(menu.upcast_ref()).into_iter();
        all.map(|(label, _)| label).take(2).collect()
    };
    let click = |menu: &gtk::Popover, name: &str| {
        let all = buttons(menu.upcast_ref());
        let (_, button) = all.iter().find(|(label, _)| label == name).expect("it");
        button.emit_clicked();
        wait("no menu", || menu.parent().is_none());
    };
    let opened = &rig.ui.state().shared.opened;
    let menu = menu_at(1);
    assert_eq!(labels(&menu), ["Open Folder", "Copy Path"]);
    click(&menu, "Open Folder");
    wait("it", || !opened.borrow().is_empty());
    assert_eq!(opened.take(), [Leads::Folder(rig.folder.join("src"))]);
    let menu = menu_at(8);
    assert_eq!(labels(&menu), ["Open Link", "Copy Link"]);
    click(&menu, "Copy Link");
    let clipboard = output.clipboard();
    let is_copied = || {
        let content = clipboard.content();
        let text = content.and_then(|it| it.value(glib::Type::STRING).ok());
        text.and_then(|it| it.get::<String>().ok()).as_deref() == Some("https://example.org")
    };
    wait("the copy", is_copied);
    let menu = menu_at(3);
    assert_eq!(labels(&menu), ["Copy", "Paste"], "there is a blank");
    menu.popdown();
    wait("no menu", || menu.parent().is_none());
    // As a shortcut, with the pointer nowhere near.
    rig.command("link.open");
    pass(Duration::from_millis(50));
    assert!(opened.borrow().is_empty());
}

#[gtk::test]
fn groups_can_be_named_and_joined() {
    let rig = Rig::new();
    for _ in 0..2 {
        rig.command("tab.new");
        rig.ready();
    }
    rig.command("group.split");
    assert_eq!(rig.ui.group_views().len(), 3, "nothing is selected");
    let add = |index: i64| {
        let command = Invocation::new("group.add-tab").arg("index", index);
        rig.ui.state.dispatch(Caller::Ui, command);
    };
    add(0);
    let name = Invocation::new("group.rename").arg("name", "servers");
    rig.ui.state.dispatch(Caller::Ui, name);
    assert_eq!(rig.titles()[0], "servers");
    assert_eq!(rig.ui.group_views().len(), 2);
    add(0);
    assert_eq!(rig.ui.group_views().len(), 2, "it is there already");
    let tooltip = &rig.ui.group_views()[0].tooltip;
    assert!(tooltip.starts_with("servers (2 panes)\n• "), "{tooltip}");
}

/// A new pane is laid out twice. The shell must not start in the first, tiny
/// size: what a start-up file prints would be squeezed into it.
#[gtk::test]
fn a_shell_starts_with_room_to_print() {
    let rig = Rig::new();
    std::fs::write(rig.folder.join(".bashrc"), "stty size >> sizes\n").unwrap();
    for command in ["split.new-tile", "split.new-tile", "tab.new"] {
        rig.command(command);
        rig.ready();
    }
    let sizes = std::fs::read_to_string(rig.folder.join("sizes")).unwrap();
    let mut count = 0;
    for line in sizes.lines() {
        let (rows, columns) = line.split_once(' ').expect("two numbers");
        let (rows, columns): (u32, u32) = (rows.parse().unwrap(), columns.parse().unwrap());
        assert!(rows >= 4 && columns >= 20, "{sizes}");
        count += 1;
    }
    assert_eq!(count, 3, "{sizes}");
}

#[gtk::test]
fn text_size_changes_what_the_programs_are_told() {
    let rig = Rig::new();
    let terminal = rig.ready();
    // The compositor sizes the window after it has opened.
    let size = || terminal.size();
    let mut before = None;
    while before != size() {
        before = size();
        pass(Duration::from_millis(100));
    }
    let before = before.unwrap();
    for _ in 0..5 {
        rig.command("view.text-zoom-in");
    }
    wait("fewer columns", || {
        terminal.size().unwrap().cols < before.cols
    });
    rig.command("view.text-zoom-reset");
    wait("as before", || size() == Some(before));
}

/// Every menu and every page opens, at both ends of the sizes.
#[gtk::test]
fn the_menus_and_the_settings_open() {
    let rig = Rig::new();
    rig.command("split.new-tile");
    rig.ready();
    for (scale, text) in [(1.0, 1.0), (0.5, 0.75), (2.0, 2.0)] {
        rig.ui.state.set_scale(scale);
        rig.ui.state.set_ui_text_size(text);
        rig.settled();
        let menu = rig.ui.header.open_menu();
        wait("the menu", || menu.is_mapped());
        menu.popdown();
        wait("no menu", || !menu.is_mapped());
        wait("the keyboard", || rig.ui.focused_terminal().has_keyboard());
        wait("it to be taken apart", || menu.parent().is_none());
        let left = rig.ui.header.menu_button().state_flags();
        assert!(!left.contains(gtk::StateFlags::FOCUS_VISIBLE), "{left:?}");
        rig.command("app.settings");
        wait("the settings", || rig.dialog().is_some());
        let dialog = rig.dialog().unwrap();
        assert_eq!(dialog.title(), "Settings");
        let terminal = rig.ui.focused_terminal();
        assert!(!terminal.has_keyboard());
        dialog.force_close();
        wait("the keyboard", || terminal.has_keyboard());
    }
}

#[test]
fn a_key_like_ctrl_counts_as_soon_as_it_is_pressed() {
    let none = gdk::ModifierType::empty();
    let ctrl = gdk::ModifierType::CONTROL_MASK;
    let both = ctrl | gdk::ModifierType::SHIFT_MASK;
    let after = |key, pressed, before| held_after(key, pressed, before);
    assert_eq!(after(gdk::Key::Control_L, true, none), ctrl);
    assert_eq!(after(gdk::Key::Shift_R, true, ctrl), both);
    assert_eq!(after(gdk::Key::Shift_L, false, both), ctrl);
    assert_eq!(after(gdk::Key::Control_R, false, ctrl), none);
    assert_eq!(after(gdk::Key::c, true, ctrl), ctrl);
}

#[test]
fn the_question_names_what_runs() {
    assert_eq!(
        running_body(&["vim notes".to_string()]),
        "“vim notes” is still running. Closing ends it."
    );
    assert_eq!(
        running_body(&["top".to_string(), "ssh host".to_string()]),
        "2 programs are still running. Closing ends them:\n• top\n• ssh host"
    );
}

#[test]
fn what_cannot_be_done_is_said_in_a_sentence() {
    let sentences = [
        WorkspaceError::NotEnoughTabs { selected: 0 },
        WorkspaceError::GroupNotSplit,
        WorkspaceError::AlreadyInGroup,
    ]
    .map(|error| sentence(&error));
    assert_eq!(
        sentences,
        [
            "Select two or more tabs first: hold Ctrl and click them",
            "This tab has only one pane",
            "The tab is already in that group"
        ]
    );
}

#[test]
fn a_terminal_that_goes_leaves_the_focus_where_it_was() {
    let id = TabId::from_raw;
    let mut model = workspace::Window::new(id(1));
    model.add_standalone(id(2), None);
    model.add_standalone(id(3), None);
    model.focus_tab(id(1)).unwrap();
    remove_tile(&mut model, id(2)).unwrap();
    assert_eq!(
        (model.focused_tab, model.order()),
        (id(1), vec![id(1), id(3)])
    );
    // The same out of a split.
    model.show_in_new_tile(id(4)).unwrap();
    model.show_in_new_tile(id(5)).unwrap();
    model.focus_tab(id(1)).unwrap();
    remove_tile(&mut model, id(4)).unwrap();
    assert_eq!(model.focused_tab, id(1));
    // From the one that has it, it moves to a neighbour.
    remove_tile(&mut model, id(1)).unwrap();
    assert_eq!(model.focused_tab, id(5));
    model.check_invariants().unwrap();
    remove_tile(&mut model, id(5)).unwrap();
    assert!(remove_tile(&mut model, id(3)).is_err(), "the last one");
}

/// `gimbal-terminal -e`: the window is the program's, and goes with it.
#[gtk::test]
fn a_window_for_a_program_goes_when_that_ends_well() {
    let rig = Rig::new();
    let state = rig.ui.state();
    let start = |script: &str| {
        let exit = Rc::new(Cell::new(None));
        let program = crate::terminal::Program {
            arguments: ["sh", "-c", script].map(Into::into).to_vec(),
            exit: exit.clone(),
        };
        let start = Start {
            program: Some(program),
            ..Start::shell(&rig.folder)
        };
        (state.new_window(start), exit)
    };
    let (well, exit) = start("exit 0");
    wait("the window to go", || well.is_gone());
    assert_eq!(exit.get(), Some(0));

    let (badly, exit) = start("exit 3");
    wait("the end", || exit.get() == Some(3));
    pass(std::time::Duration::from_millis(50));
    assert!(!badly.is_gone() && badly.running().is_empty());
    assert_eq!(badly.focused_terminal().title(), "sh");
    // Another terminal in it is a shell, and the window stays for that.
    badly.new_tab();
    wait("a shell", || badly.focused_terminal().is_ready());
    badly.close_now(&[badly.tab_ids()[0]]);
    assert!(!badly.is_gone());
    badly.close_at_once();
}
