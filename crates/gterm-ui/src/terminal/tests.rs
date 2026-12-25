// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/tests.rs
//! The terminal by itself, with real bash in it. Keys are given to the tile as
//! strokes: GTK has no way to make a key event, and nothing may type into the
//! desktop.

use super::*;
use gterm_engine::blocks::Kind;

/// A tile in a window of its own, on the test's private display.
struct Rig {
    tile: Rc<TerminalTile>,
    window: gtk::Window,
    notices: Rc<RefCell<Vec<Notice>>>,
    folder: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.window.destroy();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Run the main loop until `done`, or fail.
#[track_caller]
pub fn wait(what: &str, done: impl Fn() -> bool) {
    let context = glib::MainContext::default();
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Run the main loop for a while.
pub fn pass(time: Duration) {
    let end = Instant::now() + time;
    wait("time to pass", || Instant::now() >= end);
}

impl Rig {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        adw::init().expect("libadwaita");
        let folder = std::env::temp_dir().join(format!(
            "gimbal-terminal-tile-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&folder).expect("a scratch folder");
        let look = Look::new(&gterm_core::config::Config::default());
        let tile = TerminalTile::new(1, &folder, look);
        let notices = Rc::new(RefCell::new(Vec::new()));
        let heard = notices.clone();
        tile.connect_notice(move |notice| heard.borrow_mut().push(notice));
        let window = gtk::Window::builder()
            .default_width(900)
            .default_height(600)
            .child(&tile.widget())
            .build();
        window.present();
        let rig = Self {
            tile,
            window,
            notices,
            folder,
        };
        rig.tile.focus();
        wait("the first prompt", || rig.is_waiting());
        rig
    }

    fn with<T>(&self, read: impl FnOnce(&mut Session) -> T) -> T {
        read(&mut self.tile.session().expect("a shell").borrow_mut())
    }

    fn is_waiting(&self) -> bool {
        self.tile
            .session()
            .is_some_and(|session| session.borrow().is_waiting())
    }

    /// Put a command in the box and press Enter there.
    fn send(&self, text: &str) {
        self.tile.view.buffer().set_text(text);
        self.tile.run_box();
        assert_eq!(self.box_text(), "", "the box is emptied");
    }

    fn run(&self, text: &str) {
        let before = self.with(|session| session.blocks().len());
        self.send(text);
        wait(text, || {
            self.is_waiting() && self.with(|session| session.blocks().len()) > before
        });
    }

    fn box_text(&self) -> String {
        let buffer = self.tile.view.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, false).to_string()
    }

    /// Each block, as its command, what it shows, and its exit code.
    fn blocks(&self) -> Vec<(String, String, Option<i32>)> {
        self.with(|session| {
            session
                .blocks()
                .iter()
                .map(|block| (block.command.clone(), block.screen.text(), block.exit))
                .collect()
        })
    }

    fn running_text(&self) -> String {
        self.with(|session| {
            session
                .running()
                .map(|block| block.screen.text())
                .unwrap_or_default()
        })
    }

    fn press(&self, key: gdk::Key, mods: gdk::ModifierType) {
        let stroke = Stroke {
            action: Action::Press,
            keycode: 0,
            key,
            mods,
            consumed: gdk::ModifierType::empty(),
            unshifted: key.to_lower().to_unicode(),
        };
        self.tile.stroke(&stroke, &stroke.text());
    }

    fn type_text(&self, text: &str) {
        for character in text.chars() {
            let name = match character {
                '\n' => "Return".to_string(),
                ' ' => "space".to_string(),
                character => character.to_string(),
            };
            let key = gdk::Key::from_name(name).expect("a key with this name");
            self.press(key, gdk::ModifierType::empty());
        }
    }

    fn output_focused(&self) -> bool {
        self.tile.output.is_focus()
    }

    fn box_focused(&self) -> bool {
        self.tile.view.is_focus()
    }

    /// The tile as it looks now, as RGBA bytes.
    fn picture(&self) -> Picture {
        // Let the last change be drawn first.
        pass(Duration::from_millis(50));
        let widget = self.tile.output.clone();
        let (width, height) = (widget.width(), widget.height());
        let snapshot = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(&widget)).snapshot(
            &snapshot,
            f64::from(width),
            f64::from(height),
        );
        let node = snapshot.to_node().expect("something is drawn");
        let renderer = self.window.renderer().expect("a renderer");
        let bounds = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        let texture = renderer.render_texture(&node, Some(&bounds));
        let mut downloader = gdk::TextureDownloader::new(&texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        Picture {
            bytes: bytes.to_vec(),
            stride,
            width: width as usize,
            height: height as usize,
        }
    }
}

struct Picture {
    bytes: Vec<u8>,
    stride: usize,
    width: usize,
    height: usize,
}

impl Picture {
    /// The rows of pixels that have this colour in them.
    fn rows_with(&self, color: [u8; 3]) -> Vec<usize> {
        (0..self.height)
            .filter(|y| {
                let row = &self.bytes[y * self.stride..][..self.width * 4];
                row.chunks_exact(4).any(|pixel| pixel[..3] == color)
            })
            .collect()
    }
}

#[gtk::test]
fn each_command_is_a_block_with_its_exit_code() {
    let rig = Rig::new();
    rig.run("echo hi");
    rig.run("false");
    let expected = [
        ("echo hi".to_string(), "hi".to_string(), Some(0)),
        ("false".to_string(), String::new(), Some(1)),
    ];
    assert_eq!(rig.blocks(), expected);
    let stack = rig.tile.output.stack();
    let top = |index| stack.place(index).expect("a place").top;
    assert!(top(0) < top(1), "the newest is at the bottom");
    assert!(rig.box_focused());
}

#[gtk::test]
fn a_program_gets_the_keyboard_and_the_box_gets_it_back() {
    let rig = Rig::new();
    rig.send("read -p 'name? ' x; echo got $x");
    wait("the question", || rig.running_text().starts_with("name?"));
    wait("the keyboard", || rig.output_focused());
    assert!(rig.tile.takes_keys());
    assert_eq!(rig.tile.im.input_purpose(), gtk::InputPurpose::Terminal);
    rig.type_text("bob\n");
    wait("the end", || rig.is_waiting());
    assert_eq!(rig.blocks()[0].1, "name? bob\ngot bob");
    assert!(rig.box_focused() && !rig.tile.takes_keys());
    assert_eq!(rig.box_text(), "");
}

#[gtk::test]
fn a_quick_command_leaves_the_keyboard_in_the_box() {
    let rig = Rig::new();
    rig.run("true");
    pass(2 * KEYBOARD_AFTER);
    assert!(rig.box_focused());
}

#[gtk::test]
fn what_was_typed_too_early_comes_back_into_the_box() {
    let rig = Rig::new();
    rig.send("sleep 0.3");
    wait("the keyboard", || rig.output_focused());
    rig.type_text("ls");
    wait("the text", || rig.box_text() == "ls");
    assert!(rig.box_focused());
    rig.run("echo clean");
    assert_eq!(rig.blocks()[1].1, "clean", "and is off bash's own line");
}

#[gtk::test]
fn a_full_screen_program_fills_the_tile_and_the_blocks_return() {
    let rig = Rig::new();
    rig.run("echo before");
    let rows = |rig: &Rig| rig.with(|session| session.size().rows);
    let small = rows(&rig);
    rig.send(r"printf '\e[?1049h\e[2Jinside'; read x; printf '\e[?1049l'; stty size");
    wait("the program", || rig.tile.full_screen.get());
    wait("the bigger size", || rows(&rig) > small);
    assert!(!rig.tile.command.is_visible());
    assert!(rig.output_focused());
    assert_eq!(rig.running_text(), "inside");
    rig.type_text("\n");
    wait("the end", || rig.is_waiting());
    wait("the old size", || rows(&rig) == small);
    assert!(rig.tile.command.is_visible() && rig.box_focused());
    assert_eq!(rig.blocks()[0].1, "before");
    assert_eq!(rig.blocks()[1].2, Some(0));
    // Bash and what it starts are told the size, too.
    rig.run("stty size");
    let size = rig.with(|session| session.size());
    assert_eq!(rig.blocks()[2].1, format!("{} {}", size.rows, size.cols));
}

#[gtk::test]
fn a_flood_leaves_the_window_answering_and_ctrl_c_stops_it() {
    let rig = Rig::new();
    rig.send("yes");
    wait("the keyboard", || rig.output_focused());
    let longest = Rc::new(Cell::new(Duration::ZERO));
    let last = Rc::new(Cell::new(Instant::now()));
    let timer = {
        let (longest, last) = (longest.clone(), last.clone());
        glib::timeout_add_local(Duration::from_millis(5), move || {
            longest.set(longest.get().max(last.replace(Instant::now()).elapsed()));
            glib::ControlFlow::Continue
        })
    };
    pass(Duration::from_secs(1));
    timer.remove();
    let frames = rig.tile.output.take_frames();
    assert!(frames.count > 10, "it is drawn as it runs: {frames:?}");
    // Generous, for a debug build on a busy machine. The notes have the
    // numbers of a release build.
    assert!(longest.get() < Duration::from_millis(500), "{longest:?}");
    let pressed = Instant::now();
    rig.press(gdk::Key::c, gdk::ModifierType::CONTROL_MASK);
    wait("the end", || rig.is_waiting());
    assert!(pressed.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.blocks()[0].2, Some(130));
}

/// The processes of a shell's session.
pub fn processes(shell: i32) -> Vec<i32> {
    std::fs::read_dir("/proc")
        .expect("/proc")
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid: &i32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                // The name can hold spaces and brackets: read after it.
                let rest = stat.rsplit(')').next().unwrap_or_default();
                let fields: Vec<&str> = rest.split_whitespace().collect();
                fields.first() != Some(&"Z") && fields.get(3) == Some(&shell.to_string().as_str())
            })
        })
        .collect()
}

#[gtk::test]
fn closing_the_tile_leaves_no_process_behind() {
    let rig = Rig::new();
    let shell = rig.with(|session| session.shell());
    rig.send("sleep 1000 & sleep 1000");
    wait("the command", || {
        rig.tile.running_command().as_deref() == Some("sleep 1000 & sleep 1000")
    });
    wait("both", || processes(shell).len() == 3);
    drop(rig);
    wait("the end of them all", || processes(shell).is_empty());
}

#[gtk::test]
fn a_paste_reaches_the_program_or_the_box_but_never_bash() {
    let rig = Rig::new();
    rig.send("read -r x; echo got $x");
    wait("the keyboard", || rig.output_focused());
    rig.tile.take_paste("one\n");
    wait("the end", || rig.is_waiting());
    assert_eq!(rig.blocks()[0].1, "one\ngot one");
    rig.tile.take_paste("echo two\necho three\n");
    pass(Duration::from_millis(100));
    assert_eq!(rig.blocks().len(), 1, "nothing ran");
    assert_eq!(rig.box_text(), "echo two\necho three\n");
}

#[gtk::test]
fn commands_sent_early_run_in_turn() {
    let rig = Rig::new();
    rig.send("sleep 0.2; echo one");
    rig.send("echo two");
    rig.send("echo three");
    wait("all three", || {
        rig.is_waiting() && rig.with(|session| session.blocks().len()) == 3
    });
    let shown: Vec<String> = rig.blocks().into_iter().map(|block| block.1).collect();
    assert_eq!(shown, ["one", "two", "three"]);
}

#[gtk::test]
fn the_view_follows_new_output_unless_it_is_scrolled_up() {
    let rig = Rig::new();
    let output = &rig.tile.output;
    let adjustment = output.vadjustment().expect("an adjustment");
    let end = || adjustment.upper() - adjustment.page_size();
    rig.run("seq 300");
    assert!(output.is_following());
    assert!(end() > 0.0);
    assert_eq!(adjustment.value(), end());

    rig.send("sleep 0.3; seq 300; read x");
    adjustment.set_value(120.0);
    assert!(!output.is_following());
    let before = adjustment.upper();
    wait("the output", || rig.running_text().ends_with("300"));
    pass(Duration::from_millis(50));
    assert!(adjustment.upper() > before);
    assert_eq!(adjustment.value(), 120.0, "what is being read stays put");
    // Typing goes back to where the typing shows.
    rig.type_text("x");
    assert_eq!(adjustment.value(), end());
}

#[gtk::test]
fn only_blocks_in_view_have_a_picture() {
    let rig = Rig::new();
    for n in 0..30 {
        rig.run(&format!("echo {n}; echo; echo"));
    }
    pass(Duration::from_millis(50));
    let shown = |rig: &Rig| {
        (1..=30)
            .filter(|id| rig.tile.output.shows(*id))
            .collect::<Vec<u64>>()
    };
    let at_end = shown(&rig);
    assert_eq!(at_end.last(), Some(&30));
    assert!(at_end.len() < 15, "{at_end:?}");
    rig.tile.output.vadjustment().unwrap().set_value(0.0);
    let at_start = shown(&rig);
    assert_eq!(at_start.first(), Some(&1));
    assert!(at_start.len() < 15, "{at_start:?}");
}

#[gtk::test]
fn a_job_in_the_background_gets_a_block_that_grows() {
    let rig = Rig::new();
    rig.run("(sleep 0.2; seq 3; sleep 0.2; seq 50) & disown");
    wait("the whole block", || {
        rig.blocks()
            .last()
            .is_some_and(|block| block.1.ends_with("50"))
    });
    let last = rig.with(|session| session.blocks().last().map(|block| block.kind));
    assert_eq!(last, Some(Kind::Note));
    pass(Duration::from_millis(50));
    let stack = rig.tile.output.stack();
    assert_eq!(stack.place(1).map(|place| place.rows), Some(53));
    rig.run("true");
    let stack = rig.tile.output.stack();
    assert_eq!(stack.place(1).map(|place| place.rows), Some(53));
}

#[gtk::test]
fn the_shell_ending_closes_the_tile() {
    let rig = Rig::new();
    rig.send("exit 3");
    wait("the notice", || {
        rig.notices.borrow().contains(&Notice::Over)
    });
    assert!(rig.tile.running_command().is_none());
}

#[gtk::test]
fn the_title_names_the_folder() {
    let rig = Rig::new();
    rig.notices.borrow_mut().clear();
    std::fs::create_dir(rig.folder.join("src")).expect("a folder");
    rig.run("cd src");
    assert_eq!(rig.tile.title(), "src");
    let path = rig.folder.join("src").display().to_string();
    assert_eq!(rig.tile.tooltip(), path);
    assert_eq!(rig.tile.current_folder(), rig.folder.join("src"));
    assert!(rig.notices.borrow().contains(&Notice::Titled));
}

#[gtk::test]
fn the_title_is_the_command_while_one_runs() {
    let rig = Rig::new();
    let folder = rig.tile.title();
    rig.notices.borrow_mut().clear();
    rig.run("true");
    assert!(rig.notices.borrow().is_empty(), "a quick one never shows");
    rig.send("sleep 1000\necho never");
    wait("the title", || rig.tile.title() == "sleep 1000");
    assert!(rig.tile.tooltip().starts_with("sleep 1000\n/"));
    assert_eq!(rig.notices.borrow()[0], Notice::Titled);
    rig.press(gdk::Key::c, gdk::ModifierType::CONTROL_MASK);
    wait("the folder again", || rig.tile.title() == folder);
}

#[gtk::test]
fn copy_takes_what_is_selected_in_the_box() {
    let rig = Rig::new();
    let buffer = rig.tile.view.buffer();
    buffer.set_text("echo one");
    let clipboard = rig.tile.view.clipboard();
    clipboard.set_text("before");
    rig.tile.copy();
    let (start, mut end) = buffer.bounds();
    end.backward_chars(4);
    let read = |expected: &'static str| {
        let text = Rc::new(RefCell::new(None));
        let got = text.clone();
        clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |read| {
            *got.borrow_mut() = read.ok().flatten().map(String::from);
        });
        wait(expected, || text.borrow().as_deref() == Some(expected));
    };
    read("before");
    buffer.select_range(&start, &end);
    rig.tile.copy();
    read("echo");
    rig.tile.paste();
    wait("the paste", || rig.box_text().contains("echoecho one"));
}

#[gtk::test]
fn the_box_grows_with_its_text_and_then_scrolls() {
    let rig = Rig::new();
    let view = &rig.tile.view;
    let scroller = &rig.tile.command_scroller;
    let line = scroller.height();
    // As typing does it: insert, and scroll to the cursor.
    let type_lines = |count: usize| {
        for _ in 0..count {
            view.emit_by_name::<()>("insert-at-cursor", &[&"\nmore"]);
            view.scroll_mark_onscreen(&view.buffer().get_insert());
            pass(Duration::from_millis(20));
        }
        pass(Duration::from_millis(400));
    };
    type_lines(3);
    assert!(scroller.height() >= 4 * line, "{}", scroller.height());
    assert_eq!(scroller.vadjustment().value(), 0.0, "the first line shows");
    type_lines(12);
    assert!(scroller.height() < 10 * line);
    assert!(scroller.vadjustment().value() > 0.0, "the last line shows");
}

#[gtk::test]
fn colours_land_on_their_cells_and_follow_the_theme() {
    let rig = Rig::new();
    rig.run(r"printf '\n\e[48;2;1;2;3m   \e[0m\n\e[41m   \e[0m\n'");
    let sizes = rig.tile.output.sizes();
    let place = *rig.tile.output.stack().place(0).expect("a place");
    let rows = |row: usize| {
        let top = (place.rows_top + row as f64 * sizes.cell_height) as usize;
        (top..top + sizes.cell_height as usize).collect::<Vec<_>>()
    };
    let own = |color: gterm_engine::vt::Rgb| [color.r, color.g, color.b];
    let red = |rig: &Rig| own(rig.with(|session| session.colors()).palette[1]);
    let before = rig.picture();
    assert_eq!(before.rows_with([1, 2, 3]), rows(1), "a colour of its own");
    assert_eq!(before.rows_with(red(&rig)), rows(2), "a colour by name");

    let old = red(&rig);
    rig.tile.look.set_reading_colors("paper");
    rig.tile.restyle();
    assert_ne!(red(&rig), old);
    let after = rig.picture();
    assert_eq!(after.rows_with([1, 2, 3]), rows(1));
    assert_eq!(after.rows_with(red(&rig)), rows(2));
}

#[gtk::test]
fn every_letter_has_the_colour_of_its_text() {
    let rig = Rig::new();
    // Many different lines, so that none comes from the cache of drawn ones.
    rig.run(
        r"for i in {10..25}; do printf '\e[38;2;200;0;0m%s abcdefghijklmnopqrstuvwxyz XYZ %s\e[0m\n' $i $((i * 7919)); done",
    );
    let sizes = rig.tile.output.sizes();
    let place = *rig.tile.output.stack().place(0).expect("a place");
    let picture = rig.picture();
    let mut red = 0;
    for y in place.rows_top as usize..place.bottom as usize {
        for x in sizes.pad as usize..picture.width {
            let pixel = &picture.bytes[y * picture.stride + x * 4..][..4];
            assert_eq!(pixel[1..3], [0, 0], "at {x}, {y}: {pixel:?}");
            red += usize::from(pixel[0] > 100);
        }
    }
    assert!(red > 1000, "the text is drawn: {red}");
}

#[gtk::test]
fn another_shell_still_gets_a_terminal() {
    let rig = Rig::new();
    // `read` stands in for a shell that knows nothing of our markers.
    std::fs::write(
        rig.folder.join(".bashrc"),
        "echo hello from elsewhere; read -r x; echo got $x; exit\n",
    )
    .expect(".bashrc");
    let tile = TerminalTile::new(2, &rig.folder, rig.tile.look.clone());
    let over = Rc::new(Cell::new(false));
    let heard = over.clone();
    tile.connect_notice(move |notice| heard.set(heard.get() || notice == Notice::Over));
    rig.window.set_child(Some(&tile.widget()));
    tile.focus();
    wait("the output", || tile.heard.get() > 0);
    assert!(tile.running_command().is_none(), "nothing shows yet");
    tile.stop_waiting_for_prompt(); // as the timer does
    assert_eq!(tile.running_command().as_deref(), Some("shell"));
    wait("the keyboard", || tile.output.is_focus());
    for key in [gdk::Key::a, gdk::Key::Return] {
        let stroke = Stroke {
            action: Action::Press,
            keycode: 0,
            key,
            mods: gdk::ModifierType::empty(),
            consumed: gdk::ModifierType::empty(),
            unshifted: key.to_unicode(),
        };
        tile.stroke(&stroke, &stroke.text());
    }
    let shown = || {
        let session = tile.session().expect("a session");
        session.borrow().blocks()[0].screen.text()
    };
    wait("the answer", || shown().contains("got a"));
    assert!(shown().starts_with("hello from elsewhere"));
    wait("its end", || over.get());
}

#[gtk::test]
fn a_shell_that_cannot_start_says_why() {
    let rig = Rig::new();
    std::fs::write(rig.folder.join(".bashrc"), "echo broken here; exit 4\n").expect(".bashrc");
    let tile = TerminalTile::new(2, &rig.folder, rig.tile.look.clone());
    let notices = Rc::new(RefCell::new(Vec::new()));
    let heard = notices.clone();
    tile.connect_notice(move |notice| heard.borrow_mut().push(notice));
    rig.window.set_child(Some(&tile.widget()));
    wait("the shell to end", || {
        tile.session()
            .is_some_and(|session| session.borrow().is_over())
    });
    pass(Duration::from_millis(50));
    assert!(!notices.borrow().contains(&Notice::Over), "it stays open");
    let session = tile.session().expect("a session");
    let shown = session.borrow().blocks()[0].screen.text();
    assert!(shown.contains("broken here"), "{shown:?}");
}
