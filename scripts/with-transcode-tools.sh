#!/usr/bin/env bash
# Invoke ONLY inside ferrex-dev check (add --gpu DEVICE for hardware tests).
# Pin FFmpeg and userspace VA-API drivers to the same locked nixpkgs ABI.
set -euo pipefail
: "${FERREX_DEV_COMMIT:?Run through ferrex-dev check}"
build_output() {
    nix --extra-experimental-features 'nix-command flakes' build --no-link --json --inputs-from . "$1" |
        python3 -c 'import json,sys; outputs=json.load(sys.stdin)[0]["outputs"]; print(outputs.get(sys.argv[1],outputs.get("out","")))' "$2"
}
tools_root=$(build_output nixpkgs#ffmpeg_8-full bin)
test -x "$tools_root/bin/ffmpeg"
test -x "$tools_root/bin/ffprobe"
export PATH="$tools_root/bin:$PATH"
export FERREX_TRANSCODE_FFMPEG="$tools_root/bin/ffmpeg"
export FFPROBE_PATH="$tools_root/bin/ffprobe"
printf 'Transcode tools: %s\n' "$tools_root"
if test -n "${FERREX_TEST_GPU:-}"; then
    vendor=$(cat "/sys/class/drm/${FERREX_TEST_GPU##*/}/device/vendor")
    case "$vendor" in
        0x1002) driver_root=$(build_output nixpkgs#mesa out); export LIBVA_DRIVER_NAME=radeonsi ;;
        0x8086) driver_root=$(build_output nixpkgs#intel-media-driver out); export LIBVA_DRIVER_NAME=iHD ;;
        *) echo "Unsupported GPU vendor: $vendor" >&2; exit 1 ;;
    esac
    export LIBVA_DRIVERS_PATH="$driver_root/lib/dri"
    test -f "$LIBVA_DRIVERS_PATH/${LIBVA_DRIVER_NAME}_drv_video.so"
    printf 'Transcode VA-API driver: %s/%s_drv_video.so\n' "$LIBVA_DRIVERS_PATH" "$LIBVA_DRIVER_NAME"
fi
exec "$@"
