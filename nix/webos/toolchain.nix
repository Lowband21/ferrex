# Keep ARM-specific flags out of host tools and procedural macros.
{
  lib,
  llvmPackages_22,
  pkg-config,
  qemu-user,
  runCommand,
  symlinkJoin,
  writeShellScriptBin,
  sysroot,
}:
let
  llvm = llvmPackages_22;
  clang = llvm.clang-unwrapped;
  triple = "arm-webos-linux-gnueabi";
  rustTarget = "armv7-unknown-linux-gnueabi";
  envTarget = lib.replaceStrings [ "-" ] [ "_" ] rustTarget;
  cargoTarget = "CARGO_TARGET_${lib.toUpper envTarget}";
  common = [
    "--target=${triple}"
    "--sysroot=${sysroot}"
    "-march=armv7-a"
    "-mfpu=neon"
    "-mfloat-abi=softfp"
  ];
  link = [
    "-fuse-ld=lld"
    "--ld-path=${llvm.lld}/bin/ld.lld"
    "-Wl,-rpath-link,${sysroot}/lib"
    "-Wl,-rpath-link,${sysroot}/usr/lib"
  ];
  compiler =
    name:
    writeShellScriptBin "${triple}-${name}" ''
      gcc=(${sysroot}/lib/gcc/${triple}/*)
      flags=(${lib.escapeShellArgs common} "--gcc-install-dir=$gcc")
      if [[ "${name}" == clang++ ]]; then
        include=(${sysroot}/usr/include/c++/*)
        flags+=(-nostdinc++ -isystem "$include" -isystem "$include/${triple}" -isystem "$include/backward")
      fi
      linking=1
      executable=1
      for arg in "$@"; do
        case "$arg" in -c|-S|-E|-M|-MM|-fsyntax-only) linking=0 ;;
          -shared|-static|-static-pie|-r) executable=0 ;; esac
      done
      if [[ "$linking" == 1 ]]; then
        flags+=(${lib.escapeShellArgs link})
        if [[ "$executable" == 1 ]]; then
          # The unwrapped Nix clang does not choose an ELF interpreter.
          flags+=(-Wl,--dynamic-linker=/lib/ld-linux.so.3)
        fi
      fi
      exec ${clang}/bin/${name} "''${flags[@]}" "$@"
    '';
  cc = compiler "clang";
  cxx = compiler "clang++";
  binutils = runCommand "webos-binutils" { } ''
    mkdir -p "$out/bin"
    for tool in ar ranlib nm objdump objcopy strip readelf; do
      ln -s ${llvm.llvm}/bin/llvm-$tool "$out/bin/${triple}-$tool"
    done
  '';
  runner = writeShellScriptBin "webos-run" ''
    # Never use the host shell's library search path inside the guest.
    exec ${qemu-user}/bin/qemu-arm -cpu cortex-a15 -L ${sysroot} \
      -U LD_PRELOAD -U LD_LIBRARY_PATH "$@"
  '';
  tools = symlinkJoin {
    name = "ferrex-webos-cross-toolchain";
    paths = [
      cc
      cxx
      binutils
      runner
    ];
  };
  targetFlags = "-C target-cpu=cortex-a15 -C target-feature=-soft-float,+vfp3,+neon -C debuginfo=0";
in
tools.overrideAttrs (old: {
  passthru = (old.passthru or { }) // {
    inherit
      triple
      rustTarget
      targetFlags
      sysroot
      ;
    llvm = llvm.llvm;
    cargoEnv = {
      "${cargoTarget}_LINKER" = "${tools}/bin/${triple}-clang";
      "${cargoTarget}_RUNNER" = "${tools}/bin/webos-run";
      "${cargoTarget}_RUSTFLAGS" = targetFlags;
      "CC_${envTarget}" = "${tools}/bin/${triple}-clang";
      "CXX_${envTarget}" = "${tools}/bin/${triple}-clang++";
      "AR_${envTarget}" = "${tools}/bin/${triple}-ar";
      "RANLIB_${envTarget}" = "${tools}/bin/${triple}-ranlib";
      "BINDGEN_EXTRA_CLANG_ARGS_${envTarget}" = lib.concatStringsSep " " common;
      "PKG_CONFIG_${envTarget}" = "${pkg-config}/bin/pkg-config";
      "PKG_CONFIG_SYSROOT_DIR_${envTarget}" = "${sysroot}";
      "PKG_CONFIG_LIBDIR_${envTarget}" = "${sysroot}/usr/lib/pkgconfig:${sysroot}/usr/share/pkgconfig";
    };
  };
})
