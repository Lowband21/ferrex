# Library goldens

`LibraryGoldens.swift` contains fixed examples from the server's Rust
FlatBuffers encoder. `LibraryGoldenTests` reads them through the iPhone
client's production transport, sync, in-memory cache and detail mapping.

| Constant | Encoder function | Server caller |
| --- | --- | --- |
| `libraryList` | `library::serialize_library_list` | `handle_library.rs`, `GET /api/v1/libraries` |
| `movieBatchSync` | `batch_sync::serialize_batch_sync_response` | `handle_movie_batches.rs`, `movie-batches:sync` |
| `movieBatchFetch` | `batch_data::serialize_batch_fetch_response` | `archive_publication.rs`, `movie-batches:fetch` |
| `seriesBundleSync` | `batch_sync::serialize_series_bundle_sync_response` | `handle_series_bundles.rs`, `series-bundles:sync` |
| `seriesBundleFetch`, `seriesBundleFetchOne` | `batch_data::serialize_series_bundle_fetch_response` | `archive_publication.rs`, `series-bundles:fetch` |

The generator in `crates/ferrex-flatbuffers/src/ios_library_goldens.rs` uses
fixed UUIDs and timestamps. It exercises both movie and episode variants of
`ParsedMediaInfo`, including optional fields checked during verification.

## Regenerate the fixtures

Run `cargo test --locked -p ferrex-flatbuffers --lib ios_library_goldens`
after changing the encoder or its inputs. If the test reports an intended
change, generate a candidate from the repository root.

```bash
(
  set -euo pipefail
  candidate=$(mktemp)
  trap 'rm -f "$candidate"' EXIT
  cargo test --locked -p ferrex-flatbuffers --lib -- \
    --ignored --exact --nocapture ios_library_goldens::print_ios_library_goldens \
    | sed -n '/^BEGIN LibraryGoldens.swift/,/^END LibraryGoldens.swift/{//!p}' \
    > "$candidate"
  test -s "$candidate"
  cp "$candidate" mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift
)
```

Review the changed Swift constants. Rerun the Rust test to compare every
byte, then run the [iPhone client tests](../../../README.md).
