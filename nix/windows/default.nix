# Ferrex's Windows builds and test loop, for x86_64 Windows (MinGW-w64 with UCRT, LLVM). See
# docs/windows-validation.md for how a check uses them.
{
  pkgs,
  rustToolchain,
}:
let
  sysroot = pkgs.callPackage ./sysroot.nix { set = "sysroot"; };
  lavapipe = pkgs.callPackage ./sysroot.nix { set = "lavapipe"; };
  toolchain = pkgs.callPackage ./toolchain.nix { inherit sysroot; };
in
{
  inherit sysroot lavapipe toolchain;
  shells = {
    windows-cross = pkgs.callPackage ./shell.nix { inherit rustToolchain toolchain; };
  };
}
