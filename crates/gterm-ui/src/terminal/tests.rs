// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-ui/src/terminal/tests.rs
//! The terminal by itself, with real bash in it. Keys are given to the tile as
//! strokes: GTK has no way to make a key event, and nothing may type into the
//! desktop.

use super::*;
use gterm_engine::blocks::Kind;

mod typing;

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
        let config = Config::default();
        let shared = Shared::new(
            Look::new(&config),
            History::nowhere(),
            crate::help::tests::help_in(&folder),
            Some(folder.join("snippets.toml")),
            &config,
        );
        let tile = TerminalTile::new(1, Start::shell(&folder), &shared);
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

    /// Another terminal that shares this one's settings and history.
    fn another(&self, start: Start) -> Rc<TerminalTile> {
        TerminalTile::new(2, start, &self.tile.shared)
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
        wait("the box to be emptied", || self.box_text().is_empty());
    }

    /// What the box has to say.
    fn said(&self) -> Option<String> {
        let said = &self.tile.below.said;
        (said.get_visible() && self.tile.below.row.get_visible()).then(|| said.text().into())
    }

    /// The commands of the blocks, and how each went.
    fn went(&self) -> Vec<(String, Option<i32>)> {
        let blocks = self.blocks().into_iter();
        blocks.map(|(command, _, exit)| (command, exit)).collect()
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

    /// A point on a character: the left part of its cell.
    fn on(&self, block: usize, row: usize, column: usize) -> (f64, f64) {
        let sizes = self.tile.output.sizes();
        let place = *self.tile.output.stack().place(block).expect("a place");
        let scrolled = self.tile.output.vadjustment().expect("one").value();
        (
            sizes.pad + (column as f64 + 0.25) * sizes.cell_width,
            place.rows_top + (row as f64 + 0.5) * sizes.cell_height - scrolled,
        )
    }

    /// A point on a character of a full-screen program.
    fn on_screen(&self, row: usize, column: usize) -> (f64, f64) {
        let sizes = self.tile.output.sizes();
        (
            sizes.pad + (column as f64 + 0.25) * sizes.cell_width,
            sizes.pad + (row as f64 + 0.5) * sizes.cell_height,
        )
    }

    /// A point on the left part of a block's heading.
    fn on_heading(&self, block: usize) -> (f64, f64) {
        let (x, y) = self.on(block, 0, 0);
        (x, y - self.tile.output.sizes().header)
    }

    fn click(&self, clicks: i32, at: (f64, f64), state: gdk::ModifierType) {
        self.tile.pointer_pressed(1, clicks, at, state);
        self.tile.pointer_released(at, state);
    }

    fn drag(&self, from: (f64, f64), to: (f64, f64), state: gdk::ModifierType) {
        self.tile.pointer_pressed(1, 1, from, state);
        self.tile.pointer_moved(to, state);
        self.tile.pointer_released(to, state);
    }

    /// Do this to one block, as its buttons and its menu do.
    fn on_block(&self, index: usize, run: impl FnOnce(&Rc<TerminalTile>)) {
        let id = self.with(|session| session.blocks()[index].id);
        self.tile.act_on(id, || run(&self.tile));
    }

    fn marked(&self) -> Option<usize> {
        let id = self.tile.output.marked()?;
        self.with(|session| session.blocks().iter().position(|block| block.id == id))
    }

    fn scrolled(&self) -> f64 {
        self.tile.output.vadjustment().expect("one").value()
    }

    fn selected(&self) -> Option<String> {
        self.tile.output.selected_text()
    }

    /// Wait until this clipboard has this text.
    #[track_caller]
    fn clipboard_has(&self, clipboard: &gdk::Clipboard, expected: &str) {
        let text = Rc::new(RefCell::new(None));
        let got = text.clone();
        clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |read| {
            *got.borrow_mut() = read.ok().flatten().map(String::from);
        });
        wait(expected, || text.borrow().is_some());
        assert_eq!(text.borrow().as_deref(), Some(expected));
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
fn a_quiet_programs_output_is_made_smaller_while_it_runs() {
    let rig = Rig::new();
    // The compositor gives the window its size in a moment, and wider is bigger.
    pass(Duration::from_millis(150));
    rig.send("seq 50000; read x; echo more; read x");
    // The test says when a second has passed. The output can take longer than one.
    wait("the start", || rig.tile.clock.borrow().is_some());
    rig.tile.stop_clock();
    wait("the output", || rig.running_text().ends_with("50000"));
    let memory = || rig.with(|session| session.running().map_or(0, |it| it.screen.memory()));
    rig.tile.heard_before.set(0);
    let before = memory();
    rig.tile.a_second_passed(); // it has printed a lot in this one
    pass(Duration::from_millis(100));
    assert_eq!(memory(), before);
    rig.tile.a_second_passed();
    wait("less memory", || memory() < before / 4);
    // It goes on as if nothing had happened.
    rig.type_text("\n");
    wait("more", || rig.running_text().ends_with("50000\n\nmore"));
    assert_eq!(rig.running_text().lines().count(), 50002);
    rig.type_text("\n");
    wait("the end", || rig.is_waiting());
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
fn ctrl_up_goes_back_through_the_commands_and_ctrl_down_returns() {
    let rig = Rig::new();
    let step = |back: bool| {
        rig.tile.walk_history(back);
        rig.box_text()
    };
    assert_eq!(step(true), "", "there are none yet");
    for command in [
        "echo one",
        " echo secret",
        "echo two\necho lines",
        "echo one",
    ] {
        rig.run(command);
    }
    let buffer = rig.tile.view.buffer();
    buffer.set_text("half a comm");
    assert_eq!(step(false), "half a comm");
    assert_eq!(step(true), "echo one");
    assert_eq!(step(true), "echo two\necho lines");
    assert_eq!(buffer.cursor_position(), buffer.char_count(), "at its end");
    assert_eq!(
        step(true),
        "echo two\necho lines",
        "each one once, and no secret"
    );
    assert_eq!(step(false), "echo one");
    buffer.undo();
    assert_eq!(rig.box_text(), "echo two\necho lines");
    assert_eq!(step(false), "half a comm");

    // Running one starts again from the newest.
    step(true);
    step(true);
    rig.tile.run_box();
    wait("the end", || rig.is_waiting());
    assert_eq!(step(true), "echo two\necho lines");
    assert!(rig.box_focused());
}

#[gtk::test]
fn the_other_terminals_commands_come_after_this_ones() {
    let rig = Rig::new();
    rig.run("echo here");
    let other = rig.another(Start::shell(&rig.folder));
    other.view.buffer().set_text("echo elsewhere");
    other.run_box();
    let step = |back: bool| {
        rig.tile.walk_history(back);
        rig.box_text()
    };
    assert_eq!(step(true), "echo here");
    assert_eq!(step(true), "echo elsewhere");
    other.walk_history(true);
    other.walk_history(true);
    let buffer = other.view.buffer();
    let (start, end) = buffer.bounds();
    assert_eq!(buffer.text(&start, &end, false), "echo here");
}

/// `gimbal-terminal -e`, in the rig's window.
struct Ran {
    tile: Rc<TerminalTile>,
    exit: Rc<Cell<Option<i32>>>,
    over: Rc<Cell<bool>>,
}

fn program(rig: &Rig, words: &[&str]) -> Ran {
    let exit = Rc::new(Cell::new(None));
    let tile = rig.another(Start {
        folder: rig.folder.clone(),
        program: Some(Program {
            arguments: words.iter().map(OsString::from).collect(),
            exit: exit.clone(),
        }),
    });
    let over = Rc::new(Cell::new(false));
    let heard = over.clone();
    tile.connect_notice(move |notice| heard.set(heard.get() || notice == Notice::Over));
    rig.window.set_child(Some(&tile.widget()));
    tile.focus();
    Ran { tile, exit, over }
}

fn note(tile: &TerminalTile) -> Option<String> {
    let first = tile.root.first_child()?.downcast::<gtk::Label>().ok()?;
    Some(first.text().into())
}

#[gtk::test]
fn a_program_can_have_the_terminal_to_itself() {
    let rig = Rig::new();
    let Ran { tile, exit, over } = program(&rig, &["sh", "-c", "read x; echo got $x; read y"]);
    assert_eq!(tile.title(), "sh");
    wait("the program", || tile.wants_keys());
    assert!(tile.output.is_focus() && !tile.command.is_visible());
    let press = |key: gdk::Key| {
        let stroke = Stroke {
            action: Action::Press,
            keycode: 0,
            key,
            mods: NONE,
            consumed: NONE,
            unshifted: key.to_unicode(),
        };
        tile.stroke(&stroke, &stroke.text());
    };
    press(gdk::Key::a);
    press(gdk::Key::Return);
    let shown = || {
        let session = tile.session().expect("a session");
        session.borrow().blocks()[0].screen.text()
    };
    wait("its answer", || shown() == "a\ngot a");
    wait("its name", || {
        tile.title() == "sh -c 'read x; echo got $x; read y'"
    });
    assert!(!over.get());
    tile.walk_history(true);
    press(gdk::Key::Return);
    wait("its end", || over.get());
    assert_eq!(exit.get(), Some(0));
    assert_eq!(note(&tile), None);
}

#[gtk::test]
fn a_program_that_ends_badly_leaves_what_it_said() {
    let rig = Rig::new();
    let Ran { tile, exit, over } = program(&rig, &["sh", "-c", "echo broken; exit 3"]);
    wait("its end", || note(&tile).is_some());
    assert_eq!(exit.get(), Some(3));
    assert!(!over.get() && tile.waits_for_enter.get());
    let said = "It ended with an error. Press Enter to close.";
    assert_eq!(note(&tile).as_deref(), Some(said));
    assert!(tile.output.is_focus() && tile.running_command().is_none());
    let session = tile.session().expect("a session");
    assert_eq!(session.borrow().blocks()[0].screen.text(), "broken");
    // It can still be copied.
    let sizes = tile.output.sizes();
    let place = *tile.output.stack().place(0).expect("a place");
    let row = (sizes.pad + 1.0, place.rows_top + sizes.cell_height / 2.0);
    tile.pointer_pressed(1, 2, row, NONE);
    tile.pointer_released(row, NONE);
    assert_eq!(tile.output.selected_text().as_deref(), Some("broken"));
}

#[gtk::test]
fn a_program_that_is_not_there_is_named() {
    let rig = Rig::new();
    let Ran { tile, exit, over } = program(&rig, &["no-such-program", "-x"]);
    wait("the reason", || note(&tile).is_some());
    let said = "There is no program called “no-such-program”. Press Enter to close.";
    assert_eq!(note(&tile).as_deref(), Some(said));
    assert_eq!(exit.get(), Some(127));
    assert!(!over.get() && tile.output.is_focus());
}

#[gtk::test]
fn several_commands_run_one_after_the_other_with_a_block_each() {
    let rig = Rig::new();
    let text = "echo one\nfor i in 1 2; do\n  echo $i\ndone\n\n# and then\ncd /; pwd";
    rig.send(text);
    wait("all of them", || {
        rig.is_waiting() && rig.blocks().len() == 3
    });
    let ran = [
        ("echo one".to_string(), "one".to_string(), Some(0)),
        (
            "for i in 1 2; do\n  echo $i\ndone".to_string(),
            "1\n2".to_string(),
            Some(0),
        ),
        ("cd /; pwd".to_string(), "/".to_string(), Some(0)),
    ];
    assert_eq!(rig.blocks(), ran);
    assert_eq!((rig.box_text().as_str(), rig.said()), ("", None));
    assert!(rig.box_focused());
    // They come back as they were written.
    rig.tile.walk_history(true);
    assert_eq!(rig.box_text(), text);
}

#[gtk::test]
fn a_list_stops_where_one_fails_and_the_rest_can_be_brought_back() {
    let rig = Rig::new();
    let all = "echo one\nfalse\necho three\necho four";
    rig.send(all);
    wait("its end", || rig.said().is_some());
    let ran = [
        ("echo one".to_string(), Some(0)),
        ("false".to_string(), Some(1)),
    ];
    assert_eq!(rig.went(), ran);
    let said = "“false” failed. The 2 commands after it didn't run.";
    assert_eq!(rig.said().as_deref(), Some(said));
    assert_eq!(rig.box_text(), "", "what is typed now is a new command");
    let back = &rig.tile.below.back;
    assert!(back.get_visible() && rig.box_focused());

    // It still says so while that is being written.
    let buffer = rig.tile.view.buffer();
    buffer.set_text("git st");
    assert_eq!(rig.said().as_deref(), Some(said));
    back.emit_clicked();
    let command = Notice::Command("terminal.previous-command");
    assert_eq!(rig.notices.borrow().last(), Some(&command));
    rig.tile.walk_history(true); // as the window does then
    assert_eq!(rig.box_text(), "false\necho three\necho four");
    assert!(rig.said().is_none() && !back.get_visible());
    rig.tile.walk_history(false);
    assert_eq!(rig.box_text(), "git st");

    // Put right, it goes on from there. Further back is the whole list.
    let rest = "true\necho three";
    buffer.set_text(rest);
    rig.tile.run_box();
    wait("both", || rig.is_waiting() && rig.blocks().len() == 4);
    for text in [rest, "false\necho three\necho four", all] {
        rig.tile.walk_history(true);
        assert_eq!(rig.box_text(), text);
    }
}

#[gtk::test]
fn with_the_switch_off_the_rest_runs_unless_ctrl_c_was_pressed() {
    let rig = Rig::new();
    rig.tile.shared.stop_if_one_fails.set(false);
    rig.send("false\necho two");
    wait("both", || rig.is_waiting() && rig.blocks().len() == 2);
    assert_eq!(rig.said(), None);
    // Ctrl+C ends it, or it ends itself, as if badly or as if all was well.
    for (count, command) in [
        (3, "sleep 1000"),
        (4, "bash -c 'trap \"exit 1\" INT; cat'"),
        (5, "bash -c 'trap \"exit 0\" INT; cat'"),
    ] {
        rig.send(&format!("{command}\necho never"));
        wait("the keyboard", || rig.output_focused());
        rig.press(gdk::Key::c, gdk::ModifierType::CONTROL_MASK);
        wait("the end", || rig.said().is_some());
        let said = format!("“{command}” was stopped. The command after it didn't run.");
        assert_eq!(rig.said(), Some(said));
        assert_eq!((rig.blocks().len(), rig.box_text().as_str()), (count, ""));
        assert!(rig.box_focused());
    }
    // The next command that runs has nothing to do with it.
    rig.run("true");
    assert_eq!(rig.said(), None);
    // One that takes Ctrl+C as any other key goes on, and so does its list.
    let asks = "bash -c 'trap \"echo no\" INT; until read -r x; do :; done; echo $x'";
    rig.send(&format!("{asks}\necho two"));
    wait("the keyboard", || rig.output_focused());
    rig.press(gdk::Key::c, gdk::ModifierType::CONTROL_MASK);
    wait("its answer", || rig.running_text().contains("no"));
    rig.type_text("a\n");
    wait("both", || rig.is_waiting() && rig.blocks().len() == 8);
    assert_eq!(rig.blocks()[7].1, "two");
}

#[gtk::test]
fn ctrl_c_stops_a_list_at_any_moment() {
    let rig = Rig::new();
    // Each is over before it would get the keyboard.
    rig.send(&vec!["sleep 0.02"; 200].join("\n"));
    wait("a few of them", || rig.blocks().len() > 3);
    assert!(rig.box_focused());
    rig.tile.interrupt();
    wait("the end", || rig.said().is_some());
    let count = rig.blocks().len();
    assert!(count < 100, "{count}");
    pass(Duration::from_millis(100));
    assert_eq!(rig.blocks().len(), count, "and nothing comes after it");

    // Between two commands, while the prompt takes its time.
    rig.run("PROMPT_COMMAND+=('sleep 0.3')");
    rig.send("true\necho never");
    wait("the end of the first", || rig.tile.ended.get().is_some());
    let now = rig.tile.running_command();
    assert_eq!(now.as_deref(), Some("true"), "it isn't over yet");
    rig.tile.interrupt();
    let said = "Stopped. The last command didn't run.";
    assert_eq!(rig.said().as_deref(), Some(said));
    assert!(rig.box_focused());
    wait("the prompt", || rig.is_waiting());
    assert_eq!(rig.blocks().last().expect("one").0, "true");
    assert_eq!(rig.tile.running_command(), None);

    // Before it has started.
    rig.send("sleep 1000\necho never");
    assert!(rig.tile.lists.borrow().is_sent() && !rig.tile.wants_keys());
    rig.tile.interrupt();
    wait("the end", || {
        rig.said()
            .is_some_and(|said| said.starts_with("“sleep 1000” was stopped."))
    });
}

#[gtk::test]
fn what_was_sent_apart_still_runs_and_what_is_being_written_stays() {
    let rig = Rig::new();
    rig.send("sleep 0.2; false\necho never");
    rig.send("echo apart");
    let buffer = rig.tile.view.buffer();
    buffer.set_text("half a command");
    let cursor = 6;
    buffer.place_cursor(&buffer.iter_at_offset(cursor));
    wait("both", || rig.is_waiting() && rig.blocks().len() == 2);
    let ran = [
        ("sleep 0.2; false".to_string(), Some(1)),
        ("echo apart".to_string(), Some(0)),
    ];
    assert_eq!(rig.went(), ran);
    assert_eq!(rig.box_text(), "half a command");
    assert_eq!(buffer.cursor_position(), cursor);
    let said = "“sleep 0.2; false” failed. The command after it didn't run.";
    assert_eq!(rig.said().as_deref(), Some(said));
}

#[gtk::test]
fn the_keyboard_stays_with_the_programs_of_a_list() {
    let rig = Rig::new();
    rig.send("read -s -p 'password: ' x\nread y; echo got $x$y");
    wait("the keyboard", || rig.output_focused());
    rig.type_text("a\n");
    wait("the second", || {
        rig.blocks().len() == 2 && !rig.is_waiting()
    });
    assert!(rig.output_focused(), "from the first moment");
    rig.type_text("b\n");
    wait("the end", || rig.is_waiting());
    assert_eq!(rig.blocks()[1].1, "b\ngot ab");
    assert!(rig.box_focused());
}

#[gtk::test]
fn a_list_takes_the_keyboard_from_the_box_only_once() {
    let rig = Rig::new();
    rig.send("read x\nread y\nread z");
    wait("the keyboard", || rig.output_focused());
    // The person goes back to the box, to write the next one.
    rig.tile.view.grab_focus();
    for count in [2, 3] {
        rig.type_text("a\n");
        wait("the next", || {
            rig.blocks().len() == count && !rig.is_waiting()
        });
        pass(2 * KEYBOARD_AFTER);
        assert!(rig.box_focused());
    }
    // Its own programs get it again.
    rig.type_text("a\n");
    wait("the end", || rig.is_waiting());
    rig.send("read x");
    wait("the keyboard", || rig.output_focused());
}

#[gtk::test]
fn what_is_typed_while_a_list_runs_is_not_lost() {
    let rig = Rig::new();
    rig.send("sleep 0.3\necho two\nsleep 0.3\necho four");
    wait("the keyboard", || rig.output_focused());
    rig.type_text("ls");
    wait("the text", || rig.box_text() == "ls");
    wait("the third", || rig.blocks().len() == 3 && !rig.is_waiting());
    rig.type_text("x");
    wait("the last", || rig.is_waiting() && rig.blocks().len() == 4);
    assert_eq!(rig.box_text(), "lsx");
    let shown: Vec<String> = rig.blocks().into_iter().map(|block| block.1).collect();
    assert_eq!(shown, ["ls", "two", "x", "four"], "and isn't run");

    // While bash still reads a long list, too.
    let list: Vec<String> = (0..200).map(|n| format!("true {n}")).collect();
    let buffer = rig.tile.view.buffer();
    buffer.set_text(&list.join("\n"));
    rig.tile.run_box();
    assert!(!rig.box_text().is_empty(), "it is still at it");
    buffer.insert(&mut buffer.end_iter(), "echo last");
    rig.tile.run_box();
    wait("them all", || {
        rig.is_waiting() && rig.blocks().len() == 4 + 201
    });
    assert_eq!(rig.blocks()[204].0, "echo last");
    assert_eq!(rig.box_text(), "");
}

#[gtk::test]
fn a_command_in_a_list_that_starts_with_a_space_leaves_no_trace() {
    let rig = Rig::new();
    rig.send("echo one\n echo secret\necho two");
    wait("all three", || rig.is_waiting() && rig.blocks().len() == 3);
    rig.tile.walk_history(true);
    assert_eq!(rig.box_text(), "echo one\necho two");
    rig.tile.walk_history(true);
    assert_eq!(rig.box_text(), "echo one\necho two", "there is no other");
    rig.run(" echo secret");
    rig.run("HISTTIMEFORMAT= history | grep -c 'echo secret'");
    let counted = rig.blocks().pop().expect("one").1;
    assert_eq!(counted, "1", "bash itself has only the question");
}

#[gtk::test]
fn a_command_that_changes_the_prompt_does_not_hold_up_its_list() {
    let rig = Rig::new();
    // As starship's does, which hides our marker once.
    rig.send("PROMPT_COMMAND+=('PS1=\"star> \"')\necho two\nfalse\necho never");
    wait("the end", || rig.said().is_some());
    assert_eq!(rig.blocks().len(), 3);
    assert_eq!(rig.blocks()[1].1, "two");
    assert_eq!(rig.tile.running_command(), None);
}

#[gtk::test]
fn enter_in_an_unfinished_command_starts_a_new_line() {
    let rig = Rig::new();
    let buffer = rig.tile.view.buffer();
    let enter = |text: &str| {
        buffer.set_text(text);
        rig.tile.run_box();
        wait("a new line", || rig.box_text() == format!("{text}\n"));
        rig.said()
    };
    assert_eq!(enter("for i in 1 2; do"), None);
    assert_eq!(
        enter("echo it's"),
        Some("A single quote (') is still open.".to_string())
    );
    assert_eq!(
        enter("ls\necho $(date"),
        Some("A round bracket is still open.".to_string())
    );
    assert_eq!(rig.blocks().len(), 0);
    buffer.set_text("");
    rig.run("echo fine");
}

#[gtk::test]
fn what_bash_cannot_read_stays_until_enter_is_pressed_again() {
    let rig = Rig::new();
    let buffer = rig.tile.view.buffer();
    buffer.set_text("echo one\nfi");
    rig.tile.run_box();
    wait("the reason", || rig.said().is_some());
    let said = "Bash can't read line 2, near “fi”. Nothing was run. Enter again runs it anyway.";
    assert_eq!(rig.said().as_deref(), Some(said));
    assert_eq!(
        (rig.box_text().as_str(), rig.blocks().len()),
        ("echo one\nfi", 0)
    );

    buffer.set_text("echo )");
    rig.tile.run_box();
    wait("the reason", || rig.said().is_some());
    assert!(
        rig.said()
            .unwrap()
            .starts_with("Bash can't read this, near “)”.")
    );
    rig.tile.run_box();
    wait("bash's own word", || {
        rig.is_waiting() && rig.blocks().len() == 1
    });
    assert_eq!(rig.box_text(), "");
    let kind = rig.with(|session| session.blocks()[0].kind);
    assert_eq!(kind, Kind::Refused);
}

#[gtk::test]
fn the_switch_shows_with_a_second_line_and_follows_the_setting() {
    let rig = Rig::new();
    let (below, buffer) = (&rig.tile.below, rig.tile.view.buffer());
    buffer.set_text("one line");
    assert!(!below.row.get_visible());
    buffer.set_text("one\ntwo");
    assert!(below.row.get_visible() && below.stop.get_visible());
    assert!(below.stop.is_active());
    rig.notices.borrow_mut().clear();
    below.stop.set_active(false);
    let command = Notice::Command("terminal.when-one-fails-next");
    assert_eq!(*rig.notices.borrow(), [command]);
    // The setting changes somewhere else: it follows, and asks for nothing.
    rig.tile.shared.stop_if_one_fails.set(false);
    rig.tile.settings_changed();
    rig.tile.shared.stop_if_one_fails.set(true);
    rig.tile.settings_changed();
    assert!(below.stop.is_active());
    assert_eq!(rig.notices.borrow().len(), 1);
    buffer.set_text("");
    assert!(!below.row.get_visible());
}

#[gtk::test]
fn a_block_is_copied_whole_or_in_part() {
    let rig = Rig::new();
    rig.run("printf 'a\\nb\\n'");
    rig.run("true");
    let clipboard = rig.tile.output.clipboard();
    rig.on_block(0, |tile| tile.copy_block(What::Both));
    rig.clipboard_has(&clipboard, "printf 'a\\nb\\n'\na\nb");
    rig.on_block(0, |tile| tile.copy_block(What::Output));
    rig.clipboard_has(&clipboard, "a\nb");
    rig.on_block(0, |tile| tile.copy_block(What::Command));
    rig.clipboard_has(&clipboard, "printf 'a\\nb\\n'");
    // There is nothing to copy, so what was copied stays.
    rig.on_block(1, |tile| tile.copy_block(What::Output));
    rig.clipboard_has(&clipboard, "printf 'a\\nb\\n'");
    // Without a mark it's the newest command, and with one that.
    rig.tile.copy_block(What::Both);
    rig.clipboard_has(&clipboard, "true");
    rig.tile.output.mark(Some(1));
    assert!(rig.tile.has_selection());
    rig.tile.copy();
    rig.clipboard_has(&clipboard, "printf 'a\\nb\\n'\na\nb");
    // A program that runs can be copied so far.
    rig.send("echo so far; read x");
    wait("the output", || rig.running_text() == "so far");
    rig.on_block(2, |tile| tile.copy_block(What::Output));
    rig.clipboard_has(&clipboard, "so far");
}

#[gtk::test]
fn a_command_runs_again_where_it_ran() {
    let rig = Rig::new();
    std::fs::create_dir(rig.folder.join("src")).expect("a folder");
    rig.run("echo again");
    rig.on_block(0, |tile| tile.run_again());
    wait("it to run", || rig.is_waiting() && rig.blocks().len() == 2);
    assert_eq!(rig.blocks()[1], rig.blocks()[0]);
    assert_eq!(rig.box_text(), "");
    // Without a mark it's the newest command.
    rig.run("echo newest");
    rig.tile.run_again();
    wait("it to run", || rig.is_waiting() && rig.blocks().len() == 4);
    assert_eq!(rig.blocks()[3].1, "newest");

    // In another folder it can mean something else.
    rig.run("cd src");
    rig.tile.view.buffer().set_text("half a comm");
    rig.on_block(0, |tile| tile.run_again());
    pass(Duration::from_millis(50));
    assert_eq!(rig.blocks().len(), 5, "nothing ran");
    assert_eq!(rig.box_text(), "echo again\nhalf a comm");
    let folder = rig.folder.display();
    let said = format!("This ran in {folder}, and you are in {folder}/src. Enter runs it here.");
    assert_eq!(rig.said(), Some(said));
    assert!(rig.box_focused());
    // One that runs can't run again.
    rig.tile.view.buffer().set_text("");
    rig.send("read x");
    wait("the program", || rig.output_focused());
    rig.tile.run_again();
    rig.type_text("\n");
    wait("the end", || rig.is_waiting());
    pass(Duration::from_millis(50));
    assert_eq!(rig.blocks().len(), 6);
}

#[gtk::test]
fn the_keys_go_from_command_to_command_and_back_to_the_end() {
    let rig = Rig::new();
    for command in [
        "seq 100",
        "(sleep 0.05; echo note) & disown",
        "seq 100",
        "seq 100",
    ] {
        rig.run(command);
        pass(Duration::from_millis(80));
    }
    // The block of the job in the background is no command.
    assert_eq!(rig.blocks().len(), 5);
    let output = &rig.tile.output;
    let heading_shows = |index: usize| {
        let place = *output.stack().place(index).expect("a place");
        let page = f64::from(output.height());
        let top = place.top - rig.scrolled();
        top >= 0.0 && top < page
    };
    assert_eq!(rig.marked(), None);
    // Up is first the start of the newest one.
    for index in [4, 3, 1, 0, 0] {
        rig.tile.go(true);
        assert_eq!(rig.marked(), Some(index));
        assert!(heading_shows(index));
        assert!(!output.is_following());
    }
    for index in [1, 3, 4] {
        rig.tile.go(false);
        assert_eq!(rig.marked(), Some(index));
        assert!(heading_shows(index));
    }
    rig.tile.go(false);
    assert_eq!(rig.marked(), None);
    assert!(output.is_following(), "past the newest is its end");

    // From somewhere in the middle, it's the nearest.
    let middle = output.stack().place(3).expect("a place").rows_top + 200.0;
    output.vadjustment().expect("one").set_value(middle);
    rig.tile.go(true);
    assert_eq!(rig.marked(), Some(3));
    output.mark(None);
    output.vadjustment().expect("one").set_value(middle);
    rig.tile.go(false);
    assert_eq!(rig.marked(), Some(4));
    assert!(output.back_to_newest() && output.is_following());
    assert!(!output.back_to_newest(), "it is there already");

    // By pages, with a row that stays in sight.
    let page = f64::from(output.height()) - output.sizes().cell_height;
    let before = rig.scrolled();
    rig.tile.go_by_page(true);
    assert_eq!(rig.scrolled(), before - page);
    rig.tile.go_by_page(false);
    assert_eq!(rig.scrolled(), before);
    assert!(output.is_following());
}

#[gtk::test]
fn a_mark_and_a_selection_take_turns() {
    let rig = Rig::new();
    rig.run("echo one");
    rig.click(1, rig.on_heading(0), NONE);
    assert_eq!(rig.marked(), Some(0));
    rig.drag(rig.on(0, 0, 0), rig.on(0, 0, 2), NONE);
    assert_eq!(
        (rig.marked(), rig.selected().as_deref()),
        (None, Some("on"))
    );
    rig.tile.go(true);
    assert_eq!((rig.marked(), rig.selected()), (Some(0), None));
    // In the box, too.
    let buffer = rig.tile.view.buffer();
    buffer.set_text("in the box");
    let (start, end) = buffer.bounds();
    buffer.select_range(&start, &end);
    assert_eq!(rig.marked(), None);
    // A second click on the heading takes it away, and so does one elsewhere.
    for at in [rig.on_heading(0), rig.on(0, 0, 2)] {
        rig.click(1, rig.on_heading(0), NONE);
        assert_eq!(rig.marked(), Some(0));
        rig.click(1, at, NONE);
        assert_eq!(rig.marked(), None);
    }
    // Running something is going on from there.
    rig.click(1, rig.on_heading(0), NONE);
    rig.run("echo two");
    assert_eq!(rig.marked(), None);
}

#[gtk::test]
fn a_folded_block_is_its_heading_and_opens_with_a_click() {
    let rig = Rig::new();
    rig.run("seq 30");
    rig.run("true");
    rig.run("seq 5");
    let output = &rig.tile.output;
    let rows = |index: usize| output.stack().place(index).expect("a place").rows;
    let height = output.stack().height;
    rig.on_block(0, |tile| tile.fold_block());
    assert_eq!((rows(0), rows(2)), (0, 5));
    assert!(output.stack().height < height);
    let under = output.under(rig.on_heading(0).1).expect("a block");
    assert!(under.folded && under.has_output);
    // There is nothing to fold here.
    rig.on_block(1, |tile| tile.fold_block());
    assert!(!output.is_folded(2));
    // A copy still has all of it.
    rig.on_block(0, |tile| tile.copy_block(What::Output));
    let all: Vec<String> = (1..=30).map(|n| n.to_string()).collect();
    rig.clipboard_has(&output.clipboard(), &all.join("\n"));
    // A selection is what shows.
    pass(Duration::from_millis(50));
    rig.drag(rig.on_heading(0), rig.on(2, 0, 1), NONE);
    assert_eq!(rig.selected().as_deref(), Some("seq 30\ntrue\nseq 5\n1"));

    rig.notices.borrow_mut().clear();
    rig.click(1, rig.on_heading(0), NONE);
    assert!(
        rig.notices
            .borrow()
            .contains(&Notice::Command("block.fold"))
    );
    rig.tile.fold_all(true);
    assert_eq!((rows(0), rows(1), rows(2)), (0, 0, 0));
    rig.run("seq 3");
    assert_eq!(rows(3), 3, "a new one is open");
    rig.tile.fold_all(false);
    assert_eq!((rows(0), rows(2)), (30, 5));
    // One that runs stays open.
    rig.send("echo asking; read x");
    wait("the program", || rig.running_text() == "asking");
    rig.tile.fold_block();
    rig.tile.fold_all(true);
    pass(Duration::from_millis(50));
    assert_eq!((rows(0), rows(4)), (0, 2));
}

#[gtk::test]
fn folding_a_long_block_from_inside_shows_its_heading() {
    let rig = Rig::new();
    rig.run("echo before");
    rig.run("seq 300");
    for n in 0..30 {
        rig.run(&format!("echo {n}; echo; echo"));
    }
    let output = &rig.tile.output;
    let inside = output.stack().place(1).expect("a place").rows_top + 2000.0;
    output.vadjustment().expect("one").set_value(inside);
    rig.on_block(1, |tile| tile.fold_block());
    let top = output.stack().place(1).expect("a place").top - rig.scrolled();
    assert!((0.0..=output.sizes().pad).contains(&top), "{top}");
    assert!(!output.is_following());
}

#[gtk::test]
fn the_buttons_are_there_for_the_block_under_the_pointer() {
    let rig = Rig::new();
    rig.run("seq 3");
    rig.run("true");
    let tools = &rig.tile.tools;
    let shown = || {
        let all = [&tools.copy, &tools.again, &tools.fold];
        let names = all.iter().filter(|_| tools.frame.get_visible());
        names
            .filter(|button| button.get_visible())
            .map(|button| button.tooltip_text().expect("a name").to_string())
            .collect::<Vec<_>>()
    };
    let at = |index: usize| {
        let (_, y) = rig.on_heading(index);
        rig.tile.tools_for(Some(y));
        // In the middle of the heading, wherever they were before.
        let row = tools.frame.first_child().expect("the buttons");
        let height = row.measure(gtk::Orientation::Vertical, -1).1;
        assert!(height > 0);
        if tools.frame.get_visible() {
            let middle = f64::from(tools.frame.margin_top()) + f64::from(height) / 2.0;
            let heading = rig.tile.output.under(y).expect("a block").top
                + rig.tile.output.sizes().header / 2.0;
            assert!((middle - heading).abs() <= 1.0, "{middle}, {heading}");
        }
    };
    assert!(shown().is_empty());
    at(0);
    assert_eq!(
        shown(),
        ["Copy Command and Output", "Run Again", "Fold Output"]
    );
    at(1);
    assert_eq!(shown(), ["Copy Command and Output", "Run Again"]);
    rig.tile.tools_for(None);
    assert!(shown().is_empty());
    at(1);

    // A click asks for the command, about that block.
    at(0);
    rig.notices.borrow_mut().clear();
    let meant = Rc::new(Cell::new(None));
    let (weak, heard) = (Rc::downgrade(&rig.tile), meant.clone());
    rig.tile.connect_notice(move |notice| {
        if notice == Notice::Command("block.fold") {
            let tile = weak.upgrade().expect("still there");
            heard.set(tile.acting_on.get());
            tile.fold_block();
        }
    });
    tools.fold.emit_clicked();
    let first = rig.with(|session| session.blocks()[0].id);
    assert_eq!(meant.get(), Some(first));
    assert_eq!(rig.tile.acting_on.get(), None);
    assert_eq!(shown()[2], "Unfold Output", "it goes by what is there now");

    // While something is being selected they are in the way.
    rig.tile.pointer_pressed(1, 1, rig.on_heading(1), NONE);
    at(1);
    assert!(shown().is_empty());
    rig.tile.pointer_released(rig.on_heading(1), NONE);
    // A running program can be copied, and no more.
    rig.send("echo so far; read x");
    wait("the output", || rig.running_text() == "so far");
    at(2);
    assert_eq!(shown(), ["Copy Command and Output"]);
}

#[gtk::test]
fn the_newest_can_be_at_the_top() {
    let rig = Rig::new();
    rig.run("echo old");
    rig.tile.shared.newest_on_top.set(true);
    rig.tile.settings_changed();
    let output = &rig.tile.output;
    let top = |index: usize| output.stack().place(index).expect("a place").top;
    rig.run("echo newer");
    assert!(top(1) < top(0));
    assert_eq!(rig.scrolled(), 0.0);

    // As it prints, its last lines stay in sight.
    rig.send("seq 300; read x");
    wait("the output", || rig.running_text().ends_with("300"));
    pass(Duration::from_millis(50));
    let page = f64::from(output.height());
    let end = output.stack().place(2).expect("a place").bottom;
    assert!(output.is_following());
    assert_eq!(rig.scrolled(), end + output.sizes().pad - page);
    // What is being read stays put while something new comes on top.
    output.vadjustment().expect("one").set_value(top(0) - 50.0);
    assert!(!output.is_following());
    let at = top(0) - rig.scrolled();
    rig.with(|session| session.type_keys(b"\n".to_vec(), ""));
    wait("the end", || rig.is_waiting());
    rig.tile.run_list(vec!["seq 50".to_string()]);
    wait("the next", || rig.is_waiting() && rig.blocks().len() == 4);
    pass(Duration::from_millis(50));
    assert_eq!(top(0) - rig.scrolled(), at);
    rig.run("true");
    assert_eq!(
        rig.scrolled(),
        0.0,
        "the newest is short, so all of it shows"
    );

    // A selection and the keys go by what is on the screen.
    rig.run("echo x; echo y");
    rig.drag(rig.on(5, 1, 0), rig.on(3, 1, 1), NONE);
    assert_eq!(rig.selected().as_deref(), Some("y\ntrue\nseq 50\n1\n2"));
    for index in [5, 4, 3] {
        assert_ne!(rig.marked(), Some(index));
        rig.tile.go(index == 5);
        assert_eq!(rig.marked(), Some(index), "down is older here");
    }
    rig.tile.go(true);
    rig.tile.go(true);
    rig.tile.go(true);
    assert_eq!((rig.marked(), rig.scrolled()), (None, 0.0));
    // And back.
    rig.tile.shared.newest_on_top.set(false);
    rig.tile.settings_changed();
    assert!(top(4) < top(5) && output.is_following());
}

const NONE: gdk::ModifierType = gdk::ModifierType::empty();
const SHIFT: gdk::ModifierType = gdk::ModifierType::SHIFT_MASK;

#[gtk::test]
fn a_drag_selects_output_and_copy_takes_it() {
    let rig = Rig::new();
    rig.run(r"printf 'alpha beta\ngamma delta\n'");
    let output = &rig.tile.output;
    rig.drag(rig.on(0, 0, 6), rig.on(0, 1, 5), NONE);
    assert_eq!(rig.selected().as_deref(), Some("beta\ngamma"));
    rig.clipboard_has(&output.primary_clipboard(), "beta\ngamma");
    output.clipboard().set_text("before");
    rig.tile.copy();
    rig.clipboard_has(&output.clipboard(), "beta\ngamma");
    assert!(rig.box_focused());

    // From right to left is the same, and a click takes it away.
    rig.drag(rig.on(0, 0, 10), rig.on(0, 0, 6), NONE);
    assert_eq!(rig.selected().as_deref(), Some("beta"));
    rig.click(1, rig.on(0, 0, 2), NONE);
    assert_eq!(rig.selected(), None);
    assert!(!rig.tile.has_selection());
    // With nothing selected, copying leaves the clipboard alone.
    rig.tile.copy();
    rig.clipboard_has(&output.clipboard(), "beta\ngamma");
}

#[gtk::test]
fn two_clicks_take_a_word_and_three_a_line() {
    let rig = Rig::new();
    rig.run("echo 'see (/usr/share/x.txt) and more'");
    rig.click(2, rig.on(0, 0, 9), NONE);
    assert_eq!(rig.selected().as_deref(), Some("/usr/share/x.txt"));
    rig.click(3, rig.on(0, 0, 9), NONE);
    assert_eq!(
        rig.selected().as_deref(),
        Some("see (/usr/share/x.txt) and more")
    );
    rig.click(2, rig.on(0, 0, 60), NONE);
    assert!(!rig.tile.has_selection(), "there is no word");
    // A drag that began with two clicks goes from word to word.
    rig.tile.pointer_pressed(1, 2, rig.on(0, 0, 9), NONE);
    rig.tile.pointer_moved(rig.on(0, 0, 24), NONE);
    rig.tile.pointer_released(rig.on(0, 0, 24), NONE);
    assert_eq!(rig.selected().as_deref(), Some("/usr/share/x.txt) and"));
    // Shift and a click make it longer, and shorter.
    rig.click(1, rig.on(0, 0, 4), NONE);
    rig.click(1, rig.on(0, 0, 9), SHIFT);
    assert_eq!(rig.selected().as_deref(), Some("(/usr"));
    rig.click(1, rig.on(0, 0, 5), SHIFT);
    assert_eq!(rig.selected().as_deref(), Some("("));
}

#[gtk::test]
fn a_selection_over_blocks_has_the_commands_between_them() {
    let rig = Rig::new();
    rig.run("echo one");
    rig.run("true");
    rig.run("echo three");
    pass(Duration::from_millis(50));
    let whole = "ne\ntrue\necho three\nthr";
    rig.drag(rig.on(0, 0, 1), rig.on(2, 0, 3), NONE);
    assert_eq!(rig.selected().as_deref(), Some(whole));
    rig.drag(rig.on(2, 0, 3), rig.on(0, 0, 1), NONE);
    assert_eq!(rig.selected().as_deref(), Some(whole));

    // Back into the first block, the others let go of their part.
    rig.tile.pointer_pressed(1, 1, rig.on(0, 0, 0), NONE);
    rig.tile.pointer_moved(rig.on(2, 0, 3), NONE);
    rig.tile.pointer_moved(rig.on(0, 0, 2), NONE);
    rig.tile.pointer_released(rig.on(0, 0, 2), NONE);
    assert_eq!(rig.selected().as_deref(), Some("on"));
    let parts = rig.with(|session| {
        let texts = session
            .blocks()
            .iter()
            .map(|block| block.screen.selected_text());
        texts.collect::<Vec<_>>()
    });
    assert_eq!(parts, [Some("on".to_string()), None, None]);

    // A heading by itself is the command.
    rig.click(2, rig.on_heading(2), NONE);
    assert_eq!(rig.selected().as_deref(), Some("echo three"));
    rig.drag(rig.on_heading(1), rig.on(2, 0, 0), NONE);
    assert_eq!(rig.selected().as_deref(), Some("true\necho three"));
}

#[gtk::test]
fn a_terminal_has_one_selection() {
    let rig = Rig::new();
    rig.run("echo output");
    let buffer = rig.tile.view.buffer();
    buffer.set_text("in the box");
    let (start, end) = buffer.bounds();
    buffer.select_range(&start, &end);
    rig.drag(rig.on(0, 0, 0), rig.on(0, 0, 3), NONE);
    assert!(!buffer.has_selection());
    assert_eq!(rig.selected().as_deref(), Some("out"));
    assert_eq!(rig.box_text(), "in the box");
    let (start, end) = buffer.bounds();
    buffer.select_range(&start, &end);
    assert_eq!(rig.selected(), None);
    assert!(rig.tile.has_selection());
    // Or one marked block, which is what gets copied then.
    for mark in [
        |rig: &Rig| rig.tile.go(true),
        |rig: &Rig| {
            rig.click(1, rig.on_heading(0), NONE);
        },
    ] {
        let (start, end) = buffer.bounds();
        buffer.select_range(&start, &end);
        assert_eq!(rig.marked(), None);
        mark(&rig);
        assert_eq!((rig.marked(), buffer.has_selection()), (Some(0), false));
    }
}

#[gtk::test]
fn the_view_stands_still_while_something_is_selected() {
    let rig = Rig::new();
    let adjustment = rig.tile.output.vadjustment().expect("an adjustment");
    rig.run("seq 200");
    rig.send("sleep 0.2; seq 300; sleep 0.4; seq 200; read x");
    // Before the output comes, take hold of a number that shows.
    let (at, to) = (rig.on(0, 195, 0), rig.on(0, 197, 3));
    let value = adjustment.value();
    rig.tile.pointer_pressed(1, 1, at, NONE);
    wait("the first output", || rig.running_text().ends_with("300"));
    pass(Duration::from_millis(50));
    assert_eq!(adjustment.value(), value);
    rig.tile.pointer_moved(to, NONE);
    rig.tile.pointer_released(to, NONE);
    assert_eq!(rig.selected().as_deref(), Some("196\n197\n198"));
    wait("the rest", || rig.running_text().ends_with("200"));
    pass(Duration::from_millis(50));
    assert_eq!(adjustment.value(), value, "it is still being read");
    assert_eq!(rig.selected().as_deref(), Some("196\n197\n198"));

    // A click with nothing selected doesn't stop the view from following.
    rig.tile.output.follow();
    rig.click(1, (100.0, 100.0), NONE);
    assert!(rig.tile.output.is_following());
}

#[gtk::test]
fn the_view_moves_when_the_pointer_leaves_it() {
    let rig = Rig::new();
    let output = &rig.tile.output;
    let adjustment = output.vadjustment().expect("an adjustment");
    rig.run("seq 500");
    adjustment.set_value(2000.0);
    let start = rig.on(0, 100, 0);
    let start = if start.1 > 0.0 && start.1 < f64::from(output.height()) {
        start
    } else {
        (start.0, 50.0)
    };
    rig.tile.pointer_pressed(1, 1, start, NONE);
    let below = (start.0, f64::from(output.height()) + 60.0);
    rig.tile.pointer_moved(below, NONE);
    wait("the view to move", || adjustment.value() > 2400.0);
    rig.tile.pointer_released(below, NONE);
    let value = adjustment.value();
    let lines = rig.selected().expect("a selection").lines().count();
    assert!(lines > 30, "{lines}");
    pass(Duration::from_millis(100));
    assert_eq!(adjustment.value(), value, "and stops with the button");
}

#[gtk::test]
fn a_program_that_asks_for_the_mouse_gets_it() {
    let rig = Rig::new();
    // The terminal shows what `cat` is sent before it has read a line.
    rig.send(r"printf '\e[?1002h\e[?1006hhello\n'; cat");
    wait("the program", || rig.running_text() == "hello");
    let heard = || {
        let text = rig.running_text();
        text.lines().nth(1).unwrap_or_default().to_string()
    };
    let (from, to) = (rig.on(0, 0, 1), rig.on(0, 1, 4));
    rig.drag(from, to, NONE);
    let drag = "^[[<0;2;1M^[[<32;5;2M^[[<0;5;2m";
    wait("the drag", || heard() == drag);
    assert_eq!(rig.selected(), None);
    // The wheel, one notch and three rows of a touchpad.
    rig.tile.pointer_moved(from, NONE);
    assert!(rig.tile.wheel(-1.0, gdk::ScrollUnit::Wheel, NONE));
    let rows = 3.0 * rig.tile.output.sizes().cell_height;
    assert!(rig.tile.wheel(rows / 2.0, gdk::ScrollUnit::Surface, NONE));
    assert!(rig.tile.wheel(rows / 2.0, gdk::ScrollUnit::Surface, NONE));
    let all = format!("{drag}^[[<64;2;1M^[[<65;2;1M");
    wait("the wheel", || heard() == all);

    // With Shift, the person selects.
    rig.drag(from, rig.on(0, 0, 4), SHIFT);
    assert_eq!(rig.selected().as_deref(), Some("ell"));
    assert!(!rig.tile.wheel(-1.0, gdk::ScrollUnit::Wheel, SHIFT));
    pass(Duration::from_millis(50));
    assert_eq!(heard(), all);
    // The next click is the program's again.
    rig.click(1, from, NONE);
    assert_eq!(rig.selected(), None);
    wait("the click", || heard().ends_with("^[[<0;2;1M^[[<0;2;1m"));
}

#[gtk::test]
fn an_older_block_is_not_the_programs() {
    let rig = Rig::new();
    rig.run("echo older");
    rig.send(r"printf '\e[?1000h\e[?1006h'; cat");
    wait("the program", || {
        rig.with(|session| session.running().is_some_and(|it| it.screen.wants_mouse()))
    });
    pass(Duration::from_millis(50));
    rig.drag(rig.on(0, 0, 0), rig.on(0, 0, 3), NONE);
    assert_eq!(rig.selected().as_deref(), Some("old"));
    assert_eq!(rig.running_text(), "");
}

#[gtk::test]
fn the_wheel_moves_inside_a_full_screen_program() {
    let rig = Rig::new();
    rig.send(r"printf '\e[?1049h\e[2J\e[H'; cat");
    wait("the program", || rig.tile.full_screen.get());
    wait("the keyboard", || rig.output_focused());
    assert!(rig.tile.wheel(-1.0, gdk::ScrollUnit::Wheel, NONE));
    wait("three rows up", || rig.running_text() == "^[[A^[[A^[[A");
    let row = rig.tile.output.sizes().cell_height;
    assert!(rig.tile.wheel(row, gdk::ScrollUnit::Surface, NONE));
    wait("one down", || rig.running_text().ends_with("^[[A^[[B"));
    // It can be selected in, too.
    rig.drag(rig.on_screen(0, 0), rig.on_screen(0, 3), NONE);
    assert_eq!(rig.selected().as_deref(), Some("^[["));
    rig.press(gdk::Key::c, gdk::ModifierType::CONTROL_MASK);
    wait("the end", || rig.is_waiting());
}

#[gtk::test]
fn a_program_hears_of_the_focus_if_it_asked() {
    let rig = Rig::new();
    rig.send(r"printf '\e[?1004h'; cat");
    wait("the program", || {
        rig.with(|session| session.running().is_some_and(|it| it.screen.wants_focus()))
    });
    // On this display no window is ever the active one, so GTK says nothing.
    rig.tile.focus_changed(true);
    wait("the news", || rig.running_text() == "^[[I");
    rig.tile.focus_changed(false);
    wait("the other news", || rig.running_text() == "^[[I^[[O");
}

#[gtk::test]
fn a_selection_shows_under_its_text_whatever_colours_that_has() {
    let rig = Rig::new();
    rig.run(r"printf 'plain\n\e[48;2;1;2;3m\e[38;2;4;5;6mcoloured\e[0m\n'");
    let sizes = rig.tile.output.sizes();
    let place = *rig.tile.output.stack().place(0).expect("a place");
    let rows = |row: usize| {
        let top = (place.rows_top + row as f64 * sizes.cell_height) as usize;
        (top..top + sizes.cell_height as usize).collect::<Vec<_>>()
    };
    let byte = |value: f64| (value * 255.0).round() as u8;
    let marked = rig.tile.look.terminal_inks().selection;
    let marked = [byte(marked.r), byte(marked.g), byte(marked.b)];
    assert!(rig.picture().rows_with(marked).is_empty());
    rig.drag(rig.on(0, 0, 0), rig.on(0, 1, 3), NONE);
    let picture = rig.picture();
    assert_eq!(picture.rows_with(marked), [rows(0), rows(1)].concat());
    assert_eq!(
        picture.rows_with([1, 2, 3]),
        rows(1),
        "the rest of the word"
    );
    rig.click(1, rig.on(0, 0, 0), NONE);
    assert!(rig.picture().rows_with(marked).is_empty());

    rig.click(3, rig.on_heading(0), NONE);
    let heading = rig.picture().rows_with(marked);
    assert!(!heading.is_empty() && heading.iter().all(|y| *y < rows(0)[0]));
}

#[gtk::test]
fn the_box_grows_with_its_text_and_then_scrolls() {
    let rig = Rig::new();
    let view = &rig.tile.view;
    let scroller = &rig.tile.command_scroller;
    let line = scroller.height();
    assert_eq!(scroller.max_content_height(), BOX_LINES * line);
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

    // Pastes: one line more than fits, and many more.
    let adjustment = scroller.vadjustment();
    for lines in [9, 200] {
        view.buffer().set_text("");
        pass(Duration::from_millis(400));
        assert_eq!(scroller.height(), line);
        let text: Vec<String> = (1..=lines).map(|n| n.to_string()).collect();
        let text = text.join("\n");
        view.clipboard().set_text(&text);
        view.emit_by_name::<()>("paste-clipboard", &[]);
        wait("the paste", || rig.box_text() == text);
        pass(Duration::from_millis(400));
        let below = adjustment.upper() - f64::from(scroller.height());
        assert!(below > 0.0, "it doesn't all fit");
        assert_eq!(adjustment.value(), below, "the last line is at the bottom");
    }
    // The cursor can be further up.
    let buffer = view.buffer();
    let mut middle = buffer.iter_at_line(100).expect("a line");
    buffer.place_cursor(&middle);
    buffer.insert(&mut middle, "here\n");
    pass(Duration::from_millis(300));
    let at = f64::from(
        view.iter_location(&buffer.iter_at_mark(&buffer.get_insert()))
            .y(),
    );
    let (top, height) = (adjustment.value(), f64::from(scroller.height()));
    assert!(top <= at && at < top + height, "{at} in {top}, {height}");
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
    let tile = rig.another(Start::shell(&rig.folder));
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
    let tile = rig.another(Start::shell(&rig.folder));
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
