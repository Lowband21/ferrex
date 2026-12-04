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
# flatc's enum accessor substitutes its default for an unknown raw value.
# Preserve the wire value so credential adapters can reject a future scope
# instead of silently promoting it to Full. Keep the generated field offset.
python3 - "$OUT_DIR/auth_generated.swift" <<'PY'
from pathlib import Path
import sys
p = Path(sys.argv[1])
s = p.read_text()
needle = '  public var scope: ferrex_auth_SessionScope {'
assert s.count(needle) == 2, 'review auth scope generation after schema/compiler change'
raw = '  public var scopeRawValue: Int8 { let o = _accessor.offset(VTOFFSET.scope.v); return o == 0 ? 0 : _accessor.readBuffer(of: Int8.self, at: o) }\n'
p.write_text(s.replace(needle, raw + needle))
PY
printf 'Generated Swift bindings with %s\n' "$(flatc --version)"
