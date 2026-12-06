# ferrex-client-core corpus

`ClientCoreCorpus.swift` holds ferrex-client-core's fixture answers byte for
byte, copied from `crates/ferrex-client-core/fixtures/` at accepted main
`51cd74315369e742ed93c18c5b761cc72d7560b3` (0.65.1, "docs: describe the client
data layer, response tolerance and the drift test"). Those files are rendered
from the server's own `ferrex-api-types` values by client-core's `wire_contract`
test, so the client tests decode what the server writes, not bodies written in
Swift.

The client test bundle cannot read `crates/`: it ships only the folders
`scripts/build.py` stages into `AppTests/Fixtures` (the presentation and remote
corpora), and `AppTests/Fixtures` is reserved for those. So the bytes are
embedded here, as `LibraryGoldens.swift` embeds the library answers.

Each constant keeps the fixture's path, the HTTP status and `Retry-After` its
fixture root decodes it with (200 and none for every success; the error
fixtures' are in `src/wire_contract/roots/errors.rs`), and the SHA-256 of the
file. `ClientCoreCorpusTests.testEmbeddedBytesAreTheFixtureFiles` checks every
literal plus its final newline against that hash, so an edit here fails.

| Constants | Fixture directory | Decoded by |
| --- | --- | --- |
| `homeCapabilities*` | `home_capabilities/` | `decodeHomeCapabilities` |
| `homeSources*`, `homeLegacy*` | `home_sources/`, `home_legacy/` | `HomeHandle.decode` |
| `catalogIndex*` | `catalog_index/` | `CatalogIndexHandle.decode` |
| `error*` | `errors/` | every decoder's refusal classification |
| `mediaProgress*` | `media_progress/` | `decodeMediaProgress` |
| `seriesWatch*` | `series_watch/` | `SeriesWatchHandle.decode` |
| `nextEpisode*` | `next_episode/` | `decodeNextEpisode` |

The corpus has no answer to a single-library index request: `catalog_index/`
holds an all-libraries answer and the answer for an account that may read no
library. Tests of the library-scoped read use both to check that the caller's
checks refuse them, and build the scoped success in the handler's shape in the
test itself, saying so.

## Refreshing

Nothing fails when client-core's fixtures change and this copy does not, so
refresh it with the client-core change that moves them. Each constant is the
file's text without its final newline, in a raw string literal indented eight
spaces, and its `sha256` is the hash of the whole file. The workstation's
renderer (`ferrex-local/state/wave2/ios-live-home/render_corpus.py COMMIT OUT`,
in the local companion repository) reads each file with
`git show COMMIT:crates/ferrex-client-core/fixtures/...` from accepted main and
writes this file; update the commit above with it. A refreshed copy is a
change to the client tests and lands on a client suite receipt
(`build.py client-test --device-build`).
