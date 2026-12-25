// SPDX-License-Identifier: GPL-3.0-or-later
//! What helps while a command is written: Tab, the grey rest, what is said about a
//! command, the panel, and snippets. All with real bash.

use super::*;
use gterm_core::snippets::Snippet;

const SHIFT: gdk::ModifierType = gdk::ModifierType::SHIFT_MASK;

impl Rig {
    /// As if typed at the end.
    fn write(&self, text: &str) {
        let buffer = self.tile.view.buffer();
        buffer.set_text(text);
        buffer.place_cursor(&buffer.end_iter());
    }

    fn type_more(&self, text: &str) {
        self.tile
            .view
            .emit_by_name::<()>("insert-at-cursor", &[&text]);
    }

    fn key(&self, key: gdk::Key) -> bool {
        self.tile.typing_key(key, NONE)
    }

    /// Write this, press Tab, and wait for what comes of it.
    #[track_caller]
    fn tab(&self, text: &str, expected: &str) {
        self.write(text);
        assert!(self.key(gdk::Key::Tab), "{text:?}");
        wait(expected, || self.box_text() == expected);
    }

    fn listed(&self) -> Vec<String> {
        let rows = self.tile.completion.rows.rows();
        let is_open = self.tile.completion.is_open();
        assert_eq!(self.tile.completion.frame.get_visible(), is_open);
        rows.into_iter()
            .filter(|_| is_open)
            .map(|row| row.text)
            .collect()
    }

    fn found(&self) -> Vec<(String, String)> {
        let rows = self.tile.finder.rows.rows().into_iter();
        rows.map(|row| (row.text, row.about)).collect()
    }

    fn selected_in_box(&self) -> Option<String> {
        let buffer = self.tile.view.buffer();
        let (start, end) = buffer.selection_bounds()?;
        Some(buffer.text(&start, &end, false).to_string())
    }

    fn explained(&self) -> String {
        let label = Some(&self.tile.explanation.label).filter(|label| label.get_visible());
        label.map_or_else(String::new, |label| label.text().into())
    }
}

#[gtk::test]
fn tab_writes_the_only_one_and_lists_several() {
    let rig = Rig::new();
    rig.run("complete -W 'alpha alpine beta' thing; mkdir -p 'my dir/in' Docs; touch 'my file'");
    let blocks = rig.blocks().len();
    rig.tab("thing b", "thing beta ");
    rig.tab("cat my\\ f", r"cat my\ file ");
    rig.tab("cat 'my f", "cat 'my file' ");
    rig.tab("cd my\\ d", r"cd my\ dir/");
    rig.tab("cd ~/doc", "cd ~/Docs/");
    rig.tab("echo $HOM", "echo $HOME");
    rig.tab("ls | thing b", "ls | thing beta ");
    rig.tab("for i in 1; do\n  thing b", "for i in 1; do\n  thing beta ");
    assert_eq!(rig.listed(), [""; 0]);

    // What several have in common, and a list of them.
    rig.tab("thing a", "thing alp");
    wait("the list", || rig.listed() == ["alpha", "alpine"]);
    assert!(rig.box_focused(), "typing goes on in the box");
    rig.type_more("i");
    assert_eq!(rig.listed(), ["alpine"]);
    assert!(
        rig.key(gdk::Key::Return),
        "Enter takes it, and runs nothing"
    );
    assert_eq!(
        (rig.box_text().as_str(), rig.listed().len()),
        ("thing alpine ", 0)
    );

    rig.tab("thing a", "thing alp");
    wait("the list", || rig.listed().len() == 2);
    assert!(rig.key(gdk::Key::Down) && rig.key(gdk::Key::Tab));
    assert_eq!(rig.box_text(), "thing alpine ");
    rig.tab("thing a", "thing alp");
    wait("the list", || rig.listed().len() == 2);
    assert!(rig.key(gdk::Key::Escape));
    assert_eq!(
        (rig.box_text().as_str(), rig.listed().len()),
        ("thing alp", 0)
    );
    // A click in the list is for the list. Anywhere else it closes it.
    rig.tab("thing a", "thing alp");
    wait("the list", || rig.listed().len() == 2);
    let place = |widget: &gtk::Box| {
        let bounds = widget.compute_bounds(&rig.tile.frame).expect("its place");
        (f64::from(bounds.x()), f64::from(bounds.y()))
    };
    let (x, y) = place(&rig.tile.completion.frame);
    rig.tile.clicked_at(x + 2.0, y + 2.0);
    assert_eq!(rig.listed().len(), 2);
    rig.tile.clicked_at(x + 2.0, y - 2.0);
    assert_eq!((rig.listed().len(), rig.box_focused()), (0, true));
    // Letters taken back bring others back, and a new word ends it.
    rig.write("thing alp");
    rig.key(gdk::Key::Tab);
    wait("the list", || rig.listed().len() == 2);
    let buffer = rig.tile.view.buffer();
    for _ in 0..3 {
        buffer.backspace(&mut buffer.end_iter(), true, true);
    }
    wait("all three", || rig.listed() == ["alpha", "alpine", "beta"]);
    rig.type_more(" ");
    assert_eq!(rig.listed().len(), 0);

    assert_eq!(rig.blocks().len(), blocks, "and nothing of it is a command");
}

#[gtk::test]
fn tab_goes_from_folder_to_folder_and_says_when_there_is_nothing() {
    let rig = Rig::new();
    rig.run("mkdir -p a/one a/two a/two/in; touch a/three; complete -r");
    rig.tab("ls a/", "ls a/");
    wait("the list", || rig.listed() == ["one/", "three", "two/"]);
    rig.type_more("tw");
    assert_eq!(rig.listed(), ["two/"]);
    // The next folder by hand: the list goes along.
    rig.type_more("o/");
    wait("what is in it", || rig.listed() == ["in/"]);
    rig.key(gdk::Key::Return);
    assert_eq!(rig.box_text(), "ls a/two/in/");
    rig.write("ls a/xyz");
    rig.key(gdk::Key::Tab);
    wait("the news", || rig.explained() == "Nothing fits here.");
    assert_eq!(rig.box_text(), "ls a/xyz");
    // At the start of a line of several it makes room, as in an editor.
    rig.write("if true; then\n");
    assert!(!rig.key(gdk::Key::Tab));
    rig.write("");
    assert!(rig.key(gdk::Key::Tab), "but not in an empty box");
    assert_eq!(rig.box_text(), "");
}

#[gtk::test]
fn while_a_program_runs_files_can_still_be_completed() {
    let rig = Rig::new();
    rig.run("touch notes.txt");
    rig.send("read x");
    wait("the keyboard", || rig.output_focused());
    rig.tab("cat no", "cat notes.txt ");
    rig.write("ec");
    rig.key(gdk::Key::Tab);
    assert_eq!(
        rig.explained(),
        "Bash is busy. Only files can be completed now."
    );
    assert_eq!(rig.running_text(), "", "and none of it reaches the program");
    rig.type_text("\n");
    wait("the end", || rig.is_waiting());
}

#[gtk::test]
fn what_is_typed_while_bash_looks_still_counts() {
    let rig = Rig::new();
    rig.run("_slow() { sleep 0.2; COMPREPLY=(alpha alpine beta); }; complete -F _slow slow");
    rig.write("slow a");
    rig.key(gdk::Key::Tab);
    rig.type_more("lpi");
    wait("the right one", || rig.box_text() == "slow alpine ");
    // With another word there is nothing to do any more.
    rig.write("slow a");
    rig.key(gdk::Key::Tab);
    rig.type_more("lpha x");
    pass(Duration::from_millis(350));
    assert_eq!(
        (rig.box_text().as_str(), rig.listed().len()),
        ("slow alpha x", 0)
    );
    // A command that is run in the meantime runs at once.
    rig.write("slow a");
    rig.key(gdk::Key::Tab);
    let start = Instant::now();
    rig.run("echo quick");
    assert!(
        start.elapsed() < Duration::from_millis(150),
        "{:?}",
        start.elapsed()
    );
}

#[gtk::test]
fn the_rest_of_a_command_shows_in_grey_and_can_be_taken() {
    let rig = Rig::new();
    let view = &rig.tile.view;
    rig.run("echo one two");
    rig.run("echo other");
    rig.write("echo o");
    assert_eq!(view.rest(), "ther");
    rig.type_more("n");
    assert_eq!(view.rest(), "e two");
    assert_eq!(rig.box_text(), "echo on", "it's no part of the text");
    let buffer = view.buffer();
    buffer.place_cursor(&buffer.iter_at_offset(2));
    assert_eq!(view.rest(), "", "only at the end");
    assert!(!rig.key(gdk::Key::Right), "and there the arrow is an arrow");
    buffer.place_cursor(&buffer.end_iter());
    assert!(rig.key(gdk::Key::Right));
    assert_eq!(
        (rig.box_text().as_str(), view.rest().as_str()),
        ("echo one two", "")
    );
    rig.write("echo on");
    assert!(rig.key(gdk::Key::End));
    assert_eq!(rig.box_text(), "echo one two");
    for nothing in ["", " echo", "xyz", "echo one two"] {
        rig.write(nothing);
        assert_eq!(view.rest(), "", "{nothing:?}");
    }
    // Several lines show as one, and are taken whole.
    rig.run("for i in 1; do\n  echo $i\ndone");
    rig.write("for i");
    assert_eq!(view.shown_rest(), " in 1; do …");
    rig.key(gdk::Key::Right);
    assert_eq!(rig.box_text(), "for i in 1; do\n  echo $i\ndone");
    // What ran here comes before what is newer. A folder that isn't here isn't
    // suggested.
    rig.run("mkdir sub; cd sub");
    rig.run("echo of sub");
    rig.write("echo o");
    assert_eq!(view.rest(), "f sub");
    rig.run("cd ..");
    rig.write("echo o");
    assert_eq!(view.rest(), "ther");
    rig.run("cd sub");
    rig.run("cd ..");
    rig.write("cd s");
    wait("the folder", || view.rest() == "ub");
    rig.run("mkdir gone");
    rig.run("cd gone");
    rig.run("cd ..; rmdir gone");
    rig.write("cd g");
    pass(Duration::from_millis(100));
    assert_eq!(view.rest(), "");

    rig.tile.shared.suggests.set(false);
    rig.tile.settings_changed();
    rig.write("echo o");
    assert_eq!(view.rest(), "");
}

#[gtk::test]
fn a_command_is_explained_while_it_is_written() {
    let rig = Rig::new();
    rig.write("tar");
    wait("the command", || rig.explained() == "Archiving utility");
    rig.type_more(" -x");
    wait("the option", || {
        rig.explained() == "-x, --extract  Extract files from an archive"
    });
    rig.type_more("f");
    wait("the next one", || {
        rig.explained() == "-f, --file  Use this archive"
    });
    rig.type_more(" a.tar");
    wait("the command", || rig.explained() == "Archiving utility");
    // It gives way to the text.
    let room = || {
        let view = &rig.tile.view;
        let end = view.iter_location(&view.buffer().end_iter()).x();
        rig.tile.explanation.label.margin_start() - end
    };
    let mut hid = false;
    for _ in 0..160 {
        rig.type_more("b");
        assert!(rig.explained().is_empty() || room() > 0);
        hid |= rig.explained().is_empty();
    }
    assert!(hid);
    rig.write("git commit --amend");
    wait("the option", || {
        rig.explained() == "--amend  Replace the last commit"
    });
    rig.write("");
    assert_eq!(rig.explained(), "");
    rig.write("no-such-command -x");
    pass(Duration::from_millis(300));
    assert_eq!(rig.explained(), "");
    rig.tile.shared.explains.set(false);
    rig.tile.settings_changed();
    rig.write("tar");
    pass(Duration::from_millis(300));
    assert_eq!(rig.explained(), "");
    assert_eq!(rig.blocks().len(), 0);
}

#[gtk::test]
fn examples_go_into_the_box_with_places_to_fill_in() {
    let rig = Rig::new();
    rig.write("ls | tar x | cat");
    let buffer = rig.tile.view.buffer();
    buffer.place_cursor(&buffer.iter_at_offset(8));
    rig.tile.show_help();
    wait("the panel", || rig.tile.finder.is_open());
    let heading = ("tar".to_string(), "Archiving utility".to_string());
    assert_eq!(rig.tile.finder.heading(), Some(heading));
    assert!(rig.tile.finder.manual.get_visible());
    assert_eq!(rig.found()[0].0, "Extract an archive");
    assert_eq!(rig.found()[1].1, "tar tf path/to/a.tar");
    rig.tile.finder.entry.set_text("list");
    wait("the one", || rig.found().len() == 1);
    rig.tile.finder.entry.set_text("");
    wait("both", || rig.found().len() == 2);
    rig.tile.take_found(0);
    assert!(!rig.tile.finder.is_open() && rig.box_focused());
    // Only the command itself has gone, and the first place is selected.
    assert_eq!(
        rig.box_text(),
        "ls | tar xf path/to/a.tar --directory folder | cat"
    );
    assert_eq!(rig.selected_in_box().as_deref(), Some("path/to/a.tar"));
    assert!(rig.key(gdk::Key::Tab));
    assert_eq!(rig.selected_in_box().as_deref(), Some("folder"));
    assert!(rig.tile.typing_key(gdk::Key::ISO_Left_Tab, SHIFT));
    assert_eq!(rig.selected_in_box().as_deref(), Some("path/to/a.tar"));
    buffer.delete_selection(true, true);
    rig.type_more("b.tar");
    assert_eq!(rig.tile.first_blank().as_deref(), Some("folder"));

    // One that is left stands in the way of Enter, once.
    rig.write("");
    rig.tile
        .put_parts(0, 0, &snippets::parts("echo {{first}} {{second}}"));
    rig.tile.run_box();
    let said = "“first” stands for something else. Fill it in, or press Enter again to run it as \
                it is.";
    assert_eq!(rig.said().as_deref(), Some(said));
    assert_eq!(
        (rig.blocks().len(), rig.selected_in_box().as_deref()),
        (0, Some("first"))
    );
    buffer.delete_selection(true, true);
    rig.type_more("1");
    assert_eq!(rig.said(), None);
    rig.tile.run_box();
    assert!(rig.said().is_some_and(|said| said.starts_with("“second”")));
    rig.tile.run_box();
    wait("it to run", || rig.is_waiting() && rig.blocks().len() == 1);
    assert_eq!(rig.blocks()[0].1, "1 second");
}

#[gtk::test]
fn a_command_is_found_again_in_the_panel() {
    let rig = Rig::new();
    rig.run("echo first");
    rig.run("echo second");
    let snippet = Snippet {
        name: "Say it".into(),
        command: "echo {{what}}".into(),
    };
    rig.tile.shared.save_snippet(None, &snippet).expect("saved");
    rig.write("echo");
    rig.tile.find_command();
    let finder = &rig.tile.finder;
    assert!(finder.is_open());
    assert_eq!(
        finder.entry.text(),
        "echo",
        "what is in the box is what is looked for"
    );
    let texts = || -> Vec<String> { rig.found().into_iter().map(|row| row.0).collect() };
    assert_eq!(texts(), ["Say it", "echo second", "echo first"]);
    assert!(
        rig.found()[1].1.ends_with("· just now"),
        "{:?}",
        rig.found()[1]
    );
    // Once more goes on to the next.
    rig.tile.find_command();
    assert_eq!(finder.rows.chosen(), Some(1));
    wait("its place", || finder.panel.width() > 0);
    let bounds = finder
        .panel
        .compute_bounds(&rig.tile.frame)
        .expect("its place");
    let (x, y) = (f64::from(bounds.x()), f64::from(bounds.y()));
    rig.tile.clicked_at(x + 2.0, y + 2.0);
    assert!(finder.is_open());
    rig.tile.clicked_at(x + 2.0, y - 2.0);
    assert!(!finder.is_open() && rig.box_focused());
    rig.tile.find_command();
    rig.tile.find_command();
    rig.tile.take_found(1);
    assert_eq!(rig.box_text(), "echo second");
    assert_eq!(rig.blocks().len(), 2, "it isn't run");

    rig.write("extract");
    rig.tile.find_command();
    wait("the example", || texts() == ["Extract an archive"]);
    assert_eq!(rig.found()[0].1, "tar xf path/to/a.tar --directory folder");
    finder.entry.set_text("nothing like it");
    wait("nothing", || {
        finder.said().as_deref() == Some("Nothing was found.")
    });
    rig.tile.close_finder();
    assert_eq!(rig.box_text(), "extract", "closing it changes nothing");

    // Into a script, it goes on a line of its own.
    rig.write("one\ntwo");
    rig.tile.find_command();
    assert_eq!(finder.entry.text(), "");
    assert_eq!(texts().len(), 3);
    rig.tile.take_found(2);
    assert_eq!(rig.box_text(), "one\ntwo\necho first");
}

#[gtk::test]
fn a_snippet_comes_from_a_block_and_goes_in_with_tab() {
    let rig = Rig::new();
    rig.run("echo '{{x}}'");
    let command = rig.tile.command_to_save();
    assert_eq!(
        command, r"echo '\{\{x\}\}'",
        "its own brackets are no place to fill in"
    );
    rig.tile.put_parts(0, 0, &snippets::parts("ls {{folder}}"));
    assert_eq!(
        rig.tile.command_to_save(),
        "ls {{folder}}",
        "what is in the box comes first"
    );
    rig.on_block(0, |tile| {
        assert!(tile.command_to_save().starts_with("echo"))
    });

    let snippet = |name: &str, command: &str| Snippet {
        name: name.into(),
        command: command.into(),
    };
    let shared = &rig.tile.shared;
    let first = snippet("qzx one", "echo {{what}}");
    shared.save_snippet(None, &first).expect("saved");
    rig.write("qzx");
    rig.key(gdk::Key::Tab);
    wait("the command", || rig.box_text() == "echo what");
    assert_eq!(rig.selected_in_box().as_deref(), Some("what"));
    // They are read again each time, for one that was written by hand.
    let file = rig.folder.join("snippets.toml");
    let by_hand = "[[snippet]]\nname = \"by hand\"\ncommand = \"ls\"\n";
    std::fs::write(&file, by_hand).expect("the file");
    rig.write("");
    rig.tile.find_command();
    assert_eq!(rig.found()[0], ("by hand".to_string(), "ls".to_string()));
    rig.tile.close_finder();
    std::fs::write(&file, "broken [").expect("the file");
    assert!(shared.read_snippets().is_some());
    assert!(shared.save_snippet(None, &first).is_err());
    assert_eq!(
        shared.snippets.borrow().len(),
        1,
        "the ones that are known stay"
    );
}
