#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
command -v rg >/dev/null || { echo "ripgrep is required" >&2; exit 1; }

fail_on_match() {
  local pattern="$1"
  local message="$2"
  shift 2

  local matches
  matches="$(rg -n --glob '*.rs' "$pattern" "$@" || true)"
  if [[ -n "$matches" ]]; then
    printf '%s\n' "$matches"
    printf '%s\n' "$message" >&2
    exit 1
  fi
}

# Vulkan render-context ownership is isolated in the feature-gated wrapper
# module. Native-VO control/presenter code must not acquire frame or swapchain
# responsibilities just because the composited backend exists alongside it.
render_api_matches="$(
  rg -n --glob '*.rs' '\bmpv_render_(context|param|update|report|frame|api)\b|\bMPV_RENDER_' \
    crates/ferrex-player-mpv/src \
    crates/ferrex-player-playback/src/mpv_adapter.rs \
    crates/ferrex-player-playback/src/mpv_adapter \
    crates/ferrex-player-playback/src/companion_receiver/control_probe.rs \
    crates/ferrex-player-playback/src/companion_receiver/pause_probe.rs \
    | rg -v ':[[:space:]]*//' \
    | rg -v '^crates/ferrex-player-mpv/src/render(_owner)?\.rs:' \
    || true
)"
if [[ -n "$render_api_matches" ]]; then
  printf '%s\n' "$render_api_matches"
  printf '%s\n' 'libmpv render-context symbols escaped the dedicated Vulkan render subsystem' >&2
  exit 1
fi

# libmpv control and native presenters must not gain a decoded-frame upload path
# through wgpu. Iced-facing layout/host acquisition lives at the separate slot
# boundary and therefore is intentionally not searched here.
fail_on_match \
  '\b(wgpu|iced_wgpu)::|\buse[[:space:]]+(wgpu|iced_wgpu)\b' \
  'native mpv control/presenter code imports wgpu; decoded frames must stay in the native VO' \
  crates/ferrex-player-mpv/src \
  crates/ferrex-player-playback/src/mpv_adapter.rs \
  crates/ferrex-player-playback/src/mpv_adapter \
  crates/ferrex-player-playback/src/companion_receiver/control_probe.rs \
  crates/ferrex-player-playback/src/companion_receiver/pause_probe.rs \
  crates/ferrex-player-playback/src/presenter.rs \
  crates/ferrex-player-playback/src/windows_presenter.rs \
  crates/ferrex-player-playback/src/native_presentation.rs

# Check the locked graph, including inactive target and feature dependencies.
# A Linux-only check must also catch a Windows-only runtime reintroduction.
if rg -n '^name = "(gstreamer|subwave|appsink)[^"]*"' Cargo.lock; then
  printf '%s\n' 'Unexpected desktop video runtime in Cargo.lock' >&2
  exit 1
fi
fail_on_match \
  '(?i)\b(ExternalMpv|PlayMediaWithIdInMpv|FERREX_MPV_PATH|external_mpv|subwave\w*|gstreamer\w*|appsink)\b|Command::new\(\s*"([^"]*[/\\])?mpv(\.exe)?"' \
  'desktop playback must stay inside the embedded mpv session' \
  crates/ferrex-player/src crates/ferrex-player-*/src

# Keep the session test path independent of GPU, windowing and native linkage.
headless_graph="$(cargo tree --locked -p ferrex-player-playback --no-default-features \
  --edges normal,build,dev --prefix none)"
if grep -E '^(iced|iced_wgpu|wgpu|winit|libmpv2-sys) v' <<<"$headless_graph"; then
  printf '%s\n' 'Playback tests without the UI feature pulled in a renderer or native library' >&2
  exit 1
fi

# Raw libmpv ownership stays in its isolated wrapper.
fail_on_match \
  '\blibmpv2_sys\b' \
  'raw libmpv bindings escaped the ferrex-player-mpv wrapper' \
  crates/ferrex-player-playback \
  crates/ferrex-player-ui \
  crates/ferrex-player-app

raw_mpv_manifest_matches="$(
  rg -n --glob 'Cargo.toml' '\blibmpv2[-_]sys\b' Cargo.toml crates \
    | rg -v '^crates/ferrex-player-mpv/Cargo\.toml:' \
    || true
)"
if [[ -n "$raw_mpv_manifest_matches" ]]; then
  printf '%s\n' "$raw_mpv_manifest_matches"
  printf '%s\n' 'a crate outside ferrex-player-mpv depends directly on raw libmpv bindings' >&2
  exit 1
fi

# Typed wrapper access is limited to the playback adapter (including its native
# companion reply-correlation probes), the generation-scoped compositor bridge,
# and the app's Vulkan GPU-host implementation. The two receiver probe modules
# classify typed native replies; they do not own libmpv or rendering. The
# host-availability test device also lives inside the compositor bridge, keeping
# the rest of video policy independent of the wrapper crate. The app's GPU-host
# startup test (included only into quit.rs's test module) drives the same seam.
mpv_wrapper_matches="$(
  rg -n --glob '*.rs' '\bferrex_player_mpv\b' \
    crates/ferrex-player-playback \
    crates/ferrex-player-ui \
    crates/ferrex-player-app \
    | rg -v '^crates/ferrex-player-playback/src/mpv_adapter\.rs:' \
    | rg -v '^crates/ferrex-player-playback/src/mpv_adapter/[^:]+\.rs:' \
    | rg -v '^crates/ferrex-player-playback/src/companion_receiver/(control_probe|pause_probe)\.rs:' \
    | rg -v '^crates/ferrex-player-playback/src/vulkan_compositor\.rs:' \
    | rg -v '^crates/ferrex-player-app/src/app/gpu_host\.rs:' \
    | rg -v '^crates/ferrex-player-app/src/app/quit/native_startup_tests\.rs:' \
    || true
)"
if [[ -n "$mpv_wrapper_matches" ]]; then
  printf '%s\n' "$mpv_wrapper_matches"
  printf '%s\n' 'typed libmpv wrapper access escaped the composited playback/GPU-host boundary' >&2
  exit 1
fi

mpv_wrapper_manifest_matches="$(
  rg -n --glob 'Cargo.toml' '\bferrex-player-mpv\b' Cargo.toml crates \
    | rg -v '^Cargo\.toml:' \
    | rg -v '^crates/ferrex-player-mpv/Cargo\.toml:' \
    | rg -v '^crates/ferrex-player-playback/Cargo\.toml:' \
    | rg -v '^crates/ferrex-player-app/Cargo\.toml:' \
    || true
)"
if [[ -n "$mpv_wrapper_manifest_matches" ]]; then
  printf '%s\n' "$mpv_wrapper_manifest_matches"
  printf '%s\n' 'a crate outside the composited playback/GPU-host seam depends on ferrex-player-mpv' >&2
  exit 1
fi

mpv_dependency_package_aliases="$(
  rg -n --glob 'Cargo.toml' \
    'package[[:space:]]*=[[:space:]]*"(ferrex-player-mpv|libmpv2-sys)"' \
    Cargo.toml crates \
    || true
)"
if [[ -n "$mpv_dependency_package_aliases" ]]; then
  printf '%s\n' "$mpv_dependency_package_aliases"
  printf '%s\n' 'libmpv dependencies must use their canonical Cargo package keys' >&2
  exit 1
fi

mpv_dependency_metadata="$(cargo metadata --locked --no-deps --format-version=1)"
renamed_mpv_dependencies="$(
  printf '%s\n' "$mpv_dependency_metadata" \
    | sed 's/{"name":/\n{"name":/g' \
    | rg '^\{"name":"(ferrex-player-mpv|libmpv2-sys)","source":' \
    | rg -v '"rename":null' \
    || true
)"
if [[ -n "$renamed_mpv_dependencies" ]]; then
  printf '%s\n' "$renamed_mpv_dependencies"
  printf '%s\n' 'Cargo metadata reports a renamed libmpv dependency' >&2
  exit 1
fi

# Player state is event/timer driven. A decoded-frame callback must not return
# as a progress/event polling mechanism during legacy cleanup.
fail_on_match \
  '\bon_new_frame\b|\bNewFrame\b' \
  'player code contains a frame-driven state/progress callback' \
  crates/ferrex-player-playback/src \
  crates/ferrex-player-ui/src \
  crates/ferrex-player-app/src

printf '%s\n' 'native mpv architecture boundary check passed'
