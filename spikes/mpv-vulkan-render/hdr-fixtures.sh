#!/usr/bin/env bash
set -euo pipefail

readonly WIDTH=1280
readonly HEIGHT=720
readonly SDR_FPS=24
readonly SDR_FRAME_COUNT=12
readonly SUSTAINED_SECONDS=30
readonly SUSTAINED_SDR_FRAME_COUNT=720
readonly SUSTAINED_HDR_FRAME_COUNT=30
readonly PQ_ENCODED_SHA256=ecfe4b6aec8aae30f76a595a33eeaeb23efb393a40393eda2854e0da520f67f2
readonly HLG_ENCODED_SHA256=4abeb3f14808b910af8c4a9d896312c4ab8ae1e5cb9262294a8b37b226594035
readonly PQ_DECODED_SHA256=98fc02372b527d0d9cebf1a44b132fab2ff4e0cf2e5bc4fd0fb6a0826174bcf3
readonly HLG_DECODED_SHA256=8776555c6e542a11c210cd764d9a0c75c3b6aee836a603098683f4a2da0c63d7
readonly H264_SDR_ENCODED_SHA256=2a92ecb9d20201e35f287f5386ff9a9e68bd086d094ff365d08057154c5dd6a1
readonly HEVC_SDR_ENCODED_SHA256=71a65e5f73cde3bacc51a415170dfe5881eddca5765b327db3e627bb32f7daf3
readonly H264_SDR_DECODED_SHA256=1e1ccaf53faf79bfa026a53e4e33fa36c1da481f2b0d153a826f4093a541cba9
readonly HEVC_SDR_DECODED_SHA256=a150542decc6f109c894b5ce68b477a1eab00d20616eeaa57d95110caf7b968a
readonly SUSTAINED_H264_SDR_ENCODED_SHA256=e5ebb156fbbf72951df437caec10358b4c1a3cf7de278a2c39172a276540e11f
readonly SUSTAINED_PQ_ENCODED_SHA256=ff66469c957d99410b5ae223e619c9dad8f7a6266d4bf9ebbeda4a1bb4117246
readonly SUSTAINED_HLG_ENCODED_SHA256=b61a99ed372300c49b9be2af11216814c2e39eb705979472e5cab9256daf9eb7
readonly EXPECTED_FFMPEG_VERSION=8.1
readonly EXPECTED_X265_VERSION=4.2+1-e444744

script_dir="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ffmpeg="${FERREX_HDR_FFMPEG:-ffmpeg}"
ffprobe="${FERREX_HDR_FFPROBE:-ffprobe}"
x265="${FERREX_HDR_X265:-x265}"
python="${FERREX_HDR_PYTHON:-python3}"
checker="${FERREX_HDR_CHECKER:-${script_dir}/check-hdr-fixture.py}"

die() {
  printf 'HDR fixture error: %s\n' "$*" >&2
  exit 1
}

require_toolchain() {
  local actual_ffmpeg_version actual_x265_version
  actual_ffmpeg_version="$("$ffmpeg" -version | sed -n '1s/^ffmpeg version \([^ ]*\).*/\1/p')"
  [[ "$actual_ffmpeg_version" == "$EXPECTED_FFMPEG_VERSION" ]] ||
    die "ffmpeg version is ${actual_ffmpeg_version:-unknown}, expected $EXPECTED_FFMPEG_VERSION"

  actual_x265_version="$("$x265" --version 2>&1 | sed -n 's/^x265 \[info\]: HEVC encoder version //p' | head -n 1)"
  [[ "$actual_x265_version" == "$EXPECTED_X265_VERSION" ]] ||
    die "x265 version is ${actual_x265_version:-unknown}, expected $EXPECTED_X265_VERSION"

  [[ -f "$checker" ]] || die "semantic checker does not exist: $checker"
}

probe_value() {
  local fixture="$1"
  local field="$2"
  "$ffprobe" -v error -select_streams v:0 \
    -show_entries "stream=${field}" \
    -of default=noprint_wrappers=1:nokey=1 "$fixture"
}

require_probe_value() {
  local fixture="$1"
  local field="$2"
  local expected="$3"
  local actual
  actual="$(probe_value "$fixture" "$field")"
  [[ "$actual" == "$expected" ]] ||
    die "$(basename "$fixture") ${field} is ${actual:-missing}, expected $expected"
}

require_format_value() {
  local fixture="$1"
  local field="$2"
  local expected="$3"
  local actual
  actual="$("$ffprobe" -v error -show_entries "format=${field}" \
    -of default=noprint_wrappers=1:nokey=1 "$fixture")"
  [[ "$actual" == "$expected" ]] ||
    die "$(basename "$fixture") format ${field} is ${actual:-missing}, expected $expected"
}

generate_raw() {
  local transfer="$1"
  local output="$2"
  local filter

  case "$transfer" in
    pq)
      filter="geq=lum='if(lt(Y,240),573,if(lt(X,W/5),64,if(lt(X,2*W/5),283,if(lt(X,3*W/5),490,if(lt(X,4*W/5),573,722)))))':cb='if(lt(Y,H/3),if(lt(X,W/3),544,if(lt(X,2*W/3),512,480)),512)':cr='if(lt(Y,H/3),if(lt(X,W/3),512,if(lt(X,2*W/3),544,480)),512)',setparams=range=limited:color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc"
      ;;
    hlg)
      filter="geq=lum='if(lt(Y,240),721,if(lt(X,W/5),64,if(lt(X,2*W/5),283,if(lt(X,3*W/5),502,if(lt(X,4*W/5),721,940)))))':cb='if(lt(Y,H/3),if(lt(X,W/3),544,if(lt(X,2*W/3),512,480)),512)':cr='if(lt(Y,H/3),if(lt(X,W/3),512,if(lt(X,2*W/3),544,480)),512)',setparams=range=limited:color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc"
      ;;
    *) die "unknown transfer $transfer" ;;
  esac

  "$ffmpeg" -hide_banner -loglevel error -nostdin -fflags +bitexact \
    -f lavfi -i "nullsrc=s=${WIDTH}x${HEIGHT}:r=1:d=1,format=yuv420p10le" \
    -vf "$filter" -frames:v 1 -an -pix_fmt yuv420p10le \
    -flags:v +bitexact -f rawvideo -y "$output"
}

generate_sdr_raw() {
  local pixel_format="$1"
  local output="$2"

  "$ffmpeg" -hide_banner -loglevel error -nostdin -fflags +bitexact \
    -sws_flags bitexact \
    -f lavfi \
    -i "testsrc2=size=${WIDTH}x${HEIGHT}:rate=${SDR_FPS}:duration=0.5,format=${pixel_format},setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709" \
    -frames:v "$SDR_FRAME_COUNT" -an -pix_fmt "$pixel_format" \
    -flags:v +bitexact -f rawvideo -y "$output"
}

encode_fixture() {
  local transfer="$1"
  local raw="$2"
  local output="$3"
  local -a transfer_options

  case "$transfer" in
    pq)
      transfer_options=(
        --transfer smpte2084
        --hdr10
        --master-display 'G(8500,39850)B(6550,2300)R(35400,14600)WP(15635,16450)L(10000000,1)'
        --max-cll '1000,400'
      )
      ;;
    hlg) transfer_options=(--transfer arib-std-b67) ;;
    *) die "unknown transfer $transfer" ;;
  esac

  # Feeding stdin leaves the total frame count unknown when x265 selects its
  # profile. That deliberately produces Main 10 instead of the intra-only RExt
  # profile selected when the CLI is told up front that the input is one frame.
  "$x265" \
    --input - --input-res "${WIDTH}x${HEIGHT}" --fps 1 \
    --input-depth 10 --output-depth 10 --input-csp i420 \
    --lossless --preset ultrafast --asm 0 --pools none --frame-threads 1 \
    --no-wpp --no-info --repeat-headers --bframes 0 --hash 3 \
    --range limited --colorprim bt2020 --colormatrix bt2020nc \
    --log-level error --no-progress "${transfer_options[@]}" \
    --output "$output" < "$raw"
}

encode_h264_sdr_fixture() {
  local raw="$1"
  local output="$2"

  # Disable CPU assembly and every source of encoder parallelism. The H.264
  # metadata filter writes the complete BT.709 VUI explicitly; libx264 does
  # not otherwise retain color primaries and transfer in this configuration.
  "$ffmpeg" -hide_banner -loglevel error -nostdin \
    -f rawvideo -pixel_format yuv420p -video_size "${WIDTH}x${HEIGHT}" \
    -framerate "$SDR_FPS" -i "$raw" \
    -fflags +bitexact -map 0:v:0 -frames:v "$SDR_FRAME_COUNT" -an \
    -c:v libx264 -preset ultrafast -crf 18 -threads:v 1 \
    -x264-params 'asm=0:cpu-independent=1:threads=1:sliced-threads=0:lookahead-threads=1:sync-lookahead=0:rc-lookahead=0:bframes=0:keyint=12:min-keyint=12:scenecut=0' \
    -bsf:v 'h264_metadata=video_full_range_flag=0:colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1' \
    -flags:v +bitexact -map_metadata -1 -map_chapters -1 \
    -f matroska -y "$output"
}

encode_hevc_sdr_fixture() {
  local raw="$1"
  local elementary="$2"
  local output="$3"

  "$x265" \
    --input "$raw" --input-res "${WIDTH}x${HEIGHT}" --fps "$SDR_FPS" \
    --frames "$SDR_FRAME_COUNT" --input-depth 10 --output-depth 10 \
    --input-csp i420 --profile main10 \
    --lossless --preset ultrafast --asm 0 --pools none --frame-threads 1 \
    --no-wpp --no-info --repeat-headers --bframes 0 --hash 3 \
    --keyint "$SDR_FRAME_COUNT" --min-keyint "$SDR_FRAME_COUNT" --no-scenecut \
    --range limited --colorprim bt709 --transfer bt709 --colormatrix bt709 \
    --log-level error --no-progress --output "$elementary"

  # Apply bitexact to the output format, after the input. This suppresses the
  # random Matroska SegmentUID and makes the complete container reproducible.
  "$ffmpeg" -hide_banner -loglevel error -nostdin \
    -framerate "$SDR_FPS" -i "$elementary" -fflags +bitexact \
    -map 0:v:0 -frames:v "$SDR_FRAME_COUNT" -an -c:v copy \
    -map_metadata -1 -map_chapters -1 -f matroska -y "$output"
}

encode_sustained_sdr_fixture() {
  local input="$1"
  local output="$2"
  local loop_count=$((SUSTAINED_SECONDS * SDR_FPS / SDR_FRAME_COUNT - 1))

  # Repeat the already pinned half-second elementary sequence. Stream-copying
  # retains its exact BT.709/H.264 identity while producing enough timestamped
  # media for ordered seek, resize, fullscreen, and teardown acceptance.
  "$ffmpeg" -hide_banner -loglevel error -nostdin \
    -stream_loop "$loop_count" -i "$input" -fflags +bitexact \
    -map 0:v:0 -frames:v "$SUSTAINED_SDR_FRAME_COUNT" -an -c:v copy \
    -map_metadata -1 -map_chapters -1 -f matroska -y "$output"
}

encode_sustained_hdr_fixture() {
  local input="$1"
  local repeated="$2"
  local output="$3"

  # The raw HEVC demuxer cannot seek for -stream_loop. Concatenating the
  # deterministic one-frame access unit gives every second an independent
  # keyframe with the same VUI and, for PQ, HDR10 mastering metadata.
  : > "$repeated"
  for ((frame = 0; frame < SUSTAINED_HDR_FRAME_COUNT; frame++)); do
    cat "$input" >> "$repeated"
  done
  "$ffmpeg" -hide_banner -loglevel error -nostdin \
    -framerate 1 -i "$repeated" -fflags +bitexact \
    -map 0:v:0 -frames:v "$SUSTAINED_HDR_FRAME_COUNT" -an -c:v copy \
    -map_metadata -1 -map_chapters -1 -f matroska -y "$output"
}

verify_fixture() {
  local transfer="$1"
  local fixture="$2"
  local scratch="$3"
  local expected_encoded expected_decoded expected_transfer actual_encoded

  case "$transfer" in
    pq)
      expected_encoded="$PQ_ENCODED_SHA256"
      expected_decoded="$PQ_DECODED_SHA256"
      expected_transfer=smpte2084
      ;;
    hlg)
      expected_encoded="$HLG_ENCODED_SHA256"
      expected_decoded="$HLG_DECODED_SHA256"
      expected_transfer=arib-std-b67
      ;;
    *) die "unknown transfer $transfer" ;;
  esac

  [[ -f "$fixture" ]] || die "fixture does not exist: $fixture"
  actual_encoded="$(sha256sum "$fixture" | cut -d ' ' -f 1)"
  [[ "$actual_encoded" == "$expected_encoded" ]] ||
    die "${transfer} encoded SHA-256 is $actual_encoded, expected $expected_encoded"

  require_probe_value "$fixture" codec_name hevc
  require_probe_value "$fixture" profile 'Main 10'
  require_probe_value "$fixture" width "$WIDTH"
  require_probe_value "$fixture" height "$HEIGHT"
  require_probe_value "$fixture" pix_fmt yuv420p10le
  require_probe_value "$fixture" color_range tv
  require_probe_value "$fixture" color_space bt2020nc
  require_probe_value "$fixture" color_transfer "$expected_transfer"
  require_probe_value "$fixture" color_primaries bt2020

  local frame_count
  frame_count="$("$ffprobe" -v error -count_frames -select_streams v:0 \
    -show_entries stream=nb_read_frames \
    -of default=noprint_wrappers=1:nokey=1 "$fixture")"
  [[ "$frame_count" == 1 ]] || die "${transfer} frame count is ${frame_count:-missing}, expected 1"

  if [[ "$transfer" == pq ]]; then
    local frame_metadata
    frame_metadata="$("$ffprobe" -v error -read_intervals '%+#1' -show_frames -of json "$fixture")"
    grep -Fq '"side_data_type": "Mastering display metadata"' <<< "$frame_metadata" ||
      die 'PQ mastering-display metadata is missing'
    grep -Fq '"side_data_type": "Content light level metadata"' <<< "$frame_metadata" ||
      die 'PQ MaxCLL/MaxFALL metadata is missing'
  fi

  local decoded="${scratch}/${transfer}.yuv420p10le"
  "$ffmpeg" -hide_banner -loglevel error -nostdin -xerror -err_detect explode \
    -i "$fixture" -map 0:v:0 -frames:v 1 -pix_fmt yuv420p10le \
    -f rawvideo -y "$decoded"
  "$python" "$checker" "$transfer" "$decoded"

  local actual_decoded
  actual_decoded="$(sha256sum "$decoded" | cut -d ' ' -f 1)"
  [[ "$actual_decoded" == "$expected_decoded" ]] ||
    die "${transfer} decoded SHA-256 is $actual_decoded, expected $expected_decoded"
}

verify_sdr_fixture() {
  local kind="$1"
  local fixture="$2"
  local scratch="$3"
  local expected_codec expected_profile expected_pixel_format
  local expected_encoded expected_decoded decoded_pixel_format decoded

  case "$kind" in
    h264)
      expected_codec=h264
      expected_profile='Constrained Baseline'
      expected_pixel_format=yuv420p
      expected_encoded="$H264_SDR_ENCODED_SHA256"
      expected_decoded="$H264_SDR_DECODED_SHA256"
      decoded_pixel_format=yuv420p
      ;;
    hevc)
      expected_codec=hevc
      expected_profile='Main 10'
      expected_pixel_format=yuv420p10le
      expected_encoded="$HEVC_SDR_ENCODED_SHA256"
      expected_decoded="$HEVC_SDR_DECODED_SHA256"
      decoded_pixel_format=yuv420p10le
      ;;
    *) die "unknown SDR fixture kind $kind" ;;
  esac

  [[ -f "$fixture" ]] || die "fixture does not exist: $fixture"
  local actual_encoded
  actual_encoded="$(sha256sum "$fixture" | cut -d ' ' -f 1)"
  [[ "$actual_encoded" == "$expected_encoded" ]] ||
    die "${kind} SDR encoded SHA-256 is $actual_encoded, expected $expected_encoded"

  require_probe_value "$fixture" codec_name "$expected_codec"
  require_probe_value "$fixture" profile "$expected_profile"
  require_probe_value "$fixture" width "$WIDTH"
  require_probe_value "$fixture" height "$HEIGHT"
  require_probe_value "$fixture" pix_fmt "$expected_pixel_format"
  require_probe_value "$fixture" color_range tv
  require_probe_value "$fixture" color_space bt709
  require_probe_value "$fixture" color_transfer bt709
  require_probe_value "$fixture" color_primaries bt709
  require_probe_value "$fixture" r_frame_rate "${SDR_FPS}/1"

  local frame_count
  frame_count="$("$ffprobe" -v error -count_frames -select_streams v:0 \
    -show_entries stream=nb_read_frames \
    -of default=noprint_wrappers=1:nokey=1 "$fixture")"
  [[ "$frame_count" == "$SDR_FRAME_COUNT" ]] ||
    die "${kind} SDR frame count is ${frame_count:-missing}, expected $SDR_FRAME_COUNT"

  decoded="${scratch}/${kind}-sdr.${decoded_pixel_format}"
  "$ffmpeg" -hide_banner -loglevel error -nostdin -xerror -err_detect explode \
    -i "$fixture" -map 0:v:0 -frames:v "$SDR_FRAME_COUNT" \
    -pix_fmt "$decoded_pixel_format" -f rawvideo -y "$decoded"

  local actual_decoded
  actual_decoded="$(sha256sum "$decoded" | cut -d ' ' -f 1)"
  [[ "$actual_decoded" == "$expected_decoded" ]] ||
    die "${kind} SDR decoded SHA-256 is $actual_decoded, expected $expected_decoded"
}

verify_sustained_fixture() {
  local profile="$1"
  local fixture="$2"
  local scratch="$3"
  local expected_encoded expected_frames expected_duration
  local expected_codec expected_profile expected_pixel_format
  local expected_space expected_transfer expected_primaries
  local decoded_pixel_format expected_decoded tail_start tail_frames

  case "$profile" in
    sdr)
      expected_encoded="$SUSTAINED_H264_SDR_ENCODED_SHA256"
      expected_frames="$SUSTAINED_SDR_FRAME_COUNT"
      expected_duration=29.940000
      expected_codec=h264
      expected_profile='Constrained Baseline'
      expected_pixel_format=yuv420p
      expected_space=bt709
      expected_transfer=bt709
      expected_primaries=bt709
      decoded_pixel_format=yuv420p
      expected_decoded="$H264_SDR_DECODED_SHA256"
      tail_start=$((SUSTAINED_SDR_FRAME_COUNT - SDR_FRAME_COUNT))
      tail_frames="$SDR_FRAME_COUNT"
      ;;
    pq)
      expected_encoded="$SUSTAINED_PQ_ENCODED_SHA256"
      expected_frames="$SUSTAINED_HDR_FRAME_COUNT"
      expected_duration=30.000000
      expected_codec=hevc
      expected_profile='Main 10'
      expected_pixel_format=yuv420p10le
      expected_space=bt2020nc
      expected_transfer=smpte2084
      expected_primaries=bt2020
      decoded_pixel_format=yuv420p10le
      expected_decoded="$PQ_DECODED_SHA256"
      tail_start=$((SUSTAINED_HDR_FRAME_COUNT - 1))
      tail_frames=1
      ;;
    hlg)
      expected_encoded="$SUSTAINED_HLG_ENCODED_SHA256"
      expected_frames="$SUSTAINED_HDR_FRAME_COUNT"
      expected_duration=30.000000
      expected_codec=hevc
      expected_profile='Main 10'
      expected_pixel_format=yuv420p10le
      expected_space=bt2020nc
      expected_transfer=arib-std-b67
      expected_primaries=bt2020
      decoded_pixel_format=yuv420p10le
      expected_decoded="$HLG_DECODED_SHA256"
      tail_start=$((SUSTAINED_HDR_FRAME_COUNT - 1))
      tail_frames=1
      ;;
    *) die "unknown sustained fixture profile $profile" ;;
  esac

  [[ -f "$fixture" ]] || die "sustained fixture does not exist: $fixture"
  local actual_encoded
  actual_encoded="$(sha256sum "$fixture" | cut -d ' ' -f 1)"
  [[ "$actual_encoded" == "$expected_encoded" ]] ||
    die "sustained ${profile} encoded SHA-256 is $actual_encoded, expected $expected_encoded"

  require_probe_value "$fixture" codec_name "$expected_codec"
  require_probe_value "$fixture" profile "$expected_profile"
  require_probe_value "$fixture" width "$WIDTH"
  require_probe_value "$fixture" height "$HEIGHT"
  require_probe_value "$fixture" pix_fmt "$expected_pixel_format"
  require_probe_value "$fixture" color_range tv
  require_probe_value "$fixture" color_space "$expected_space"
  require_probe_value "$fixture" color_transfer "$expected_transfer"
  require_probe_value "$fixture" color_primaries "$expected_primaries"
  require_format_value "$fixture" duration "$expected_duration"

  local frame_count
  frame_count="$("$ffprobe" -v error -count_frames -select_streams v:0 \
    -show_entries stream=nb_read_frames \
    -of default=noprint_wrappers=1:nokey=1 "$fixture")"
  [[ "$frame_count" == "$expected_frames" ]] ||
    die "sustained ${profile} frame count is ${frame_count:-missing}, expected $expected_frames"

  local decoded="${scratch}/sustained-${profile}-tail.${decoded_pixel_format}"
  "$ffmpeg" -hide_banner -loglevel error -nostdin -xerror -err_detect explode \
    -i "$fixture" -vf "select=gte(n\\,${tail_start})" \
    -frames:v "$tail_frames" -pix_fmt "$decoded_pixel_format" \
    -fps_mode passthrough -f rawvideo -y "$decoded"
  local actual_decoded
  actual_decoded="$(sha256sum "$decoded" | cut -d ' ' -f 1)"
  [[ "$actual_decoded" == "$expected_decoded" ]] ||
    die "sustained ${profile} tail SHA-256 is $actual_decoded, expected $expected_decoded"

  if [[ "$profile" == pq || "$profile" == hlg ]]; then
    "$python" "$checker" "$profile" "$decoded"
  fi
}

verify_directory() {
  local directory="$1"
  local scratch
  scratch="$(mktemp -d "${TMPDIR:-/tmp}/ferrex-hdr-verify.XXXXXX")"
  verify_fixture pq "${directory}/ferrex-pq-vectors-deterministic.hevc" "$scratch"
  verify_fixture hlg "${directory}/ferrex-hlg-vectors-deterministic.hevc" "$scratch"
  verify_sdr_fixture h264 "${directory}/h264-sdr-8bit.mkv" "$scratch"
  verify_sdr_fixture hevc "${directory}/hevc-main10-sdr.mkv" "$scratch"
  verify_sustained_fixture sdr "${directory}/ferrex-sustained-sdr-h264.mkv" "$scratch"
  verify_sustained_fixture pq "${directory}/ferrex-sustained-pq.mkv" "$scratch"
  verify_sustained_fixture hlg "${directory}/ferrex-sustained-hlg.mkv" "$scratch"

  local manifest="${directory}/manifest.txt"
  [[ -f "$manifest" ]] || die "fixture manifest is missing: $manifest"
  grep -Fxq 'schema=1' "$manifest" || die 'fixture manifest schema drifted'
  grep -Fxq "generator.ffmpeg_version=$EXPECTED_FFMPEG_VERSION" "$manifest" || die 'FFmpeg manifest pin drifted'
  grep -Fxq "generator.x265_version=$EXPECTED_X265_VERSION" "$manifest" || die 'x265 manifest pin drifted'
  grep -Fxq 'generator.x264_cpu_assembly=disabled' "$manifest" || die 'x264 assembly manifest pin drifted'
  grep -Fxq 'generator.x264_cpu_independent=enabled' "$manifest" || die 'x264 CPU-independence manifest drifted'
  grep -Fxq 'generator.x265_cpu_assembly=disabled' "$manifest" || die 'x265 assembly manifest pin drifted'
  grep -Fxq "pq.encoded_sha256=$PQ_ENCODED_SHA256" "$manifest" || die 'PQ manifest hash drifted'
  grep -Fxq "pq.decoded_yuv420p10le_sha256=$PQ_DECODED_SHA256" "$manifest" || die 'PQ decoded manifest hash drifted'
  grep -Fxq "hlg.encoded_sha256=$HLG_ENCODED_SHA256" "$manifest" || die 'HLG manifest hash drifted'
  grep -Fxq "hlg.decoded_yuv420p10le_sha256=$HLG_DECODED_SHA256" "$manifest" || die 'HLG decoded manifest hash drifted'
  grep -Fxq "sdr.frame_count=$SDR_FRAME_COUNT" "$manifest" || die 'SDR frame-count manifest drifted'
  grep -Fxq 'sdr.h264.expected_hw_surface=nv12' "$manifest" || die 'H.264 hardware-surface manifest drifted'
  grep -Fxq "sdr.h264.encoded_sha256=$H264_SDR_ENCODED_SHA256" "$manifest" || die 'H.264 SDR manifest hash drifted'
  grep -Fxq "sdr.h264.decoded_yuv420p_sha256=$H264_SDR_DECODED_SHA256" "$manifest" || die 'H.264 SDR decoded manifest hash drifted'
  grep -Fxq 'sdr.hevc.expected_hw_surface=p010' "$manifest" || die 'HEVC hardware-surface manifest drifted'
  grep -Fxq "sdr.hevc.encoded_sha256=$HEVC_SDR_ENCODED_SHA256" "$manifest" || die 'HEVC SDR manifest hash drifted'
  grep -Fxq "sdr.hevc.decoded_yuv420p10le_sha256=$HEVC_SDR_DECODED_SHA256" "$manifest" || die 'HEVC SDR decoded manifest hash drifted'
  grep -Fxq "sustained.duration_seconds=$SUSTAINED_SECONDS" "$manifest" || die 'sustained duration manifest drifted'
  grep -Fxq "sustained.sdr.frame_count=$SUSTAINED_SDR_FRAME_COUNT" "$manifest" || die 'sustained SDR frame-count manifest drifted'
  grep -Fxq "sustained.sdr.encoded_sha256=$SUSTAINED_H264_SDR_ENCODED_SHA256" "$manifest" || die 'sustained SDR manifest hash drifted'
  grep -Fxq "sustained.pq.frame_count=$SUSTAINED_HDR_FRAME_COUNT" "$manifest" || die 'sustained PQ frame-count manifest drifted'
  grep -Fxq "sustained.pq.encoded_sha256=$SUSTAINED_PQ_ENCODED_SHA256" "$manifest" || die 'sustained PQ manifest hash drifted'
  grep -Fxq "sustained.hlg.frame_count=$SUSTAINED_HDR_FRAME_COUNT" "$manifest" || die 'sustained HLG frame-count manifest drifted'
  grep -Fxq "sustained.hlg.encoded_sha256=$SUSTAINED_HLG_ENCODED_SHA256" "$manifest" || die 'sustained HLG manifest hash drifted'
  printf 'video fixture verification passed: %s\n' "$directory"
  rm -rf -- "$scratch"
}

generate_directory() {
  local destination="$1"
  [[ -n "$destination" && "$destination" != / ]] || die 'refusing unsafe output directory'

  local scratch
  scratch="$(mktemp -d "${TMPDIR:-/tmp}/ferrex-hdr-generate.XXXXXX")"
  generate_raw pq "${scratch}/pq.raw"
  generate_raw hlg "${scratch}/hlg.raw"
  generate_sdr_raw yuv420p "${scratch}/h264-sdr.raw"
  generate_sdr_raw yuv420p10le "${scratch}/hevc-main10-sdr.raw"
  encode_fixture pq "${scratch}/pq.raw" "${scratch}/ferrex-pq-vectors-deterministic.hevc"
  encode_fixture hlg "${scratch}/hlg.raw" "${scratch}/ferrex-hlg-vectors-deterministic.hevc"
  encode_h264_sdr_fixture "${scratch}/h264-sdr.raw" "${scratch}/h264-sdr-8bit.mkv"
  encode_hevc_sdr_fixture \
    "${scratch}/hevc-main10-sdr.raw" \
    "${scratch}/hevc-main10-sdr.hevc" \
    "${scratch}/hevc-main10-sdr.mkv"
  encode_sustained_sdr_fixture \
    "${scratch}/h264-sdr-8bit.mkv" \
    "${scratch}/ferrex-sustained-sdr-h264.mkv"
  encode_sustained_hdr_fixture \
    "${scratch}/ferrex-pq-vectors-deterministic.hevc" \
    "${scratch}/ferrex-sustained-pq.hevc" \
    "${scratch}/ferrex-sustained-pq.mkv"
  encode_sustained_hdr_fixture \
    "${scratch}/ferrex-hlg-vectors-deterministic.hevc" \
    "${scratch}/ferrex-sustained-hlg.hevc" \
    "${scratch}/ferrex-sustained-hlg.mkv"

  {
    printf 'schema=1\n'
    printf 'generator.ffmpeg_version=%s\n' "$EXPECTED_FFMPEG_VERSION"
    printf 'generator.x265_version=%s\n' "$EXPECTED_X265_VERSION"
    printf 'generator.x264_cpu_assembly=disabled\n'
    printf 'generator.x264_cpu_independent=enabled\n'
    printf 'generator.x265_cpu_assembly=disabled\n'
    printf 'pq.encoded_sha256=%s\n' "$PQ_ENCODED_SHA256"
    printf 'pq.decoded_yuv420p10le_sha256=%s\n' "$PQ_DECODED_SHA256"
    printf 'hlg.encoded_sha256=%s\n' "$HLG_ENCODED_SHA256"
    printf 'hlg.decoded_yuv420p10le_sha256=%s\n' "$HLG_DECODED_SHA256"
    printf 'sdr.frame_count=%s\n' "$SDR_FRAME_COUNT"
    printf 'sdr.h264.expected_hw_surface=nv12\n'
    printf 'sdr.h264.encoded_sha256=%s\n' "$H264_SDR_ENCODED_SHA256"
    printf 'sdr.h264.decoded_yuv420p_sha256=%s\n' "$H264_SDR_DECODED_SHA256"
    printf 'sdr.hevc.expected_hw_surface=p010\n'
    printf 'sdr.hevc.encoded_sha256=%s\n' "$HEVC_SDR_ENCODED_SHA256"
    printf 'sdr.hevc.decoded_yuv420p10le_sha256=%s\n' "$HEVC_SDR_DECODED_SHA256"
    printf 'sustained.duration_seconds=%s\n' "$SUSTAINED_SECONDS"
    printf 'sustained.sdr.frame_count=%s\n' "$SUSTAINED_SDR_FRAME_COUNT"
    printf 'sustained.sdr.encoded_sha256=%s\n' "$SUSTAINED_H264_SDR_ENCODED_SHA256"
    printf 'sustained.pq.frame_count=%s\n' "$SUSTAINED_HDR_FRAME_COUNT"
    printf 'sustained.pq.encoded_sha256=%s\n' "$SUSTAINED_PQ_ENCODED_SHA256"
    printf 'sustained.hlg.frame_count=%s\n' "$SUSTAINED_HDR_FRAME_COUNT"
    printf 'sustained.hlg.encoded_sha256=%s\n' "$SUSTAINED_HLG_ENCODED_SHA256"
  } > "${scratch}/manifest.txt"

  verify_directory "$scratch"
  mkdir -p "$destination"
  install -m 0644 "${scratch}/ferrex-pq-vectors-deterministic.hevc" "$destination/"
  install -m 0644 "${scratch}/ferrex-hlg-vectors-deterministic.hevc" "$destination/"
  install -m 0644 "${scratch}/h264-sdr-8bit.mkv" "$destination/"
  install -m 0644 "${scratch}/hevc-main10-sdr.mkv" "$destination/"
  install -m 0644 "${scratch}/ferrex-sustained-sdr-h264.mkv" "$destination/"
  install -m 0644 "${scratch}/ferrex-sustained-pq.mkv" "$destination/"
  install -m 0644 "${scratch}/ferrex-sustained-hlg.mkv" "$destination/"
  install -m 0644 "${scratch}/manifest.txt" "$destination/"
  verify_directory "$destination"
  rm -rf -- "$scratch"
}

usage() {
  printf 'usage: %s generate DIRECTORY | verify [DIRECTORY]\n' "$(basename "$0")" >&2
  exit 2
}

require_toolchain
mode="${1:-verify}"
case "$mode" in
  generate)
    [[ $# == 2 ]] || usage
    generate_directory "$2"
    ;;
  verify)
    [[ $# -le 2 ]] || usage
    directory="${2:-${FERREX_HDR_FIXTURE_DIR:-}}"
    [[ -n "$directory" ]] || usage
    verify_directory "$directory"
    ;;
  *) usage ;;
esac
