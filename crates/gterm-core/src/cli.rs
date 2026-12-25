// SPDX-License-Identifier: GPL-3.0-or-later
// After gimbal-text bdf9adb crates/gt-core/src/cli.rs
//! The command line: `gimbal-terminal [OPTION…] [FOLDER] [-e PROGRAM …]`.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

pub const HELP: &str = "\
Usage:
  gimbal-terminal [OPTION…] [FOLDER]
  gimbal-terminal [FOLDER] -e PROGRAM [ARGUMENT…]

  Opens a window with a terminal in FOLDER, or in the folder you are in. The
  first start also brings back what was open before.

Options:
  -e PROGRAM …       Run this program in the window instead of a shell. The
                     window closes when it ends, unless something went wrong.
                     This command ends with the window, with the program's
                     exit code.
  -h, --help         Show this help and exit
  -V, --version      Show the version and exit
";

/// Whether this process runs as root, as it does under `sudo`. The app never
/// does: under `sudo` it can't reach the desktop's display (sudo drops
/// `WAYLAND_DISPLAY`, so GTK only says "Failed to open display").
pub fn running_as_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// What `gimbal-terminal` prints, instead of starting, when it runs as root.
pub const ROOT_REFUSAL: &str = "\
Gimbal Terminal doesn't run with sudo or as root.

Under sudo it can't open a window on your screen. Run it as yourself, and use
sudo inside it for the commands that need it:

    gimbal-terminal
";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandLine {
    pub help: bool,
    pub version: bool,
    pub folder: Option<PathBuf>,
    /// What follows `-e`: a program and its arguments.
    pub program: Option<Vec<OsString>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// `args` are what follows the program's name.
pub fn parse(args: &[OsString]) -> Result<CommandLine, Error> {
    let mut line = CommandLine::default();
    let mut only_folders = false;
    for (index, arg) in args.iter().enumerate() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "-e" if !only_folders => {
                // Everything after it is the program's, whatever it looks like.
                let program = args[index + 1..].to_vec();
                if program.first().is_none_or(|name| name.is_empty()) {
                    return Err(Error("-e needs a program to run".to_string()));
                }
                line.program = Some(program);
                break;
            }
            "--" if !only_folders => only_folders = true,
            "-h" | "--help" if !only_folders => line.help = true,
            "-V" | "--version" if !only_folders => line.version = true,
            option if !only_folders && option.len() > 1 && option.starts_with('-') => {
                return Err(Error(format!("unknown option {option}")));
            }
            _ if line.folder.is_some() => {
                return Err(Error("only one folder can be given".to_string()));
            }
            _ => line.folder = Some(PathBuf::from(arg)),
        }
    }
    Ok(line)
}

/// Where the first terminal starts. `here` is the folder the command was
/// given in. Started from the desktop that can be `/`, which nobody means.
pub fn start_folder(folder: Option<&Path>, here: Option<&Path>, home: &Path) -> PathBuf {
    let base = here.filter(|here| *here != Path::new("/")).unwrap_or(home);
    folder.map_or_else(|| base.to_path_buf(), |folder| base.join(folder))
}

/// Whether there is the folder that was asked for. This can take minutes on a server
/// that is gone, so a running app leaves it to the one that was started.
pub fn check_folder(folder: &Path) -> Result<(), Error> {
    if folder.is_dir() {
        Ok(())
    } else {
        Err(Error(format!("{} is not a folder", folder.display())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &[&str]) -> Result<CommandLine, Error> {
        parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn a_folder_and_the_two_options_are_understood() {
        assert_eq!(line(&[]), Ok(CommandLine::default()));
        assert_eq!(line(&["src"]).unwrap().folder, Some("src".into()));
        assert!(line(&["-h"]).unwrap().help && line(&["--version"]).unwrap().version);
        assert_eq!(line(&["--", "-h"]).unwrap().folder, Some("-h".into()));
        assert!(
            line(&["--nonsense"])
                .unwrap_err()
                .to_string()
                .contains("--nonsense")
        );
        assert!(line(&["a", "b"]).is_err());
    }

    #[test]
    fn everything_after_e_is_the_programs() {
        let words = |words: &[&str]| Some(words.iter().map(OsString::from).collect::<Vec<_>>());
        let vim = line(&["-e", "vim", "--version", "-e", "a b"]).unwrap();
        assert_eq!(vim.program, words(&["vim", "--version", "-e", "a b"]));
        assert!(!vim.version && vim.folder.is_none());
        let there = line(&["src", "-e", "htop"]).unwrap();
        assert_eq!(
            (there.folder, there.program),
            (Some("src".into()), words(&["htop"]))
        );
        assert!(line(&["-e"]).is_err() && line(&["-e", ""]).is_err());
        assert_eq!(line(&["--", "-e"]).unwrap().folder, Some("-e".into()));
    }

    #[test]
    fn a_terminal_starts_where_it_was_asked_for() {
        let home = std::env::temp_dir();
        let start = |folder: Option<&str>, here: Option<&str>| {
            start_folder(folder.map(Path::new), here.map(Path::new), &home)
        };
        assert_eq!(start(None, Some("/usr")), Path::new("/usr"));
        assert_eq!(start(None, Some("/")), home);
        assert_eq!(start(None, None), home);
        assert_eq!(start(Some("/usr"), None), Path::new("/usr"));
        assert_eq!(start(Some("bin"), Some("/usr")), Path::new("/usr/bin"));
        let missing = start(Some("no-such-folder"), Some("/usr"));
        let error = check_folder(&missing).unwrap_err();
        assert_eq!(error.to_string(), "/usr/no-such-folder is not a folder");
        assert_eq!(check_folder(&home), Ok(()));
    }

    #[test]
    fn the_root_refusal_says_what_to_do_instead() {
        assert!(ROOT_REFUSAL.contains("use\nsudo inside it"));
        assert!(HELP.contains("[FOLDER]"));
    }
}
