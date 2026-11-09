#!/usr/bin/env bash
# I1 purity guard for the shared presentation crates
# (docs/developer/shared-presentation/user-plan.md, section 2.1).
#
# 1. Direct dependency allowlist for ferrex-presentation and its FFI wrapper.
# 2. No banned runtime crate anywhere in their normal dependency trees.
# 3. Source gate for clocks, threads, randomness, globals, I/O and UI runtimes.
# 4. The FFI crate type-checks for aarch64-linux-android.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

fail() {
  echo "presentation purity: $*" >&2
  exit 1
}

# ferrex-model is admitted only because it no longer depends on tmdb-api;
# rule 2 below keeps that true.
core_allow='^(serde|thiserror|uuid|ferrex-player-foundation|ferrex-model|uniffi)$'
ffi_allow='^(ferrex-presentation|serde|thiserror|uuid|ferrex-player-foundation|ferrex-model|uniffi)$'

metadata="$(cargo metadata --format-version 1 --no-deps --locked)"

check_direct() {
  local crate="$1" allow="$2" deps
  deps="$(printf '%s' "$metadata" | jq -r --arg crate "$crate" '
    .packages[] | select(.name == $crate) | .dependencies[]
    | select(.kind == null or .kind == "build") | .name')"
  if ! printf '%s' "$metadata" | jq -e --arg crate "$crate" \
    'any(.packages[]; .name == $crate)' >/dev/null; then
    fail "$crate is not a workspace member"
  fi
  local bad
  bad="$(printf '%s\n' "$deps" | sed '/^$/d' | grep -vE "$allow" || true)"
  if [[ -n "$bad" ]]; then
    printf '%s\n' "$bad" >&2
    fail "$crate has a dependency outside the I1 allowlist"
  fi
}

check_direct ferrex-presentation "$core_allow"
check_direct ferrex-presentation-ffi "$ffi_allow"

banned_tree='^(tokio|tokio-[[:alnum:]_-]+|reqwest|hyper|hyper-[[:alnum:]_-]+|mio|async-std|rustls|tmdb-api|sqlx|iced|iced_[[:alnum:]_-]+|subwave[[:alnum:]_-]*|chrono|rand|ferrex-core) v'
for crate in ferrex-presentation ferrex-presentation-ffi; do
  tree="$(cargo tree --locked -p "$crate" --all-features --edges normal,build --prefix none)"
  if printf '%s\n' "$tree" | grep -E "$banned_tree"; then
    fail "$crate pulls a banned runtime crate into its dependency tree"
  fi
done

# Clock, thread, randomness, global, I/O and UI-runtime use in library sources.
# Tests and fixture writers live under tests/ and are not part of the shipped library.
banned_source='\bInstant\b|SystemTime::now|\bstd::thread\b|\bthread::spawn\b|\btokio\b|\breqwest\b|\biced(_[[:alnum:]_]+)?\b|new_v4|new_v7|now_v7|\bgetrandom\b|\brand::|\bstd::(fs|net|process|env)\b|\bstatic[[:space:]]+mut\b|thread_local!|\bOnceLock\b|\bLazyLock\b|\bprintln!|\beprintln!|\blog::'
for src in crates/ferrex-presentation/src crates/ferrex-presentation-ffi/src; do
  [[ -d "$src" ]] || fail "$src is missing"
  if grep -R -nE "$banned_source" "$src"; then
    fail "$src uses a clock, thread, randomness, global, I/O or UI runtime (I1)"
  fi
done

cargo check --locked --target aarch64-linux-android -p ferrex-presentation-ffi --all-features

echo "presentation purity check passed"
