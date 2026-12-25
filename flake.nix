# SPDX-License-Identifier: GPL-3.0-or-later
{
  description = "Gimbal Terminal, a GTK terminal with a block for each command";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
  # Only for libghostty-vt: 26.11 has a snapshot from before its 1.0. Gimbal OS
  # points this at its own nixpkgs-unstable.
  inputs.nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs, nixpkgs-unstable, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      inherit (pkgs) lib;

      # nixos-unstable's recipe with 26.11's packages, so the app and the
      # library use one C library.
      libghostty-vt = pkgs.callPackage
        "${nixpkgs-unstable}/pkgs/by-name/li/libghostty-vt/package.nix"
        { };

      # What the app shows as examples: the tldr pages, in English and for Linux,
      # by the tldr-pages team and contributors, CC BY 4.0. By its revision, because
      # the project's own downloads change under the same name. For newer ones, change
      # `rev` and put the hash in that the next build asks for.
      tldr-pages = pkgs.fetchFromGitHub {
        owner = "tldr-pages";
        repo = "tldr";
        rev = "9dd4d701e5e5e151a7de2beb32f59f6a6dafeba3"; # 2026-12-25
        # Of some 60,000 files.
        postFetch = "cd $out; mkdir keep; mv LICENSE.md keep/; mv pages/common pages/linux keep/; find . -mindepth 1 -maxdepth 1 ! -name keep -exec rm -r {} +; mv keep/* .; rmdir keep";
        hash = "sha256-ZcJq2BDjtErQ0dIc+AKLqrInYBf4MwHStEzlqaWow1Q=";
      };

      # All of them in one file, as `pages.rs` reads it: seven thousand small ones
      # would take 28 MB. Those for Linux come last, and count.
      examples = pkgs.runCommand "gimbal-terminal-examples" { } ''
        mkdir -p $out/share/gimbal-terminal $out/share/doc/gimbal-terminal
        awk 'FNR == 1 {
            name = FILENAME
            sub(/.*\//, "", name)
            sub(/\.md$/, "", name)
            print "=" name
          }
          { print }' ${tldr-pages}/common/*.md ${tldr-pages}/linux/*.md \
          > $out/share/gimbal-terminal/examples.txt
        cp ${tldr-pages}/LICENSE.md $out/share/doc/gimbal-terminal/examples-LICENSE.md
      '';

      gimbal-terminal = pkgs.rustPlatform.buildRustPackage {
        pname = "gimbal-terminal";
        version = (lib.importTOML ./Cargo.toml).workspace.package.version;

        # The workspace (with its embedded SVG icons) and the install data.
        # `target/`, `docs/` and `scripts/` stay out.
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./packaging
          ];
        };
        cargoLock.lockFile = ./Cargo.lock;

        nativeBuildInputs = [ pkgs.pkg-config pkgs.wrapGAppsHook4 ];
        buildInputs = [
          pkgs.glib
          pkgs.gtk4
          pkgs.libadwaita
          pkgs.gtksourceview5
          pkgs.wayland
          libghostty-vt
        ];

        # The tests open windows and need a display and a session bus; the Nix
        # sandbox has neither. `scripts/check.sh` runs them.
        doCheck = false;

        postInstall = ''
          app=io.github.kcanady21.GimbalTerminal
          install -Dm644 "packaging/$app.desktop" \
            "$out/share/applications/$app.desktop"
          install -Dm644 "packaging/icons/$app-symbolic.svg" \
            "$out/share/icons/hicolor/scalable/apps/$app-symbolic.svg"
          cp -r ${examples}/share/. $out/share/
        '';

        meta = {
          description = "GTK terminal with a block for each command";
          homepage = "https://github.com/Kcanady21/gimbal-terminal";
          license = lib.licenses.gpl3Plus;
          mainProgram = "gimbal-terminal";
          platforms = [ system ];
        };
      };
    in
    {
      packages.${system} = {
        inherit examples gimbal-terminal libghostty-vt;
        default = gimbal-terminal;
      };
      checks.${system} = { inherit gimbal-terminal; };

      nixosModules.default = import ./nix/gimbal-terminal.nix {
        gimbalTerminal = gimbal-terminal;
      };
    };
}
