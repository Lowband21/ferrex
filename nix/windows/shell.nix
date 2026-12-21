# The Windows dev shells (nix/windows/default.nix): build the player for x86_64 Windows from Linux,
# through the queue, and (windows-vm) run it in the test VM:
#   legion-queue check --shell windows-cross -- python3 scripts/dev/player-cargo.py build -p ferrex-player --target x86_64-pc-windows-gnullvm
#   legion-queue check --shell windows-vm --timeout 3600 -- scripts/qa/windows-vm run
# The host side matches the player shell (stable 1.92 for cross targets, mold for host build
# scripts), so host artifacts in a slot's target directory are shared with ordinary builds.
{
  lib,
  mkShell,
  rustToolchain,
  toolchain,
  pkg-config,
  mold,
  llvmPackages,
  python3,
  jq,
  git,
  zstd,
  zip,
  name ? "ferrex-windows-cross",
  extraPackages ? [ ],
  extraEnv ? { },
}:
mkShell {
  inherit name;
  nativeBuildInputs = [
    rustToolchain
    toolchain
    toolchain.llvm
    pkg-config
    mold
    jq
    git
    zstd
    zip
  ]
  ++ (if extraPackages == [ ] then [ python3 ] else extraPackages);
  env = toolchain.cargoEnv // {
    FERREX_WINDOWS_TARGET = toolchain.rustTarget;
    FERREX_WINDOWS_SYSROOT = "${toolchain.sysroot}/clang64";
    LIBCLANG_PATH = "${lib.getLib llvmPackages.libclang}/lib";
  } // extraEnv;
  shellHook = ''
    export CARGO_TARGET_DIR="$PWD/target-nix"
    echo "${name}: Windows target $FERREX_WINDOWS_TARGET"
  '';
}
