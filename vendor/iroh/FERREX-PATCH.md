# Iroh 1.5.0 source and local patch

This directory contains the published `iroh` 1.5.0 crate, without a dependency
upgrade. The registry archive SHA-256 is
`40ac5d8330439176254581b6db4bc6f1d947d7cc741fda4e04b96d758addf1db`.
Its upstream source is the `iroh` directory of
https://github.com/n0-computer/iroh/tree/ea3bbb6ab41fa23816d7f9e3220ab77d444435b2/iroh
(as recorded in `.cargo_vcs_info.json`). `Cargo.toml.orig` is upstream's manifest;
`Cargo.toml` is the registry-normalized manifest. Both remain unchanged.

The only Rust change adds `ServerConfigBuilder::set_migration(bool)` in
`src/endpoint/quic.rs`, delegating to the existing Noq server configuration.
Default behavior is unchanged. The Ferrex network lab uses `false` before
accepting incoming connections. Noq remains the unmodified 1.5.0 release.

This setting alone is not a direct-only transport. Application send streams also
need immutable direct-path affinity, no early application data or DATAGRAMs,
and an explicit reconnect when the pinned path is unavailable. Ferrex's product
relay mode remains disabled while this capability is evaluated in the lab.

The archive includes `LICENSE-BSD3`. The dual MIT/Apache-2.0 licence files,
omitted from the registry archive, are copied from the same upstream commit's
repository root:

- `LICENSE-MIT`: SHA-256 `f169adb8124d3b005416d8485d00777c9a7bdd9099982c52a4493f9732e6d050`.
- `LICENSE-APACHE`: SHA-256 `903131e2786f073a942fbf8fae122d9e576e4dad758c6da7f9f2ba58fd8611ab`.

On any Iroh/Noq update, re-audit path creation, migration, affinity scheduling and
socket transport dispatch, then rerun the opt-in `assisted_direct` acceptance
lab. Do not remove this patch until an equivalent upstream API is adopted and
that acceptance still passes.
