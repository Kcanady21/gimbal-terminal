// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing files that only the person can read.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Make the folder this file goes into.
pub(crate) fn make_folder_for(file: &Path) -> io::Result<()> {
    let Some(folder) = file.parent() else {
        return Ok(());
    };
    DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

/// Put this in the file. It is written beside it, and then put in its place, so there
/// is always a whole one.
pub(crate) fn replace(file: &Path, text: &str) -> io::Result<()> {
    make_folder_for(file)?;
    let mut beside = file.as_os_str().to_owned();
    beside.push(".new");
    let beside = PathBuf::from(beside);
    let _ = fs::remove_file(&beside);
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&beside)?;
    out.write_all(text.as_bytes())?;
    // Or the name could be on the disk without the text when the power goes.
    out.sync_all()?;
    fs::rename(&beside, file)
}
