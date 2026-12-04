# Mobile wire bindings

The `.fbs` files in `../schemas` are the authoritative binary wire model.
Kotlin, Rust and Swift use the same tables, field ordinals and raw RFC 4122 UUID
bytes. Append fields; never reorder fields or reuse enum values. A table is not
an endpoint: decode the root type specified by that endpoint, not the final
`root_type` declaration of a different schema file.

Run `generate-swift.sh` with FlatBuffers **25.12.19**. The Swift package must
use Google's `FlatBuffers` runtime from tag `v25.12.19` (the upstream root Swift package). Generated files are checked in under
`mobile/ios/Sources/FerrexFoundation/ClientContracts/Generated`.
`generate-swift.sh --check` regenerates into a temporary directory and compares
all output. In Ferrex development run these commands through `ferrex-dev check`.

Swift network adapters must use the runtime's checked-root verifier before
reading untrusted bytes, enforce a response byte budget, and explicitly select
the endpoint's response table. A valid FlatBuffer is not authentication or
content authorization. Required structural fields are verified; semantic
validation still belongs to the shared contract. Never reinterpret an unknown
authority/scope enum as a grant, or absent progress as zero progress.

The optional timestamp convention is documented in `common.fbs`; UUID byte
order is documented in `ids.fbs`. FlatBuffers adds unknown table fields without
breaking older readers. JSON/WebSocket models remain Rust serde types; adding
Swift bindings does not change those endpoints to FlatBuffers.
