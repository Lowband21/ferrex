# Ferrex Player's Windows release: the composited player cross-built in the release profile, and
# two artifacts made from it.
#
# - ferrex-player-windows-x86_64.zip: a portable folder, `Ferrex Player\ferrex-player.exe` with
#   libmpv and every DLL they import from the pinned MSYS2 sysroot.
# - ferrex-player-windows-x86_64-setup.exe: an NSIS installer of the same folder, per user (no
#   administrator rights) under %LOCALAPPDATA%\Programs\Ferrex Player, with a Start-menu entry and
#   an uninstaller registered in Settings' installed apps.
#
# The player comes from the Space's vendored Cargo sources with the iced patches Windows needs
# (flake.nix, `windowsPlayerCargoVendorDir`), so a release build reads no cargo configuration.
# As nix/build-info/README.md asks, only this outer layer sees the release version: the compiled
# player does not, so a new version alone does not rebuild it.
{
  lib,
  runCommand,
  python3,
  zip,
  nsis,
  imagemagick,
  pkg-config,
  llvmPackages,
  craneLib,
  toolchain,
  libmpv,
  src,
  cargoVendorDir,
  version,
  revision,
  icon,
}:
let
  target = toolchain.rustTarget;
  sys = "${toolchain.sysroot}/clang64";
  numeric = builtins.match "([0-9]+)\\.([0-9]+)\\.([0-9]+).*" version;
  # NSIS's VIProductVersion takes four numbers.
  productVersion =
    if numeric == null then "0.0.0.0" else lib.concatStringsSep "." (numeric ++ [ "0" ]);
  common = toolchain.cargoEnv // {
    inherit src cargoVendorDir;
    pname = "ferrex-player-windows";
    # Fixed, so the compiled player's derivation does not change with the release version.
    version = "0";
    strictDeps = true;
    CARGO_BUILD_TARGET = target;
    cargoExtraArgs = "--locked -p ferrex-player --features mpv-vulkan-composited";
    doCheck = false;
    SQLX_OFFLINE = "true";
    LIBCLANG_PATH = "${lib.getLib llvmPackages.libclang}/lib";
    LIBMPV_LIB_DIR = "${libmpv}/lib";
    LIBMPV_INCLUDE_DIR = "${libmpv}/include";
    LIBMPV_DLL = "${libmpv}/bin/libmpv-2.dll";
    FERREX_WINDOWS_TARGET = target;
    FERREX_WINDOWS_SYSROOT = sys;
    nativeBuildInputs = [
      toolchain
      toolchain.llvm
      pkg-config
    ];
  };
  deps = craneLib.buildDepsOnly (common // { pname = "ferrex-player-windows-deps"; });
  player = craneLib.buildPackage (
    common
    // {
      cargoArtifacts = deps;
      # Windows binaries: nothing to patch, and host strip and RPATH tools do not apply.
      dontFixup = true;
      doNotRemoveReferencesToRustToolchain = true;
      installPhaseCommand = ''
        mkdir -p $out/bin
        cp target/${target}/release/ferrex-player.exe $out/bin/
      '';
    }
  );
  installer = ./installer.nsi;
in
runCommand "ferrex-player-windows-x86_64-${version}"
  {
    nativeBuildInputs = [
      python3
      zip
      nsis
      imagemagick
    ];
    passthru = { inherit player deps; };
  }
  ''
    root="$TMPDIR/Ferrex Player"
    python3 -I ${./image/vm.py} bundle --strict --out "$root" \
      --search ${libmpv}/bin --search ${sys}/bin \
      --objdump ${toolchain.llvm}/bin/llvm-objdump \
      ${player}/bin/ferrex-player.exe
    test -f "$root/libmpv-2.dll"
    ${toolchain.llvm}/bin/llvm-strip --strip-debug "$root"/*.dll
    cp -r --no-preserve=mode ${libmpv}/share/licenses "$root/licenses"
    magick ${icon} -define icon:auto-resize=256,128,64,48,32,16 "$root/ferrex-player.ico"

    mkdir -p $out
    (cd "$TMPDIR" && zip -qry -X "$out/ferrex-player-windows-x86_64.zip" "Ferrex Player")
    makensis -V2 -INPUTCHARSET UTF8 \
      -DSOURCE="$root" -DOUT="$out/ferrex-player-windows-x86_64-setup.exe" \
      -DVERSION=${lib.escapeShellArg version} -DPRODUCT_VERSION=${productVersion} \
      -DREVISION=${lib.escapeShellArg revision} \
      ${installer}
  ''
