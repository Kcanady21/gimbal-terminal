// SPDX-License-Identifier: GPL-3.0-or-later
//! What is under the pointer and can be opened. Nothing really is: a test only hears
//! what would have been.

use super::*;
use crate::terminal::links::Leads;

const CTRL: gdk::ModifierType = gdk::ModifierType::CONTROL_MASK;
const NOTHING: gdk::ModifierType = gdk::ModifierType::empty();

impl Rig {
    fn opened(&self) -> Vec<Leads> {
        self.tile.shared.opened.take()
    }

    /// The text that is underlined.
    fn underlined(&self) -> Option<String> {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        let (id, from, to) = self.tile.output.imp().link.get()?;
        self.with(|session| {
            let block = session.blocks().iter().find(|block| block.id == id)?;
            block.screen.text_between(from, to)
        })
    }

    /// Point at a letter with these keys held, and wait for what is underlined.
    #[track_caller]
    fn point(&self, at: (f64, f64), state: gdk::ModifierType) -> Option<String> {
        self.tile.pointer_moved(at, state);
        wait("an answer", || !self.tile.links.asking.get());
        self.underlined()
    }

    fn file(&self, name: &str, line: Option<u32>, column: Option<u32>) -> Leads {
        Leads::File {
            path: self.folder.join(name),
            line,
            column,
        }
    }
}

#[gtk::test]
fn with_ctrl_held_a_link_is_underlined_and_a_click_opens_it() {
    let rig = Rig::new();
    rig.run("mkdir src; touch src/a.rs 'my file'; echo 'at src/a.rs:3:7, src/b.rs:1 and https://example.org/x.'");
    let on = |column| rig.on(0, 0, column);
    assert_eq!(rig.point(on(5), NOTHING), None);
    assert_eq!(rig.point(on(5), CTRL).as_deref(), Some("src/a.rs:3:7"));
    // The other letters of it, and beside it.
    assert_eq!(rig.point(on(12), CTRL).as_deref(), Some("src/a.rs:3:7"));
    assert_eq!(rig.point(on(1), CTRL), None);
    assert_eq!(rig.point(on(20), CTRL), None, "there is no such file");
    assert_eq!(
        rig.point(on(40), CTRL).as_deref(),
        Some("https://example.org/x")
    );
    rig.click(1, on(40), CTRL);
    assert_eq!(
        rig.opened(),
        [Leads::Address("https://example.org/x".into())]
    );
    assert_eq!(rig.tile.output.selected_text(), None);
    rig.point(on(5), CTRL);
    rig.click(1, on(5), CTRL);
    assert_eq!(rig.opened(), [rig.file("src/a.rs", Some(3), Some(7))]);

    // The keys are let go, and pressed again.
    rig.tile.look_for_link(on(5), NOTHING);
    assert_eq!(rig.underlined(), None);
    rig.click(1, on(5), NOTHING);
    pass(Duration::from_millis(50));
    assert_eq!(rig.opened(), []);
    // A click that comes before anybody could look.
    rig.click(1, on(5), CTRL);
    wait("it", || !rig.tile.shared.opened.borrow().is_empty());
    assert_eq!(rig.opened().len(), 1);
    rig.click(1, on(1), CTRL);
    rig.click(1, on(20), CTRL);
    pass(Duration::from_millis(50));
    assert_eq!(rig.opened(), []);

    // What `ls` prints: a folder, and a name with a blank in it.
    rig.run("ls -1d --quoting-style=shell my* src");
    assert_eq!(rig.point(rig.on(1, 0, 4), CTRL).as_deref(), Some("my file"));
    assert_eq!(rig.point(rig.on(1, 1, 1), CTRL).as_deref(), Some("src"));
    rig.click(1, rig.on(1, 1, 1), CTRL);
    assert_eq!(rig.opened(), [Leads::Folder(rig.folder.join("src"))]);
    // It was printed there, wherever one is now.
    rig.run("cd src");
    assert_eq!(rig.point(rig.on(1, 1, 1), CTRL).as_deref(), Some("src"));
    rig.run("echo src/a.rs a.rs my");
    let last = |column| rig.on(3, 0, column);
    assert_eq!(rig.point(last(2), CTRL).as_deref(), Some("src/a.rs"));
    assert_eq!(rig.point(last(10), CTRL).as_deref(), Some("a.rs"));
    rig.tile.forget_link();
    assert_eq!(rig.underlined(), None);
}

#[gtk::test]
fn a_link_that_a_program_made_says_where_it_leads() {
    let rig = Rig::new();
    rig.run(r"printf '\e]8;;https://example.org/real\e\\https://example.com\e]8;;\e\\ \e]8;;vscode://x\e\\there\e]8;;\e\\'");
    let on = |column| rig.on(0, 0, column);
    let tip = |column| rig.tile.tip_at(on(column).0, on(column).1);
    assert_eq!(
        tip(3).as_deref(),
        Some("Ctrl+click opens\nhttps://example.org/real")
    );
    assert_eq!(
        rig.point(on(3), CTRL).as_deref(),
        Some("https://example.com")
    );
    rig.click(1, on(3), CTRL);
    assert_eq!(
        rig.opened(),
        [Leads::Address("https://example.org/real".into())]
    );
    assert_eq!((tip(22), rig.point(on(22), CTRL)), (None, None));
}

#[gtk::test]
fn a_program_with_the_mouse_keeps_ctrl_and_shift_brings_the_links() {
    let rig = Rig::new();
    rig.send("printf '\\e[?1000h\\e[?1006hhttps://example.org'; read x");
    wait("the program", || rig.running_text().ends_with(".org"));
    let at = rig.on(0, 0, 3);
    assert_eq!(rig.point(at, CTRL), None);
    let both = CTRL | gdk::ModifierType::SHIFT_MASK;
    assert_eq!(rig.point(at, both).as_deref(), Some("https://example.org"));
    let tip = rig.tile.tip_at(at.0, at.1).expect("a tip");
    assert!(tip.starts_with("Ctrl+Shift+click opens"));
    rig.click(1, at, both);
    assert_eq!(rig.opened().len(), 1);
    // Something else is written there.
    rig.type_text("\n");
    wait("the end", || rig.is_waiting());
}

#[gtk::test]
fn what_is_written_over_a_link_is_none() {
    let rig = Rig::new();
    rig.send("printf 'https://example.org'; read x; printf '\\e[A\\rnothing at all here'; read x");
    wait("the program", || rig.running_text().ends_with(".org"));
    let at = rig.on(0, 0, 3);
    rig.tile.tools_for(Some(at.1));
    assert_eq!(rig.point(at, CTRL).as_deref(), Some("https://example.org"));
    rig.type_text("\n");
    wait("nothing", || rig.underlined().is_none());
}

#[gtk::test]
fn a_link_over_two_rows_is_one_and_goes_along_with_the_view() {
    let rig = Rig::new();
    let columns = rig.with(|session| usize::from(session.size().cols));
    let long = format!("https://example.org/{}", "x".repeat(columns));
    rig.run(&format!("echo {long}"));
    assert_eq!(
        rig.point(rig.on(0, 1, 2), CTRL).as_deref(),
        Some(long.as_str())
    );
    // The view moves on under a pointer that stands still.
    rig.tile.tools_for(Some(rig.on(0, 1, 2).1));
    rig.run("seq 200");
    wait("nothing", || rig.underlined().is_none());
}
