# ferrex-model

Shared Rust types for media IDs, libraries, metadata, watch state, scan progress and playback plans. Start with the [crate exports](src/lib.rs) or see [ferrex-contracts](../ferrex-contracts/README.md) for traits over these values.

For another crate in the Ferrex workspace, enable only the [features](Cargo.toml) you need. For example, use `serde` for serialization.

```toml
[dependencies]
ferrex-model = { workspace = true, features = ["serde"] }
```

Other features include `rkyv` for archived data, `chrono` for dates, `sqlx` for database integration and `connect` for direct connection types.

[Workspace guide](https://docs.ferrexmedia.org/reference/rust-api/) · MIT OR Apache-2.0
