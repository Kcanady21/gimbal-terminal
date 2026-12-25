// SPDX-License-Identifier: GPL-3.0-or-later
//! Hearing what happened in a tab nobody looks at. On the tests' display no window is
//! ever in front, unless the test says so.

use super::*;

impl Rig {
    fn marks(&self) -> Vec<Option<Mark>> {
        let views = self.ui.group_views();
        views.into_iter().map(|view| view.mark).collect()
    }

    /// The notifications so far, each as one text.
    fn told(&self) -> Vec<String> {
        let told = self.ui.state().told.borrow();
        let texts = told.iter();
        texts
            .map(|(_, told)| format!("{} | {}", told.title, told.body))
            .collect()
    }

    fn quick(&self) {
        let short = Some(Duration::from_millis(100));
        self.ui.state().tells_after.set(short);
    }

    fn look(&self, looks: bool) {
        self.ui.pretends_active.set(looks);
        self.ui.look();
    }
}

fn has_dot(widget: &gtk::Widget, class: &str) -> bool {
    let pill = widget.downcast_ref::<gtk::CenterBox>().expect("a pill");
    let dot = pill.start_widget();
    dot.is_some_and(|dot| dot.has_css_class("gl-mark") && dot.has_css_class(class))
}

#[gtk::test]
fn a_tab_is_marked_until_somebody_looks() {
    let rig = Rig::new();
    rig.look(true);
    let first = rig.ready();
    first.run("sleep 0.3; false");
    rig.command("tab.new");
    let second = rig.ready();
    wait("the mark", || rig.marks() == [Some(Mark::Failed), None]);
    assert!(has_dot(&rig.ui.header.pill(0), "failed"));
    let tooltip = rig.ui.header.pill(0).tooltip_text().unwrap();
    assert!(tooltip.starts_with("Failed\n"), "{tooltip}");
    assert_eq!(rig.told(), [""; 0], "it was too short to tell");
    // One that ends well after it changes nothing: the other matters more.
    first.run("true");
    wait("it", || first.block_ids().len() == 2 && first.is_ready());
    assert_eq!(rig.marks(), [Some(Mark::Failed), None]);
    rig.command("tab.previous");
    assert_eq!(rig.marks(), [None, None]);
    assert!(!has_dot(&rig.ui.header.pill(0), "failed"));

    // What one looks at isn't marked, unless the window is behind another.
    first.run("true");
    wait("it", || first.block_ids().len() == 3 && first.is_ready());
    assert_eq!(rig.marks(), [None, None]);
    rig.look(false);
    first.run("true");
    wait("the mark", || rig.marks() == [Some(Mark::Done), None]);
    rig.look(true);
    assert_eq!(rig.marks(), [None, None]);
    assert!(second.mark().is_none());
}

#[gtk::test]
fn the_end_of_a_long_command_is_told_and_a_click_goes_there() {
    let rig = Rig::new();
    rig.quick();
    let first = rig.ready();
    first.run("cd src && sleep 0.2 # hunter2");
    rig.command("tab.new");
    rig.ready();
    wait("the news", || rig.told().len() == 1);
    let folder = crate::terminal::short(&rig.folder);
    let told = rig.told().remove(0);
    assert!(told.starts_with("sleep has finished | After "), "{told}");
    assert!(told.ends_with(&format!(" ms, in {folder}.")), "{told}");

    // Several that were sent at once count as one, up to the one that fails.
    first.run("sleep 0.1\nsleep 0.1");
    wait("the news", || rig.told().len() == 2);
    assert!(rig.told()[1].starts_with("2 commands have finished | "));
    first.run("true\nsleep 0.2; (exit 3)\ntrue\ntrue");
    wait("the news", || rig.told().len() == 3);
    let told = &rig.told()[2];
    assert!(
        told.starts_with("sleep has failed | Exit 3 after "),
        "{told}"
    );
    assert!(told.ends_with(" 2 more commands didn't run."), "{told}");
    // Kept out of the history, and out of here.
    first.run(" sleep 0.2");
    wait("the news", || rig.told().len() == 4);
    assert!(rig.told()[3].starts_with("A command has finished | "));

    let state = rig.ui.state().clone();
    assert!(state.has_notification(first.id()));
    let other = state.new_window(Start::shell(&rig.folder));
    state.click_notification(first.id());
    assert_eq!(rig.ui.focused_id(), id_of(&first));
    assert!(first.has_keyboard());
    other.gtk_window().destroy();
    // Looking takes one back, and so does closing.
    first.run("sleep 0.2");
    wait("the news", || rig.told().len() == 5);
    rig.look(true);
    assert!(!state.has_notification(first.id()) && first.mark().is_none());
    rig.look(false);
    first.run("sleep 0.2");
    wait("the news", || rig.told().len() == 6);
    rig.ui.close_now(&[id_of(&first)]);
    assert!(!state.has_notification(first.id()));

    // Never means never, but for the mark.
    let never = Invocation::new("terminal.notify-after").arg("value", "never");
    state.dispatch(Caller::Ui, never);
    rig.ready().run("sleep 0.2");
    wait("the mark", || rig.marks() == [Some(Mark::Done)]);
    pass(Duration::from_millis(100));
    assert_eq!(rig.told().len(), 6);
}

#[gtk::test]
fn whoever_stops_a_command_is_told_nothing() {
    let rig = Rig::new();
    rig.quick();
    let first = rig.start("sleep 1001");
    pass(Duration::from_millis(150));
    first.stop();
    wait("the end", || first.is_ready());
    pass(Duration::from_millis(100));
    assert_eq!((rig.told().len(), rig.marks()), (0, vec![None]));
}

#[gtk::test]
fn a_program_can_ask_for_the_person() {
    let rig = Rig::new();
    let first = rig.ready();
    first.run("printf '\\a'; printf '\\a'; sleep 1001");
    wait("the news", || rig.told().len() == 1);
    assert_eq!(rig.marks(), [Some(Mark::Wants)]);
    let folder = crate::terminal::short(&rig.folder);
    assert_eq!(rig.told(), [format!("sleep asks for you | In {folder}.")]);
    // The second time comes a little later, but it comes.
    first.stop();
    wait("the end", || first.is_ready());
    rig.look(true);
    rig.look(false);
    let message = "printf '\\e]777;notify;Agent;Your turn\\a'; sleep 1001";
    first.run(message);
    wait("the news", || rig.told().len() == 2);
    assert_eq!(rig.told()[1], "sleep says | Agent: Your turn");
    first.stop();
    wait("the end", || first.is_ready());

    rig.look(true);
    let count = rig.told().len();
    first.run("printf '\\a'");
    pass(Duration::from_millis(1200));
    assert_eq!(
        (rig.told().len(), rig.marks()),
        (count, vec![None]),
        "one sees it"
    );
    rig.look(false);
    let off = Invocation::new("terminal.program-calls").arg("value", "off");
    rig.ui.state().dispatch(Caller::Ui, off);
    first.run("printf '\\a'; sleep 1001");
    pass(Duration::from_millis(1200));
    assert_eq!((rig.told().len(), rig.marks()), (count, vec![None]));
}

#[gtk::test]
fn a_pane_and_the_pill_for_many_tabs_show_marks_too() {
    let rig = Rig::new();
    rig.command("split.new-tile");
    rig.ready();
    rig.settled();
    let first = rig.ui.terminals.borrow()[0].clone();
    first.run("true");
    wait("the mark", || rig.marks() == [Some(Mark::Done)]);
    let shows = |class: &str| {
        let view = rig.ui.split_view.borrow().clone().expect("a split");
        has_dot(&view.bar(id_of(&first)).upcast(), class)
    };
    assert!(shows("done"));
    first.run("false");
    wait("the mark", || shows("failed"));
    rig.look(true);
    assert!(!shows("failed"));
    rig.look(false);

    for _ in 0..12 {
        rig.command("tab.new");
    }
    rig.ready();
    wait("one pill", || rig.ui.header.is_collapsed());
    first.run("false");
    wait("the mark", || has_dot(&rig.ui.header.pill(0), "failed"));
}
