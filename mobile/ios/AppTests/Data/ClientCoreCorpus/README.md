# Client response fixtures

[ClientCoreCorpus.swift](ClientCoreCorpus.swift) embeds the [shared Rust fixtures](../../../../../crates/ferrex-client-core/fixtures/) in the iPhone test bundle. Each entry includes the response body, HTTP status, any `Retry-After` value and a checksum. The Android tests read the original fixtures directly.

The [Rust generator](../../../../../crates/ferrex-client-core/src/wire_contract/copies.rs) maps fixture paths to Swift constants in `IOS_ANSWERS`. Add an entry there when adding a fixture. Regenerate both copies from the repository root.

```sh
FERREX_WIRE_CONTRACT_WRITE=1 cargo test --locked -p ferrex-client-core --lib wire_contract
cargo test --locked -p ferrex-client-core --lib wire_contract
```

Review the diff in the JSON and Swift files together. The Rust test compares the committed Swift source with the rendered fixtures. [ClientCoreCorpusTests](../../../README.md) checks the bytes and hashes on the client. For binary library responses, use the separate [library fixtures](../LibraryGoldens/README.md).
