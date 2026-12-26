#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
source scripts/release/lib.sh

expect_rejected() {
  if (verify_release_tag "$1") >/dev/null 2>&1; then
    die "accepted invalid release tag $1"
  fi
}

# Exercise the real checkout, then test both Cargo version declarations independently.
verify_release_tag "v$(workspace_version)"
verify_release_tag "ferrexctl-v$(ferrexctl_version)"

fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT
cd "$fixture"
mkdir -p crates/ferrexctl/src
touch crates/ferrexctl/src/lib.rs
cat >Cargo.toml <<'TOML'
[workspace]
members = ["crates/ferrexctl"]
resolver = "3"

[workspace.package]
version = "1.2.3-alpha.1"
TOML
cat >crates/ferrexctl/Cargo.toml <<'TOML'
[package]
name = "ferrexctl"
edition = "2024"
version.workspace = true
TOML

cargo generate-lockfile --offline
verify_release_tag v1.2.3-alpha.1
verify_release_tag ferrexctl-v1.2.3-alpha.1
expect_rejected ferrexctl-v1.2.3
expect_rejected v1.2.4
expect_rejected main

[[ $(release_image_ref ExampleOwner v1.2.3-alpha.1) == ghcr.io/exampleowner/ferrex-server:1.2.3-alpha.1 ]]
[[ $(release_image_ref ExampleOwner ferrexctl-v1.2.3-alpha.1) == ghcr.io/exampleowner/ferrexctl:1.2.3-alpha.1 ]]

cat >crates/ferrexctl/Cargo.toml <<'TOML'
[package]
name = "ferrexctl"
edition = "2024"
version = "2.0.0"
TOML
cargo generate-lockfile --offline
verify_release_tag ferrexctl-v2.0.0
expect_rejected ferrexctl-v1.2.3-alpha.1
expect_rejected v2.0.0
