# Same demuxers, packet drivers and subtitle renderer on the set and in the
# Linux reference test. The production desktop packages never import this.
{
  pkgs,
  toolchain ? null,
}:
let
  inherit (pkgs) lib stdenv;
  sources = pkgs.callPackage ../prototypes/mpv-vulkan-render/sources.nix { };
  arm = toolchain != null;
  target = toolchain.triple;
  family = if arm then "webos" else "linux";
  common = {
    nativeBuildInputs = [ pkgs.pkg-config ] ++ lib.optional arm toolchain;
    dontFixup = arm;
    enableParallelBuilding = true;
  };
  cross = pkgs.writeText "webos-meson.ini" ''
    [binaries]
    c = '${target}-clang'
    cpp = '${target}-clang++'
    ar = '${target}-ar'
    strip = '${target}-strip'
    pkg-config = ['pkg-config', '--static']
    [host_machine]
    system = 'linux'
    cpu_family = 'arm'
    cpu = 'cortex-a15'
    endian = 'little'
    [properties]
    needs_exe_wrapper = true
    [built-in options]
    b_staticpic = true
    c_link_args = ['-Wl,--exclude-libs,ALL']
    cpp_link_args = ['-Wl,--exclude-libs,ALL']
  '';
  pkgDirs = deps: lib.concatMapStringsSep ":" (dep: "${dep}/lib/pkgconfig") deps;
  mesonPackage =
    {
      name,
      version,
      src,
      deps ? [ ],
      tools ? [ ],
      options ? [ ],
      extra ? { },
    }:
    stdenv.mkDerivation (
      common
      // {
        pname = "ferrex-${family}-${name}";
        inherit version src;
        nativeBuildInputs =
          common.nativeBuildInputs
          ++ [
            pkgs.meson
            pkgs.ninja
            pkgs.python3
          ]
          ++ tools;
        buildInputs = lib.optionals (!arm) deps;
        configurePhase = ''
          runHook preConfigure
          ${lib.optionalString arm ''
            unset PKG_CONFIG_PATH
            export PKG_CONFIG_LIBDIR=${lib.escapeShellArg (pkgDirs deps)}
          ''}
          meson setup build --prefix="$out" --libdir=lib --buildtype=release \
            --default-library=${
              if arm && name != "libmpv-packets" then "static" else "shared"
            } --wrap-mode=nodownload -Dauto_features=disabled \
            ${lib.optionalString arm "--cross-file ${cross} -Dpkg_config_path=${lib.replaceStrings [ ":" ] [ "," ] (pkgDirs deps)}"} \
            ${lib.escapeShellArgs options}
          runHook postConfigure
        '';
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
      }
      // extra
    );

  zlib =
    if !arm then
      pkgs.zlib
    else
      stdenv.mkDerivation (
        common
        // {
          pname = "ferrex-webos-zlib";
          inherit (pkgs.zlib) src version;
          configurePhase = ''
            CC=${target}-clang AR=${target}-ar RANLIB=${target}-ranlib \
              CFLAGS="-O3 -fPIC" CHOST=${target} ./configure --prefix="$out" --static
          '';
        }
      );

  tls =
    if !arm then
      pkgs.openssl
    else
      stdenv.mkDerivation (
        common
        // {
          pname = "ferrex-webos-openssl";
          inherit (pkgs.openssl) src version;
          nativeBuildInputs = common.nativeBuildInputs ++ [ pkgs.perl ];
          configurePhase = ''
            export CC=clang CXX=clang++ AR=ar RANLIB=ranlib
            perl Configure linux-armv4 --prefix="$out" --libdir=lib \
              --cross-compile-prefix=${target}- no-shared -fPIC no-tests no-docs no-apps \
              no-engine no-module no-asm
          '';
          installTargets = [ "install_sw" ];
        }
      );

  freetype = mesonPackage {
    name = "freetype";
    inherit (pkgs.freetype) src version;
    deps = [ zlib ];
    options = [ "-Dzlib=system" ];
  };
  fribidi = mesonPackage {
    name = "fribidi";
    inherit (pkgs.fribidi) src version;
    options = [
      "-Ddocs=false"
      "-Dbin=false"
      "-Dtests=false"
    ];
  };
  harfbuzz = mesonPackage {
    name = "harfbuzz";
    inherit (pkgs.harfbuzz) src version;
    extra.postPatch = "patchShebangs src test";
  };
  ass =
    if !arm then
      pkgs.libass
    else
      mesonPackage {
        name = "libass";
        inherit (pkgs.libass) src version;
        deps = [
          freetype
          harfbuzz
          fribidi
          zlib
        ];
        options = [ "-Drequire-system-font-provider=false" ];
      };
  placebo = mesonPackage {
    name = "libplacebo";
    version = "7.${toString sources.pins.libplacebo.api}.0";
    src = sources.libplacebo;
    tools = [
      pkgs.python3Packages.jinja2
      pkgs.python3Packages.glad2
    ];
    # Disabled Vulkan still exports ABI stubs that include vulkan.h.
    options = [
      "-Dc_args=-I${pkgs.vulkan-headers}/include"
      "-Ddemos=false"
      "-Dtests=false"
    ];
    extra.postPatch = ''
      substituteInPlace meson.build --replace-fail "python_env.append" "#"
    '';
  };

  ffmpeg = stdenv.mkDerivation (
    common
    // {
      pname = "ferrex-${family}-ffmpeg-packets";
      inherit (pkgs.ffmpeg_8) src version;
      nativeBuildInputs = common.nativeBuildInputs ++ [
        pkgs.nasm
        pkgs.perl
      ];
      buildInputs = lib.optionals (!arm) [
        tls
        zlib
      ];
      configurePhase = ''
        runHook preConfigure
        ${lib.optionalString arm ''
          unset PKG_CONFIG_PATH
          export PKG_CONFIG_LIBDIR=${
            pkgDirs [
              tls
              zlib
            ]
          }
        ''}
        ./configure --prefix="$out" \
          ${lib.optionalString arm ''
            --enable-cross-compile --target-os=linux --arch=arm --cpu=cortex-a15 \
            --cross-prefix=${target}- --cc=${target}-clang --cxx=${target}-clang++ \
            --as=${target}-clang --host-cc=cc --pkg-config=pkg-config --pkg-config-flags=--static \
            --extra-cflags="-I${tls}/include -I${zlib}/include" \
            --extra-ldflags="-L${tls}/lib -L${zlib}/lib" \
          ''}${
            if arm then "--enable-pic --disable-shared --enable-static" else "--enable-shared --disable-static"
          } \
          --disable-doc --disable-debug --disable-programs \
          --disable-autodetect --enable-version3 --enable-openssl --enable-zlib \
          --disable-avdevice --disable-encoders --disable-muxers --disable-decoders \
          --enable-decoder=ass,ssa,subrip,srt,webvtt,movtext,text,pgssub,dvdsub,dvbsub \
          --disable-filters --enable-filter=aresample,format,scale \
          --disable-bsfs --enable-bsf=h264_mp4toannexb,hevc_mp4toannexb,aac_adtstoasc,extract_extradata \
          --disable-protocols --enable-protocol=file,http,https,tls,tcp,udp,rtp,crypto,data,httpproxy \
          --disable-demuxers --enable-demuxer=matroska,mov,mpegts,hls,aac,ac3,eac3,hevc,h264,ivf,ogg,flv,webvtt,srt,ass,sup,vobsub
        for flag in GPL NONFREE; do
          grep -Fxq "#define CONFIG_''${flag} 0" config.h
        done
        for codec in H264 HEVC AV1 VP9 AAC AC3 EAC3; do
          grep -Fxq "#define CONFIG_''${codec}_DECODER 0" config_components.h
        done
        runHook postConfigure
      '';
    }
  );

  # Keep the decoder's system dependencies separate. A bundled HarfBuzz or
  # FFmpeg with only our feature set must never replace a library needed by
  # LG's media service. Link private PIC objects into the replaceable mpv
  # shared object and export only its own API.
  libraries = [
    ffmpeg
    placebo
    ass
    zlib
    tls
  ]
  ++ lib.optionals arm [
    freetype
    harfbuzz
    fribidi
  ];
in
mesonPackage {
  name = "libmpv-packets";
  version = "0.41.0-git-${lib.substring 0 7 sources.pins.mpv.upstream}-packets";
  src = sources.mpvUpstream;
  deps = libraries;
  options = [
    "-Dgl=disabled"
    "-Dgpl=false"
    "-Dlibmpv=true"
    "-Dcplayer=false"
    "-Dbuild-date=false"
    "-Diconv=enabled"
    "-Dzlib=enabled"
    "-Dtests=false"
    "-Dfuzzers=false"
  ]
  # libplacebo uses C++ float conversions. Use the cross-file link options
  # explicitly here. Host LDFLAGS do not reach Meson's target compiler.
  ++ lib.optionals arm [
    "-Dc_link_args=['-Wl,--exclude-libs,ALL','-Wl,-z,defs','-l:libstdc++.a']"
  ];
  extra = {
    postPatch = ''
      patchShebangs TOOLS
      python3 ${./packet}/install.py
      printf '%s\n' "$version" > MPV_VERSION
    '';
    postInstall = ''
      install -m 644 packet.h "$out/include/mpv/packet.h"
      mkdir -p "$out/share/licenses/libmpv"
      cp LICENSE.LGPL Copyright "$out/share/licenses/libmpv"
      ${lib.optionalString arm ''
        ${target}-strip --strip-unneeded "$(readlink -f "$out/lib/libmpv.so.2")"
        ${target}-readelf -d "$out/lib/libmpv.so.2" > dynamic
        grep -E 'SONAME|NEEDED' dynamic
        if grep -Eq 'NEEDED.*lib(av|sw|ass|placebo|z\.|freetype|harfbuzz|fribidi|ssl|crypto)' dynamic; then
          echo "A private decoder dependency escaped the media library" >&2
          exit 1
        fi
        ${target}-nm -D --defined-only "$out/lib/libmpv.so.2" > public-api
        ${target}-nm -D --undefined-only "$out/lib/libmpv.so.2" > imports
        if grep -E ' U _Z' imports; then
          echo "Unresolved private C++ functions in libmpv" >&2
          exit 1
        fi
        grep -q ' mpv_create$' public-api
        if grep -Eq ' (hb_|FT_|avcodec_|SSL_|EVP_|fribidi_|ass_|inflate|pl_)' public-api; then
          echo "Private symbols exposed to the system player" >&2
          exit 1
        fi
      ''}
      test -f "$out/lib/libmpv.so.2"
    '';
    passthru = {
      inherit
        ffmpeg
        ass
        placebo
        libraries
        ;
    };
  };
}
