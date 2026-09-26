{ bash
, coreutils
, fetchurl
, ffmpeg-full
, gnugrep
, gnused
, lib
, makeWrapper
, python3
, stdenvNoCC
, x265
,
}:

let
  x265Fixture = x265.overrideAttrs (old: {
    version = "4.2";
    src = fetchurl {
      url = "https://bitbucket.org/multicoreware/x265_git/downloads/x265_4.2.tar.gz";
      hash = "sha256-QLHqBFPgMJ8OupNODd9TP49ilZZmeeiJTo8cHI1eEhA=";
    };
    patches = builtins.filter
      (
        patch: !(lib.hasInfix "x265-fix-cmake-4-" (baseNameOf (toString patch)))
      )
      (old.patches or [ ]);
  });
  fixtureDirectory = "share/ferrex-mpv-vulkan-render/hdr-fixtures";
in
stdenvNoCC.mkDerivation {
  pname = "ferrex-mpv-vulkan-hdr-fixtures";
  version = "2026-07-28";
  dontUnpack = true;
  strictDeps = true;

  nativeBuildInputs = [ makeWrapper ];

  buildPhase = ''
    runHook preBuild
    export FERREX_HDR_FFMPEG=${lib.getExe ffmpeg-full}
    export FERREX_HDR_FFPROBE=${lib.getExe' ffmpeg-full "ffprobe"}
    export FERREX_HDR_X265=${lib.getExe x265Fixture}
    export FERREX_HDR_PYTHON=${lib.getExe python3}
    export FERREX_HDR_CHECKER=${./check-hdr-fixture.py}
    ${lib.getExe bash} ${./hdr-fixtures.sh} generate "$PWD/generated"
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    mkdir -p "$out/${fixtureDirectory}" "$out/libexec" "$out/bin"
    install -m 0644 generated/* "$out/${fixtureDirectory}/"
    install -m 0755 ${./hdr-fixtures.sh} "$out/libexec/ferrex-hdr-fixtures"
    install -m 0644 ${./check-hdr-fixture.py} "$out/libexec/check-hdr-fixture.py"
    substituteInPlace "$out/libexec/ferrex-hdr-fixtures" \
      --replace-fail '#!/usr/bin/env bash' '#!${lib.getExe bash}'
    makeWrapper "$out/libexec/ferrex-hdr-fixtures" "$out/bin/ferrex-hdr-fixtures" \
      --prefix PATH : ${
        lib.makeBinPath [
          coreutils
          gnugrep
          gnused
        ]
      } \
      --set FERREX_HDR_FFMPEG ${lib.getExe ffmpeg-full} \
      --set FERREX_HDR_FFPROBE ${lib.getExe' ffmpeg-full "ffprobe"} \
      --set FERREX_HDR_X265 ${lib.getExe x265Fixture} \
      --set FERREX_HDR_PYTHON ${lib.getExe python3} \
      --set FERREX_HDR_CHECKER "$out/libexec/check-hdr-fixture.py" \
      --set FERREX_HDR_FIXTURE_DIR "$out/${fixtureDirectory}"
    runHook postInstall
  '';

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    "$out/bin/ferrex-hdr-fixtures" verify
    runHook postInstallCheck
  '';

  passthru = {
    encodedSha256 = {
      pq = "ecfe4b6aec8aae30f76a595a33eeaeb23efb393a40393eda2854e0da520f67f2";
      hlg = "4abeb3f14808b910af8c4a9d896312c4ab8ae1e5cb9262294a8b37b226594035";
      h264Sdr = "2a92ecb9d20201e35f287f5386ff9a9e68bd086d094ff365d08057154c5dd6a1";
      hevcSdr = "71a65e5f73cde3bacc51a415170dfe5881eddca5765b327db3e627bb32f7daf3";
    };
    sustainedEncodedSha256 = {
      sdr = "e5ebb156fbbf72951df437caec10358b4c1a3cf7de278a2c39172a276540e11f";
      pq = "ff66469c957d99410b5ae223e619c9dad8f7a6266d4bf9ebbeda4a1bb4117246";
      hlg = "b61a99ed372300c49b9be2af11216814c2e39eb705979472e5cab9256daf9eb7";
    };
    decodedYuv420p10leSha256 = {
      pq = "98fc02372b527d0d9cebf1a44b132fab2ff4e0cf2e5bc4fd0fb6a0826174bcf3";
      hlg = "8776555c6e542a11c210cd764d9a0c75c3b6aee836a603098683f4a2da0c63d7";
      hevcSdr = "a150542decc6f109c894b5ce68b477a1eab00d20616eeaa57d95110caf7b968a";
    };
    decodedYuv420pSha256 = {
      h264Sdr = "1e1ccaf53faf79bfa026a53e4e33fa36c1da481f2b0d153a826f4093a541cba9";
    };
    fileNames = {
      h264Sdr = "h264-sdr-8bit.mkv";
      hevcSdr = "hevc-main10-sdr.mkv";
      pq = "ferrex-pq-vectors-deterministic.hevc";
      hlg = "ferrex-hlg-vectors-deterministic.hevc";
    };
    sustainedFileNames = {
      sdr = "ferrex-sustained-sdr-h264.mkv";
      pq = "ferrex-sustained-pq.mkv";
      hlg = "ferrex-sustained-hlg.mkv";
    };
    expectedHardwareSurface = {
      h264Sdr = "nv12";
      hevcSdr = "p010";
    };
    sdrFrameCount = 12;
    sustainedDurationSeconds = 30;
    sustainedFrameCount = {
      sdr = 720;
      pq = 30;
      hlg = 30;
    };
    inherit fixtureDirectory x265Fixture;
  };

  meta = {
    description = "Pinned fail-closed SDR, PQ, and HLG fixtures for the Ferrex Vulkan architecture proof";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
  };
}
