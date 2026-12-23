# ferrex-client-core corpus

`ClientCoreCorpus.swift` holds ferrex-client-core's fixture answers byte for
byte: every `*.json` file under `crates/ferrex-client-core/fixtures/<root>/`
(not the `archive/` folders). Those files are rendered from the server's own
`ferrex-api-types` values by client-core's `wire_contract` test, so the client
tests decode what the server writes, not bodies written in Swift.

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
| `collectionPreview` | `collection_preview/` | `CollectionBrowseCaptureHandle.confirmed` |
| `collectionActions`, `collectionEdit` | `collection_authoring/`, `collection_edits/` | `CollectionAuthoringHandle.decode`, `snapshot` |
| `collectionDirectory` | `collections/` | `CollectionDirectoryHandle.decode` |
| `collectionItems` | `collection_items/` | `CollectionItemsHandle.decode` |
| `discoverSuggestions` | `discover/` | `DiscoverRunHandle.decode` |
| `searchSeries` | `search/` | `SearchRequestHandle.decode` |
| `homeCapabilities*` | `home_capabilities/` | `decodeHomeCapabilities` |
| `homeSources*`, `homeLegacy*` | `home_sources/`, `home_legacy/` | `HomeHandle.decode` |
| `catalogIndexAllLibraries`, `catalogIndexNoReadableLibrary` | `catalog_index/` | `CatalogIndexHandle.decode`, and `decodeAnswer` against the request client-core builds |
| `catalogIndexLibraryMovies` | `catalog_index_library/` | `CatalogIndexHandle.decodeAnswer` |
| `catalogIndexCapabilities*` | `catalog_index_capabilities/` | `decodeCatalogIndexCapabilities` |
| `error*` | `errors/` | every decoder's refusal classification |
| `mediaProgress*` | `media_progress/` | `decodeMediaProgress` |
| `seriesWatch*` | `series_watch/` | `SeriesWatchHandle.decode` |
| `nextEpisode*` | `next_episode/` | `decodeNextEpisode` |
| `channelCapabilities`, `channelLegacy` | `channel_capabilities/` | `ChannelClientHandle` |
| `channelDirectory`, `channelMode`, `channelForecast` | `channel_directory/`, `channel_mode/`, `channel_forecast/` | `ChannelClientHandle.cards`, `.decodeMode`, `.decodeForecast` |
| `seriesReference` | `series_reference/` | `ReferenceRequestHandle.decodeSeries` |
| `channelPreview` | `channel_preview/` | `ChannelDraftHandle.confirm` |
| `accountDevices`, `accountPermissions`, `accountPreferences` | `account_devices/`, `account_permissions/`, `account_preferences/` | `AccountClientHandle` |
| `adminUsers`, `adminRoles`, `adminPolicy` | `admin_users/`, `admin_roles/`, `admin_policy/` | `AdministrationHandle`, `UserDirectoryHandle` |
| `adminLibraries`, `adminSecurity` | `admin_libraries/`, `admin_security/` | `AdministrationHandle` |
| `adminScans` | `admin_scans/` | `ScanClientHandle.decodeActive` |
| `mediaReferences` | `media_references/` | `ReferenceRequestHandle.decode` |
| `movieReference` | `movie_reference/` | `ReferenceRequestHandle.decodeMovie` |
| `playback*` | `playback/` | `FilmPlaybackHandle.answered` |

`catalog_index/` holds an all-libraries answer and the answer for an account
that may read no library; `catalog_index_library/` holds one library's answer
(library …a1's movies for the default query). Each answers the request this
client sends, with consistent totals and a real observation, so the
library-scoped read's tests admit the scoped answer and refuse the other two.

## Regenerating

`wire_contract` renders this file from the fixtures (its `copies` module, which
also names each constant) and fails when the file here differs, naming the
answers that moved. So a change to client-core's fixtures carries this file
with it. Regenerate both with

```sh
FERREX_WIRE_CONTRACT_WRITE=1 cargo test -p ferrex-client-core --lib wire_contract -- --nocapture
```

and review the diff. A check slot keeps its own copy of the tree, so the writer
also prints every file it writes between `==== WIRE_CONTRACT` marker lines,
this one as `../../mobile/ios/AppTests/Data/ClientCoreCorpus/ClientCoreCorpus.swift`.
A fixture without a constant fails until `copies::IOS_ANSWERS` names it. A
refreshed copy is a change to the client tests and lands on a client suite
receipt (`build.py client-test --device-build`).

The two checks guard opposite directions, and the landing gate runs them on
different changes. `wire_contract` runs only on a change under `crates/`: it
catches fixtures that move without this file. A change to `mobile/ios/AppTests/`
alone runs only the client suite, where `ClientCoreCorpusTests` compares each
literal with the hash beside it in this same file. So a hand edit here that
also updates its hash lands, and the next client-core change fails
`wire_contract` with a drift it did not cause. Regenerate; never edit by hand.
