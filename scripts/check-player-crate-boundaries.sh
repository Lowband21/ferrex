#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

non_ui_crates=(
  ferrex-player-foundation
  ferrex-player-api
  ferrex-player-auth
  ferrex-player-repository
  ferrex-player-library
  ferrex-player-media
  ferrex-player-metadata
  ferrex-player-search
  ferrex-player-user-admin
)

runtime_dependency_pattern='^[[:space:]]*(iced|iced_[[:alnum:]_-]*|iced_aw|lucide-icons|ferrex-player-mpv|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*)[[:space:]]*='
runtime_source_pattern='\b(iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)::|\buse[[:space:]]+(iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)\b|\bextern[[:space:]]+crate[[:space:]]+(iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)\b'
app_layer_dependency_pattern='^[[:space:]]*(ferrex-player|ferrex-player-app|ferrex-player-ui)[[:space:]]*='
app_layer_source_pattern='\b(ferrex_player|ferrex_player_app|ferrex_player_ui)::|\buse[[:space:]]+(ferrex_player|ferrex_player_app|ferrex_player_ui)\b|\bextern[[:space:]]+crate[[:space:]]+(ferrex_player|ferrex_player_app|ferrex_player_ui)\b'
foundation_dependency_pattern='^[[:space:]]*(ferrex-player|ferrex-player-app|ferrex-player-ui|ferrex-core|ferrex-model|ferrex-contracts|iced|iced_[[:alnum:]_-]*|iced_aw|lucide-icons|ferrex-player-mpv|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*)[[:space:]]*='
foundation_source_pattern='\b(ferrex_player|ferrex_player_app|ferrex_player_ui|ferrex_core|ferrex_model|ferrex_contracts|iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)::|\buse[[:space:]]+(ferrex_player|ferrex_player_app|ferrex_player_ui|ferrex_core|ferrex_model|ferrex_contracts|iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)\b|\bextern[[:space:]]+crate[[:space:]]+(ferrex_player|ferrex_player_app|ferrex_player_ui|ferrex_core|ferrex_model|ferrex_contracts|iced|iced_[[:alnum:]_]*|iced_aw|ferrex_player_mpv|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)\b'
tree_runtime_pattern='^[[:space:]]*(iced|iced_[[:alnum:]_-]*|iced_aw|lucide-icons|ferrex-player-mpv|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*)[[:space:]]+v'

check_manifest() {
  local manifest="$1"
  local pattern="$2"
  local message="$3"

  if grep -nE "$pattern" "$manifest"; then
    echo "$message" >&2
    exit 1
  fi
}

check_sources() {
  local src_dir="$1"
  local pattern="$2"
  local message="$3"

  if grep -R -nE "$pattern" "$src_dir"; then
    echo "$message" >&2
    exit 1
  fi
}

check_manifest_with_allowlist() {
  local manifest="$1"
  local pattern="$2"
  local allow_pattern="$3"
  local message="$4"
  local matches

  matches="$(grep -nE "$pattern" "$manifest" | grep -vE "$allow_pattern" || true)"
  if [[ -n "$matches" ]]; then
    printf '%s\n' "$matches"
    echo "$message" >&2
    exit 1
  fi
}

check_sources_with_allowlist() {
  local src_dir="$1"
  local pattern="$2"
  local allow_pattern="$3"
  local message="$4"
  local matches

  matches="$(grep -R -nE "$pattern" "$src_dir" | grep -vE "$allow_pattern" || true)"
  if [[ -n "$matches" ]]; then
    printf '%s\n' "$matches"
    echo "$message" >&2
    exit 1
  fi
}

for crate in "${non_ui_crates[@]}"; do
  manifest="$repo_root/crates/$crate/Cargo.toml"
  src_dir="$repo_root/crates/$crate/src"

  check_manifest \
    "$manifest" \
    "$runtime_dependency_pattern" \
    "$crate has a UI/video runtime dependency; keep UI and playback dependencies in the desktop layers"
  check_manifest \
    "$manifest" \
    "$app_layer_dependency_pattern" \
    "$crate depends on the player facade/app/UI layer; lower crates must not depend upward"
  check_sources \
    "$src_dir" \
    "$runtime_source_pattern" \
    "$crate imports a UI/video runtime crate; keep UI and playback code in the desktop layers"
  check_sources \
    "$src_dir" \
    "$app_layer_source_pattern" \
    "$crate imports the player facade/app/UI layer; lower crates must not depend upward"
done

settings_manifest="$repo_root/crates/ferrex-player-settings/Cargo.toml"
settings_src_dir="$repo_root/crates/ferrex-player-settings/src"
settings_iced_core_manifest_allow='^[[:digit:]]+:[[:space:]]*iced_core[[:space:]]*='
settings_iced_core_source_allow='^[^:]+:[[:digit:]]+:[[:space:]]*((pub[[:space:]]+)?use[[:space:]]+iced_core\b|extern[[:space:]]+crate[[:space:]]+iced_core\b)|^[^:]+:[[:digit:]]+:.*\biced_core::'

check_manifest_with_allowlist \
  "$settings_manifest" \
  "$runtime_dependency_pattern" \
  "$settings_iced_core_manifest_allow" \
  "ferrex-player-settings has a UI/video runtime dependency beyond the allowed iced_core color DTO boundary"
check_manifest \
  "$settings_manifest" \
  "$app_layer_dependency_pattern" \
  "ferrex-player-settings depends on the player facade/app/UI layer; lower crates must not depend upward"
check_sources_with_allowlist \
  "$settings_src_dir" \
  "$runtime_source_pattern" \
  "$settings_iced_core_source_allow" \
  "ferrex-player-settings imports a UI/video runtime crate beyond the allowed iced_core color DTO boundary"
check_sources \
  "$settings_src_dir" \
  "$app_layer_source_pattern" \
  "ferrex-player-settings imports the player facade/app/UI layer; lower crates must not depend upward"

check_manifest \
  "$repo_root/crates/ferrex-player-foundation/Cargo.toml" \
  "$foundation_dependency_pattern" \
  "ferrex-player-foundation has a banned direct dependency"
check_sources \
  "$repo_root/crates/ferrex-player-foundation/src" \
  "$foundation_source_pattern" \
  "ferrex-player-foundation imports a banned crate/layer"

for crate in "${non_ui_crates[@]}"; do
  tree="$(cd "$repo_root" && cargo tree -p "$crate" --edges normal --prefix none)"
  if printf '%s\n' "$tree" | grep -E "$tree_runtime_pattern"; then
    echo "$crate pulls in a UI or video runtime transitively through normal dependencies" >&2
    exit 1
  fi
done

settings_tree="$(cd "$repo_root" && cargo tree -p ferrex-player-settings --edges normal --prefix none)"
if printf '%s\n' "$settings_tree" \
  | grep -E "$tree_runtime_pattern" \
  | grep -vE '^[[:space:]]*iced_core[[:space:]]+v'; then
  echo "ferrex-player-settings pulls in a UI or video runtime transitively beyond the allowed iced_core color DTO boundary" >&2
  exit 1
fi

# The kit draws. It may use Iced and its icons, and no crate of this repository
# except the shared design contracts, so that it builds quickly and every
# surface can use it without pulling in the app.
kit_manifest="$repo_root/crates/ferrex-player-kit/Cargo.toml"
kit_src_dir="$repo_root/crates/ferrex-player-kit/src"
kit_dependency_pattern='^[[:space:]]*(ferrex-[[:alnum:]_-]*|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*)[[:space:]]*='
kit_dependency_allow='^[[:digit:]]+:[[:space:]]*ferrex-design[[:space:]]*='
kit_source_pattern='\b(ferrex_[[:alnum:]_]*|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)::|\b(use|extern[[:space:]]+crate)[[:space:]]+(ferrex_[[:alnum:]_]*|libmpv2_sys|gstreamer[[:alnum:]_]*|subwave[[:alnum:]_]*)\b'
kit_source_allow='\bferrex_design\b|^[^:]+:[[:digit:]]+:[[:space:]]*//[/!].*\bferrex_player_kit\b'

check_manifest_with_allowlist \
  "$kit_manifest" \
  "$kit_dependency_pattern" \
  "$kit_dependency_allow" \
  "ferrex-player-kit depends on another crate of this repository; it may only use Iced, its icons and ferrex-design"
check_sources_with_allowlist \
  "$kit_src_dir" \
  "$kit_source_pattern" \
  "$kit_source_allow" \
  "ferrex-player-kit imports another crate of this repository; it may only use Iced, its icons and ferrex-design"

kit_tree="$(cd "$repo_root" && cargo tree -p ferrex-player-kit --edges normal --prefix none)"
if printf '%s\n' "$kit_tree" \
  | grep -E '^[[:space:]]*(ferrex-[[:alnum:]_-]*|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*)[[:space:]]+v' \
  | grep -vE '^[[:space:]]*ferrex-(player-kit|design)[[:space:]]+v'; then
  echo "ferrex-player-kit pulls in another crate of this repository or a video runtime transitively" >&2
  exit 1
fi

# Access receipts are current by their grant on the suspend-inclusive clock (D6). The snapshot's
# wall-clock checks are the server's; a receipt still reaches them through Deref, so player code
# must not call them. Only test servers (src/testing) model a wall-clock server.
receipt_clock_pattern='\.is_current_at\(|\bverifies_snapshot\('
for src_dir in "$repo_root"/crates/ferrex-player*/src; do
  check_sources_with_allowlist \
    "$src_dir" \
    "$receipt_clock_pattern" \
    '^[^:]*/src/testing(/|\.rs:)' \
    "player code checks access on the wall clock; use AccessReceipt::is_current (D6)"
done

# Shared presentation crates: dependency allowlist, purity gate, Android target.
"$repo_root/scripts/check-presentation-purity.sh"

echo "player crate dependency boundary check passed"
