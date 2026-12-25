// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding text in all tabs, with real shells in several tabs and windows.

use super::*;

impl Rig {
    /// Run something here, and wait until it's over.
    #[track_caller]
    fn print(&self, command: &str) -> Rc<TerminalTile> {
        let terminal = self.ready();
        let before = terminal.block_ids().len();
        terminal.run(command);
        wait(command, || {
            terminal.block_ids().len() > before && terminal.is_ready()
        });
        terminal
    }

    /// Look for this, and wait until everything has been searched.
    #[track_caller]
    fn find(&self, text: &str) {
        self.ui.find.entry.set_text(text);
        wait("the search", || {
            self.ui.find.turn.borrow().is_none() && self.ui.find.pause.borrow().is_none()
        });
    }

    /// The rows, each with its heading if it has one.
    fn listed(&self) -> Vec<(String, String)> {
        let rows = self.ui.find.rows.rows().into_iter();
        rows.map(|row| (row.about, row.text)).collect()
    }

    fn said(&self) -> String {
        let count = &self.ui.find.count;
        assert!(count.get_visible());
        count.text().into()
    }

    fn selected(&self) -> Option<String> {
        self.ui.focused_terminal().selected_text()
    }
}

#[gtk::test]
fn text_is_found_in_every_tab_and_window_and_shows_behind_the_panel() {
    let rig = Rig::new();
    let first = rig.print("echo needle one; seq 300; echo a Needle more");
    rig.command("tab.new");
    let second = rig.print("printf 'nothing\\nhay needle hay\\n'");
    rig.command("tab.new");
    let third = rig.print("true needle");
    let other = rig
        .ui
        .state()
        .clone()
        .new_window(Start::shell(&rig.folder.join("src")));
    let fourth = other.focused_terminal();
    wait("a prompt", || fourth.is_ready());
    fourth.run("echo needle elsewhere");
    wait("it", || fourth.block_ids().len() == 1 && fourth.is_ready());

    rig.ui.find_text();
    assert!(rig.ui.find.has_focus());
    rig.find("n");
    assert_eq!(rig.listed(), [], "one letter is everywhere");
    rig.find("NEEDLE");
    assert_eq!(rig.said(), "Found 9 times, in 4 commands");
    let folder = crate::terminal::short(&rig.folder);
    let rows = rig.listed();
    let lines: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
    assert_eq!(
        lines,
        [
            "true needle",
            "echo needle one; seq 300; echo a Needle more",
            "echo needle one; seq 300; echo a Needle more",
            "needle one",
            "a Needle more",
            "printf 'nothing\\nhay needle hay\\n'",
            "hay needle hay",
            "echo needle elsewhere",
            "needle elsewhere"
        ]
    );
    assert_eq!(rows[0].0, format!("true needle · {folder} · just now"));
    assert!(rows[1].0.contains(" (4 times) · ") && rows[2].0.is_empty());
    let elsewhere = format!(" (2 times) · {folder}/src · just now · in another window");
    assert!(rows[7].0.ends_with(&elsewhere), "{:?}", rows[7]);

    // The first one shows by itself. It's the command, so that is selected.
    assert_eq!(rig.ui.focused_id(), id_of(&third));
    assert_eq!(rig.selected().as_deref(), Some("true needle"));
    assert!(rig.ui.find.has_focus(), "typing goes on in the panel");
    // Down to one in another tab, above what shows there.
    for _ in 0..3 {
        rig.ui.choose_found(1);
    }
    assert_eq!(rig.ui.focused_id(), id_of(&first));
    wait("the first one", || {
        rig.selected().as_deref() == Some("needle")
    });
    assert!(!first.follows());
    assert!(rig.ui.find.has_focus());
    // And back out again: everything is as it was.
    rig.ui.leave_find();
    assert!(!rig.ui.find.is_open());
    assert_eq!(rig.ui.focused_id(), id_of(&third));
    assert!(third.has_keyboard() && third.follows() && first.follows());
    assert_eq!((rig.selected(), first.selected_text()), (None, None));

    // The same text is there the next time, and this time it's taken.
    rig.ui.find_text();
    assert_eq!(rig.ui.find.entry.text(), "NEEDLE");
    rig.find("needle hay");
    assert_eq!(rig.said(), "Found 2 times, in one command");
    rig.ui.find_text();
    wait("the second one", || {
        second.selected_text().as_deref() == Some("needle hay")
    });
    rig.ui.go_to_chosen();
    assert!(!rig.ui.find.is_open());
    assert_eq!(rig.ui.focused_id(), id_of(&second));
    assert!(second.has_keyboard());
    assert_eq!(rig.selected().as_deref(), Some("needle hay"));
    // What is selected is what one looks for next, and from there.
    rig.ui.find_text();
    assert_eq!(rig.ui.find.entry.text(), "needle hay");
    rig.find("needle hay");
    assert_eq!(rig.ui.find.rows.chosen(), Some(1));
    rig.find("not there");
    assert_eq!(rig.said(), "Nothing was found.");
    rig.ui.go_to_chosen();
    assert!(rig.ui.find.is_open(), "there is nowhere to go");
    rig.ui.leave_find();

    // One in the other window shows there, and the panel stays here.
    rig.ui.find_text();
    rig.find("elsewhere");
    assert_eq!(
        fourth.selected_text().as_deref(),
        Some("echo needle elsewhere")
    );
    assert!(rig.ui.find.has_focus());
    rig.ui.leave_find();
    assert_eq!(fourth.selected_text(), None);
    other.gtk_window().destroy();
}

#[gtk::test]
fn a_folded_block_is_opened_for_what_is_in_it() {
    let rig = Rig::new();
    let terminal = rig.print("echo a needle");
    let block = terminal.block_ids()[0];
    terminal.act_on(block, || terminal.fold_block());
    let is_folded = || terminal.is_folded(block);
    assert!(is_folded());
    rig.ui.find_text();
    rig.find("needle");
    assert!(is_folded(), "the command is above the fold");
    rig.ui.choose_found(1);
    assert!(!is_folded());
    rig.ui.leave_find();
    assert!(is_folded());
    rig.ui.find_text();
    rig.find("a needle");
    rig.ui.choose_found(1);
    rig.ui.go_to_chosen();
    assert!(!is_folded(), "one is there now");
}

#[gtk::test]
fn a_place_is_brought_into_sight_wherever_it_is() {
    let rig = Rig::new();
    let terminal = rig.print("seq 1000 1999");
    rig.print("seq 2000 2999");
    for (text, block) in [
        ("1000", 0),
        ("1500", 0),
        ("1999", 0),
        ("2000", 1),
        ("2500", 1),
    ] {
        rig.ui.find_text();
        rig.find(text);
        // The first one is in the command, for some.
        let id = *terminal.block_ids().iter().rev().nth(block).unwrap();
        while terminal.selected_text().as_deref() != Some(text) {
            rig.ui.choose_found(1);
        }
        let (top, bottom) = terminal.where_selected().expect("a selection");
        let height = f64::from(terminal.output_widget().height());
        assert!(top >= 0.0 && bottom <= height, "{text}: {top} {bottom}");
        assert!(terminal.shows(id), "{text}");
        rig.ui.go_to_chosen();
    }
    // A program that goes on prints on while one looks at something above.
    terminal.run("for i in 1 2 3 4 5 6; do seq 3000 3100; sleep 0.05; done");
    rig.ui.find_text();
    rig.find("2222");
    assert_eq!(rig.selected().as_deref(), Some("2222"));
    let at = terminal.where_selected();
    wait("the end", || terminal.is_ready());
    assert_eq!(terminal.where_selected(), at);
    rig.ui.leave_find();
}

#[gtk::test]
fn a_click_or_another_command_closes_the_panel_and_one_stays_there() {
    let rig = Rig::new();
    let first = rig.print("echo needle one");
    rig.command("tab.new");
    rig.print("echo two");
    rig.ui.find_text();
    rig.find("needle");
    assert_eq!(rig.ui.focused_id(), id_of(&first));
    rig.ui.close_find();
    rig.ui.focus_terminal();
    assert_eq!(rig.ui.focused_id(), id_of(&first));
    assert!(first.has_keyboard());
    // The keyboard goes somewhere else by itself.
    rig.ui.find_text();
    first.focus();
    wait("it to close", || !rig.ui.find.is_open());
    // A terminal that is closed in the meantime can't be gone to.
    rig.command("tab.next");
    rig.ui.find_text();
    rig.find("needle");
    rig.ui.leave_find();
    rig.ui.find_text();
    rig.find("needle");
    rig.ui.close_now(&[id_of(&first)]);
    rig.ui.choose_found(1);
    rig.ui.go_to_chosen();
    assert_eq!(rig.ui.tab_count(), 1);
    rig.ui.leave_find();
}

#[gtk::test]
fn the_window_goes_on_while_a_long_output_is_searched() {
    let rig = Rig::new();
    let terminal = rig.print("seq -f 'line %.0f of a long output that takes a while' 100000");
    rig.ui.find_text();
    rig.ui.find.entry.set_text("line 77777 ");
    let mut longest = Duration::ZERO;
    let context = glib::MainContext::default();
    while rig.ui.find.turn.borrow().is_some() {
        let start = std::time::Instant::now();
        context.iteration(false);
        longest = longest.max(start.elapsed());
    }
    assert!(longest < Duration::from_millis(100), "{longest:?}");
    rig.find("line 77777 ");
    assert_eq!(rig.said(), "Found once");
    assert_eq!(terminal.selected_text().as_deref(), Some("line 77777"));
    // Everywhere is too much for a list.
    rig.find("long output");
    assert!(
        rig.said()
            .starts_with("Found 100,001 times, in one command. 200 are listed")
    );
    assert!(rig.listed()[0].0.contains("(the last 200 of 100,001)"));
    rig.ui.leave_find();
}
