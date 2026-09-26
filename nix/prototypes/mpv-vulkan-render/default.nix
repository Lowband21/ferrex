{ pkgs, pkgsPlayer }:

let
  sources = pkgs.callPackage ./sources.nix { };
  mpv = pkgsPlayer.callPackage ./mpv.nix { inherit sources; };
  regularWaylandAcceptanceRunner =
    pkgs.callPackage ./regular-wayland-acceptance-runner.nix { };
  regularWaylandAcceptanceCheck = pkgs.runCommand
    "ferrex-regular-wayland-acceptance-contract"
    { nativeBuildInputs = [ regularWaylandAcceptanceRunner ]; }
    ''
      mkdir -p "$out"
      ferrex-regular-wayland-acceptance --check > "$out/contract.txt"
    '';
in
{
  inherit mpv sources regularWaylandAcceptanceRunner regularWaylandAcceptanceCheck;
}
