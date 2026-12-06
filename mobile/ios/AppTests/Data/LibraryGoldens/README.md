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

The inputs are fixed in `library_goldens.rs` (fixed UUIDs in the form of
`LibraryFixtures.id(n)`, fixed timestamps), so the output changes only when
the encoder or those inputs do. The model values the server decodes from its
archives before encoding are written out directly. They fill the optional
strings the encoder writes even where the client does not read them (the
verifier still checks them), and give the movie file the parsed movie name and
the episode files the parsed episode name, both cases of the file's
`ParsedMediaInfo` union.

## Producing them

`library_goldens.rs` is not part of any crate. From the repository root it is
run as an integration test of `ferrex-flatbuffers`, and the Swift it prints
between two marker lines is the file:

```sh
T=crates/ferrex-flatbuffers/tests/ios_library_goldens.rs
cp mobile/ios/AppTests/Data/LibraryGoldens/library_goldens.rs "$T"
cargo test --locked -p ferrex-flatbuffers --test ios_library_goldens -- --nocapture --exact print_ios_library_goldens \
  | sed -n '/^BEGIN LibraryGoldens.swift/,/^END LibraryGoldens.swift/{//!p}'
rm "$T"
```

On the workstation the command runs through
`ferrex-dev check -- bash -c '...'`, whose slot is a copy, so the output is
taken from the check's log. The committed file was produced that way at main
`8fff6ec36` (feat(client-core): decode the catalog index in Rust and link it
into connect-ffi), with this folder added; two runs printed identical output
(SHA-256 `654a9d94f03a2d1a79597529113f4cbad86f4acd23e99f7efd77098236324c25`).
No gate runs the generator, so a later encoder change shows only when the
command is run again and its output differs.
