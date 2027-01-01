# The immutable player has no release identity. Changing only the version or
# revision reruns packaging without rebuilding Rust or its media libraries.
{
  lib,
  callPackage,
  runCommand,
  python3,
  binutils,
  imagemagick,
  cacert,
  pkg-config,
  llvmPackages_22,
  craneLib,
  toolchain,
  packetTV,
  bridge,
  src,
  cargoVendorDir,
  version,
  revision,
}:
let
  target = toolchain.rustTarget;
  triple = toolchain.triple;
  common = toolchain.cargoEnv // {
    inherit src cargoVendorDir;
    pname = "ferrex-player-webos";
    version = "0";
    strictDeps = true;
    CARGO_BUILD_TARGET = target;
    # Use the same code generation as the player timed on the TV. Avoid
    # rebuilding the complete UI and dependency graph at the final link.
    CARGO_PROFILE_RELEASE_LTO = "off";
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16";
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABI_RUSTFLAGS =
      toolchain.targetFlags + " -C link-arg=-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib";
    PKG_CONFIG_LIBDIR_armv7_unknown_linux_gnueabi = "${packetTV}/lib/pkgconfig";
    PKG_CONFIG_PATH_armv7_unknown_linux_gnueabi = "${packetTV}/lib/pkgconfig";
    PKG_CONFIG_SYSROOT_DIR_armv7_unknown_linux_gnueabi = "/";
    LIBCLANG_PATH = "${lib.getLib llvmPackages_22.libclang}/lib";
    SQLX_OFFLINE = "true";
    cargoExtraArgs = "--locked -p ferrex-player --no-default-features --features webos --bin ferrex-player";
    doCheck = false;
    nativeBuildInputs = [
      toolchain
      toolchain.llvm
      pkg-config
    ];
  };
  deps = craneLib.buildDepsOnly common;
  player = craneLib.buildPackage (
    common
    // {
      cargoArtifacts = deps;
      dontFixup = true;
      doNotRemoveReferencesToRustToolchain = true;
      installPhaseCommand = ''
        mkdir -p "$out/bin"
        ${triple}-strip --strip-unneeded target/${target}/release/ferrex-player -o "$out/bin/ferrex-player"
      '';
    }
  );
  sources = callPackage ./media-sources.nix { inherit packetTV; };
  icon = ../../flatpak/icons/512x512/apps/io.github.lowband21.FerrexPlayer.png;
in
runCommand "ferrex-player-webos-${version}"
  {
    nativeBuildInputs = [
      toolchain
      python3
      imagemagick
      binutils
    ];
    passthru = {
      inherit player deps sources;
      device = callPackage ./exercise.nix {
        inherit
          craneLib
          common
          deps
          toolchain
          packetTV
          bridge
          icon
          ;
      };
    };
  }
  ''
    set -euo pipefail
    mkdir -p "$out" app/lib app/fonts app/licenses
    cp ${player}/bin/ferrex-player app/
    cp -L ${packetTV}/lib/libmpv.so.2 app/lib/libmpv.so.2
    ${triple}-strip --strip-unneeded ${bridge}/lib/libferrex-webos.so -o app/lib/libferrex-webos.so
    cp ${../../design/assets/fonts/Inter.ttf} app/fonts/Inter.ttf
    cp ${../../design/assets/fonts/OFL.txt} app/fonts/OFL.txt
    cp ${cacert}/etc/ssl/certs/ca-bundle.crt app/ca-bundle.crt
    cp -R ${sources}/licenses/. app/licenses/
    chmod u+w app/licenses
    cp ${../../LICENSE} app/licenses/LICENSE
    cp ${../../LICENSE-APACHE} app/licenses/LICENSE-APACHE
    cp ${../../LICENSE-MIT} app/licenses/LICENSE-MIT
    magick ${icon} -resize 80x80 -strip PNG32:app/icon.png
    magick ${icon} -resize 130x130 -strip PNG32:app/large.png

    ${triple}-readelf -l app/ferrex-player | grep -F 'Requesting program interpreter: /lib/ld-linux.so.3'
    ${triple}-readelf -d app/ferrex-player > dynamic
    grep -F 'Library rpath: [$ORIGIN/lib]' dynamic
    if grep -E 'RUNPATH|lib(udev|GLX|vulkan|xkbcommon|X11)' dynamic; then exit 1; fi
    webos-run -E LD_TRACE_LOADED_OBJECTS=1 -E LD_BIND_NOW=1 -E LD_WARN=1 \
      -E LD_PRELOAD="$PWD/app/lib/libferrex-webos.so" ./app/ferrex-player > linked 2>&1
    cat linked
    grep -E 'libmpv.so.2 => .*/app/lib/libmpv.so.2' linked
    grep -F 'libplayerAPIs.so' linked
    if grep -E 'not found|undefined symbol|cannot be preloaded' linked; then exit 1; fi

    python3 -B ${./package.py} app "$out" ${lib.escapeShellArg version} ${lib.escapeShellArg revision}
    python3 -B ${./test-package.py} "$out"
    cp ${sources}/ferrex-webos-media.tar.gz "$out/"
  ''
