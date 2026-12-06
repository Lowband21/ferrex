# Library goldens

`LibraryGoldens.swift` holds library answers as the server writes them: bytes
from the Rust FlatBuffers encoder (`crates/ferrex-flatbuffers`) that the
server's handlers call, not from the Swift builders the other library tests
use. `LibraryGoldenTests` reads them through the production transport, sync,
cache (in memory, not on disk) and detail mapping.

| Constant | Encoder function | Server caller |
| --- | --- | --- |
| `libraryList` | `library::serialize_library_list` | `handle_library.rs`, `GET /api/v1/libraries` |
| `movieBatchSync` | `batch_sync::serialize_batch_sync_response` | `handle_movie_batches.rs`, `movie-batches:sync` |
| `movieBatchFetch` | `batch_data::serialize_batch_fetch_response` | `archive_publication.rs`, `movie-batches:fetch` |
| `seriesBundleSync` | `batch_sync::serialize_series_bundle_sync_response` | `handle_series_bundles.rs`, `series-bundles:sync` |
| `seriesBundleFetch`, `seriesBundleFetchOne` | `batch_data::serialize_series_bundle_fetch_response` | `archive_publication.rs`, `series-bundles:fetch` |

The inputs are fixed in the generator,
`crates/ferrex-flatbuffers/src/ios_library_goldens.rs` (fixed UUIDs in the
form of `LibraryFixtures.id(n)`, fixed timestamps), so the output changes only
when the encoder or those inputs do. The model values the server decodes from
its archives before encoding are written out directly. They fill the optional
strings the encoder writes even where the client does not read them (the
verifier still checks them), and give the movie file the parsed movie name and
the episode files the parsed episode name, both cases of the file's
`ParsedMediaInfo` union.

## Producing them

The generator is a test module of `ferrex-flatbuffers`. Its library test
`ios_library_goldens_match_the_encoder` renders the file from those inputs and
fails when the committed `LibraryGoldens.swift` differs from it by a byte,
naming the first line that differs and the command below. The landing queue's
test gate runs it for every change to that crate or to a crate it builds on,
such as `ferrex-model`, so an encoder change cannot land while this file is
stale.

From the repository root, the ignored test `print_ios_library_goldens` prints
the file between two marker lines, and this writes it here:

```sh
cargo test --locked -p ferrex-flatbuffers --lib -- \
  --ignored --exact --nocapture ios_library_goldens::print_ios_library_goldens \
  | sed -n '/^BEGIN LibraryGoldens.swift/,/^END LibraryGoldens.swift/{//!p}' \
  > mobile/ios/AppTests/Data/LibraryGoldens/LibraryGoldens.swift
```

On the workstation cargo runs only through `ferrex-dev check`, whose slot is
a copy, so the redirect above would write the slot's file. Run the `cargo test`
part alone there (`ferrex-dev check -- cargo test ... print_ios_library_goldens`)
and apply the `sed` to the log the check names, writing its output to
`LibraryGoldens.swift` here. A regenerated file is a change to these tests and
lands on a client suite receipt (`build.py client-test --device-build`).

The comparison runs only with that crate's tests: a change to
`LibraryGoldens.swift` alone goes to the iOS client suite and not to the Rust
test, so change the file only by regenerating it.
