# The FFmpeg that Ferrex converts films with, and the graphics drivers it uses.
#
# A driver is loaded into the program that uses it, so both have to be built
# against the same libraries. Bringing Intel's and AMD's along means that a
# machine needs nothing but its kernel. NVIDIA's libraries belong to the
# kernel's driver and come from the machine.
#
# docker/Dockerfile.dev installs the same release.
{
  lib,
  stdenv,
  runCommand,
  makeBinaryWrapper,
  fetchFromGitHub,
  ffmpeg_8-full,
  mesa,
  intel-media-driver,
  intel-vaapi-driver,
  intel-compute-runtime,
  intel-compute-runtime-legacy1,
}:
let
  version = "8.1.3-2";

  ffmpeg =
    (ffmpeg_8-full.override {
      inherit version;
      source = fetchFromGitHub {
        owner = "jellyfin";
        repo = "jellyfin-ffmpeg";
        tag = "v${version}";
        hash = "sha256-m6A/d7WszBzAqRAVkzN0PL0do9vZlceucDBgwT5VILE=";
      };
      # Large, and nothing here uses them.
      buildFfplay = false;
      withFlite = false;
      withFrei0r = false;
      withOpenal = false;
      withRav1e = false;
      withSamba = false;
      withSdl2 = false;
      withWhisper = false;
    }).overrideAttrs
      (old: {
        pname = "jellyfin-ffmpeg";
        configureFlags = old.configureFlags ++ [ "--extra-version=Jellyfin" ];
        postPatch = ''
          for file in $(cat debian/patches/series); do
            patch -p1 < debian/patches/$file
          done
          ${old.postPatch or ""}
        '';
      });

  # Newer Intel graphics have one OpenCL driver, those up to the eleventh
  # generation another. Both call their file the same.
  openCl = runCommand "intel-opencl-drivers" { } ''
    install -D ${intel-compute-runtime}/etc/OpenCL/vendors/*.icd $out/intel.icd
    install -D ${intel-compute-runtime-legacy1}/etc/OpenCL/vendors/*.icd \
      $out/intel-legacy.icd
  '';

  intel = stdenv.hostPlatform.isx86_64;
  libva = lib.makeSearchPath "lib/dri" (
    [ mesa ]
    ++ lib.optionals intel [
      intel-media-driver
      intel-vaapi-driver
    ]
  );
in
runCommand "ferrex-ffmpeg-${version}"
  {
    nativeBuildInputs = [ makeBinaryWrapper ];
    meta = {
      inherit (ffmpeg.meta) license;
      description = "FFmpeg with the graphics drivers that Ferrex uses";
      mainProgram = "ffmpeg";
      platforms = lib.platforms.linux;
    };
  }
  ''
    vulkan=$(find ${mesa}/share/vulkan/icd.d -name 'radeon_icd.*' \
      -o -name 'intel_icd.*' | sort | paste -sd:)
    for program in ffmpeg ffprobe; do
      makeWrapper ${lib.getBin ffmpeg}/bin/$program $out/bin/$program \
        --set-default LIBVA_DRIVERS_PATH ${libva} \
        --set-default VK_DRIVER_FILES "$vulkan" \
        ${lib.optionalString intel "--set-default OCL_ICD_VENDORS ${openCl}"}
    done
  ''
