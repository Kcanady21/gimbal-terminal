// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/lib.rs
//! Gimbal Terminal's terminal, without anything on screen: bash on a pseudo-terminal,
//! one library terminal for each command, and the keys programs understand.
//!
//! - [`session`] is what a tile talks to.
//! - [`blocks`] holds the rules for blocks, with no terminal in them.
//! - [`shell`] starts bash with our markers, and [`pty`] runs it.
//! - [`vt`] is one terminal and the picture drawn from it, and [`keys`] turns a
//!   key press into bytes. Both stand on `sys`, the bindings to libghostty-vt.
//!
//! `unsafe` is allowed in `sys`, `vt`, `keys` and `pty`, and nowhere else. No
//! raw pointer leaves the crate.

pub mod blocks;
pub mod keys;
pub mod pty;
pub mod session;
pub mod shell;
mod sys;
pub mod vt;
