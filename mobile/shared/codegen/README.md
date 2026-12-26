# Mobile wire bindings

The [FlatBuffers schemas](../schemas/) define the binary tables shared by Rust, Kotlin and Swift. Check the [endpoint's format](https://docs.ferrexmedia.org/reference/mobile/device-auth-flatbuffers/) before choosing a table. Many endpoints use JSON.

## Regenerate bindings

From the repository root, use `flatc` 25.12.19 with Python 3 and `rustfmt` available. The scripts replace generated sources. Review the diff before committing it with a schema change.

```sh
./mobile/shared/codegen/generate-rust.sh
./mobile/shared/codegen/generate-kotlin.sh
./mobile/shared/codegen/generate-swift.sh
./mobile/shared/codegen/generate-swift.sh --check
cargo test --locked -p ferrex-flatbuffers
```

- [Rust](../../../crates/ferrex-flatbuffers/src/generated/) includes the module root and generated readers and writers.
- [Kotlin](../../android/app/src/main/java/ferrex/) is shared by both Android variants. The script accounts for the pinned Java runtime.
- [Swift](../../ios/Sources/FerrexFoundation/ClientContracts/Generated/) requires the matching `v25.12.19` runtime. `--check` regenerates into a temporary directory and compares all files.

Run the affected [Android](../../android/README.md) and [iPhone](../../ios/README.md) tests. If the Rust library encoder changes, check the [Swift library fixtures](../../ios/AppTests/Data/LibraryGoldens/README.md).

## Compatibility

Append fields. Preserve existing ordinals and enum values. Use the [UUID byte order](../schemas/ids.fbs) and [optional timestamps](../schemas/common.fbs) defined in the schemas.

Limit response size and verify the expected root before reading untrusted bytes. Validate semantics separately. Treat unknown permission scopes as unrecognized and preserve the distinction between absent progress and zero progress.
