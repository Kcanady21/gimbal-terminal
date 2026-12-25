# SPDX-License-Identifier: GPL-3.0-or-later
# NixOS module for Gimbal Terminal. The flake imports it with the package built
# from this repository.
{ gimbalTerminal }:
{ config, lib, ... }:
let
  cfg = config.programs.gimbal-terminal;
in
{
  options.programs.gimbal-terminal = {
    enable = lib.mkEnableOption "Gimbal Terminal";

    package = lib.mkOption {
      type = lib.types.package;
      default = gimbalTerminal;
      defaultText = "gimbal-terminal.packages.x86_64-linux.default";
      description = "The Gimbal Terminal package.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];
  };
}
