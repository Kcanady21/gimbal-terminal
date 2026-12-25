// SPDX-License-Identifier: GPL-3.0-or-later
//! Gimbal Terminal: the GTK4 + libadwaita front end.

mod app;
mod header;
mod help;
mod log;
mod look;
mod platform;
mod settings;
mod shortcuts;
mod snippets;
mod split;
mod terminal;
mod title_bar;
mod window;

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use gterm_core::cli::{self, CommandLine};
use terminal::{Program, Start};

thread_local! {
    /// The process state, alive for as long as the app runs.
    static STATE: RefCell<Option<Rc<app::State>>> = const { RefCell::new(None) };
}

fn main() -> glib::ExitCode {
    // What needs no window is answered before GTK looks for a display.
    if cli::running_as_root() {
        eprint!("{}", cli::ROOT_REFUSAL);
        return glib::ExitCode::FAILURE;
    }
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let line = match cli::parse(&args) {
        Ok(CommandLine { help: true, .. }) => {
            print!("{}", cli::HELP);
            return glib::ExitCode::SUCCESS;
        }
        Ok(CommandLine { version: true, .. }) => {
            println!("{} {}", gterm_core::APP_NAME, gterm_core::VERSION);
            return glib::ExitCode::SUCCESS;
        }
        Ok(line) => line,
        Err(error) => {
            eprintln!("{error}\nTry “gimbal-terminal --help” for the options.");
            return glib::ExitCode::new(2);
        }
    };
    let library = match gterm_engine::vt::check_library() {
        Ok(version) => version,
        Err(reason) => {
            eprintln!("{reason}");
            return glib::ExitCode::FAILURE;
        }
    };
    log::start();
    log::install_panic_hook();
    log::install_glib_writer();
    if line.program.is_some() {
        return run_program(line, library);
    }

    let application = adw::Application::builder()
        .application_id(gterm_core::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    // Not in a second start, which only passes its folder on.
    application.connect_startup(move |_| {
        log::init_primary(false);
        log!("terminal", "libghostty-vt {library}");
    });
    application.connect_command_line(command_line);
    application.connect_shutdown(|_| log::shutdown());
    application.run()
}

/// `-e`: a window for one program, in a process of its own. Whoever started it
/// waits for this program, and not for windows of an app that was running
/// already, or that is used for others in the meantime.
fn run_program(line: CommandLine, library: String) -> glib::ExitCode {
    let here = std::env::current_dir().ok();
    let folder = match cli::start_folder(line.folder.as_deref(), here.as_deref(), &glib::home_dir())
    {
        Ok(folder) => folder,
        Err(error) => {
            eprintln!("{error}");
            return glib::ExitCode::new(2);
        }
    };
    let exit = Rc::new(Cell::new(None));
    let start = Start {
        folder,
        program: Some(Program {
            arguments: line.program.unwrap_or_default(),
            exit: exit.clone(),
        }),
    };
    let application = adw::Application::builder()
        .application_id(gterm_core::APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    application.connect_startup(move |_| {
        log::init_primary(true);
        log!("terminal", "libghostty-vt {library}");
    });
    application.connect_activate(move |application| {
        state_for(application).new_window(start.clone());
    });
    application.connect_shutdown(|_| log::shutdown());
    let ended = application.run_with_args::<&str>(&[]);
    if ended != glib::ExitCode::SUCCESS {
        return ended;
    }
    glib::ExitCode::new(exit.get().unwrap_or(HUNG_UP) as u8)
}

/// The program was still running when its window closed: 128 and `SIGHUP`, as a
/// shell would say.
const HUNG_UP: i32 = 129;

fn state_for(application: &adw::Application) -> Rc<app::State> {
    STATE.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.get_or_insert_with(|| app::State::new(application))
            .clone()
    })
}

/// Every start, the first one and those a running app hears about, opens a
/// window.
fn command_line(
    application: &adw::Application,
    command_line: &gio::ApplicationCommandLine,
) -> glib::ExitCode {
    // GApplication passes the caller's whole argv, program name included.
    let args: Vec<OsString> = command_line.arguments().into_iter().skip(1).collect();
    let folder = cli::parse(&args).and_then(|line| {
        cli::start_folder(
            line.folder.as_deref(),
            command_line.cwd().as_deref(),
            &glib::home_dir(),
        )
    });
    match folder {
        Ok(folder) => {
            state_for(application).new_window(Start::shell(&folder));
            glib::ExitCode::SUCCESS
        }
        Err(error) => {
            command_line.printerr_literal(&format!("{error}\n"));
            glib::ExitCode::new(2)
        }
    }
}
