#!/usr/bin/env bash
set -euo pipefail

readonly HYPRCTL=${FERREX_PINNED_HYPRCTL:?missing pinned hyprctl}
readonly HYPRLAND_PACKAGE_VERSION=${FERREX_PINNED_HYPRLAND_VERSION:?missing pinned Hyprland version}
readonly HYPRLAND_MINIMUM_VERSION=${FERREX_PINNED_HYPRLAND_MINIMUM_VERSION:?missing minimum Hyprland version}
readonly WESTON=${FERREX_PINNED_WESTON:?missing pinned Weston}
readonly WESTON_DEBUG=${FERREX_PINNED_WESTON_DEBUG:?missing pinned weston-debug}
readonly WESTON_VERSION=${FERREX_PINNED_WESTON_VERSION:?missing pinned Weston version}
readonly WAYLAND_INFO=${FERREX_PINNED_WAYLAND_INFO:?missing pinned wayland-info}
readonly VALIDATION_ROOT=${FERREX_PINNED_VALIDATION_ROOT:?missing validation root}
readonly VALIDATION_LAYER_DIR=${FERREX_PINNED_VALIDATION_LAYER_DIR:?missing validation layer directory}
readonly VALIDATION_SETTINGS=${FERREX_PINNED_VALIDATION_SETTINGS:?missing validation settings}
readonly VALIDATION_SETTINGS_SHA256=${FERREX_PINNED_VALIDATION_SETTINGS_SHA256:?missing validation settings hash}
readonly VALIDATION_REVIEWED_API=${FERREX_PINNED_VALIDATION_REVIEWED_API:?missing reviewed validation API}
VALIDATION_LAYER_MANIFEST=$(find "$VALIDATION_LAYER_DIR" \
  -name 'VkLayer_khronos_validation.json' -print -quit)
VALIDATION_LAYER_LIBRARY=$(find "$VALIDATION_ROOT/lib" \
  -name 'libVkLayer_khronos_validation.so' -print -quit)
readonly VALIDATION_LAYER_MANIFEST VALIDATION_LAYER_LIBRARY

usage() {
  cat >&2 <<'USAGE'
usage: ferrex-regular-wayland-acceptance [--validation|--no-validation] --hyprland PLAYER MEDIA
       ferrex-regular-wayland-acceptance [--validation|--no-validation] --hyprland-migration PLAYER MEDIA
       ferrex-regular-wayland-acceptance [--validation|--no-validation] --weston-sdr PLAYER MEDIA
       ferrex-regular-wayland-acceptance --check
       ferrex-regular-wayland-acceptance --print-contract

PLAYER and MEDIA must be exact absolute paths. The runner records their
canonical paths and SHA-256 identities and refuses to accept anything except
Auto -> MpvVulkanComposited for every playback generation.

--hyprland validates an active named Hyprland 0.55+ compositor advertising
wp_color_manager_v1. It requires WaylandScRgb, initial preferred-description
readiness/change evidence, a rotating swapchain, forward/backward seek, real
compositor-driven resize, fullscreen, repeated teardown/reopen, one mapped
Ferrex toplevel, and no fallback.

--weston-sdr starts pinned nested Weston headless with --no-config. It first
proves wp_color_manager_v1 is absent, then requires the same composited target
with an UNORM swapchain plus matching sRGB Iced view, a structured same-target
MissingCapability fallback, SDR signaling, one Ferrex-owned toplevel, and no
mpv/GStreamer window or backend fallback.

--hyprland-migration additionally requires:
  FERREX_WAYLAND_SDR_OUTPUT   output whose colorManagementPreset is srgb
  FERREX_WAYLAND_HDR_OUTPUT   output whose preset is hdr or hdredid
It moves the live Ferrex window HDR -> SDR -> HDR, requires refreshed preferred
feedback after both changes, and proves playback generation does not change.
Because Hyprland may ignore a later client resize after an output move, this leg
accepts a proven fullscreen surface reconfiguration instead. The separate
--hyprland leg remains the strict client-resize acceptance gate.

Environment:
  FERREX_WAYLAND_LOG                    new absolute evidence-log path
  FERREX_WAYLAND_GATE_TIMEOUT_SECS      readiness timeout (default: 20)
  FERREX_WAYLAND_VALIDATION             0 or 1 (default: 1)
  FERREX_WAYLAND_SDR_PRESET             migration SDR preset (default: srgb)
  FERREX_WAYLAND_HDR_PRESETS            comma list (default: hdr,hdredid)
  FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT  minimum 3 (default: 3)
USAGE
}

die() {
  printf 'ferrex-regular-wayland-acceptance: %s\n' "$*" >&2
  exit 2
}

version_at_least() {
  local observed=$1 minimum=$2 first
  first=$(printf '%s\n%s\n' "$minimum" "$observed" | sort -V | head -n 1)
  [[ "$first" == "$minimum" ]]
}

extract_semver() {
  local value=$1
  if [[ "$value" =~ ([0-9]+\.[0-9]+\.[0-9]+) ]]; then
    printf '%s\n' "${BASH_REMATCH[1]}"
  else
    return 1
  fi
}

print_contract() {
  cat <<CONTRACT
hyprland.client=$HYPRCTL
hyprland.package_version=$HYPRLAND_PACKAGE_VERSION
hyprland.minimum_version=$HYPRLAND_MINIMUM_VERSION
hyprland.identity=active-version-and-commit
hyprland.required_global=wp_color_manager_v1
hyprland.required_surface=Rgba16Float+VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT
hyprland.expected_profile=WaylandScRgb
hyprland.preferred_feedback=initial-ready-and-change
hyprland.dispatch=lua-window-move
hyprland.resize=lua-window-resize-exact
hyprland.migration=optional-hdr-to-sdr-to-hdr
hyprland.migration.generation=unchanged
hyprland.migration.feedback=refreshed-after-each-move
weston=$WESTON
weston.version=$WESTON_VERSION
weston.backend=headless
weston.renderer=vulkan
weston.shell=desktop
weston.config=disabled
weston.debug_protocol=isolated-socket-only
weston.color_management=disabled
weston.required_absent_global=wp_color_manager_v1
weston.expected_profile=SdrFallback(ColorManagementUnavailable)
weston.expected_swapchain=UNORM+matching-sRGB-view
weston.expected_fallback=missing_capability-same-target
smoke.backend_request=auto
smoke.expected_target=mpv_vulkan_composited
smoke.seek_order=forward-then-backward
smoke.resize_policy.lifecycle=require_client_resize
smoke.resize_policy.migration=client-resize-or-fullscreen-reconfiguration
smoke.reopen_count.minimum=3
window.expected_toplevels=1
window.owner=ferrex-player
window.mpv_owned=forbidden
backend.gstreamer_fallback=forbidden
validation.layer=VK_LAYER_KHRONOS_validation
validation.reviewed_api=$VALIDATION_REVIEWED_API
validation.settings=$VALIDATION_SETTINGS
validation.settings.sha256=$VALIDATION_SETTINGS_SHA256
validation.failure_policy=validation-error-or-vuid
CONTRACT
}

check_validation_profile() {
  [[ -r "$VALIDATION_LAYER_MANIFEST" ]] \
    || die 'Khronos validation manifest is missing'
  [[ -r "$VALIDATION_LAYER_LIBRARY" ]] \
    || die 'Khronos validation library is missing'
  [[ -r "$VALIDATION_SETTINGS" ]] \
    || die 'Khronos validation settings are missing'
  grep -Fq '"name": "VK_LAYER_KHRONOS_validation"' \
    "$VALIDATION_LAYER_MANIFEST" \
    || die 'validation manifest has the wrong layer name'
  grep -Fq "$VALIDATION_LAYER_LIBRARY" "$VALIDATION_LAYER_MANIFEST" \
    || die 'validation manifest does not resolve to the pinned library'

  local observed_api observed_hash
  observed_api=$(jq -er '.layer.api_version' "$VALIDATION_LAYER_MANIFEST") \
    || die 'validation manifest has no API version'
  [[ "$observed_api" == "$VALIDATION_REVIEWED_API" ]] \
    || die "validation profile was reviewed for API $VALIDATION_REVIEWED_API, got $observed_api"
  observed_hash=$(sha256sum -- "$VALIDATION_SETTINGS")
  observed_hash=${observed_hash%% *}
  [[ "$observed_hash" == "$VALIDATION_SETTINGS_SHA256" ]] \
    || die 'validation settings hash drifted'
  grep -Fxq 'khronos_validation.validate_sync = true' \
    "$VALIDATION_SETTINGS" \
    || die 'validation profile lost synchronization validation'
  grep -Fxq 'khronos_validation.syncval_submit_time_validation = true' \
    "$VALIDATION_SETTINGS" \
    || die 'validation profile lost submit-time synchronization validation'
}

check_static_contract() {
  [[ -x "$HYPRCTL" ]] || die 'pinned hyprctl is missing'
  [[ -x "$WESTON" ]] || die 'pinned Weston is missing'
  [[ -x "$WESTON_DEBUG" ]] || die 'pinned weston-debug is missing'
  [[ -x "$WAYLAND_INFO" ]] || die 'pinned wayland-info is missing'
  local package_semver weston_help weston_debug_help weston_output
  package_semver=$(extract_semver "$HYPRLAND_PACKAGE_VERSION") \
    || die 'pinned Hyprland package has no semantic version'
  version_at_least "$package_semver" "$HYPRLAND_MINIMUM_VERSION" \
    || die "pinned Hyprland client is older than $HYPRLAND_MINIMUM_VERSION"
  weston_output=$($WESTON --version 2>&1)
  [[ "$weston_output" == *"weston $WESTON_VERSION"* ]] \
    || die "pinned Weston version check failed: $weston_output"
  weston_help=$($WESTON --help 2>&1)
  grep -Fq -- '--renderer=NAME' <<<"$weston_help" \
    || die 'pinned Weston lacks explicit renderer selection'
  grep -Fq -- '--no-config' <<<"$weston_help" \
    || die 'pinned Weston lacks the no-config capability gate'
  grep -Fq -- '--debug' <<<"$weston_help" \
    || die 'pinned Weston lacks the isolated debug-protocol gate'
  weston_debug_help=$($WESTON_DEBUG --help 2>&1)
  grep -Fq -- '--list' <<<"$weston_debug_help" \
    || die 'pinned weston-debug lacks stream discovery'
  check_validation_profile
  print_contract
  printf '%s\n' 'static_contract=passed'
}

validate_inputs() {
  local player=$1 media=$2
  [[ "$player" == /* && -x "$player" ]] \
    || die "PLAYER must be an absolute executable path: $player"
  [[ "$media" == /* && -f "$media" ]] \
    || die "MEDIA must be an absolute regular-file path: $media"
}

canonicalize_inputs() {
  local player=$1 media=$2
  PLAYER=$(readlink -f -- "$player")
  MEDIA=$(readlink -f -- "$media")
  PLAYER_SHA256=$(sha256sum -- "$PLAYER")
  PLAYER_SHA256=${PLAYER_SHA256%% *}
  MEDIA_SHA256=$(sha256sum -- "$MEDIA")
  MEDIA_SHA256=${MEDIA_SHA256%% *}
  readonly PLAYER MEDIA PLAYER_SHA256 MEDIA_SHA256
}

new_evidence_path() {
  if [[ -n ${FERREX_WAYLAND_LOG:-} ]]; then
    [[ "$FERREX_WAYLAND_LOG" == /* ]] \
      || die 'FERREX_WAYLAND_LOG must be absolute'
    [[ ! -e "$FERREX_WAYLAND_LOG" ]] \
      || die "refusing to overwrite existing log: $FERREX_WAYLAND_LOG"
    printf '%s\n' "$FERREX_WAYLAND_LOG"
  else
    mktemp /tmp/ferrex-regular-wayland-acceptance.XXXXXX.log
  fi
}

wait_for_pattern() {
  local log=$1 pattern=$2 pid=$3 attempts=$4 description=$5
  local attempt
  for ((attempt = 0; attempt < attempts; attempt++)); do
    if grep -Fq -- "$pattern" "$log"; then
      return 0
    fi
    kill -0 "$pid" 2>/dev/null \
      || die "$description: process $pid exited; log=$log"
    sleep 0.05
  done
  die "$description timed out; log=$log"
}

wait_for_socket() {
  local socket=$1 pid=$2 attempts=$3 log=$4
  local attempt
  for ((attempt = 0; attempt < attempts; attempt++)); do
    [[ -S "$socket" ]] && return 0
    kill -0 "$pid" 2>/dev/null \
      || die "Weston exited before publishing its socket; log=$log"
    sleep 0.05
  done
  die "Weston socket readiness timed out; log=$log"
}

count_pattern() {
  local pattern=$1 log=$2
  grep -Fc -- "$pattern" "$log" || true
}

gate_attempt_count() {
  local seconds=${FERREX_WAYLAND_GATE_TIMEOUT_SECS:-20}
  if [[ ! "$seconds" =~ ^[0-9]+$ ]] \
    || ((seconds < 1 || seconds > 120)); then
    die 'FERREX_WAYLAND_GATE_TIMEOUT_SECS must be an integer from 1 to 120'
  fi
  printf '%s\n' "$((seconds * 20))"
}

last_playback_generation() {
  local log=$1 line
  line=$(grep -F 'FERREX_SMOKE event=playback_ready generation=' "$log" \
    | tail -n 1 || true)
  [[ "$line" =~ generation=([0-9]+) ]] || return 1
  printf '%s\n' "${BASH_REMATCH[1]}"
}

audit_external_backend_processes() {
  local player_pid=$1 status ppid name
  for status in /proc/[0-9]*/status; do
    [[ -r "$status" ]] || continue
    ppid=$(awk '$1 == "PPid:" { print $2; exit }' "$status")
    [[ "$ppid" == "$player_pid" ]] || continue
    name=$(awk '$1 == "Name:" { print $2; exit }' "$status")
    case ${name,,} in
      mpv|mpv-*|gst-launch*|gst-play*)
        die "forbidden external playback child $name was spawned by PID $player_pid"
        ;;
    esac
  done
  printf 'FERREX_WAYLAND_WINDOW_AUDIT event=processes player_pid=%s external_mpv=false external_gstreamer=false\n' \
    "$player_pid"
}

validation_environment() {
  VALIDATION_ENV=()
  if [[ "$VALIDATION" == 1 ]]; then
    VALIDATION_ENV=(
      VK_LAYER_PATH="$VALIDATION_LAYER_DIR"
      VK_INSTANCE_LAYERS=VK_LAYER_KHRONOS_validation
      VK_LAYER_SETTINGS_PATH="$VALIDATION_SETTINGS"
      VK_LOADER_DEBUG="${FERREX_WAYLAND_VK_LOADER_DEBUG:-error,warn,layer}"
    )
  fi
}

player_environment() {
  local hold_seconds=$1 strict_resize=$2
  PLAYER_ENV=(
    env
    -u ENABLE_HDR_WSI
    -u ENABLE_GAMESCOPE_WSI
    -u DISABLE_GAMESCOPE_WSI
    -u VK_IMPLICIT_LAYER_PATH
    -u VK_ADD_IMPLICIT_LAYER_PATH
    -u VK_LAYER_PATH
    -u VK_ADD_LAYER_PATH
    -u VK_INSTANCE_LAYERS
    -u VK_LAYER_SETTINGS_PATH
    -u VK_LOADER_DEBUG
    -u VK_LOADER_LAYERS_ENABLE
    -u VK_LOADER_LAYERS_DISABLE
    -u VK_VALIDATION_FEATURE_ENABLES
    -u VK_VALIDATION_FEATURE_DISABLES
    WGPU_BACKEND=vulkan
    FERREX_MPV_VULKAN_SMOKE_MEDIA="$MEDIA"
    FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS="${FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS:-180}"
    FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT="$REOPEN_COUNT"
    FERREX_MPV_VULKAN_SMOKE_SEEK_SECONDS="${FERREX_MPV_VULKAN_SMOKE_SEEK_SECONDS:-5}"
    FERREX_MPV_VULKAN_SMOKE_HOLD_SECS="$hold_seconds"
    FERREX_MPV_VULKAN_SMOKE_STRICT_RESIZE="$strict_resize"
    FERREX_MPV_LOG_LEVEL="${FERREX_MPV_LOG_LEVEL:-info}"
    RUST_LOG="${FERREX_WAYLAND_RUST_LOG:-ferrex_player_app::app::wayland_color=debug,ferrex_player_app::app::gpu_host=info,ferrex_player_app::app::smoke_harness=info,ferrex_player_playback=info,ferrex_player_mpv=info}"
    "${VALIDATION_ENV[@]}"
  )
}

assert_common_acceptance() {
  local log=$1 player_status=$2 expected_hdr=$3 expected_fallback_count=$4
  local resize_policy=$5
  local expected_opens open_count auto_count ready_count target_count backend_count
  local forward_count backward_count resize_count fullscreen_resize_count
  local deferred_resize_count enabled_policy_count rotating_count pass_count
  expected_opens=$((REOPEN_COUNT + 1))

  [[ "$player_status" -eq 0 ]] \
    || die "Ferrex exited with status $player_status; log=$log"
  pass_count=$(count_pattern \
    "FERREX_SMOKE event=complete status=passed reopen_count=$REOPEN_COUNT" \
    "$log")
  [[ "$pass_count" -eq 1 ]] \
    || die "smoke harness did not pass exactly once; log=$log"
  [[ $(count_pattern 'FERREX_SMOKE event=complete status=failed' "$log") -eq 0 ]] \
    || die "smoke harness reported failure; log=$log"

  open_count=$(count_pattern 'FERREX_SMOKE event=open attempt=' "$log")
  auto_count=$(grep -F 'FERREX_SMOKE event=open attempt=' "$log" \
    | grep -Fc 'request=auto expected_target=mpv_vulkan_composited' || true)
  ready_count=$(count_pattern 'FERREX_SMOKE event=playback_ready' "$log")
  target_count=$(grep -F 'FERREX_SMOKE event=playback_ready' "$log" \
    | grep -Fc 'target=PlaybackTarget { backend: Mpv, presentation: GpuComposited }' || true)
  backend_count=$(count_pattern \
    'Using in-process mpv backend target=mpv-vulkan-composited' "$log")
  [[ "$open_count" -eq "$expected_opens" \
    && "$auto_count" -eq "$expected_opens" \
    && "$ready_count" -eq "$expected_opens" \
    && "$target_count" -eq "$expected_opens" \
    && "$backend_count" -eq "$expected_opens" ]] \
    || die "Auto/composited reopen coverage incomplete: expected=$expected_opens open=$open_count auto=$auto_count ready=$ready_count target=$target_count backend=$backend_count; log=$log"

  local snapshot_contract_count
  snapshot_contract_count=$(grep -F 'FERREX_SMOKE event=playback_ready' "$log" \
    | grep -Fc "native_hdr=$expected_hdr fallback_count=$expected_fallback_count" \
    || true)
  [[ "$snapshot_contract_count" -eq "$expected_opens" ]] \
    || die "snapshot HDR/fallback contract incomplete: expected=$expected_opens observed=$snapshot_contract_count; log=$log"

  forward_count=$(count_pattern \
    'FERREX_SMOKE event=seek_verified direction=forward' "$log")
  backward_count=$(count_pattern \
    'FERREX_SMOKE event=seek_verified direction=backward' "$log")
  [[ "$forward_count" -eq 1 && "$backward_count" -eq 1 ]] \
    || die "bidirectional seek proof incomplete: forward=$forward_count backward=$backward_count; log=$log"
  local forward_line backward_line
  forward_line=$(grep -Fn 'FERREX_SMOKE event=seek_verified direction=forward' "$log")
  backward_line=$(grep -Fn 'FERREX_SMOKE event=seek_verified direction=backward' "$log")
  [[ ${forward_line%%:*} -lt ${backward_line%%:*} ]] \
    || die "seek verification order is wrong; log=$log"

  resize_count=$(count_pattern 'FERREX_SMOKE event=resize_verified' "$log")
  fullscreen_resize_count=$(count_pattern \
    'FERREX_SMOKE event=fullscreen_reconfiguration_verified' "$log")
  deferred_resize_count=$(count_pattern \
    'FERREX_SMOKE event=resize_deferred reason=client_request_not_observed' \
    "$log")
  case $resize_policy in
    strict)
      enabled_policy_count=$(grep -F 'FERREX_SMOKE event=enabled ' "$log" \
        | grep -Fc 'resize_policy=require_client_resize' || true)
      [[ "$enabled_policy_count" -eq 1 \
        && "$resize_count" -eq 1 \
        && "$fullscreen_resize_count" -eq 0 \
        && "$deferred_resize_count" -eq 0 ]] \
        || die "strict client resize policy was not verified exactly once: policy=$enabled_policy_count client=$resize_count deferred=$deferred_resize_count fullscreen=$fullscreen_resize_count; log=$log"
      ;;
    fullscreen-fallback)
      enabled_policy_count=$(grep -F 'FERREX_SMOKE event=enabled ' "$log" \
        | grep -Fc 'resize_policy=allow_fullscreen_reconfiguration' || true)
      [[ $((resize_count + fullscreen_resize_count)) -eq 1 ]] \
        || die "migration lifecycle did not prove exactly one client resize or fullscreen reconfiguration: client=$resize_count fullscreen=$fullscreen_resize_count; log=$log"
      [[ "$enabled_policy_count" -eq 1 ]] \
        || die "migration resize policy was not enabled exactly once: policy=$enabled_policy_count; log=$log"
      if [[ "$fullscreen_resize_count" -eq 1 ]]; then
        [[ "$deferred_resize_count" -eq 1 ]] \
          || die "fullscreen reconfiguration lacked the exact deferred client-resize reason: deferred=$deferred_resize_count; log=$log"
        if ! grep -F \
          'FERREX_SMOKE event=resize_deferred reason=client_request_not_observed' \
          "$log" \
          | grep -Fq 'fullscreen_reconfiguration_required=true'; then
          die "fullscreen reconfiguration was not explicitly required by the deferred resize; log=$log"
        fi
      else
        [[ "$deferred_resize_count" -eq 0 ]] \
          || die "client resize succeeded but a deferred-resize marker was emitted: deferred=$deferred_resize_count; log=$log"
      fi
      ;;
    *)
      die "unknown resize assertion policy: $resize_policy"
      ;;
  esac
  grep -Fq 'FERREX_SMOKE event=phase phase=fullscreen_hold' "$log" \
    || die "fullscreen entry was not verified; log=$log"
  grep -Fq 'FERREX_SMOKE event=phase phase=await_fullscreen_restore' "$log" \
    || die "fullscreen restore was not exercised; log=$log"
  rotating_count=$(count_pattern \
    'Ferrex Vulkan rotating swapchain verified:' "$log")
  [[ "$rotating_count" -ge 1 ]] \
    || die "rotating swapchain was not verified; log=$log"

  [[ $(count_pattern 'playback_fallback' "$log") -eq 0 ]] \
    || die "backend fallback was observed; log=$log"
  [[ $(count_pattern 'Ferrex Vulkan composition failed:' "$log") -eq 0 ]] \
    || die "Vulkan composition failure was observed; log=$log"
  [[ $(grep -Ec 'Validation Error|VUID-[A-Za-z0-9_-]+' "$log" || true) -eq 0 ]] \
    || die "Vulkan validation emitted an error/VUID; log=$log"
  if [[ "$VALIDATION" == 1 ]]; then
    grep -Fq 'Insert instance layer "VK_LAYER_KHRONOS_validation"' "$log" \
      || die "validation layer insertion was not observed; log=$log"
  fi
}

hyprland_identity() {
  local version_json raw_version
  version_json=$($HYPRCTL -j version) \
    || die 'could not identify the active Hyprland compositor'
  raw_version=$(jq -er '.version // .tag // empty' <<<"$version_json") \
    || die 'active Hyprland did not report a version'
  ACTIVE_HYPRLAND_VERSION=$(extract_semver "$raw_version") \
    || die "active Hyprland version is not semantic: $raw_version"
  version_at_least "$ACTIVE_HYPRLAND_VERSION" "$HYPRLAND_MINIMUM_VERSION" \
    || die "active Hyprland $ACTIVE_HYPRLAND_VERSION is older than $HYPRLAND_MINIMUM_VERSION"
  ACTIVE_HYPRLAND_COMMIT=$(jq -er '.commit // "unknown"' <<<"$version_json")
  readonly ACTIVE_HYPRLAND_VERSION ACTIVE_HYPRLAND_COMMIT
}

probe_active_hyprland_globals() {
  local output=$1
  [[ -n ${WAYLAND_DISPLAY:-} && -n ${XDG_RUNTIME_DIR:-} ]] \
    || die 'active Wayland environment is unavailable'
  [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]] \
    || die 'active Hyprland instance is unavailable'
  "$WAYLAND_INFO" >"$output" 2>&1 \
    || die "could not inspect active Wayland globals; evidence=$output"
  grep -Fq 'wp_color_manager_v1' "$output" \
    || die "active Hyprland does not advertise wp_color_manager_v1; evidence=$output"
  if grep -Fq 'gamescope_control' "$output"; then
    die "active regular-Wayland gate unexpectedly exposes gamescope_control; evidence=$output"
  fi
}

hyprland_player_window() {
  local pid=$1 clients count address
  clients=$($HYPRCTL -j clients) \
    || die 'could not query Hyprland clients'
  count=$(jq -er --argjson pid "$pid" \
    '[.[] | select(.pid == $pid)] | length' <<<"$clients")
  [[ "$count" -eq 1 ]] \
    || die "expected one Ferrex-owned Hyprland toplevel for PID $pid, observed $count"
  address=$(jq -er --argjson pid "$pid" \
    'first(.[] | select(.pid == $pid) | .address)' <<<"$clients") \
    || die "could not identify the Ferrex Hyprland window for PID $pid"
  [[ "$address" =~ ^0x[0-9a-fA-F]+$ ]] \
    || die "Hyprland returned an invalid Ferrex window address: $address"
  printf '%s\n' "$address"
}

monitor_field() {
  local output=$1 expression=$2 monitors
  monitors=$($HYPRCTL -j monitors) \
    || die 'could not query Hyprland monitors'
  jq -er --arg output "$output" \
    "first(.[] | select(.name == \$output) | $expression)" <<<"$monitors" \
    || die "Hyprland output is unavailable or incomplete: $output"
}

wait_for_window_on_monitor() {
  local address=$1 monitor_id=$2 player_pid=$3 attempts=$4
  local attempt observed clients
  for ((attempt = 0; attempt < attempts; attempt++)); do
    clients=$($HYPRCTL -j clients 2>/dev/null || true)
    observed=$(jq -er --arg address "$address" \
      'first(.[] | select(.address == $address) | .monitor)' \
      <<<"$clients" 2>/dev/null || true)
    [[ "$observed" == "$monitor_id" ]] && return 0
    kill -0 "$player_pid" 2>/dev/null \
      || die 'Ferrex exited during output migration'
    sleep 0.05
  done
  return 1
}

move_window_to_output() {
  local address=$1 output=$2 player_pid=$3 attempts=$4
  local monitor_id response
  monitor_id=$(monitor_field "$output" '.id')
  [[ "$output" =~ ^[A-Za-z0-9_.:-]+$ ]] \
    || die "Hyprland output has an unsafe name for Lua dispatch: $output"
  response=$($HYPRCTL dispatch \
    "hl.dsp.window.move({ monitor = \"$output\", window = \"address:$address\", follow = false })") \
    || die "Hyprland rejected moving Ferrex to output $output"
  [[ "$response" == "ok" ]] \
    || die "Hyprland move dispatcher failed for $output: $response"
  wait_for_window_on_monitor "$address" "$monitor_id" "$player_pid" "$attempts" \
    || die "Ferrex did not reach Hyprland output $output"
}

run_hyprland_resize() {
  local log=$1 player_pid=$2 address=$3 attempts=$4
  local request width height response
  wait_for_pattern "$log" 'FERREX_SMOKE event=resize width=' \
    "$player_pid" "$attempts" 'Hyprland resize request'
  request=$(grep -F 'FERREX_SMOKE event=resize width=' "$log" | tail -n 1)
  [[ "$request" =~ event=resize[[:space:]]width=([0-9]+)[[:space:]]height=([0-9]+) ]] \
    || die "could not parse the requested Hyprland resize; log=$log"
  width=${BASH_REMATCH[1]}
  height=${BASH_REMATCH[2]}
  ((width >= 64 && width <= 16384 && height >= 64 && height <= 16384)) \
    || die "requested Hyprland resize is outside the safe acceptance range: ${width}x${height}"
  response=$($HYPRCTL dispatch \
    "hl.dsp.window.resize({ x = $width, y = $height, relative = false, window = \"address:$address\" })") \
    || die "Hyprland rejected resizing Ferrex to ${width}x${height}"
  [[ "$response" == "ok" ]] \
    || die "Hyprland resize dispatcher failed for ${width}x${height}: $response"
  printf 'FERREX_WAYLAND_RESIZE event=dispatch width=%s height=%s address=%s response=ok\n' \
    "$width" "$height" "$address" >>"$log"
}

hyprland_cleanup() {
  local player_pid=${1:-}
  if [[ -n "$player_pid" ]] && kill -0 "$player_pid" 2>/dev/null; then
    kill "$player_pid" 2>/dev/null || true
    wait "$player_pid" 2>/dev/null || true
  fi
}

wait_for_feedback_refresh() {
  local log=$1 old_changed=$2 old_ready=$3 player_pid=$4 attempts=$5 output=$6
  local attempt changed ready generation
  for ((attempt = 0; attempt < attempts; attempt++)); do
    changed=$(count_pattern 'Wayland preferred image description changed:' "$log")
    ready=$(count_pattern 'Wayland preferred image description ready:' "$log")
    if [[ "$changed" -gt "$old_changed" && "$ready" -gt "$old_ready" ]]; then
      generation=$(last_playback_generation "$log") \
        || die 'playback generation disappeared during migration'
      printf 'FERREX_WAYLAND_MIGRATION event=feedback output=%s changed_count=%s ready_count=%s playback_generation=%s\n' \
        "$output" "$changed" "$ready" "$generation" >>"$log"
      return 0
    fi
    kill -0 "$player_pid" 2>/dev/null \
      || die "Ferrex exited while waiting for preferred feedback on $output"
    sleep 0.05
  done
  return 1
}

run_hyprland_migration() {
  local log=$1 player_pid=$2 address=$3 attempts=$4
  local sdr_output hdr_output sdr_preset hdr_preset allowed_hdr
  local baseline_generation changed_count ready_count observed_generation
  sdr_output=${FERREX_WAYLAND_SDR_OUTPUT:?FERREX_WAYLAND_SDR_OUTPUT is required for migration}
  hdr_output=${FERREX_WAYLAND_HDR_OUTPUT:?FERREX_WAYLAND_HDR_OUTPUT is required for migration}
  [[ "$sdr_output" != "$hdr_output" ]] \
    || die 'migration SDR and HDR outputs must differ'
  sdr_preset=$(monitor_field "$sdr_output" '.colorManagementPreset')
  hdr_preset=$(monitor_field "$hdr_output" '.colorManagementPreset')
  [[ "$sdr_preset" == "${FERREX_WAYLAND_SDR_PRESET:-srgb}" ]] \
    || die "output $sdr_output is not the expected SDR preset: $sdr_preset"
  allowed_hdr=",${FERREX_WAYLAND_HDR_PRESETS:-hdr,hdredid},"
  [[ "$allowed_hdr" == *",$hdr_preset,"* ]] \
    || die "output $hdr_output is not an accepted HDR preset: $hdr_preset"

  move_window_to_output "$address" "$hdr_output" "$player_pid" "$attempts"
  sleep 0.25
  baseline_generation=$(last_playback_generation "$log") \
    || die 'could not capture baseline playback generation for migration'
  changed_count=$(count_pattern 'Wayland preferred image description changed:' "$log")
  ready_count=$(count_pattern 'Wayland preferred image description ready:' "$log")
  printf 'FERREX_WAYLAND_MIGRATION event=baseline output=%s preset=%s playback_generation=%s changed_count=%s ready_count=%s\n' \
    "$hdr_output" "$hdr_preset" "$baseline_generation" "$changed_count" \
    "$ready_count" >>"$log"

  move_window_to_output "$address" "$sdr_output" "$player_pid" "$attempts"
  wait_for_feedback_refresh "$log" "$changed_count" "$ready_count" \
    "$player_pid" "$attempts" "$sdr_output" \
    || die "preferred feedback did not refresh on SDR output $sdr_output"
  observed_generation=$(last_playback_generation "$log")
  [[ "$observed_generation" == "$baseline_generation" ]] \
    || die "playback generation changed on HDR-to-SDR migration: $baseline_generation -> $observed_generation"

  changed_count=$(count_pattern 'Wayland preferred image description changed:' "$log")
  ready_count=$(count_pattern 'Wayland preferred image description ready:' "$log")
  move_window_to_output "$address" "$hdr_output" "$player_pid" "$attempts"
  wait_for_feedback_refresh "$log" "$changed_count" "$ready_count" \
    "$player_pid" "$attempts" "$hdr_output" \
    || die "preferred feedback did not refresh on HDR output $hdr_output"
  observed_generation=$(last_playback_generation "$log")
  [[ "$observed_generation" == "$baseline_generation" ]] \
    || die "playback generation changed on SDR-to-HDR migration: $baseline_generation -> $observed_generation"
  printf 'FERREX_WAYLAND_MIGRATION event=complete sequence=hdr-sdr-hdr playback_generation=%s status=passed\n' \
    "$baseline_generation" >>"$log"
}

assert_hyprland_acceptance() {
  local log=$1 migration=$2 expected_opens ready_count changed_count profile_count
  expected_opens=$((REOPEN_COUNT + 1))
  grep -Fq 'Regular Wayland scRGB capability gate passed:' "$log" \
    || die "regular-Wayland scRGB capability gate did not pass; log=$log"
  profile_count=$(grep -F 'Ferrex selected Vulkan GPU host surface policy:' "$log" \
    | grep -Fc 'color_profile=WaylandScRgb, format=Rgba16Float, view_format=None' || true)
  [[ "$profile_count" -eq 1 ]] \
    || die "WaylandScRgb/Rgba16Float surface policy was not selected exactly once; log=$log"
  ready_count=$(count_pattern 'Wayland preferred image description ready:' "$log")
  changed_count=$(count_pattern 'Wayland preferred image description changed:' "$log")
  [[ "$ready_count" -ge 1 && "$changed_count" -ge 1 ]] \
    || die "preferred-description ready/change evidence incomplete: ready=$ready_count changed=$changed_count; log=$log"
  [[ $(count_pattern 'Wayland preferred image description failed:' "$log") -eq 0 ]] \
    || die "preferred image description failed; log=$log"
  [[ $(count_pattern 'Ferrex Vulkan presentation fallback:' "$log") -eq 0 ]] \
    || die "regular-Wayland HDR unexpectedly used a presentation fallback; log=$log"
  local hdr_snapshot_count
  hdr_snapshot_count=$(grep -F 'FERREX_SMOKE event=playback_ready' "$log" \
    | grep -Fc 'native_hdr=true fallback_count=0 last_fallback=None' || true)
  [[ "$hdr_snapshot_count" -eq "$expected_opens" ]] \
    || die "native-HDR no-fallback coverage incomplete: expected=$expected_opens observed=$hdr_snapshot_count; log=$log"
  [[ $(count_pattern 'FERREX_WAYLAND_RESIZE event=dispatch ' "$log") -eq 1 ]] \
    || die "Hyprland compositor-driven resize was not dispatched exactly once; log=$log"
  if [[ "$migration" == true ]]; then
    grep -Fq 'FERREX_WAYLAND_MIGRATION event=complete sequence=hdr-sdr-hdr' "$log" \
      || die "output migration did not complete; log=$log"
  fi
}

run_hyprland() {
  local migration=$1 log globals_log player_pid player_status address
  local attempts hold_seconds clients_log strict_resize resize_policy
  log=$(new_evidence_path)
  globals_log=${log}.globals
  clients_log=${log}.clients
  [[ ! -e "$globals_log" && ! -e "$clients_log" ]] \
    || die "refusing to overwrite companion evidence for $log"
  hyprland_identity
  probe_active_hyprland_globals "$globals_log"
  attempts=$(gate_attempt_count)
  hold_seconds=${FERREX_MPV_VULKAN_SMOKE_HOLD_SECS:-3}
  strict_resize=1
  resize_policy=strict
  if [[ "$migration" == true ]]; then
    hold_seconds=${FERREX_MPV_VULKAN_SMOKE_HOLD_SECS:-15}
    strict_resize=0
    resize_policy=fullscreen-fallback
  fi
  player_environment "$hold_seconds" "$strict_resize"

  printf 'FERREX_WAYLAND_DRIVER event=start mode=hyprland migration=%s compositor_version=%s compositor_commit=%s player=%s player_sha256=%s media=%s media_sha256=%s validation=%s\n' \
    "$migration" "$ACTIVE_HYPRLAND_VERSION" "$ACTIVE_HYPRLAND_COMMIT" \
    "$PLAYER" "$PLAYER_SHA256" "$MEDIA" "$MEDIA_SHA256" "$VALIDATION" \
    >"$log"
  "${PLAYER_ENV[@]}" "$PLAYER" >>"$log" 2>&1 &
  player_pid=$!
  trap 'hyprland_cleanup "$player_pid"' EXIT
  wait_for_pattern "$log" 'FERREX_SMOKE event=playback_ready generation=' \
    "$player_pid" "$attempts" 'Hyprland playback readiness'
  address=$(hyprland_player_window "$player_pid")
  $HYPRCTL -j clients >"$clients_log"
  printf 'FERREX_WAYLAND_WINDOW_AUDIT event=hyprland player_pid=%s address=%s toplevel_count=1 mpv_owned=false\n' \
    "$player_pid" "$address" >>"$log"
  audit_external_backend_processes "$player_pid" >>"$log"

  if [[ "$migration" == true ]]; then
    run_hyprland_migration "$log" "$player_pid" "$address" "$attempts"
  fi
  run_hyprland_resize "$log" "$player_pid" "$address" "$attempts"

  set +e
  wait "$player_pid"
  player_status=$?
  set -e
  player_pid=
  trap - EXIT
  assert_common_acceptance "$log" "$player_status" true 0 "$resize_policy"
  assert_hyprland_acceptance "$log" "$migration"
  grep -E 'FERREX_WAYLAND_(DRIVER|WINDOW_AUDIT|MIGRATION|RESIZE)|Regular Wayland scRGB|Wayland preferred image description|selected Vulkan GPU host|FERREX_SMOKE event=(open|playback_ready|seek_verified|resize_verified|resize_deferred|fullscreen_reconfiguration_verified|complete)' \
    "$log" || true
  printf 'mode=hyprland migration=%s compositor=Hyprland compositor_version=%s player_status=%s smoke_status=passed profile=WaylandScRgb preferred_ready=true preferred_changed=true rotating_swapchain=true single_ferrex_window=true backend_fallback=false log=%s globals=%s clients=%s\n' \
    "$migration" "$ACTIVE_HYPRLAND_VERSION" "$player_status" "$log" \
    "$globals_log" "$clients_log"
}

weston_cleanup() {
  local runtime_dir=$1 weston_pid=$2 player_pid=${3:-}
  if [[ -n "$player_pid" ]] && kill -0 "$player_pid" 2>/dev/null; then
    kill "$player_pid" 2>/dev/null || true
    wait "$player_pid" 2>/dev/null || true
  fi
  if [[ -n "$weston_pid" ]] && kill -0 "$weston_pid" 2>/dev/null; then
    kill "$weston_pid" 2>/dev/null || true
    wait "$weston_pid" 2>/dev/null || true
  fi
  if [[ -n "$runtime_dir" && "$runtime_dir" == /tmp/ferrex-weston-acceptance.* ]]; then
    if [[ ${FERREX_WAYLAND_KEEP_PROFILE:-0} == 1 ]]; then
      printf 'FERREX_WAYLAND_DRIVER event=profile_retained path=%s\n' "$runtime_dir"
    else
      rm -rf -- "$runtime_dir"
    fi
  fi
}

assert_weston_sdr_acceptance() {
  local log=$1 expected_opens fallback_count snapshot_count policy_count
  expected_opens=$((REOPEN_COUNT + 1))
  policy_count=$(grep -Ec \
    'color_profile=SdrFallback\(ColorManagementUnavailable\), format=(Bgra8Unorm|Rgba8Unorm), view_format=Some\((Bgra8UnormSrgb|Rgba8UnormSrgb)\)' \
    "$log" || true)
  [[ "$policy_count" -eq 1 ]] \
    || die "UNORM plus sRGB-view SDR surface policy was not selected exactly once; log=$log"
  grep -Fq 'color_profile=SdrFallback(ColorManagementUnavailable), format=Bgra8Unorm, view_format=Some(Bgra8UnormSrgb)' "$log" \
    || grep -Fq 'color_profile=SdrFallback(ColorManagementUnavailable), format=Rgba8Unorm, view_format=Some(Rgba8UnormSrgb)' "$log" \
    || die "SDR swapchain and view formats do not match; log=$log"
  fallback_count=$(grep -F \
    'Ferrex Vulkan presentation fallback: code=MissingCapability' "$log" \
    | grep -Fc 'color-management-v1 is not advertised' || true)
  [[ "$fallback_count" -eq "$expected_opens" ]] \
    || die "structured MissingCapability fallback coverage incomplete: expected=$expected_opens observed=$fallback_count; log=$log"
  snapshot_count=$(grep -F 'FERREX_SMOKE event=playback_ready' "$log" \
    | grep -Fc 'native_hdr=false fallback_count=1 last_fallback=Some(MissingCapability)' || true)
  [[ "$snapshot_count" -eq "$expected_opens" ]] \
    || die "structured same-target fallback snapshots incomplete: expected=$expected_opens observed=$snapshot_count; log=$log"
  [[ $(grep -Ec 'color_profile=(WaylandScRgb|GamescopeHdr)|format=Rgba16Float|Regular Wayland scRGB capability gate passed:|Wayland preferred image description' "$log" || true) -eq 0 ]] \
    || die "unsupported compositor emitted HDR/scRGB tagging evidence; log=$log"
}

run_weston_sdr() {
  local log globals_log weston_log scene_log runtime_dir socket socket_path
  local weston_pid='' player_pid='' player_status attempts scene_count
  log=$(new_evidence_path)
  globals_log=${log}.globals
  weston_log=${log}.weston
  scene_log=${log}.scene
  [[ ! -e "$globals_log" && ! -e "$weston_log" && ! -e "$scene_log" ]] \
    || die "refusing to overwrite companion evidence for $log"
  runtime_dir=$(mktemp -d /tmp/ferrex-weston-acceptance.XXXXXX)
  chmod 700 "$runtime_dir"
  # Allocate the profile before app constructors can open persistent storage.
  # A private runtime alone does not isolate config, tokens or the session bus.
  mkdir -p "$runtime_dir/profile"/{home,config,data,cache,state,tmp}
  socket="ferrex-wayland-$BASHPID"
  socket_path=$runtime_dir/$socket
  trap 'weston_cleanup "$runtime_dir" "$weston_pid" "$player_pid"' EXIT

  printf 'FERREX_WAYLAND_DRIVER event=start mode=weston-sdr weston_version=%s player=%s player_sha256=%s media=%s media_sha256=%s validation=%s\n' \
    "$WESTON_VERSION" "$PLAYER" "$PLAYER_SHA256" "$MEDIA" "$MEDIA_SHA256" \
    "$VALIDATION" >"$log"
  env -u WAYLAND_DISPLAY -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE \
    -u ENABLE_HDR_WSI -u ENABLE_GAMESCOPE_WSI -u VK_IMPLICIT_LAYER_PATH \
    -u VK_LAYER_PATH -u VK_INSTANCE_LAYERS -u VK_LAYER_SETTINGS_PATH \
    -u VK_LOADER_DEBUG \
    XDG_RUNTIME_DIR="$runtime_dir" \
    "$WESTON" --backend=headless --renderer=vulkan --shell=desktop \
      --width=1280 --height=720 --fake-seat --idle-time=0 --no-config \
      --debug --debug-scopes=scene-graph --socket="$socket" --log="$weston_log" &
  weston_pid=$!
  attempts=$(gate_attempt_count)
  wait_for_socket "$socket_path" "$weston_pid" "$attempts" "$weston_log"

  env XDG_RUNTIME_DIR="$runtime_dir" WAYLAND_DISPLAY="$socket" \
    "$WAYLAND_INFO" >"$globals_log" 2>&1 \
    || die "could not inspect nested Weston globals; evidence=$globals_log"
  if grep -Fq 'wp_color_manager_v1' "$globals_log"; then
    die "pinned Weston unexpectedly advertises wp_color_manager_v1; evidence=$globals_log"
  fi
  if grep -Fq 'gamescope_control' "$globals_log"; then
    die "nested Weston unexpectedly exposes gamescope_control; evidence=$globals_log"
  fi
  printf 'FERREX_WAYLAND_SDR_GATE event=globals weston_pid=%s color_management_v1=false gamescope_control=false\n' \
    "$weston_pid" >>"$log"

  player_environment "${FERREX_MPV_VULKAN_SMOKE_HOLD_SECS:-3}" 1
  env -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE -u DBUS_SESSION_BUS_ADDRESS \
    HOME="$runtime_dir/profile/home" \
    XDG_CONFIG_HOME="$runtime_dir/profile/config" \
    XDG_DATA_HOME="$runtime_dir/profile/data" \
    XDG_CACHE_HOME="$runtime_dir/profile/cache" \
    XDG_STATE_HOME="$runtime_dir/profile/state" \
    TMPDIR="$runtime_dir/profile/tmp" \
    FERREX_SERVER_URL="http://127.0.0.1:9" \
    XDG_RUNTIME_DIR="$runtime_dir" WAYLAND_DISPLAY="$socket" \
    "${PLAYER_ENV[@]}" "$PLAYER" >>"$log" 2>&1 &
  player_pid=$!
  wait_for_pattern "$log" 'Ferrex Vulkan composited presentation progress:' \
    "$player_pid" "$attempts" 'nested Weston first presentation'
  env XDG_RUNTIME_DIR="$runtime_dir" WAYLAND_DISPLAY="$socket" \
    "$WESTON_DEBUG" scene-graph >"$scene_log" 2>&1 \
    || die "could not capture nested Weston scene graph; evidence=$scene_log"
  scene_count=$(grep -Ec \
    "View [0-9]+ \(role xdg_toplevel, PID $player_pid, .*top-level" \
    "$scene_log" || true)
  [[ "$scene_count" -eq 1 ]] \
    || die "expected exactly one Ferrex-owned Weston toplevel for PID $player_pid, observed $scene_count; evidence=$scene_log"
  printf 'FERREX_WAYLAND_WINDOW_AUDIT event=weston player_pid=%s toplevel_count=1 mpv_owned=false scene=%s\n' \
    "$player_pid" "$scene_log" >>"$log"
  audit_external_backend_processes "$player_pid" >>"$log"

  set +e
  wait "$player_pid"
  player_status=$?
  set -e
  player_pid=
  assert_common_acceptance "$log" "$player_status" false 1 strict
  assert_weston_sdr_acceptance "$log"
  printf 'FERREX_WAYLAND_SDR_ASSERT same_target=true from=mpv_vulkan_composited to=mpv_vulkan_composited fallback_code=missing_capability tone_map=sdr_srgb hdr_tagging=false gstreamer_fallback=false mpv_owned_window=false\n' \
    >>"$log"
  weston_cleanup "$runtime_dir" "$weston_pid" "$player_pid"
  weston_pid=
  runtime_dir=
  trap - EXIT

  grep -E 'FERREX_WAYLAND_(DRIVER|SDR_GATE|WINDOW_AUDIT|SDR_ASSERT)|selected Vulkan GPU host|Vulkan presentation fallback|FERREX_SMOKE event=(open|playback_ready|seek_verified|resize_verified|complete)' \
    "$log" || true
  printf 'mode=weston-sdr weston_version=%s player_status=%s smoke_status=passed profile=SdrFallback_ColorManagementUnavailable swapchain=unorm_srgb_view structured_same_target_fallback=true hdr_tagging=false rotating_swapchain=true single_ferrex_window=true backend_fallback=false log=%s globals=%s weston_log=%s scene=%s\n' \
    "$WESTON_VERSION" "$player_status" "$log" "$globals_log" "$weston_log" \
    "$scene_log"
}

case ${1:-} in
  --help|-h)
    usage
    exit 0
    ;;
  --check)
    [[ "$#" -eq 1 ]] || die '--check takes no other arguments'
    check_static_contract
    exit 0
    ;;
  --print-contract)
    [[ "$#" -eq 1 ]] || die '--print-contract takes no other arguments'
    print_contract
    exit 0
    ;;
esac

VALIDATION=${FERREX_WAYLAND_VALIDATION:-1}
case ${1:-} in
  --validation)
    VALIDATION=1
    shift
    ;;
  --no-validation)
    VALIDATION=0
    shift
    ;;
esac
[[ "$VALIDATION" == 0 || "$VALIDATION" == 1 ]] \
  || die 'FERREX_WAYLAND_VALIDATION must be 0 or 1'
readonly VALIDATION

MODE=${1:-}
shift || true
case $MODE in
  --hyprland|--hyprland-migration|--weston-sdr) ;;
  *)
    usage
    exit 2
    ;;
esac
[[ "$#" -eq 2 ]] || die "$MODE requires exactly PLAYER and MEDIA"
validate_inputs "$1" "$2"
canonicalize_inputs "$1" "$2"
REOPEN_COUNT=${FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT:-3}
if [[ ! "$REOPEN_COUNT" =~ ^[0-9]+$ ]] \
  || ((REOPEN_COUNT < 3 || REOPEN_COUNT > 20)); then
  die 'FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT must be an integer from 3 to 20'
fi
readonly REOPEN_COUNT
check_static_contract >/dev/null
validation_environment

case $MODE in
  --hyprland) run_hyprland false ;;
  --hyprland-migration) run_hyprland true ;;
  --weston-sdr) run_weston_sdr ;;
esac
