#!/usr/bin/env bash
# Swift bindings use the same source schemas as Rust and Kotlin.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
SCHEMA_DIR="$SCRIPT_DIR/../schemas"
OUT_DIR="${1:-$REPO_ROOT/mobile/ios/Sources/FerrexFoundation/ClientContracts/Generated}"
command -v flatc >/dev/null || { echo 'flatc is required' >&2; exit 1; }
EXPECTED_VERSION='flatc version 25.12.19'
[[ "$(flatc --version)" == "$EXPECTED_VERSION" ]] || {
  echo "Expected $EXPECTED_VERSION; use the matching Swift runtime" >&2
  exit 1
}
if [[ "${1:-}" == --check ]]; then
  scratch="$(mktemp -d)"
  trap 'rm -rf "$scratch"' EXIT
  bash "$0" "$scratch"
  diff -ru "$REPO_ROOT/mobile/ios/Sources/FerrexFoundation/ClientContracts/Generated" "$scratch"
  exit
fi
mkdir -p "$OUT_DIR"
flatc --swift -o "$OUT_DIR" -I "$SCHEMA_DIR" \
  "$SCHEMA_DIR/ids.fbs" "$SCHEMA_DIR/common.fbs" \
  "$SCHEMA_DIR/files.fbs" "$SCHEMA_DIR/details.fbs" \
  "$SCHEMA_DIR/media.fbs" "$SCHEMA_DIR/library.fbs" \
  "$SCHEMA_DIR/auth.fbs" "$SCHEMA_DIR/image.fbs"
printf 'Generated Swift bindings with %s\n' "$(flatc --version)"
