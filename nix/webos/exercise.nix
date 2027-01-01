# Built on demand, separate from the Homebrew release. The two builds
# share the same TV shell, media library and decoder bridge.
{
  runCommand,
  makeWrapper,
  python3,
  openssh,
  binutils,
  ffmpeg-full,
  imagemagick,
  cacert,
  craneLib,
  common,
  deps,
  toolchain,
  packetTV,
  bridge,
  icon,
}:
let
  target = toolchain.rustTarget;
  triple = toolchain.triple;
  python = python3.withPackages (ps: [ ps.pillow ]);
  tester = craneLib.buildPackage (
    common
    // {
      pname = "ferrex-webos-device-check";
      cargoArtifacts = deps;
      cargoExtraArgs = "--locked -p ferrex-player --no-default-features --features webos,tv-shell-qa --bin ferrex-player";
      CARGO_PROFILE_RELEASE_PANIC = "unwind";
      dontFixup = true;
      doNotRemoveReferencesToRustToolchain = true;
      postBuild = ''
        cargo build --locked --release --target ${target} -p ferrex-player-mpv --features webos --example webos-decoder
      '';
      installPhaseCommand = ''
        mkdir -p "$out"
        ${triple}-strip --strip-unneeded target/${target}/release/ferrex-player -o "$out/ferrex-tv-check"
        ${triple}-strip --strip-unneeded target/${target}/release/examples/webos-decoder -o "$out/metadata"
      '';
    }
  );
  qa = ../../scripts/qa;
in
runCommand "ferrex-webos-tv-check"
  {
    nativeBuildInputs = [
      toolchain
      python
      ffmpeg-full
      imagemagick
      makeWrapper
      binutils
    ];
  }
  ''
    set -eu
    mkdir -p app/{lib,fonts} metadata fixtures "$out/bin" "$out/share"
    cp ${tester}/ferrex-tv-check app/
    cp -L ${packetTV}/lib/libmpv.so.2 app/lib/
    ${triple}-strip --strip-unneeded ${bridge}/lib/libferrex-webos.so -o app/lib/libferrex-webos.so
    cp ${../../design/assets/fonts/Inter.ttf} app/fonts/Inter.ttf
    cp ${../../design/assets/fonts/OFL.txt} app/fonts/OFL.txt
    cp ${cacert}/etc/ssl/certs/ca-bundle.crt app/ca-bundle.crt
    magick ${icon} -resize 80x80 -strip PNG32:app/icon.png
    magick ${icon} -resize 130x130 -strip PNG32:app/large.png
    webos-run -E LD_LIBRARY_PATH="$PWD/app/lib" ${tester}/metadata --metadata "$PWD/metadata"
    bash ${qa}/webos/films
    python3 -B ${qa}/tv-packets.d/hdr.py metadata fixtures --size 1280x720 --seconds 4
    python3 -B ${qa}/tv-packets.d/tracks.py fixtures/tracks.mkv --size 1280x720
    mv fixtures app/
    cp ${./package.py} "$out/share/package.py"
    cp ${qa}/webos/device.py "$out/share/device.py"
    PYTHONPATH="$out/share" python3 -B - "$out/share" <<'PY'
    from pathlib import Path
    import sys
    from package import build
    Path(sys.argv[1], 'exercise.ipk').write_bytes(build(Path("app"), "0.0.1", "test", device_test=True))
    PY
    PYTHONPATH="$out/share" python3 -B ${qa}/webos/test_device.py
    makeWrapper "${python}/bin/python3" "$out/bin/ferrex-webos-tv-check" \
      --prefix PATH : "${openssh}/bin:${binutils}/bin" --add-flags "-B -s -u $out/share/device.py"
    "$out/bin/ferrex-webos-tv-check" --verify-only
  ''
