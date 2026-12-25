// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/lib.rs
//! Gimbal Terminal's terminal, without anything on screen: bash on a pseudo-terminal,
//! one library terminal for each command, and the keys programs understand.
//!
//! - [`session`] is what a tile talks to.
//! - [`blocks`] holds the rules for blocks, with no terminal in them.
//! - [`shell`] starts bash with our markers, and [`pty`] runs it. [`split`] asks
//!   bash where each command in a text ends.
//! - [`words`] asks the shell that waits what could come next, and [`help`] reads
//!   manuals.
//! - [`vt`] is one terminal and the picture drawn from it, and [`select`] what is
//!   selected in it. [`keys`] and [`mouse`] turn what the person does into bytes.
//!   All four stand on `sys`, the bindings to libghostty-vt.
//!
//! `unsafe` is allowed in those five and in `pty`, and nowhere else. No raw
//! pointer leaves the crate.

pub mod blocks;
pub mod help;
pub mod keys;
pub mod mouse;
pub mod pty;
pub mod select;
pub mod session;
pub mod shell;
pub mod split;
mod sys;
pub mod vt;
pub mod words;
