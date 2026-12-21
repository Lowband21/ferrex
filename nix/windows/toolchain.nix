# The cross toolchain for x86_64 Windows (MinGW-w64 with UCRT, LLVM), laid out as llvm-mingw does:
# nixpkgs' clang and lld 22 with the C runtime and LLVM 22's compiler-rt, libunwind and libc++ from
# the pinned MSYS2 sysroot. Its `x86_64-w64-mingw32-*` commands, the Meson cross file and the Cargo
# settings for `x86_64-pc-windows-gnullvm` are what every Windows build here uses.
{
  lib,
  runCommand,
  writeShellScriptBin,
  writeText,
  symlinkJoin,
  llvmPackages_22,
  pkg-config,
  sysroot,
}:
let
  llvm = llvmPackages_22;
  clang = llvm.clang-unwrapped;
  major = lib.versions.major clang.version;
  triple = "x86_64-w64-mingw32";
  sys = "${sysroot}/clang64";
  # MSYS2's LLVM 22 runtime, installed beside its newer default one.
  runtime = "${sys}/opt/llvm${major}";

  # Clang's own headers, with the Windows builds of compiler-rt beside them.
  resourceDir = runCommand "clang-${major}-mingw-resource-dir" { } ''
    mkdir -p "$out/lib"
    ln -s ${lib.getLib clang}/lib/clang/${major}/include "$out/include"
    ln -s ${runtime}/lib/clang/${major}/lib/windows "$out/lib/windows"
  '';

  # Flags for every compiler run, and those that only a link reads: a compile-only run gets none
  # of the latter, so a build that turns unused arguments into errors (Meson's checks do) still
  # sees what the compiler supports.
  common = [
    "--target=x86_64-w64-windows-gnu"
    "--sysroot=${sys}"
    "-resource-dir=${resourceDir}"
  ];
  link = [
    "-fuse-ld=lld"
    "--ld-path=${llvm.lld}/bin/ld.lld"
    "-rtlib=compiler-rt"
    "-unwindlib=libunwind"
    "-L${runtime}/lib"
  ];
  cxxCompile = [
    "-nostdinc++"
    "-isystem"
    "${runtime}/include/c++/v1"
  ];
  cxxLink = [ "-stdlib=libc++" ];

  wrap =
    name: program: compile: linking:
    writeShellScriptBin name ''
      for argument in "$@"; do
        case $argument in
          -c | -S | -E | -fsyntax-only | -M | -MM) exec ${program} ${lib.escapeShellArgs compile} "$@" ;;
        esac
      done
      exec ${program} ${lib.escapeShellArgs (compile ++ linking)} "$@"
    '';
  cc = wrap "${triple}-clang" "${clang}/bin/clang" common link;
  cxxWrapper = wrap "${triple}-clang++" "${clang}/bin/clang++" (common ++ cxxCompile) (link ++ cxxLink);
  windres = writeShellScriptBin "${triple}-windres" ''
    exec ${llvm.llvm}/bin/llvm-windres --target=pe-x86-64 --preprocessor=${cc}/bin/${triple}-clang \
      --preprocessor-arg=-E --preprocessor-arg=-xc --preprocessor-arg=-DRC_INVOKED "$@"
  '';

  links = runCommand "${triple}-binutils" { } ''
    mkdir -p "$out/bin"
    for tool in ar ranlib nm objdump objcopy strip dlltool readobj; do
      ln -s ${llvm.llvm}/bin/llvm-$tool "$out/bin/${triple}-$tool"
      ln -s ${llvm.llvm}/bin/llvm-$tool "$out/bin/llvm-$tool"
    done
    ln -s ${cc}/bin/${triple}-clang "$out/bin/${triple}-cc"
    ln -s ${cxxWrapper}/bin/${triple}-clang++ "$out/bin/${triple}-c++"
  '';

  tools = symlinkJoin {
    name = "ferrex-windows-cross-toolchain";
    paths = [
      cc
      cxxWrapper
      windres
      links
    ];
  };

  pkgConfigDirs = [
    "${sys}/lib/pkgconfig"
    "${sys}/share/pkgconfig"
  ];

  # Meson's cross file. Each build adds its own pkg-config directories with -Dpkg_config_path.
  mesonCross = writeText "x86_64-w64-mingw32.ini" ''
    [binaries]
    c = '${tools}/bin/${triple}-clang'
    cpp = '${tools}/bin/${triple}-clang++'
    ar = '${tools}/bin/${triple}-ar'
    ranlib = '${tools}/bin/${triple}-ranlib'
    nm = '${tools}/bin/${triple}-nm'
    strip = '${tools}/bin/${triple}-strip'
    windres = '${tools}/bin/${triple}-windres'
    pkg-config = '${pkg-config}/bin/pkg-config'

    [properties]
    pkg_config_libdir = [${lib.concatMapStringsSep ", " (dir: "'${dir}'") pkgConfigDirs}]
    needs_exe_wrapper = true

    [host_machine]
    system = 'windows'
    cpu_family = 'x86_64'
    cpu = 'x86_64'
    endian = 'little'
  '';

  rustTarget = "x86_64-pc-windows-gnullvm";
  envTarget = lib.replaceStrings [ "-" ] [ "_" ] rustTarget;
in
tools.overrideAttrs (old: {
  passthru = (old.passthru or { }) // {
    inherit
      triple
      rustTarget
      sysroot
      resourceDir
      mesonCross
      pkgConfigDirs
      ;
    llvm = llvm.llvm;
    # Cargo and the cc and pkg-config crates read these for the Windows target only.
    cargoEnv = {
      "CARGO_TARGET_${lib.toUpper envTarget}_LINKER" = "${tools}/bin/${triple}-clang";
      "CC_${envTarget}" = "${tools}/bin/${triple}-clang";
      "CXX_${envTarget}" = "${tools}/bin/${triple}-clang++";
      "AR_${envTarget}" = "${tools}/bin/${triple}-ar";
      "RANLIB_${envTarget}" = "${tools}/bin/${triple}-ranlib";
      # Line tables only: backtraces keep file:line, and a dev build of the player stays a few
      # GB instead of filling the slot's storage budget with DWARF.
      # iroh and iroh-relay also emit cdylibs. Without explicit exports MinGW
      # tries to export every internal Rust symbol and exceeds the PE limit.
      # Keep only declared exports. The player links the Rust libraries.
      "CARGO_TARGET_${lib.toUpper envTarget}_RUSTFLAGS" =
        "-C debuginfo=line-tables-only -C link-arg=-Wl,--exclude-all-symbols";
      "PKG_CONFIG_ALLOW_CROSS" = "1";
      "PKG_CONFIG_LIBDIR_${envTarget}" = lib.concatStringsSep ":" pkgConfigDirs;
    };
  };
})
