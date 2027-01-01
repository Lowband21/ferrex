{
  binutils,
  ferrexMpv_0_41_0,
  lib,
  libplacebo,
  python3,
  sources,
  stdenv,
}:

let
  upstreamCommit = "48e6c35c0e056d9e4ff04b98e012416697736d8a";
  version = "0.41.0-git-48e6c35-ferrex-vulkan-prototype";

  patchSeries = [
    {
      name = "shared-gpu-next-renderer";
      commit = "8cca5410eb886a7f3c8051e2bfb9038dde631faf";
      path = ../../../spikes/mpv-vulkan-render/0001-vo_gpu_next-extract-shared-renderer.patch;
      sha256 = "291adf265aabdd85e75d6289b015126646bbcc20390078079b9400cecb676104";
    }
    {
      name = "vulkan-libmpv-render-backend";
      commit = "7d7474dcf45e5878125ba311931caa742b2f4f5c";
      path = ../../../spikes/mpv-vulkan-render/0002-libmpv-add-vulkan-gpu-next-render-backend.patch;
      sha256 = "2aaf40fdcf2b5768f2ee8d15ca7174b1fc73d95eae8c6634e73dd6795111b2b7";
    }
    {
      name = "independent-vulkan-instance-device-versions";
      path = ../../../spikes/mpv-vulkan-render/0003-libmpv-allow-newer-vulkan-instance.patch;
      sha256 = "addad97550a1d2cd58b2c2620e5a0b205a2f0a9fbfa6bbb4bdbd400a94c2f73b";
    }
  ]
  # Only the Linux player needs these. Others keep the libmpv that they have.
  ++ lib.optionals stdenv.hostPlatform.isLinux [
    {
      name = "audio-tap-for-visualizations";
      path = ../../../spikes/mpv-vulkan-render/0004-player-copy-queued-audio-for-visualizations.patch;
      sha256 = "9b06d46291870467f3eacca62bc4eb116e3efaadf9ea5be42c2ee7594c61aa4d";
    }
    {
      name = "wake-at-the-play-end";
      path = ../../../spikes/mpv-vulkan-render/0005-player-wake-the-core-at-the-play-end.patch;
      sha256 = "cf1cac31961c505dee08c5fc12b0e4110033453fc23154b09a167fcbfd8fc8f8";
    }
  ];

  publicPatchSeries = map (patch: builtins.removeAttrs patch [ "path" ]) patchSeries;

  libplaceboApi362 = libplacebo.overrideAttrs (_old: {
    pname = "ferrex-libplacebo-scrgb-prototype";
    version = "7.362.0-ferrex-scrgb-4c654e50";
    src = sources.libplacebo;
  });

  # Start from Ferrex's reviewed LGPL-only mpv/FFmpeg dependency profile, but
  # replace the release source with the exact official master commit on which
  # the upstream-candidate patches were authored, followed by local fixes.
  mpvUpstreamBase = ferrexMpv_0_41_0.override {
    libplacebo = libplaceboApi362;
  };
  ffmpegLgpl = mpvUpstreamBase.ferrexFfmpeg;
in
assert lib.assertMsg (sources.pins.mpv.upstream == upstreamCommit)
  "mpv Vulkan prototype upstream source pin drifted";
assert lib.assertMsg (sources.pins.libplacebo.api == 362)
  "mpv Vulkan prototype requires libplacebo API 362";
assert lib.assertMsg
  (lib.all (patch: builtins.hashFile "sha256" patch.path == patch.sha256) patchSeries)
  "mpv Vulkan prototype patch hash drifted";
mpvUpstreamBase.overrideAttrs (old: {
  pname = "ferrex-mpv-vulkan-render-prototype";
  inherit version;

  src = sources.mpvUpstream;
  patches = (old.patches or [ ]) ++ map (patch: patch.path) patchSeries;

  postPatch = ''
    # Preserve nixpkgs' tool-install normalization while avoiding its release-
    # source Meson substitution, which does not match this upstream snapshot.
    pushd TOOLS
    mv mpv_identify.sh mpv_identify
    patchShebangs *.py *.sh
    mv mpv_identify mpv_identify.sh
    popd

    # Do not embed output-specific prefix/include flags into the mpv binary.
    # That would make the package non-reproducible and create an out -> dev
    # reference cycle in this multi-output derivation.
    substituteInPlace meson.build \
      --replace-fail \
        "conf_data.set_quoted('CONFIGURATION', meson.build_options().strip().replace('\\\\', '\\\\\\\\'))" \
        "conf_data.set_quoted('CONFIGURATION', '<omitted>')"

    printf '%s\n' '${version}' > MPV_VERSION
  '';

  postInstall = (old.postInstall or "") + ''
    provenance="$out/share/ferrex-mpv-vulkan-render/provenance"
    mkdir -p "$(dirname "$provenance")"
    cat > "$provenance" <<'EOF'
    mpv.upstream=${upstreamCommit}
    mpv.patch.1.commit=${(builtins.elemAt patchSeries 0).commit}
    mpv.patch.1.sha256=${(builtins.elemAt patchSeries 0).sha256}
    mpv.patch.2.commit=${(builtins.elemAt patchSeries 1).commit}
    mpv.patch.2.sha256=${(builtins.elemAt patchSeries 1).sha256}
    mpv.patch.3.name=${(builtins.elemAt patchSeries 2).name}
    mpv.patch.3.sha256=${(builtins.elemAt patchSeries 2).sha256}
    ${lib.concatImapStrings (n: patch: lib.optionalString (n > 3) ''
      mpv.patch.${toString n}.name=${patch.name}
      mpv.patch.${toString n}.sha256=${patch.sha256}
    '') patchSeries}libplacebo.api=${toString sources.pins.libplacebo.api}
    libplacebo.commit=${sources.pins.libplacebo.commit}
    EOF
  '';

  doInstallCheck = stdenv.hostPlatform.isLinux || stdenv.hostPlatform.isDarwin;
  mesonFlags = (old.mesonFlags or [ ]) ++ lib.optionals stdenv.hostPlatform.isDarwin [
    "-Dvulkan=enabled"
  ];
  nativeInstallCheckInputs = (old.nativeInstallCheckInputs or [ ])
    ++ lib.optional stdenv.hostPlatform.isLinux binutils ++ [ python3 ];
  installCheckPhase = if stdenv.hostPlatform.isDarwin then (old.installCheckPhase + ''
    # Never start the Cocoa executable in a builder without a WindowServer.
    test -e "$dev/include/mpv/render_vk.h"
    grep -Fq '#define MPV_CLIENT_API_VERSION MPV_MAKE_VERSION(2, 6)' "$dev/include/mpv/client.h"
    grep -Fq 'Version: 2.6.0' "$dev/lib/pkgconfig/mpv.pc"
    grep -q '^#define PL_API_VER 362$' '${libplaceboApi362}/include/libplacebo/config.h'
    grep -q '^#define PL_HAVE_VULKAN 1' '${libplaceboApi362}/include/libplacebo/config.h'
    python3 - "$out/lib/libmpv.2.dylib" <<'PY'
    import ctypes
    import sys

    mpv = ctypes.CDLL(sys.argv[1])
    mpv.mpv_client_api_version.restype = ctypes.c_ulong
    if mpv.mpv_client_api_version() != (2 << 16) | 6:
        raise SystemExit("expected libmpv client API 2.6")
    PY
    echo 'validated Darwin libmpv Vulkan render API 2.6 with libplacebo 362'
  '') else lib.optionalString stdenv.hostPlatform.isLinux ''
    runHook preInstallCheck

    mpv_version="$($out/bin/mpv --no-config --version)"
    printf '%s\n' "$mpv_version" | grep -Fq 'mpv v${version} '
    printf '%s\n' "$mpv_version" | grep -Fq 'libplacebo version: v7.362.0'

    provenance="$out/share/ferrex-mpv-vulkan-render/provenance"
    test -f "$provenance"
    grep -Fxq 'mpv.upstream=${upstreamCommit}' "$provenance"
    grep -Fxq 'mpv.patch.1.commit=${(builtins.elemAt patchSeries 0).commit}' "$provenance"
    grep -Fxq 'mpv.patch.1.sha256=${(builtins.elemAt patchSeries 0).sha256}' "$provenance"
    grep -Fxq 'mpv.patch.2.commit=${(builtins.elemAt patchSeries 1).commit}' "$provenance"
    grep -Fxq 'mpv.patch.2.sha256=${(builtins.elemAt patchSeries 1).sha256}' "$provenance"
    grep -Fxq 'mpv.patch.3.name=${(builtins.elemAt patchSeries 2).name}' "$provenance"
    grep -Fxq 'mpv.patch.3.sha256=${(builtins.elemAt patchSeries 2).sha256}' "$provenance"
    grep -Fxq 'mpv.patch.4.name=${(builtins.elemAt patchSeries 3).name}' "$provenance"
    grep -Fxq 'mpv.patch.4.sha256=${(builtins.elemAt patchSeries 3).sha256}' "$provenance"
    grep -Fxq 'mpv.patch.5.name=${(builtins.elemAt patchSeries 4).name}' "$provenance"
    grep -Fxq 'mpv.patch.5.sha256=${(builtins.elemAt patchSeries 4).sha256}' "$provenance"
    $out/bin/mpv --no-config --list-properties | grep -F 'ferrex-audio-tap-window' >/dev/null
    grep -Fxq 'libplacebo.api=362' "$provenance"
    grep -Fxq 'libplacebo.commit=${sources.pins.libplacebo.commit}' "$provenance"

    test -e "$out/lib/libmpv.so.2"
    test -e "$dev/include/mpv/render_vk.h"
    grep -Fq '#define MPV_CLIENT_API_VERSION MPV_MAKE_VERSION(2, 6)' \
      "$dev/include/mpv/client.h"
    grep -Eq 'MPV_RENDER_PARAM_VULKAN_INIT_PARAMS[[:space:]]*=[[:space:]]*21,' \
      "$dev/include/mpv/render.h"
    grep -Eq 'MPV_RENDER_PARAM_VULKAN_TARGET[[:space:]]*=[[:space:]]*22,' \
      "$dev/include/mpv/render.h"
    grep -Eq 'MPV_RENDER_PARAM_VULKAN_TARGET_UNREGISTER[[:space:]]*=[[:space:]]*23,' \
      "$dev/include/mpv/render.h"
    grep -Fq '#define MPV_RENDER_API_TYPE_VULKAN "vulkan"' \
      "$dev/include/mpv/render.h"
    grep -Fq 'Version: 2.6.0' "$dev/lib/pkgconfig/mpv.pc"

    ${python3}/bin/python3 - "$out/lib/libmpv.so.2" <<'PY'
    import ctypes
    import sys

    libmpv = ctypes.CDLL(sys.argv[1])
    libmpv.mpv_client_api_version.restype = ctypes.c_ulong
    actual = libmpv.mpv_client_api_version()
    expected = (2 << 16) | 6
    if actual != expected:
        raise SystemExit(
            f"installed libmpv client API is 0x{actual:08x}, expected 0x{expected:08x}"
        )
    PY

    if grep -REn '(^|[^[:alnum:]_])pl_[[:alnum:]_]*|libplacebo' \
      "$dev/include/mpv"; then
      echo 'installed mpv headers expose private libplacebo names' >&2
      exit 1
    fi
    if ${binutils}/bin/nm -D --defined-only "$out/lib/libmpv.so.2" \
      | grep -Eq '[[:space:]](pl_|libplacebo)'; then
      echo 'installed libmpv exports private libplacebo symbols' >&2
      exit 1
    fi

    grep -q '^#define PL_API_VER 362$' \
      '${libplaceboApi362}/include/libplacebo/config.h'
    grep -q 'PL_COLOR_TRC_SCRGB' \
      '${libplaceboApi362}/include/libplacebo/colorspace.h'
    grep -q 'PL_COLOR_SCRGB_WHITE 80.0f' \
      '${libplaceboApi362}/include/libplacebo/colorspace.h'
    $out/bin/mpv --no-config --target-trc=help 2>&1 | grep -q '^    scrgb$'
    $out/bin/mpv --no-config \
      --target-trc=scrgb \
      --target-prim=bt.709 \
      --target-peak=1000 \
      --dither-depth=no \
      --version >/dev/null

    ffmpeg_license="$(${ffmpegLgpl.bin}/bin/ffmpeg -hide_banner -L 2>&1)"
    printf '%s\n' "$ffmpeg_license" | grep -q 'GNU Lesser General Public'
    ffmpeg_build="$(${ffmpegLgpl.bin}/bin/ffmpeg -hide_banner -buildconf 2>&1)"
    if printf '%s\n' "$ffmpeg_build" | grep -Eq -- '--enable-(gpl|nonfree|version3)'; then
      echo 'Ferrex Vulkan prototype unexpectedly linked restricted FFmpeg options' >&2
      exit 1
    fi

    echo 'validated pinned mpv Vulkan render prototype and LGPL-only FFmpeg profile'
    runHook postInstallCheck
  '';

  passthru = (old.passthru or { }) // {
    ferrexArchitectureGate = "shared-gpu-next-renderer-vulkan-libmpv";
    ferrexFfmpeg = ffmpegLgpl;
    ferrexLibplaceboApi = sources.pins.libplacebo.api;
    ferrexLibplaceboCommit = sources.pins.libplacebo.commit;
    ferrexOfficialUpstream = upstreamCommit;
    ferrexPatchCommits = {
      sharedGpuNextRenderer = (builtins.elemAt patchSeries 0).commit;
      vulkanLibmpvRenderBackend = (builtins.elemAt patchSeries 1).commit;
    };
    ferrexPatchHashes = {
      sharedGpuNextRenderer = (builtins.elemAt patchSeries 0).sha256;
      vulkanLibmpvRenderBackend = (builtins.elemAt patchSeries 1).sha256;
      independentVulkanVersions = (builtins.elemAt patchSeries 2).sha256;
    };
    ferrexPatchSeries = publicPatchSeries;
    ferrexUpstreamSource = sources.mpvUpstream;
  };

  meta = (old.meta or { }) // {
    description = "Pinned upstream-candidate mpv Vulkan render prototype";
    license = [ lib.licenses.lgpl21Plus ];
  };
})
