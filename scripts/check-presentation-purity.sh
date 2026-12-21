#!/usr/bin/env bash
# I1 purity guard for the shared presentation crates.
#
# 1. Direct dependency allowlist for ferrex-presentation and its FFI wrapper.
# 2. No banned runtime crate anywhere in their normal dependency trees.
# 3. The libraries compile only src/: no build script, no lib path elsewhere.
# 4. Source gate for clocks, threads, randomness, globals, I/O and UI runtimes.
# 5. The FFI crate type-checks for aarch64-linux-android.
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
# The FFI layer shares wire types with remote-core. Check that crate's direct
# dependencies too, and keep its entire tree subject to the runtime ban below.
ffi_allow='^(ferrex-remote-core|ferrex-presentation|serde|thiserror|uuid|ferrex-player-foundation|ferrex-model|uniffi)$'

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
check_direct ferrex-remote-core '^(serde|serde_json|uuid|uniffi)$'

banned_tree='^(tokio|tokio-[[:alnum:]_-]+|reqwest|hyper|hyper-[[:alnum:]_-]+|mio|async-std|rustls|tmdb-api|sqlx|iced|iced_[[:alnum:]_-]+|ferrex-player-mpv|libmpv2-sys|gstreamer[[:alnum:]_-]*|subwave[[:alnum:]_-]*|chrono|rand|ferrex-core) v'
for crate in ferrex-presentation ferrex-presentation-ffi; do
  tree="$(cargo tree --locked -p "$crate" --all-features --edges normal,build --prefix none)"
  if printf '%s\n' "$tree" | grep -E "$banned_tree"; then
    fail "$crate pulls a banned runtime crate into its dependency tree"
  fi
done

# Everything the shipped libraries compile lives under src/: the lib target is
# src/lib.rs and no build script generates code. Tests and fixture writers stay
# under tests/; rule 4 bans #[path] and include! so src/ cannot pull them in.
check_layout() {
  local crate="$1" package dir lib
  package="$(printf '%s' "$metadata" | jq -c --arg crate "$crate" '.packages[] | select(.name == $crate)')"
  dir="$(printf '%s' "$package" | jq -r '.manifest_path | rtrimstr("/Cargo.toml")')"
  if printf '%s' "$package" | jq -e 'any(.targets[]; any(.kind[]; . == "custom-build"))' >/dev/null; then
    fail "$crate has a build script"
  fi
  lib="$(printf '%s' "$package" | jq -r '.targets[] | select(any(.kind[]; test("lib$"))) | .src_path')"
  [[ "$lib" == "$dir/src/lib.rs" ]] || fail "$crate library root is $lib, not src/lib.rs"
}

check_layout ferrex-presentation
check_layout ferrex-presentation-ffi

# Source gate over src/. Words are banned outright, comments included, so an
# import alias or grouped `use` cannot hide one. Each pattern is matched per
# line, then over whole files, which catches a token split across lines
# (`path\n=`, `now\n(`). Under it: core::sync::atomic needs a static to be
# global, and core::arch, raw pointers, extern blocks and static mut need
# unsafe or a pointer, so those words close what remains without std.
gate=(
  'a clock' '\bInstant\b|\bSystemTime\b|\bUNIX_EPOCH\b|\b[Tt]imestamp\b|\bnow[[:space:]]*\(|\b(new|now)_v[0-9]+\b'
  'randomness' '\bRandomState\b|\bHashMap\b|\bHashSet\b|\bgetrandom\b|\brand\b'
  'a thread' '\bthread::|\bthread_local\b|\bspawn\b|\bsleep\b'
  'global state' "(^|[^'[:alnum:]_])static\\b|\\bAtomic[[:alnum:]_]*|\\batomic\\b|\\bOnceLock\\b|\\bLazyLock\\b|\\bOnceCell\\b|\\bLazyCell\\b"
  'unsafe code or an address' '\bunsafe\b|\bextern\b|\basm\b|\barch\b|\bas_ptr\b|\bptr_eq\b|\baddr_of(_mut)?\b|\bptr::|\*const\b|\*mut\b|\bexpose_provenance\b'
  'I/O or logging' '\b(print|println|eprint|eprintln|dbg)\b|\b(fs|io|net|process|env)::|\blog\b|\btracing\b|\btrace\b|\bdeps\b|__private'
  'a file outside src/' '\bpath[[:space:]]*=|\binclude(_str|_bytes)?\b'
  'a UI or network runtime' '\btokio\b|\breqwest\b|\biced(_[[:alnum:]_]+)?\b'
)
violations=0
violation() {
  echo "presentation purity: $*" >&2
  violations=$((violations + 1))
}
scan() {
  local src="$1" what="$2" pattern="$3" mode code
  for mode in -n -lz; do
    code=0
    grep -R "$mode" -E "$pattern" "$src" || code=$?
    case "$code" in
      0) violation "$src uses $what (I1)"; return ;;
      1) ;;
      *) fail "the $what pattern did not run (grep exit $code)" ;;
    esac
  done
}
for src in crates/ferrex-presentation/src crates/ferrex-presentation-ffi/src; do
  [[ -d "$src" ]] || fail "$src is missing"
  for ((i = 0; i < ${#gate[@]}; i += 2)); do
    scan "$src" "${gate[i]}" "${gate[i + 1]}"
  done
done
# The core crate names no std item at all. The FFI wrapper's one std item is the
# handle lock (user plan, section 2.1).
scan crates/ferrex-presentation/src std '\bstd\b'
if grep -R -nwE 'std' crates/ferrex-presentation-ffi/src | grep -vE '^[^:]+:[0-9]+:use std::sync::Mutex;$'; then
  violation "crates/ferrex-presentation-ffi/src uses std beyond use std::sync::Mutex (I1)"
fi
((violations == 0)) || fail "$violations source gate violation(s)"

cargo check --locked --target aarch64-linux-android -p ferrex-presentation-ffi --all-features

echo "presentation purity check passed"
