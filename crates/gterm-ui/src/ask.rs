// SPDX-License-Identifier: GPL-3.0-or-later
//! Asking for something that can take long, for a window that never waits long.

use std::io;
use std::time::{Duration, Instant};

pub enum Answer<T> {
    Now(T),
    /// It comes through this. If it never does, the channel closes.
    Later(async_channel::Receiver<T>),
}

/// Do this in a thread of its own, and wait so long for what it gives. Most of it comes
/// at once, and then the next frame has it already.
pub fn ask<T: Send + 'static>(
    name: &str,
    patience: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<Answer<T>> {
    let (to_window, answer) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let _ = to_window.send_blocking(work());
        })?;
    let end = Instant::now() + patience;
    while Instant::now() < end {
        if let Ok(answer) = answer.try_recv() {
            return Ok(Answer::Now(answer));
        }
        std::thread::sleep(Duration::from_micros(50));
    }
    Ok(Answer::Later(answer))
}
