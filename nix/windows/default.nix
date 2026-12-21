# Ferrex's Windows builds and test loop, for x86_64 Windows (MinGW-w64 with UCRT, LLVM). See
# docs/windows-validation.md for how a check uses them.
{
  pkgs,
  rustToolchain,
  icedCompositor,
  crane,
}:
let
  sysroot = pkgs.callPackage ./sysroot.nix { set = "sysroot"; };
  lavapipe = pkgs.callPackage ./sysroot.nix { set = "lavapipe"; };
  toolchain = pkgs.callPackage ./toolchain.nix { inherit sysroot; };
  libmpv = pkgs.callPackage ./libmpv.nix { inherit toolchain; };
  image = pkgs.callPackage ./image { inherit toolchain lavapipe; };
  iced = pkgs.callPackage ./iced.nix icedCompositor;
  # What `cargo build --features mpv-vulkan-composited` for Windows links (crates/ferrex-player-mpv/build.rs).
  libmpvEnv = {
    LIBMPV_LIB_DIR = "${libmpv}/lib";
    LIBMPV_INCLUDE_DIR = "${libmpv}/include";
    LIBMPV_DLL = "${libmpv}/bin/libmpv-2.dll";
    FERREX_WINDOWS_OBJDUMP = "${toolchain.llvm}/bin/llvm-objdump";
    FERREX_WINDOWS_LIBMPV = "${libmpv}";
    # Picked up by scripts/dev/player-cargo.py for the Windows compositor.
    FERREX_WINDOWS_CARGO_CONFIG = "${iced.config}";
  };
  # The release's compiler: the crane packages' stable 1.92 with the Windows target, not the dev
  # shells' toolchain (nix/dev-toolchain.nix).
  releaseToolchain = pkgs.rust-bin.stable."1.92.0".default.override {
    targets = [ toolchain.rustTarget ];
  };
in
{
  # Ferrex Player's Windows release artifacts (release.nix), from the flake's source and its
  # vendored Cargo dependencies with Windows' iced patches.
  release =
    {
      src,
      cargoVendorDir,
      version,
      revision,
    }:
    pkgs.callPackage ./release.nix {
      craneLib = (crane.mkLib pkgs).overrideToolchain releaseToolchain;
      inherit
        toolchain
        libmpv
        src
        cargoVendorDir
        version
        revision
        ;
      icon = ../../flatpak/icons/512x512/apps/io.github.lowband21.FerrexPlayer.png;
    };
  inherit
    sysroot
    lavapipe
    toolchain
    libmpv
    image
    iced
    ;
  shells = {
    windows-cross = pkgs.callPackage ./shell.nix {
      inherit rustToolchain toolchain;
      extraEnv = libmpvEnv;
    };
    # The cross shell, the test image and what a run needs to drive it. KVM comes only from the
    # installed policy's [build.devices] grant for this shell's name.
    windows-vm = pkgs.callPackage ./shell.nix {
      inherit rustToolchain toolchain;
      name = "ferrex-windows-vm";
      extraPackages = [
        image.qemu
        pkgs.xorriso
        pkgs.ffmpeg-full
        (pkgs.python3.withPackages (ps: [ ps.pillow ]))
      ];
      extraEnv = libmpvEnv // {
        FERREX_WINDOWS_IMAGE = "${image.ready}";
        FERREX_WINDOWS_BASE = "${image.installed}";
        FERREX_WINDOWS_OVMF_CODE = image.ovmfCode;
      };
    };
  };
}
