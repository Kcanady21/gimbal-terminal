// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/pty.rs
#![allow(unsafe_code)] // one `pre_exec`, in `spawn`
//! A shell on a pseudo-terminal.
//!
//! Two threads do the waiting, so the window never does. The reader's channel
//! holds only a few chunks: when the window is behind, the reader stops, the
//! kernel's buffer fills, and the program waits. The writer is apart from it, so
//! Ctrl+C gets through a flood.

use std::ffi::c_int;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Pid, Signal};
use rustix::pty::OpenptFlags;
use rustix::termios::{InputModes, OptionalActions, Winsize};

use crate::vt::Size;

/// The most output in one message, and how many may wait: half a megabyte.
const CHUNK: usize = 64 << 10;
const WAITING_CHUNKS: usize = 8;

/// How long a shell that was told to go may take before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// Enough for a loop around `read` or `write`.
const STACK: usize = 128 << 10;

unsafe extern "C" {
    /// signal(2), from the C library that the standard library links.
    fn signal(number: c_int, action: usize) -> usize;
}
/// `SIG_DFL`.
const DEFAULT_ACTION: usize = 0;
/// The last one before the real-time signals. `KILL` and `STOP` refuse, which
/// does no harm: they always have their default.
const LAST_SIGNAL: c_int = 31;

pub enum FromShell {
    Output(Vec<u8>),
    /// The shell has ended, and this is the last message. The code is what a
    /// parent shell would show: 128 and the signal for one that was killed.
    Over(Option<i32>),
}

pub struct Pty {
    master: Arc<OwnedFd>,
    shell: Pid,
    /// The shell has been collected, so its id may belong to someone else.
    collected: Arc<AtomicBool>,
    writer: mpsc::Sender<Vec<u8>>,
    /// Closing this wakes both threads.
    _stop: OwnedFd,
}

impl Pty {
    /// Start `command` as the leader of a new session on a new terminal.
    pub fn spawn(
        mut command: Command,
        size: Size,
    ) -> io::Result<(Self, async_channel::Receiver<FromShell>)> {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = rustix::pty::openpt(flags)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let tty = rustix::pty::ioctl_tiocgptpeer(&master, flags)?;
        // Backspace over an accented letter takes the whole letter.
        let mut modes = rustix::termios::tcgetattr(&tty)?;
        modes.input_modes |= InputModes::IUTF8;
        rustix::termios::tcsetattr(&tty, OptionalActions::Now, &modes)?;
        set_size(&master, size)?;
        // Both threads poll, so they can be told to stop.
        rustix::io::ioctl_fionbio(&master, true)?;

        command
            .stdin(Stdio::from(tty.try_clone()?))
            .stdout(Stdio::from(tty.try_clone()?))
            .stderr(Stdio::from(tty));
        // SAFETY: only system calls run between fork and exec. They allocate
        // nothing and take no lock.
        unsafe {
            command.pre_exec(|| {
                // A script that starts Gimbal Terminal with `&` makes it ignore
                // Ctrl+C, `nohup` makes it ignore the hang-up, and the shell
                // and everything in it would inherit that.
                for number in 1..=LAST_SIGNAL {
                    signal(number, DEFAULT_ACTION);
                }
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        // The command still holds this side of the terminal. Letting it go
        // means the last program to close the other ends the reading.
        drop(command);
        let shell = Pid::from_child(&child);
        let exited = rustix::process::pidfd_open(shell, rustix::process::PidfdFlags::empty())?;

        let master = Arc::new(master);
        let (stopped, stop) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?;
        let writer_stopped = stopped.try_clone()?;
        let (to_window, from_shell) = async_channel::bounded(WAITING_CHUNKS);
        let (to_writer, from_window) = mpsc::channel();
        let reader_master = master.clone();
        let collected = Arc::new(AtomicBool::new(false));
        let reader_collected = collected.clone();
        thread::Builder::new()
            .name("terminal-read".into())
            .stack_size(STACK)
            .spawn(move || {
                read_shell(&reader_master, &stopped, &exited, &to_window);
                drop(reader_master);
                let status = reap(child, &exited, &reader_collected);
                let _ = to_window.send_blocking(FromShell::Over(exit_code(status)));
            })?;
        let writer_master = master.clone();
        thread::Builder::new()
            .name("terminal-write".into())
            .stack_size(STACK)
            .spawn(move || write_shell(&writer_master, &writer_stopped, &from_window))?;

        Ok((
            Self {
                master,
                shell,
                collected,
                writer: to_writer,
                _stop: stop,
            },
            from_shell,
        ))
    }

    /// Send this to the program. It never waits.
    pub fn write(&self, data: Vec<u8>) {
        if !data.is_empty() {
            let _ = self.writer.send(data);
        }
    }

    /// Tell the program about a new size.
    pub fn resize(&self, size: Size) {
        let _ = set_size(&self.master, size);
    }

    /// The shell's process id, which is also its session's.
    pub fn shell(&self) -> i32 {
        self.shell.as_raw_nonzero().get()
    }
}

impl Drop for Pty {
    /// What closing a terminal window does: the program in front and the shell
    /// are told to hang up, and the shell passes it on to its other jobs.
    fn drop(&mut self) {
        if self.collected.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(front) = rustix::termios::tcgetpgrp(&*self.master)
            && front != self.shell
        {
            hang_up(front);
        }
        hang_up(self.shell);
    }
}

fn hang_up(group: Pid) {
    let _ = rustix::process::kill_process_group(group, Signal::HUP);
    // A stopped program can't act on it until it goes on.
    let _ = rustix::process::kill_process_group(group, Signal::CONT);
}

fn set_size(master: &OwnedFd, size: Size) -> io::Result<()> {
    let pixels = |cells: u16, cell: u32| (u32::from(cells) * cell).min(u32::from(u16::MAX)) as u16;
    rustix::termios::tcsetwinsize(
        master,
        Winsize {
            ws_row: size.rows.max(1),
            ws_col: size.cols.max(1),
            ws_xpixel: pixels(size.cols, size.cell_width),
            ws_ypixel: pixels(size.rows, size.cell_height),
        },
    )?;
    Ok(())
}

/// Pass on what the shell prints until it ends, or until the tile has gone.
fn read_shell(
    master: &OwnedFd,
    stopped: &OwnedFd,
    exited: &OwnedFd,
    to: &async_channel::Sender<FromShell>,
) {
    let ready = PollFlags::IN | PollFlags::HUP | PollFlags::ERR;
    // Every program has closed the terminal, but the shell lives on.
    let mut closed = false;
    loop {
        let mut fds = [
            PollFd::new(stopped, PollFlags::IN),
            PollFd::new(exited, PollFlags::IN),
            PollFd::new(master, PollFlags::IN),
        ];
        // A closed terminal is always "ready", so leave it out by then.
        let watched = if closed { 2 } else { 3 };
        match poll(&mut fds[..watched], None) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(_) => return,
        }
        if fds[0].revents().intersects(ready) {
            return;
        }
        let has_ended = fds[1].revents().intersects(ready);
        // Read what is there even when the shell has ended: its last words.
        let (chunk, end) = if closed {
            (Vec::new(), true)
        } else {
            read_chunk(master)
        };
        closed |= end;
        let empty = chunk.is_empty();
        if !empty && to.send_blocking(FromShell::Output(chunk)).is_err() {
            return;
        }
        if has_ended && empty {
            return;
        }
    }
}

/// Everything there is to read now, up to a chunk. The kernel hands out 4 KB at
/// a time. True when no program has the terminal open any more.
fn read_chunk(master: &OwnedFd) -> (Vec<u8>, bool) {
    let mut chunk = vec![0; CHUNK];
    let mut len = 0;
    let mut end = false;
    while len < chunk.len() {
        match rustix::io::read(master, &mut chunk[len..]) {
            Ok(0) | Err(Errno::IO) => {
                end = true;
                break;
            }
            Ok(n) => len += n,
            Err(Errno::INTR) => {}
            Err(_) => break, // AGAIN: nothing more for now
        }
    }
    chunk.truncate(len);
    (chunk, end)
}

fn write_shell(master: &OwnedFd, stopped: &OwnedFd, from: &mpsc::Receiver<Vec<u8>>) {
    while let Ok(data) = from.recv() {
        let mut rest = &data[..];
        while !rest.is_empty() {
            match rustix::io::write(master, rest) {
                Ok(n) => rest = &rest[n..],
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => {
                    // The program isn't reading. Wait for it, or for the tile
                    // to go.
                    let mut fds = [
                        PollFd::new(stopped, PollFlags::IN),
                        PollFd::new(master, PollFlags::OUT),
                    ];
                    let _ = poll(&mut fds, None);
                    if !fds[0].revents().is_empty() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    }
}

/// Collect the shell, so it doesn't stay behind as a zombie. One that ignores
/// the hang-up is killed.
fn reap(mut child: Child, exited: &OwnedFd, collected: &AtomicBool) -> Option<ExitStatus> {
    let grace = Timespec {
        tv_sec: GRACE.as_secs() as i64,
        tv_nsec: 0,
    };
    let ended =
        rustix::io::retry_on_intr(|| poll(&mut [PollFd::new(exited, PollFlags::IN)], Some(&grace)));
    if !matches!(ended, Ok(1..)) {
        let _ = child.kill();
    }
    collected.store(true, Ordering::SeqCst);
    child.wait().ok()
}

fn exit_code(status: Option<ExitStatus>) -> Option<i32> {
    let status = status?;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const SIZE: Size = Size {
        cols: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    /// Everything it prints, and how it ended.
    fn finish(from: &async_channel::Receiver<FromShell>) -> (String, Option<i32>) {
        let mut text = Vec::new();
        loop {
            match from.recv_blocking().expect("the last message is Over") {
                FromShell::Output(data) => text.extend(data),
                FromShell::Over(code) => return (String::from_utf8_lossy(&text).into(), code),
            }
        }
    }

    /// The live processes of one session, from /proc.
    fn alive(session: i32) -> Vec<String> {
        std::fs::read_dir("/proc")
            .expect("/proc")
            .flatten()
            .filter_map(|entry| {
                let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
                // "pid (name) state ppid pgrp session …"; a name can hold
                // spaces and brackets.
                let (head, rest) = stat.rsplit_once(')')?;
                let fields: Vec<&str> = rest.split_whitespace().collect();
                (fields.get(3)?.parse() == Ok(session) && fields[0] != "Z")
                    .then(|| head.to_string())
            })
            .collect()
    }

    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_program_gets_a_terminal_of_the_right_size_and_its_code_comes_back() {
        let (_pty, from) = Pty::spawn(sh("tty; stty size; exit 7"), SIZE).expect("a shell");
        let (text, code) = finish(&from);
        assert!(text.contains("/dev/pts/"), "{text:?}");
        assert!(text.contains("24 80"), "{text:?}");
        assert_eq!(code, Some(7));
    }

    #[test]
    fn output_printed_just_before_the_end_is_not_lost() {
        for _ in 0..20 {
            let (_pty, from) = Pty::spawn(sh("seq 1 5000"), SIZE).expect("a shell");
            let (text, code) = finish(&from);
            assert_eq!(text.lines().count(), 5000);
            assert_eq!(code, Some(0));
        }
    }

    #[test]
    fn a_program_reads_what_is_written_and_hears_about_a_resize() {
        let script = "read a; echo got $a; trap 'stty size; exit' WINCH; echo ready; \
                      while :; do sleep 0.01; done";
        let (pty, from) = Pty::spawn(sh(script), SIZE).expect("a shell");
        pty.write(b"hello\r".to_vec());
        let mut text = String::new();
        while !text.contains("ready") {
            if let Ok(FromShell::Output(data)) = from.recv_blocking() {
                text.push_str(&String::from_utf8_lossy(&data));
            }
        }
        assert!(text.contains("got hello"), "{text:?}");
        pty.resize(Size { cols: 100, ..SIZE });
        assert!(finish(&from).0.contains("24 100"));
    }

    #[test]
    fn a_program_that_is_killed_reports_the_signal() {
        let (_pty, from) = Pty::spawn(sh("kill -TERM $$"), SIZE).expect("a shell");
        assert_eq!(finish(&from).1, Some(128 + 15));
    }

    #[test]
    fn signals_the_app_ignores_still_work_in_the_shell() {
        const IGNORE: usize = 1;
        let ignored = [Signal::INT, Signal::QUIT, Signal::HUP].map(Signal::as_raw);
        let set = |action| {
            for number in ignored {
                // SAFETY: signal(2) with constants.
                unsafe { signal(number, action) };
            }
        };
        set(IGNORE);
        let started = Pty::spawn(sh("grep SigIgn /proc/self/status"), SIZE);
        set(DEFAULT_ACTION);
        let (_pty, from) = started.expect("a shell");
        assert_eq!(finish(&from).0.trim(), "SigIgn:\t0000000000000000");
    }

    #[test]
    fn a_flood_waits_for_the_window_and_ctrl_c_gets_through() {
        let (pty, from) = Pty::spawn(sh("yes"), SIZE).expect("a shell");
        wait_until("a full channel", || from.is_full());
        // Nobody reads, so nothing more may pile up here.
        thread::sleep(Duration::from_millis(50));
        assert_eq!(from.len(), WAITING_CHUNKS);
        let clock = Instant::now();
        pty.write(vec![3]);
        let (text, code) = finish(&from);
        assert_eq!(code, Some(128 + 2));
        assert!(text.len() < 40 * CHUNK, "{} bytes after it", text.len());
        assert!(clock.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_long_paste_does_not_hold_up_the_caller() {
        // Nothing reads it for a while: far more than the kernel keeps.
        let (pty, from) = Pty::spawn(
            sh("stty raw -echo; sleep 0.3; head -c 300000 | wc -c"),
            SIZE,
        )
        .expect("a shell");
        thread::sleep(Duration::from_millis(100));
        let clock = Instant::now();
        pty.write(vec![b'x'; 300_000]);
        assert!(clock.elapsed() < Duration::from_millis(50));
        assert!(finish(&from).0.contains("300000"));
    }

    #[test]
    fn closing_leaves_no_process_behind() {
        // One in front, one behind, and one that is stopped.
        let mut command = Command::new("bash");
        command.args(["--norc", "-i"]);
        let (pty, from) = Pty::spawn(command, SIZE).expect("bash");
        let session = pty.shell();
        pty.write(b"sleep 901 &\rsleep 902 & kill -STOP $!; sleep 903\r".to_vec());
        // Counted, not named: one can be stopped before it has become `sleep`.
        wait_until("bash and its three jobs", || alive(session).len() == 4);
        drop(pty);
        wait_until("every process to go", || alive(session).is_empty());
        // The threads end too, which closes the channel.
        while from.recv_blocking().is_ok() {}
    }

    #[test]
    fn a_shell_that_ignores_the_hang_up_is_killed() {
        let (pty, from) = Pty::spawn(
            sh("trap '' HUP; echo ready; while :; do sleep 0.05; done"),
            SIZE,
        )
        .expect("a shell");
        let session = pty.shell();
        assert!(matches!(from.recv_blocking(), Ok(FromShell::Output(_))));
        drop(pty);
        wait_until("the shell to be killed", || alive(session).is_empty());
    }

    #[test]
    fn closing_during_a_flood_or_a_stuck_write_ends_the_threads() {
        for script in ["yes", "stty raw -echo; echo ready; sleep 904"] {
            let (pty, from) = Pty::spawn(sh(script), SIZE).expect("a shell");
            let session = pty.shell();
            assert!(matches!(from.recv_blocking(), Ok(FromShell::Output(_))));
            pty.write(vec![b'x'; 500_000]);
            thread::sleep(Duration::from_millis(50));
            drop(pty);
            drop(from);
            wait_until("every process to go", || alive(session).is_empty());
        }
    }
}
