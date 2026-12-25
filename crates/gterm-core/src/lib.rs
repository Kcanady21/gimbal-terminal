// SPDX-License-Identifier: GPL-3.0-or-later
//! What Gimbal Terminal decides without a window or a shell: its commands, its
//! settings, its command line, the commands run before, and how tabs, groups and
//! columns fit together.

#![forbid(unsafe_code)]

pub const APP_ID: &str = "io.github.kcanady21.GimbalTerminal";
pub const APP_NAME: &str = "Gimbal Terminal";
pub const BINARY: &str = "gimbal-terminal";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod cli;
pub mod command;
pub mod config;
pub mod desktop_keys;
mod files;
pub mod find;
pub mod history;
pub mod links;
pub mod lists;
pub mod manual;
pub mod news;
pub mod pages;
pub mod shell_text;
pub mod snippets;
pub mod tabs;
pub mod workspace;
