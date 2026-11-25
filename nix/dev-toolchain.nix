# Rust toolchain for the dev shells, and so for the landing queue's gates.
#
# Release and deploy builds do not use this: the crane packages in flake.nix
# keep their own stable 1.92 toolchain with LLVM and read no Cargo config
# from here.
#
# Two toolchains sit behind one `cargo`:
#
# * Stable 1.92 (the packages' compiler) runs everything that only checks or
#   formats code: check, clippy, fmt, doc, and any build for another target or
#   profile. So clippy and fmt still prove that the stable packages accept the
#   code; a std API newer than 1.92 or a `#![feature]` is still an error.
#
# * A pinned nightly with Cranelift runs `build`, `test`, `run` and `rustc` in
#   the dev and test profiles for the host. Workspace crates, the code that
#   changes on every edit, are compiled by Cranelift; every dependency
#   (including its proc-macros and build scripts) stays on LLVM.
#
# Both read the same base configuration: dependencies at opt-level 3, built
# once and reused from the target directory, and mold as the host linker. The
# configuration is passed with `--config` instead of .cargo/config.toml, so the
# crane packages, CI and anyone outside the shell never see it, and the crane
# package sources do not change.
#
# Cranelift as distributed has no unwinding (its support is opt-in at build
# time and not enabled in the rustup component as of 2026). A panic can unwind
# out of Cranelift code into an LLVM-compiled catcher, so plain test failures
# and #[should_panic] tests work: libtest catches them. A catch_unwind that is
# instantiated in a Cranelift-compiled crate cannot catch: std::thread::spawn,
# tokio::spawn and uniffi scaffolding all are, so a panicking thread or task
# aborts the process ("failed to initiate panic"). Destructors do not run while
# a panic unwinds through Cranelift frames. Crates that rely on catching are
# listed under `llvmCrates` and stay on LLVM.
#
# FERREX_CRANELIFT=0 sends every command to the stable toolchain (dependencies
# still at opt-level 3, mold still the linker).
{
  rust-bin,
  symlinkJoin,
  makeWrapper,
  writeText,
  writeShellScript,
  lib,
  targets ? [ ],
}:
let
  stable = rust-bin.stable."1.92.0".default.override { inherit targets; };

  # The oldest nightly whose Cranelift implements the F16C conversions
  # (llvm.x86.vcvtph2ps.*) that `half` selects at run time on current CPUs.
  # With the last 1.92 nightly (2025-10-25) those calls compile to traps and
  # abort the player. Host only: Cranelift is never used for other targets.
  nightly = rust-bin.nightly."2025-12-22".minimal.override {
    extensions = [ "rustc-codegen-cranelift-preview" ];
  };

  # Workspace crates that catch panics, or whose tests do (see above). They are
  # compiled by LLVM on the nightly toolchain too.
  llvmCrates = [
    # Its uniffi scaffolding turns a panic into an InternalException; its host
    # tests check that.
    "ferrex-presentation-ffi"
    # The thumbnail service catches a panicking decoder, and tokio tasks
    # spawned here must not take the server down.
    "ferrex-server"
  ];

  baseConfig = writeText "ferrex-dev-cargo.toml" ''
    # Dependencies: optimised once, reused from the target directory. Line
    # tables keep file:line in backtraces at a fraction of full debuginfo.
    [profile.dev.package."*"]
    opt-level = 3
    debug = "line-tables-only"

    [target.x86_64-unknown-linux-gnu]
    rustflags = ["-C", "link-arg=-fuse-ld=mold"]
  '';

  craneliftConfig = writeText "ferrex-dev-cargo-cranelift.toml" (
    ''
      [unstable]
      codegen-backend = true

      [profile.dev]
      codegen-backend = "cranelift"

      [profile.dev.package."*"]
      codegen-backend = "llvm"
    ''
    + lib.concatMapStrings (crate: ''

      [profile.dev.package.${crate}]
      codegen-backend = "llvm"
    '') llvmCrates
  );

  cargo = writeShellScript "cargo" ''
    stable() {
      export RUSTC=${stable}/bin/rustc RUSTDOC=${stable}/bin/rustdoc
      exec ${stable}/bin/cargo --config ${baseConfig} "$@"
    }

    [ "''${FERREX_CRANELIFT:-1}" = 0 ] && stable "$@"

    # The subcommand is the first argument that is not a global option.
    sub= i=1
    while [ "$i" -le "$#" ]; do
      arg=''${!i}
      case $arg in
        --config | -Z | -C | --color | --explain) i=$((i + 2)) ;;
        -*) i=$((i + 1)) ;;
        *) sub=$arg; break ;;
      esac
    done
    case $sub in
      build | b | test | t | run | r | rustc) ;;
      *) stable "$@" ;;
    esac

    # Cranelift only for the host in the dev and test profiles.
    [ -n "''${CARGO_BUILD_TARGET:-}" ] && [ "$CARGO_BUILD_TARGET" != x86_64-unknown-linux-gnu ] && stable "$@"
    next=
    for arg in "$@"; do
      [ "$arg" = -- ] && break
      if [ -n "$next" ]; then
        case $next:$arg in
          target:x86_64-unknown-linux-gnu | profile:dev | profile:test) ;;
          *) stable "$@" ;;
        esac
        next=
        continue
      fi
      case $arg in
        --target) next=target ;;
        --profile) next=profile ;;
        --release | -r) stable "$@" ;;
        --target=x86_64-unknown-linux-gnu | --profile=dev | --profile=test) ;;
        --target=* | --profile=*) stable "$@" ;;
      esac
    done

    export RUSTC=${nightly}/bin/rustc RUSTDOC=${nightly}/bin/rustdoc
    exec ${nightly}/bin/cargo --config ${baseConfig} --config ${craneliftConfig} "$@"
  '';
in
symlinkJoin {
  name = "ferrex-dev-rust-${stable.version}";
  paths = [ stable ];
  nativeBuildInputs = [ makeWrapper ];
  passthru = {
    inherit
      stable
      nightly
      baseConfig
      craneliftConfig
      ;
  };
  # cargo-clippy runs its inner `cargo check` through $CARGO; point that at the
  # wrapper so clippy and check share the same configuration and artifacts.
  postBuild = ''
    rm "$out/bin/cargo" "$out/bin/cargo-clippy"
    ln -s ${cargo} "$out/bin/cargo"
    makeWrapper ${stable}/bin/cargo-clippy "$out/bin/cargo-clippy" \
      --set CARGO "$out/bin/cargo"
  '';
}
