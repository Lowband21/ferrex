# Native webOS apps use the ARM EABI even on 64-bit sets.
{ pkgs }:
let
  sysroot = pkgs.callPackage ./sysroot.nix { };
  toolchain = pkgs.callPackage ./toolchain.nix { inherit sysroot; };
  rust = pkgs.callPackage ../dev-toolchain.nix { targets = [ toolchain.rustTarget ]; };
in
{
  inherit sysroot toolchain;
  bridge = import ./bridge.nix { inherit pkgs toolchain; };
  packetLinux = import ./libmpv.nix { inherit pkgs; };
  packetTV = import ./libmpv.nix { inherit pkgs toolchain; };
  shells.webos-cross = pkgs.mkShell {
    name = "ferrex-webos-cross";
    nativeBuildInputs = [
      rust
      toolchain
      toolchain.llvm
      pkgs.pkg-config
      pkgs.mold
      pkgs.python3
      pkgs.git
      pkgs.jq
      pkgs.zstd
      pkgs.qemu-user
    ];
    env = toolchain.cargoEnv // {
      FERREX_WEBOS_TARGET = toolchain.rustTarget;
      FERREX_WEBOS_SYSROOT = "${sysroot}";
      LIBCLANG_PATH = "${pkgs.lib.getLib pkgs.llvmPackages_22.libclang}/lib";
    };
    shellHook = ''
      export CARGO_TARGET_DIR="$PWD/target-nix"
    '';
  };
}
