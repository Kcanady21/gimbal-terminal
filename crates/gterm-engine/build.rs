// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-term/build.rs
//! Link the shared libghostty-vt. The static one links too, but its debug info
//! names the Zig compiler's store path, so an unstripped app would pull in
//! about 900 MB.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if let Err(error) = pkg_config::Config::new()
        .atleast_version("1.0.2")
        .probe("libghostty-vt")
    {
        eprintln!(
            "gterm-engine needs libghostty-vt 1.0.2 or newer. On Gimbal OS, open the \
             rust-gtk.nix build shell; the flake has it as packages.libghostty-vt.\n\n{error}"
        );
        std::process::exit(1);
    }
}
