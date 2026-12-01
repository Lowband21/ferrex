#!/usr/bin/env bash
# Invoke ONLY inside ferrex-dev check (add --gpu DEVICE for hardware tests).
# Uses the repository's locked nixpkgs input, never an incidental host FFmpeg.
set -euo pipefail
: "${FERREX_DEV_COMMIT:?Run through ferrex-dev check}"
tools_root=$(nix --extra-experimental-features 'nix-command flakes' build --no-link --print-out-paths --inputs-from . nixpkgs#ffmpeg_8-full)
export PATH="$tools_root/bin:$PATH"
export FERREX_TRANSCODE_FFMPEG="$tools_root/bin/ffmpeg"
export FFPROBE_PATH="$tools_root/bin/ffprobe"
printf 'Transcode tools: %s\n' "$tools_root"
exec "$@"
