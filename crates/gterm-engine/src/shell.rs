// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/src/shell.rs
//! Starting bash so that it says where each command begins and ends.
//!
//! Bash reads `markers.bash` in place of `~/.bashrc`, which that file loads
//! itself. The markers are a private OSC with a random token. The standard ones
//! (OSC 133) won't do: any program can print them, and fish sends them by
//! default, so `ssh` or typing `fish` would cut a block short.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::vt::MARKER_OSC;

/// What bash reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    /// A command starts. Everything after it is the command's output. Bash
    /// repeats this for each command in one paste, with one `End` for all.
    Start,
    /// The prompt hooks run: a command ended, or bash ran nothing.
    End { exit: Option<i32>, folder: PathBuf },
    /// The prompt is on screen. Bash repeats this when it redraws the prompt,
    /// such as for a command longer than the screen.
    Ready,
}

/// The random word that makes one shell's markers its own.
#[derive(Clone, Debug)]
pub struct Token(String);

impl Token {
    pub fn random() -> io::Result<Self> {
        let mut bytes = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    /// The file bash starts with.
    pub fn startup(&self) -> String {
        let pipes = self.pipes().to_string_lossy().replace('\'', "'\\''");
        [include_str!("markers.bash"), include_str!("words.bash")]
            .concat()
            .replace("@TOKEN@", &self.0)
            .replace("@PIPE@", &format!("'{pipes}'"))
    }

    /// Where the pipes for its questions are, without the ending of their names.
    pub fn pipes(&self) -> PathBuf {
        runtime_folder().join(format!("gimbal-terminal-{}", self.0))
    }

    /// Read an OSC's content as one of this shell's markers.
    pub fn parse(&self, note: &[u8]) -> Option<Marker> {
        let rest = note
            .strip_prefix(MARKER_OSC.as_bytes())?
            .strip_prefix(b";")?
            .strip_prefix(self.0.as_bytes())?
            .strip_prefix(b";")?;
        // The folder comes last and may have a `;` of its own.
        let mut parts = rest.splitn(3, |byte| *byte == b';');
        match parts.next()? {
            b"start" => Some(Marker::Start),
            b"ready" => Some(Marker::Ready),
            b"end" => Some(Marker::End {
                exit: std::str::from_utf8(parts.next()?).ok()?.parse().ok(),
                folder: PathBuf::from(OsString::from_vec(parts.next()?.to_vec())),
            }),
            _ => None,
        }
    }
}

/// The start-up file on disk, for as long as bash needs it.
pub struct StartupFile(PathBuf);

/// A folder of the person's own that is empty after a restart.
fn runtime_folder() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

impl StartupFile {
    /// Write it where only this person can read it.
    pub fn write(token: &Token) -> io::Result<Self> {
        let path = runtime_folder().join(format!("gimbal-terminal-{}.bash", token.0));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let file_on_disk = Self(path);
        file.write_all(token.startup().as_bytes())?;
        Ok(file_on_disk)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StartupFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The person's own bash if that is their shell, else the one on `PATH`. Only
/// bash has markers so far.
pub fn program(shell: Option<OsString>) -> PathBuf {
    shell
        .map(PathBuf::from)
        .filter(|shell| shell.file_name().is_some_and(|name| name == "bash"))
        .unwrap_or_else(|| PathBuf::from("bash"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> Token {
        Token("abc123".to_string())
    }

    #[test]
    fn each_marker_reads_back() {
        let t = token();
        assert_eq!(t.parse(b"7717;abc123;start"), Some(Marker::Start));
        assert_eq!(t.parse(b"7717;abc123;ready"), Some(Marker::Ready));
        assert_eq!(
            t.parse(b"7717;abc123;end;130;/home/a b"),
            Some(Marker::End {
                exit: Some(130),
                folder: PathBuf::from("/home/a b")
            })
        );
    }

    #[test]
    fn a_folder_keeps_its_semicolons_and_bytes_that_are_not_text() {
        let Some(Marker::End { folder, .. }) = token().parse(b"7717;abc123;end;0;/a;b/\xff") else {
            panic!("an end");
        };
        assert_eq!(
            folder,
            PathBuf::from(OsString::from_vec(b"/a;b/\xff".to_vec()))
        );
    }

    #[test]
    fn another_token_or_a_broken_marker_is_nothing() {
        let t = token();
        for note in [
            &b"7717;guess;start"[..],
            b"7717;abc1234;start",
            b"7717;abc123",
            b"7717;abc123;",
            b"7717;abc123;end",
            b"7717;abc123;end;0",
            b"7717;abc123;other",
            b"133;C",
            b"",
        ] {
            assert_eq!(t.parse(note), None, "{}", String::from_utf8_lossy(note));
        }
    }

    #[test]
    fn a_random_token_is_new_each_time_and_fills_the_file() {
        let (a, b) = (Token::random().unwrap(), Token::random().unwrap());
        assert_ne!(a.0, b.0);
        assert_eq!(a.0.len(), 32);
        assert!(!a.startup().contains("@TOKEN@"));
        assert!(a.startup().contains(&a.0));
    }

    #[test]
    fn the_startup_file_is_private_and_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        let file = StartupFile::write(&Token::random().unwrap()).unwrap();
        let path = file.path().to_path_buf();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn only_bash_is_started() {
        let program = |shell: &str| program(Some(OsString::from(shell)));
        assert_eq!(program("/run/sw/bin/bash"), Path::new("/run/sw/bin/bash"));
        assert_eq!(program("/usr/bin/fish"), Path::new("bash"));
        assert_eq!(program(""), Path::new("bash"));
        assert_eq!(super::program(None), Path::new("bash"));
    }
}
