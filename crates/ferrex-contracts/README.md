# ferrex-contracts

Use the traits in [`ferrex_contracts::prelude`](src/lib.rs) to work with media IDs, details and operations across owned and archived [Ferrex models](../ferrex-model/README.md).

Within the Ferrex workspace, enable `rkyv` for archived values. The `serde` and `chrono` features forward to `ferrex-model`. See the [manifest](Cargo.toml) for dependencies.

```toml
[dependencies]
ferrex-contracts = { workspace = true, features = ["rkyv"] }
```

[Workspace guide](https://docs.ferrexmedia.org/reference/rust-api/) · MIT OR Apache-2.0
