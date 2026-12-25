// SPDX-License-Identifier: GPL-3.0-or-later
//! The text of a command's manual.
//!
//! The command itself is never run to find out: `man` has the manuals of programs,
//! and bash those of the commands it has built in.
//!
//! What a person types can be a password, and other people on the computer can see
//! what a program is started with. So it is first found out which manuals there
//! are, and nothing but one of those names is ever given to `man` or bash.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long `man` may take. A long manual needs a tenth of a second.
const PATIENCE: Duration = Duration::from_secs(10);

/// More than this is no manual.
const LONGEST: u64 = 8 << 20;

/// So wide that no option's description goes on in a second line.
const WIDTH: &str = "1000";

/// The parts of the manual that are about commands, for people, for administrators
/// and to play. `printf` has a page in another part, too, for programmers.
const PARTS: [&str; 3] = ["1", "8", "6"];

/// What there are manuals for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manuals {
    bash: PathBuf,
    man: PathBuf,
    /// The commands bash has built in. It runs those, and not a program with the
    /// same name.
    builtin: HashSet<String>,
    programs: HashSet<String>,
}

impl Manuals {
    /// Look around. This takes some milliseconds.
    pub fn find(bash: &Path, man: &Path) -> Self {
        let mut list = Command::new(bash);
        list.args(["-c", "compgen -A builtin; compgen -A keyword"])
            .env_remove("BASH_ENV");
        let builtin = output(list).unwrap_or_default();
        let mut folders = Command::new(man);
        folders.arg("-w").env_remove("MANOPT");
        let folders = output(folders).unwrap_or_default();
        let mut programs = HashSet::new();
        for folder in std::env::split_paths(folders.trim()) {
            for part in PARTS {
                let files = fs::read_dir(folder.join(format!("man{part}")));
                let files = files.into_iter().flatten().flatten();
                let names = files.filter_map(|file| {
                    let file = file.file_name().into_string().ok()?;
                    page_name(&file).map(String::from)
                });
                programs.extend(names);
            }
        }
        Self {
            bash: bash.to_path_buf(),
            man: man.to_path_buf(),
            builtin: builtin.lines().map(String::from).collect(),
            programs,
        }
    }

    pub fn is_builtin(&self, name: &str) -> bool {
        self.builtin.contains(name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.is_builtin(name) || self.programs.contains(name)
    }

    /// The manual of the command with this name, as `bash` or `man` prints it.
    pub fn read(&self, name: &str) -> Option<String> {
        if self.is_builtin(name) {
            let mut help = Command::new(&self.bash);
            help.args(["-c", "help -m -- \"$1\"", "bash", name])
                .env_remove("BASH_ENV");
            // Some have none, such as `]]`.
            if let Some(text) = output(help) {
                return Some(text);
            }
        }
        if !self.programs.contains(name) {
            return None;
        }
        let mut manual = Command::new(&self.man);
        manual
            .args(["-S", &PARTS.join(":"), "-P", "cat", "--", name])
            .env("MANWIDTH", WIDTH)
            .env_remove("MANOPT")
            .env_remove("MAN_KEEP_FORMATTING");
        output(manual)
    }
}

/// `git-commit` of `git-commit.1.gz`.
fn page_name(file: &str) -> Option<&str> {
    let packed = [".gz", ".zst", ".xz", ".bz2", ".lzma"];
    let file = packed
        .iter()
        .find_map(|end| file.strip_suffix(end))
        .unwrap_or(file);
    let (name, part) = file.rsplit_once('.')?;
    let is_part = part.starts_with(|first: char| first.is_ascii_digit());
    (is_part && !name.is_empty() && !name.starts_with('-')).then_some(name)
}

/// What it prints, if it ends well.
fn output(mut command: Command) -> Option<String> {
    let mut run = move || -> io::Result<Option<String>> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut out = child.stdout.take();
        let reading = thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(out) = &mut out {
                let _ = out.take(LONGEST).read_to_end(&mut bytes);
            }
            bytes
        });
        let end = Instant::now() + PATIENCE;
        while !reading.is_finished() && Instant::now() < end {
            thread::sleep(Duration::from_millis(1));
        }
        if !reading.is_finished() {
            let _ = child.kill();
        }
        let ended = child.wait()?;
        let text = reading.join().unwrap_or_default();
        Ok((ended.success() && !text.is_empty())
            .then(|| String::from_utf8_lossy(&text).into_owned()))
    };
    run().ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gterm_core::manual::Manual;
    use std::os::unix::fs::PermissionsExt;

    /// A folder with manuals, and something that stands in for `man` and writes
    /// down what it is asked.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let name = format!("gimbal-terminal-man-{}-{number}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            for part in ["man1", "man8", "man3"] {
                fs::create_dir_all(folder.join(part)).expect("a folder");
            }
            for page in [
                "man1/git-commit.1.gz",
                "man1/broken.1",
                "man1/echo.1.gz",
                "man8/mount.8.zst",
                "man3/malloc.3.gz",
                "man1/README",
            ] {
                fs::write(folder.join(page), "").expect("a page");
            }
            let script = format!(
                "#!/usr/bin/env bash\n[ \"$1\" = -w ] && {{ echo {0}:/nowhere; exit; }}\n\
                 echo \"$@\" >>{0}/asked\n[ \"${{@: -1}}\" = broken ] && exit 16\n\
                 printf '%s|' \"$@\" \"$MANWIDTH\"\n",
                folder.display()
            );
            let man = folder.join("man");
            fs::write(&man, script).expect("a script");
            fs::set_permissions(&man, fs::Permissions::from_mode(0o700)).expect("a script");
            Self(folder)
        }

        fn manuals(&self) -> Manuals {
            Manuals::find(&crate::shell::program(None), &self.0.join("man"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn bash_has_manuals_for_what_it_has_built_in() {
        let manuals = Manuals::find(&crate::shell::program(None), Path::new("/no/such/man"));
        assert!(manuals.is_builtin("cd") && manuals.has("for") && !manuals.has("ls"));
        let cd = manuals.read("cd").expect("a manual");
        let cd = Manual::read(&cd);
        assert_eq!(cd.about, "Change the shell working directory");
        let entry = cd.entry("-P").expect("an option");
        assert!(
            entry.about.starts_with("use the physical directory"),
            "{entry:?}"
        );
        let keyword = manuals.read("for").expect("a manual");
        assert!(Manual::read(&keyword).about.starts_with("Execute commands"));
        assert_eq!(manuals.read("ls"), None);
        assert_eq!(manuals.read("]]"), None);
    }

    #[test]
    fn a_program_has_its_manual_from_man() {
        let scratch = Scratch::new();
        let manuals = scratch.manuals();
        let asked = manuals.read("git-commit").expect("a text");
        assert_eq!(asked, "-S|1:8:6|-P|cat|--|git-commit|1000|");
        assert!(manuals.has("mount") && !manuals.has("malloc") && !manuals.has("README"));
        assert_eq!(manuals.read("broken"), None);
        // Bash runs its own, so that one's manual counts.
        assert!(
            manuals
                .read("echo")
                .is_some_and(|text| text.starts_with("NAME"))
        );
    }

    #[test]
    fn nothing_that_was_typed_is_given_to_another_program() {
        let scratch = Scratch::new();
        let manuals = scratch.manuals();
        for typed in [
            "hunter2",
            "git-hunter2",
            "",
            "-f",
            "../x",
            "$(ls)",
            "*",
            "mal*",
        ] {
            assert_eq!(manuals.read(typed), None, "{typed:?}");
        }
        assert!(!scratch.0.join("asked").exists(), "nobody was asked");
    }

    #[test]
    fn a_page_is_named_by_its_file() {
        assert_eq!(page_name("ls.1.gz"), Some("ls"));
        assert_eq!(
            page_name("systemd-x.service.8.zst"),
            Some("systemd-x.service")
        );
        assert_eq!(page_name("mkfs.ext4.8"), Some("mkfs.ext4"));
        assert_eq!(page_name("lsof.1m.gz"), Some("lsof"));
        for other in ["README", "x.gz", ".1", "-f.1", "index.html"] {
            assert_eq!(page_name(other), None, "{other}");
        }
    }
}
