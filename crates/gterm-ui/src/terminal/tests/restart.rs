// SPDX-License-Identifier: GPL-3.0-or-later
//! A terminal that comes back: in its folder, with what was running in its box.

use super::*;

/// The terminal that was kept, shown in the rig's window. It has run once already.
fn again(rig: &Rig, tab: OpenTab) -> Rc<TerminalTile> {
    let tile = rig.another(Start { tab, program: None });
    rig.window.set_child(Some(&tile.widget()));
    tile.focus();
    tile
}

fn is_ready(tile: &TerminalTile) -> bool {
    let session = tile.session();
    session.is_some_and(|session| session.borrow().is_waiting())
}

fn selected(tile: &TerminalTile) -> Option<String> {
    let (start, end) = tile.view.buffer().selection_bounds()?;
    Some(tile.view.buffer().text(&start, &end, false).into())
}

#[gtk::test]
fn what_was_running_waits_in_the_box_and_only_that() {
    let rig = Rig::new();
    std::fs::create_dir(rig.folder.join("src")).expect("a folder");
    rig.send("cd src\ntrue\n PASSWORD=1 true\nsleep 1000\necho after");
    wait("it to run", || rig.tile.title() == "sleep 1000");
    rig.tile.view.buffer().set_text("echo later");
    rig.tile.run_box();
    let kept = rig.tile.to_keep();
    assert_eq!(kept.folder, rig.folder.join("src"));
    assert_eq!(kept.running.len(), 2, "{kept:?}");

    let tile = again(&rig, kept.clone());
    assert_eq!(tile.to_keep(), kept, "nobody has looked at it yet");
    let text = "sleep 1000\necho after\necho later";
    wait("the text", || tile.box_text() == text);
    wait("a prompt", || is_ready(&tile));
    assert_eq!(selected(&tile).as_deref(), Some(text));
    let said = tile.below.said.text();
    assert_eq!(
        said,
        "This was still running the last time. Enter runs it again."
    );
    pass(Duration::from_millis(50));
    let blocks = |tile: &TerminalTile| tile.session().unwrap().borrow().blocks().len();
    assert_eq!(blocks(&tile), 0, "nothing starts by itself");
    assert_eq!(tile.to_keep(), kept, "it still waits");
    assert!(tile.running_command().is_none());
    // Enter runs it, and what is typed takes its place.
    tile.run_box();
    wait("it to run", || tile.title() == "sleep 1000");
    let now = tile.to_keep();
    assert_eq!((now.running.len(), now.from), (1, 0), "it's one text now");
    let other = again(&rig, kept);
    wait("the text", || other.box_text() == text);
    other.view.buffer().set_text("ls");
    assert_eq!(other.to_keep().running, [0; 0]);
    assert!(!other.below.said.get_visible());
}

/// Several can wait at once, and what was last selected elsewhere stays that.
#[gtk::test]
fn what_waits_is_selected_in_every_pane() {
    let rig = Rig::new();
    rig.send("sleep 1000");
    wait("it to run", || rig.tile.title() == "sleep 1000");
    let kept = rig.tile.to_keep();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let panes = [0, 1].map(|_| {
        let tile = rig.another(Start {
            tab: kept.clone(),
            program: None,
        });
        row.append(&tile.widget());
        tile
    });
    let primary = rig.window.primary_clipboard();
    primary.set_text("from elsewhere");
    rig.window.set_child(Some(&row));
    for tile in &panes {
        wait("the text", || selected(tile).is_some());
    }
    pass(Duration::from_millis(50));
    for tile in &panes {
        assert_eq!(selected(tile).as_deref(), Some("sleep 1000"));
    }
    let content = primary.content().expect("it's still ours");
    let text = content.value(glib::Type::STRING).expect("a text");
    assert_eq!(text.get::<String>().as_deref(), Ok("from elsewhere"));
}

#[gtk::test]
fn a_private_command_does_not_come_back() {
    let rig = Rig::new();
    rig.send(" sleep 1000");
    wait("it to run", || rig.tile.title() == "sleep 1000");
    assert_eq!(rig.tile.to_keep().running, [0; 0]);
}

#[gtk::test]
fn a_folder_that_is_gone_or_silent_gives_the_home_folder_and_no_command() {
    let rig = Rig::new();
    rig.send("sleep 1000");
    wait("it to run", || rig.tile.title() == "sleep 1000");
    let running = rig.tile.to_keep();
    let silent = rig.folder.join("silent");
    std::fs::create_dir(&silent).expect("a folder");
    for (folder, says) in [
        (rig.folder.join("gone"), "isn't there any more"),
        (silent, "doesn't answer"),
    ] {
        let tile = again(
            &rig,
            OpenTab {
                folder: folder.clone(),
                ..running.clone()
            },
        );
        let begun = Instant::now();
        wait("the first size", || tile.restart.asking.get());
        assert!(begun.elapsed() < Duration::from_secs(1), "the window waits");
        wait("a prompt", || is_ready(&tile));
        wait("the reason", || tile.below.said.get_visible());
        let said = tile.below.said.text();
        let name = folder.file_name().unwrap().to_str().unwrap();
        assert!(said.contains(name) && said.contains(says), "{said}");
        assert!(said.ends_with("This is your home folder."));
        assert_eq!(tile.current_folder(), std::env::temp_dir());
        assert_eq!(tile.title(), title_for(&std::env::temp_dir()));
        assert_eq!(tile.box_text(), "", "it could do harm in another folder");
    }
}
