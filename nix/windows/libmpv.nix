# libmpv for x86_64 Windows, from the Linux Vulkan render prototype's sources
# (nix/prototypes/mpv-vulkan-render): mpv master 48e6c35c with the three render-API patches
# (client API 2.6, render_vk.h) on libplacebo 4c654e50 (API 362), and an LGPL-only FFmpeg 8.1,
# cross-built with the Windows toolchain against the pinned MSYS2 sysroot. The same tree gives
# mpv.exe for independent VM codec and GPU probes. The player bundle uses only linked DLLs.
#
# Windows adds libplacebo's Direct3D 11 backend (SPIRV-Cross), mpv's d3d11, gl-win32 and WASAPI
# outputs, and D3D11VA, D3D12VA, DXVA2 and Vulkan hardware decoding in FFmpeg. Everything else
# that FFmpeg could detect stays off; it uses dav1d for AV1 and Schannel for TLS.
{
  lib,
  stdenv,
  callPackage,
  ffmpeg_8,
  meson,
  ninja,
  pkg-config,
  nasm,
  python3,
  python3Packages,
  vulkan-headers,
  toolchain,
}:
let
  sources = callPackage ../prototypes/mpv-vulkan-render/sources.nix { };
  sys = "${toolchain.sysroot}/clang64";
  triple = toolchain.triple;
  # The Vulkan headers the Linux and macOS builds use (nixpkgs). MSYS2's newer headers dropped
  # VK_KHR_portability_subset, which FFmpeg 8.1 still names; the headers are the same on every
  # platform, and MSYS2's loader still provides the import library.
  vulkanInclude = "-I${vulkan-headers}/include";
  common = {
    nativeBuildInputs = [
      toolchain
      pkg-config
    ];
    # Windows binaries: nothing to patch, and host strip and RPATH tools do not apply.
    dontFixup = true;
    enableParallelBuilding = true;
  };
  meson-setup = extra: ''
    runHook preConfigure
    meson setup build --cross-file ${toolchain.mesonCross} --prefix="$out" \
      --buildtype=release --default-library=shared --wrap-mode=nodownload ${extra}
    runHook postConfigure
  '';
  ninja-phases = {
    buildPhase = ''
      runHook preBuild
      ninja -C build -j "$NIX_BUILD_CORES"
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      ninja -C build install
      runHook postInstall
    '';
  };

  ffmpeg = stdenv.mkDerivation (
    common
    // {
      pname = "ferrex-windows-ffmpeg-lgpl";
      version = ffmpeg_8.version;
      src = ffmpeg_8.src;
      nativeBuildInputs = common.nativeBuildInputs ++ [ nasm ];
      configurePhase = ''
        runHook preConfigure
        export PKG_CONFIG_LIBDIR=${lib.concatStringsSep ":" toolchain.pkgConfigDirs}
        ./configure --prefix="$out" \
          --enable-cross-compile --target-os=mingw32 --arch=x86_64 \
          --cross-prefix=${triple}- --cc=${triple}-clang --cxx=${triple}-clang++ \
          --host-cc=cc --pkg-config=pkg-config \
          --enable-shared --disable-static \
          --disable-programs --disable-doc --disable-debug \
          --disable-autodetect --extra-cflags=${vulkanInclude} \
          --enable-w32threads --enable-zlib --enable-libdav1d --enable-schannel \
          --enable-d3d11va --enable-d3d12va --enable-dxva2 --enable-vulkan
        runHook postConfigure
      '';
      # The configuration the libraries were built with: LGPL only.
      postInstall = ''
        for flag in GPL VERSION3 NONFREE; do
          grep -Fxq "#define CONFIG_$flag 0" config.h || { echo "Windows FFmpeg enables $flag" >&2; exit 1; }
        done
      '';
      passthru.license = "LGPL-2.1-or-later";
    }
  );

  libplacebo = stdenv.mkDerivation (
    common
    // ninja-phases
    // {
      pname = "ferrex-windows-libplacebo";
      version = "7.${toString sources.pins.libplacebo.api}.0-ferrex-${lib.substring 0 8 sources.pins.libplacebo.commit}";
      src = sources.libplacebo;
      # Meson runs libplacebo's generators with its own Python; these packages' setup hooks put
      # them on its PYTHONPATH, as nixpkgs' libplacebo does.
      nativeBuildInputs = common.nativeBuildInputs ++ [
        meson
        ninja
        python3Packages.jinja2
        python3Packages.glad2
      ];
      # The third-party Python modules come from the environment above, not from submodules.
      postPatch = ''
        substituteInPlace meson.build --replace-fail "python_env.append" "#"
      '';
      configurePhase = meson-setup (lib.escapeShellArgs [
        "-Dvulkan=enabled"
        "-Dvk-proc-addr=enabled"
        "-Dvulkan-registry=${vulkan-headers}/share/vulkan/registry/vk.xml"
        "-Dc_args=${vulkanInclude}"
        "-Dcpp_args=${vulkanInclude}"
        "-Dd3d11=enabled"
        "-Dshaderc=enabled"
        "-Dglslang=disabled"
        "-Dopengl=disabled"
        "-Dlcms=enabled"
        "-Ddovi=enabled"
        "-Dlibdovi=enabled"
        "-Dxxhash=enabled"
        "-Dunwind=disabled"
        "-Ddemos=false"
        "-Dtests=false"
      ]);
      postInstall = ''
        grep -q '^#define PL_API_VER ${toString sources.pins.libplacebo.api}$' "$out/include/libplacebo/config.h"
      '';
    }
  );

  version = "0.41.0-git-${lib.substring 0 7 sources.pins.mpv.upstream}-ferrex-vulkan-prototype";
in
stdenv.mkDerivation (
  common
  // ninja-phases
  // {
    pname = "ferrex-windows-libmpv";
    inherit version;
    src = sources.mpvUpstream;
    patches = [
      ../../spikes/mpv-vulkan-render/0001-vo_gpu_next-extract-shared-renderer.patch
      ../../spikes/mpv-vulkan-render/0002-libmpv-add-vulkan-gpu-next-render-backend.patch
      ../../spikes/mpv-vulkan-render/0003-libmpv-allow-newer-vulkan-instance.patch
    ];
    nativeBuildInputs = common.nativeBuildInputs ++ [
      meson
      ninja
      python3
    ];
    postPatch = ''
      patchShebangs TOOLS
      printf '%s\n' '${version}' > MPV_VERSION
    '';
    configurePhase = meson-setup (lib.escapeShellArgs [
      "-Dpkg_config_path=${ffmpeg}/lib/pkgconfig,${libplacebo}/lib/pkgconfig"
      "-Dc_args=${vulkanInclude}"
      "-Dgpl=false"
      "-Dlibmpv=true"
      "-Dcplayer=true"
      "-Dbuild-date=false"
      "-Dtests=false"
      "-Dfuzzers=false"
      "-Dd3d11=enabled"
      "-Dvulkan=enabled"
      "-Dgl=enabled"
      "-Dgl-win32=enabled"
      "-Dgl-dxinterop=enabled"
      "-Dshaderc=enabled"
      "-Dspirv-cross=enabled"
      "-Dd3d-hwaccel=enabled"
      "-Dd3d9-hwaccel=enabled"
      "-Dwasapi=enabled"
      "-Diconv=enabled"
      "-Duchardet=enabled"
      "-Dzimg=enabled"
      "-Djpeg=enabled"
      "-Dlcms2=enabled"
      "-Dzlib=enabled"
      "-Ddirect3d=disabled"
      "-Degl-angle=disabled"
      "-Dlua=disabled"
      "-Djavascript=disabled"
      "-Dlibarchive=disabled"
      "-Dlibbluray=disabled"
      "-Ddvdnav=disabled"
      "-Dcdda=disabled"
      "-Drubberband=disabled"
      "-Dvapoursynth=disabled"
      "-Dlibavdevice=disabled"
      "-Dcplugins=disabled"
      "-Dwin32-smtc=disabled"
      "-Damf=disabled"
      "-Dcuda-hwaccel=disabled"
      "-Dcuda-interop=disabled"
      "-Dopenal=disabled"
      "-Dsdl2-audio=disabled"
      "-Dsdl2-video=disabled"
      "-Dsdl2-gamepad=disabled"
      "-Dmanpage-build=disabled"
      "-Dhtml-build=disabled"
      "-Dpdf-build=disabled"
    ]);
    postInstall = ''
      test -e "$out/bin/libmpv-2.dll"
      test -e "$out/lib/libmpv.dll.a"
      test -e "$out/include/mpv/render_vk.h"
      grep -Fq '#define MPV_CLIENT_API_VERSION MPV_MAKE_VERSION(2, 6)' "$out/include/mpv/client.h"
      grep -Fq '#define MPV_RENDER_API_TYPE_VULKAN "vulkan"' "$out/include/mpv/render.h"
      mkdir -p "$out/share/licenses/ferrex-windows-libmpv"
      cp LICENSE.LGPL Copyright "$out/share/licenses/ferrex-windows-libmpv/"
      # FFmpeg's and libplacebo's DLLs beside libmpv-2.dll, so one folder holds what it loads
      # apart from the MSYS2 sysroot's libraries.
      cp ${ffmpeg}/bin/*.dll ${libplacebo}/bin/*.dll "$out/bin/"
    '';
    passthru = {
      inherit ffmpeg libplacebo sources;
      license = "LGPL-2.1-or-later";
    };
  }
)
