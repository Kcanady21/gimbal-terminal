// SPDX-License-Identifier: GPL-3.0-or-later
//! Gimbal Terminal: the GTK4 + libadwaita front end.

mod app;
mod header;
mod log;
mod look;
mod platform;
mod settings;
mod shortcuts;
mod split;
mod terminal;
mod title_bar;
mod window;

use std::cell::RefCell;
use std::ffi::OsString;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use gterm_core::cli::{self, CommandLine};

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
    match cli::parse(&args) {
        Ok(CommandLine { help: true, .. }) => {
            print!("{}", cli::HELP);
            return glib::ExitCode::SUCCESS;
        }
        Ok(CommandLine { version: true, .. }) => {
            println!("{} {}", gterm_core::APP_NAME, gterm_core::VERSION);
            return glib::ExitCode::SUCCESS;
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("{error}\nTry “gimbal-terminal --help” for the options.");
            return glib::ExitCode::new(2);
        }
    }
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

    let application = adw::Application::builder()
        .application_id(gterm_core::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    // Not in a second start, which only passes its folder on.
    application.connect_startup(move |_| {
        log::init_primary();
        log!("terminal", "libghostty-vt {library}");
    });
    application.connect_command_line(command_line);
    application.connect_shutdown(|_| log::shutdown());
    application.run()
}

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
            state_for(application).new_window(&folder);
            glib::ExitCode::SUCCESS
        }
        Err(error) => {
            command_line.printerr_literal(&format!("{error}\n"));
            glib::ExitCode::new(2)
        }
    }
}
