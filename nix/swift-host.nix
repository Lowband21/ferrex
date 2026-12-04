# Separate Swift tooling pin; do not advance the server/player package universe.
# Provides Swift 6 and its matching SwiftPM, Foundation and XCTest modules.
{ system, playerShell }:
let
  source = builtins.fetchTree {
    type = "github";
    owner = "NixOS";
    repo = "nixpkgs";
    rev = "619c39f6eac5d1ed6b8f073a9414baf7034b2356";
    narHash = "sha256-oa2P5WZer1A4wuhatl92JyHHEjrrOdIyuvTuI5LUi9Q=";
  };
  pkgs = import source { inherit system; };
in
pkgs.mkShell {
  inputsFrom = [ playerShell ];
  nativeBuildInputs = [ pkgs.swift pkgs.swiftpm ];
  buildInputs = [ pkgs.swiftPackages.XCTest ];
}
