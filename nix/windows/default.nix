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
  libmpv = pkgs.callPackage ./libmpv.nix { inherit toolchain; };
  # What `cargo build --features mpv` for Windows links (crates/ferrex-player-mpv/build.rs).
  libmpvEnv = {
    LIBMPV_LIB_DIR = "${libmpv}/lib";
    LIBMPV_INCLUDE_DIR = "${libmpv}/include";
    LIBMPV_DLL = "${libmpv}/bin/libmpv-2.dll";
    FERREX_WINDOWS_LIBMPV = "${libmpv}";
  };
in
{
  inherit
    sysroot
    lavapipe
    toolchain
    libmpv
    ;
  shells = {
    windows-cross = pkgs.callPackage ./shell.nix {
      inherit rustToolchain toolchain;
      extraEnv = libmpvEnv;
    };
  };
}
