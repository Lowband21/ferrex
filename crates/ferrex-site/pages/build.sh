#!/usr/bin/env bash
# Run from a Cloudflare Pages Git build or an ordinary Rust checkout.
set -euo pipefail
cd "$(dirname "$0")/../../.."

# Pages' Linux build image does not guarantee Cargo. In a disposable Pages
# build, use an isolated toolchain if Rust is missing from the image.
if ! command -v cargo >/dev/null; then
    if [[ ${CF_PAGES:-} != 1 || $(uname -sm) != "Linux x86_64" ]]; then
        echo "Install the Rust toolchain and retry." >&2
        exit 1
    fi

    temp="$(mktemp -d)"
    export CARGO_HOME="$temp/cargo" RUSTUP_HOME="$temp/rustup"
    url=https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init
    sha256=20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c
    curl --proto '=https' --tlsv1.2 --fail --silent --show-error --retry 3 "$url" -o "$temp/rustup-init"
    echo "$sha256  $temp/rustup-init" | sha256sum --check
    chmod 700 "$temp/rustup-init"
    "$temp/rustup-init" -y --no-modify-path --profile minimal --default-toolchain 1.95.0
    export PATH="$CARGO_HOME/bin:$PATH"
fi

export CARGO_PROFILE_DEV_DEBUG=0
python3 crates/ferrex-site/media.py
cargo run --locked --quiet -p ferrex-site
python3 crates/ferrex-site/pages/pack.py
python3 crates/ferrex-site/check.py --pages
