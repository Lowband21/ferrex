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
  image = pkgs.callPackage ./image { inherit toolchain lavapipe; };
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
    image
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
        FERREX_WINDOWS_OBJDUMP = "${toolchain.llvm}/bin/llvm-objdump";
      };
    };
  };
}
