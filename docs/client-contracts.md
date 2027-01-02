# Native client contract

Use this reference when implementing a native client. Start with the [API map](https://docs.ferrexmedia.org/reference/api/) and [sign-in formats](https://docs.ferrexmedia.org/reference/mobile/device-auth-flatbuffers/).

- [Sessions and device identity](#formats-and-authority)
- [Decoding and caches](#client-data-layer)
- [Version and capability checks](#versions-optional-fields-and-capabilities)
- [Playback](#shared-behavior-and-host-effects) and [watch parties](#watch-parties-on-the-remote-link)
- [Retries and interrupted writes](#retry-uncertain-outcomes-and-recovery)

Native adapters own authenticated transport, credential storage, suspend-inclusive clocks and media players. Rust provides shared decoding and playback decisions. Check the [handlers](../crates/ferrex-server/src/handlers/) and [Rust types](../crates/ferrex-api-types/src/api/types/) for the exact messages a build supports.

## Formats and authority

| Endpoint | Format and purpose | Authority |
| --- | --- | --- |
| `GET /api/v1/setup/status` | Setup status, auth FlatBuffers table where negotiated | Public setup only; never grants content access |
| `POST /api/v1/auth/device/login` | JSON `ApiResponse<DeviceAuthToken>` for native sign-in | Full sign-in proof and the client's stable device identity |
| `POST /api/v1/auth/refresh` | Rotating session refresh, JSON (FlatBuffers `AuthToken` where negotiated) | Original refresh credential; keeps the login's device session; lifecycle owns single flight and durable publication. If the answer gets lost, send the same credential again. Once the new session or refresh credential has been used, the old one ends the login |
| `GET /api/v1/native-capabilities` | JSON `ApiResponse<NativeCapabilities>`; its Home part is decoded by `ferrex-client-core` (client data layer) | Current authenticated account |
| `GET /api/v1/users/me/content-access` | JSON snapshot envelope, optional v2 verification lease | Current authenticated account and authorized corpus |
| `POST /api/v1/users/me/content-access/verify` | JSON snapshot request; JSON `ApiResponse<bool>` | Current authenticated account |
| `GET /api/v1/users/me/look` | JSON `ApiResponse<AccountLook>`: the [colors and the wallpaper](#the-look-of-an-account) of the account's apps | Current authenticated account, also a viewing session |
| `PUT /api/v1/users/me/look` | JSON `Choice`; answers like the read | Current authenticated account, also a viewing session |
| `GET /api/v1/users/me/look/pictures/{name}` | PNG, 1536 x 1024: what is behind the pages | Current authenticated account, also a viewing session |
| `GET /api/v1/stream/{id}/ticket` | JSON playback credential response; with `transport=cookie_v1`, a renewable native cookie grant | Current session with access to that media |
| `POST /api/v1/stream/{id}/playback` | JSON `PlaybackRequest` / `ApiResponse<Playback>`: what this device plays, the original or a stream made of it | Current session with access to that media. A 422 carries a sentence for the viewer |
| `DELETE /api/v1/stream/{id}/playback/{playback}` | The viewer has left; the server ends its work | Session that opened it |
| `GET /api/v1/remote` | WebSocket JSON, `ClientFrame` / `ServerFrame` | A device-bound session's device identity, not client-supplied account claims; other sessions get 403 |

Use the JSON response from `GET /api/v1/setup/status` to discover the
optional `oidc_player_url`. Keep that URL with the selected server. Device
login accepts one of two proofs.

- Send `username` and `password`. If the server replies with HTTP 428,
  ask for an authenticator or recovery code. Resubmit the credentials
  with `two_factor_code` as a string. The first response grants no access.
- Open the server's `oidc_player_url` in a browser and submit the resulting
  short-lived `oidc_code` alone with the device fields. The provider handles
  MFA. To remember a device for an already selected account, send that
  account's Ferrex UUID as `expected_user_id` so a different provider
  account cannot register a trusted device in its place.

Never log, persist or automatically retry either code. Discard pending
credentials when the person backs out or changes servers. A remembered
login may include `pin_enrollment`. Honor `verify_existing` by asking once
for the current PIN. Ask for a new PIN twice only for `create_if_absent`.
Confirm the purpose on the server and stop if the account state changed.

Native sign-in uses device login (PIN login and TV authorization also
issue device sessions), so every native session is bound to a server device
session (`device_session_id`, which enrolment and PIN
endpoints call `device_id`). The request carries `device_info` with the
client's stable `device_id` (the remote protocol's `client_device_id`),
`device_name`, `platform` and `app_version`, and always an explicit
`remember_device`: a plain sign-in sends `false` and no key. Remembering the
device (Android's and iOS's TV-approval step) signs the same account in again
with `remember_device: true` and the device's Ed25519 `device_public_key`;
enrolment requires that key on the device session. The server derives the
device record from the User-Agent, platform, hardware id and `device_id`, so a
client keeps all of them constant. Device login replaces the device's earlier
sessions, and refresh keeps the device session. A plain
`/api/v1/auth/login` session has no device binding. The remote channel
and enrolment refuse it.

The route constants live in `ferrex-api-types/src/api/routes.rs`; the remote upgrade
is registered in the server's v1 router. What a device says about itself and
what the server answers is in `ferrex-model/src/playback/`; `ferrex-transcode`
decides how a film reaches the device and converts it. Streaming credential
transport is defined
by the playback-ticket contract, independently of the remote WebSocket.

A native `cookie_v1` ticket is sent only as the `ferrex_playback_v1` cookie,
scoped to the exact stream path, host and port; never as a URL query. It is
bound to one media file and to the login that requested it, and each grant
lasts five minutes (`expires_in`). Requesting the ticket again with the same
login while the grant is live returns the same `access_token` with a new
`expires_in`, so a player keeps the cookie it already holds and its open
responses keep streaming. A grant that lapsed or was revoked is never
extended, and after a login rotation the old grant fails closed: in both
cases the response carries a new value, which needs a new player asset.
Revocation and content access are rechecked on every request and at least
every five seconds while a response streams, and no grant outlives its login.

JSON REST responses commonly use `status`, optional `data`, `error`, and
`message`. Missing optional values and explicit null mean absence, not zero,
success, full scope or an empty authoritative snapshot. An HTTP success code
alone does not make an error envelope successful. Errors may be non-JSON (for
example planning refusals); adapters must retain the HTTP status and classify
without exposing response bodies or credentials in logs. Never decode an error
body as the endpoint's success FlatBuffer.

FlatBuffers bindings are generated from `mobile/shared/schemas` for Rust,
Kotlin and Swift. Root tables are endpoint-specific. Verify untrusted buffers
before access, cap bytes, and then enforce semantic authority checks. JSON
UUIDs are canonical UUID strings; FlatBuffers UUID structs hold 16 RFC 4122
bytes in Rust `Uuid::as_bytes()` order. Neither is a filesystem path. Remote
positions and clocks are integer microseconds, presentation positions are
integer milliseconds, and rates are integer parts per million. Keep 64-bit
integers intact across languages; do not round-trip revisions through floating
point or a JavaScript number.

### Phone trust, PIN sessions and TV consent

The stable device UUID and key belong to the client. The server's
`device_session_id` belongs to the account's record of that device. Keep
both separate from `device_name`. The latter is a proposed display label
on registration. Subsequent logins preserve a rename, and the server may
disambiguate names. An explicit account rename uses
`PATCH /api/v1/auth/device/list` with the server's device ID and the new
name. It changes neither the stable UUID nor the signing key.

The following phone operations use JSON. Paths in the table are relative
to `/api/v1/auth/`. Check both the HTTP result and the response envelope.

| Method and path | Purpose | Binding |
| --- | --- | --- |
| `GET device/enrollment` | Read trust, PIN policy, remaining attempts and optional operation status | Full device login, `device_id` and optional `challenge_id` |
| `POST device/enrollment/challenge` | Choose `create_if_absent` or `verify_existing` | Same login, same device and unchanged PIN state |
| `POST device/enrollment` | Submit a single proof for that challenge | Remembered key and current full session |
| `POST device/pin/challenge` | Ask for a fresh sign-in challenge | Previously enrolled server device ID |
| `POST device/pin` | Authenticate for viewing | Same device, account, key and challenge |
| `GET tv/capabilities` | Check server identity, availability and proof version | Public information only |
| `POST tv/review` | Look up the eight-character code | Authorized phone session on the TV's server |
| `POST tv/requests/{id}/decision` | Approve or deny the reviewed sign-in | Same login, challenge, revision, request digest and review handle |
| `GET tv/requests/{id}/decision` | Read back an uncertain decision | Same authorized phone session |

Phone enrolment and PIN sign-in send `device_id`, `challenge_id`,
`client_proof` and `device_signature`. The PHC string uses Argon2id v19
with 65,536 KiB, three iterations, parallelism one and 32 output bytes.
Append the decoded salt to the UTF-8 PIN and also use it as the Argon2 salt.
The Ed25519 signature covers the ASCII prefix `Ferrex-PIN-v1`, the challenge
UUID's 16 bytes, the decoded nonce and the account UUID's 16 bytes, in order.
Use standard base64 for the signature. Keep all proofs and challenge material
out of logs and persistent recovery records. Persist only the enrolment
binding, purpose and challenge ID before sending a consuming request.

A PIN login returns `scope: playback`. Validate the account, device session,
server and scope before publishing access and retain the scope on refresh
and restore. The server's
[PIN policy](../crates/ferrex-server/src/handlers/users/auth/pin_session_policy.rs)
defines the viewing routes. A PIN session cannot manage the account, change
collections or approve a TV.

A TV setup invite offers to transfer connection information. Approval is
a separate action. A TV sign-in link supplies a code and expected server ID
only. Require explicit review and show the current account, code, TV-supplied
name and remember choice before accepting a decision. Send one decision ID
(UUIDv7) per choice. When an answer is lost, use the corresponding status
read. Never automatically repeat an enrolment or decision POST. Cancellation
can stop local work while the server may already have committed the request.
Discard late answers on expiry, sign-out, a different server or a changed
authorization. Exclude invite contents, codes, account labels, device names,
identifiers, raw URLs and transport details from diagnostics and shares.

### The look of an account

Somebody chooses colors and a wallpaper in the desktop app. The server keeps
them with the account, and every app of the account follows. The apps for
phones and televisions have no such setting.

`GET /api/v1/users/me/look` answers with three things:

- `chosen` is what somebody chose, or `null`. The desktop app and the console
  in a browser make all their colors from it. Other apps do not need it.
- `colors` has every color token of
  [`shipped.json`](../design/tokens/shipped.json) by its name, as `#RRGGBBAA`.
  If nobody has chosen anything, these are the shipped values. Ignore a name
  that the app does not know, and keep the shipped value of one that is
  missing.
- `picture` is the name of the picture behind the pages, for
  `GET /api/v1/users/me/look/pictures/{name}`. It is finished: draw it as it
  is, large enough to fill the screen. It has a faint grain, which hides the
  steps between dark tones, so do not store it with loss. Another name is
  another picture, so keep it under its name. A 404 says that the look has
  changed. Read it again.

Read the look after sign-in, when the app comes to the front, and every 15
seconds while it stays there. Keep the latest colors and the picture on the
device for each account, and use them from the first frame on. An older server
answers with 404. The app then keeps what it has.

`PUT /api/v1/users/me/look` takes what somebody chose, and how long ago:
`{"chosen": {…}, "seconds_ago": 0}`. An app that was offline sends it later. The
choice that was made last counts, whichever comes last. It is in the answer, and
can be another one than the app has sent.

`ferrex-design` computes the [colors](../crates/ferrex-design/src/look.rs) and
the [picture](../crates/ferrex-design/src/wallpaper.rs).

### Native phone link intake

A link is a request to review a connection or look up a destination. Never
use it to select an account, supply credentials, grant access, auto-approve
a TV or start playback. A link arriving before login may wait in memory
for at most two minutes. Drop it on cancellation, expiry, explicit sign-out
or a change of server or bound login.

| Input | Allowed effect |
| --- | --- |
| `ferrex://connect/v1/<encoded-endpoint>` | Validate with the shared connection parser and offer it to the connection screen. Require an explicit Connect action. |
| `ferrex://tv-setup/v1/<invite>` | Validate the one-use invitation. Ask before sharing private connection details. Review any resulting sign-in separately. |
| `ferrex://tv-authorize?version=1&server_id=<uuid>&code=<code>` | Prefill the matching server's eight-character TV code for review under a full login. |
| `ferrex://media?version=1&server_id=<uuid>&kind=<kind>&media_id=<uuid>` | Request media detail. Accept an optional `library_id` and, for a season or episode, `series_id`. |
| `ferrex://collection?version=1&server_id=<uuid>&collection_id=<uuid>` | Request the collection's member list. |

The last two forms specify the iOS handoff to the shared authenticated
resolver. Other platforms may implement their own senders. The three
query forms use canonical lowercase nonzero UUIDs and plain ASCII
fields, with no duplicates, unknown keys, percent escapes or fragments.
TV codes in links use uppercase Crockford Base32. Media kinds are `movie`,
`series`, `season` and `episode`. Match the server UUID
to verified content access. Wait for authenticated restoration, then ask
the resolver under that identity. Recheck the grant, shell caller and
destination before navigating. If the lookup is unavailable, denied, stale
or ambiguous, keep the current screen.

For iOS, use a [custom URL scheme](https://developer.apple.com/documentation/xcode/defining-a-custom-url-scheme-for-your-app)
and treat deliveries as untrusted. Manual connection and TV code entry
remain available. The design needs no camera, user-assigned device name,
fixed signing team or verified domain, and keeps the
[Personal Team](https://developer.apple.com/help/account/basics/about-your-developer-account)
development path open within Apple's provisioning limits. Optional HTTPS
universal links require a controlled host, provisioning that supports
[Associated Domains](https://developer.apple.com/documentation/xcode/supporting-associated-domains),
an `applinks:` entry for that host and an HTTPS
`/.well-known/apple-app-site-association` matching the signed app ID and
allowed paths. Paste supported HTTPS connection links in the server field
when there is no association.

### Private iOS diagnostics

Record only reviewed categories, bounded counts and numeric release
information. A playback measurement may add fixed state and outcome enums,
elapsed milliseconds, size buckets and audio flags. Never ingest arbitrary
text, a transport error description, a raw URL, a request or response body,
a crash report, a credential, local network details, a device identifier,
an account or library fact, a filename or a wall clock. This applies to the
on-screen summary, recorder and archive, including error and retry paths.

Retain at most 500 app events and 3,600 playback events in memory, and
clear the history on login changes. Prepare a new ZIP only at the user's
request and present it to the system share sheet. Retire the temporary file
on completion, cancellation, replacement, clearing or sign-out. Expire any
remaining file after 15 minutes. Prune abandoned shares on the next launch.
A copy the user sends to another app is outside this cleanup.

## Client data layer

For Browse on iOS, `LiveLibraryIndex` decodes the capabilities, builds
the request with `CatalogIndexRequest` and calls
`CatalogIndexHandle.decodeAnswer`. Check the account, server, policy, corpus
revision and library against the active grant before using a response.

Browse joins two optional presentation fields. The catalog index may include
`sort_values`, one scalar or null per entry in `items` order. The active
sort determines the units, as documented on
[`AllLibraryIndicesResponse`](../crates/ferrex-api-types/src/api/types/catalog_indices.rs).
Dates use UTC calendar days, including last watched. The field is omitted for
title order. Ignore a column with the wrong length. A null in a complete column
stays at its position. When separating movies and series, apply the same
permutation to the values as to the keys.

The bounded card response can include `summary.facts` for the visible titles.
Runtime is in minutes, score in tenths out of ten, resolution in pixels of
height, bitrate in bits per second and file size in bytes. The server uses
the playback inspector’s default video track and whole-file bitrate. If
the container has no rate, it uses file size and duration, then the rate
of that track. It ignores a mismatched file stamp. Older scan metadata
can supply missing values. For series, resolution and bitrate are the
independent maxima across available episodes. File size is their total.
The optional genre list contains up to two short names for the Wide layout.
Hosts can also use their local references. On mobile, read `cardSorts` with
the same offset and limit as `window`, then use `catalogCardCaption` for
visible cards. The selected scalar takes priority over cached facts and
is scoped to the admitted order. Older responses still supply the original
keys and card fields. Neither presentation field participates in membership
or playback authorization.

| Family | Wire | Decoded by |
| --- | --- | --- |
| Libraries, batches, bundles, detail records, images and negotiated authentication responses | FlatBuffers | Platform readers using the [shared schemas](../mobile/shared/schemas/) |
| Home, catalog index, progress, search and collections | JSON | Shared [client decoders](../crates/ferrex-client-core/src/) exposed by `ferrex-connect-ffi` and platform adapters |
| Channel guide, authoring, sessions and receipts | JSON | Shared projections and client-specific readers. Check the [channels contract](channels-api.md) for each operation. |
| Device login, content access and playback credentials | JSON | Host adapters and Rust client contracts |
| Playback planning and completion | JSON | `ferrex-client-core` through `ferrex-connect-ffi` |
| Remote WebSocket | JSON | `ferrex-remote-core` |

`ferrex-client-core` is sans-IO. Hosts own transport, byte budgets, caches and
clocks; they pass a response's HTTP status, its `Retry-After` header as
received, and its body, and read projections back. It decodes with
`ferrex-api-types`, the server's own serde types, so a shape change is a
compile error on one side rather than drift between hand-written decoders. Only
projections cross to native code, never the serde types: UUIDs as canonical
lowercase strings, times as `i64` milliseconds, and collections in windows of
at most 256 items (Home's rows whole, channel IDs and placements, index keys, a series'
seasons and episodes).

Each decoder takes the request it answers (Home's chosen read, the item or
series asked for, the index request built in client-core) and checks the
answer against it. What needs the session (the server ID, the account's
authority, the libraries it may read) the caller checks; each decoder's
documentation lists both halves. The index has two decodes:
`CatalogIndexHandle.decode_answer` takes the `CatalogIndexRequest` client-core
built (which carries the libraries the session may read on an all-libraries
read) and checks the answer as Android's `validate` and
`validateAllForCollection` do, its normalized query and observation proof
included. An answer that does not answer its request is
`CatalogIndexAnswerError.Mismatch`, apart from `Unusable`, which carries the
`ResponseError` `decode` would give, so a host still tells "did not match"
from "could not be read", as both apps do today. `CatalogIndexHandle.decode`
knows no request: its caller checks the request ID, stamp, totals and
libraries. It decodes the normalized query and the proof and drops them, so
its caller can check the query only from the raw bytes, and the proof goes
unchecked. Both mobile Browse readers use `decode_answer`. A
refusal is a typed `ResponseError`: its code is the server's reason token from
`error.code`, or from `error.message` when that is a token, and prose never
crosses. Text bodies, such as the watch handlers' refusals, are classified by
status alone.

Android moves to a family after iOS: a Kotlin parity test against the corpus
first, then one revertible commit that switches to Rust and deletes the Kotlin
decoder. The parity tests for Home, the index and the index capabilities
(`mobile/android/app/src/test/.../core/clientcore`) are in place; their
registry names every divergence below on those families, and each test fails
on a disagreement no entry explains or an entry it no longer observes.

### Response tolerance

The remote protocol rejects unknown enum variants (below), because both ends
ship it together through `ferrex-remote-core`. Browse responses differ: an
installed client must keep reading a newer server. Their tolerance follows
these rules:

- **It never loosens what the server accepts.** Every landing deploys the
  server, and the server deserialises some response types too, as request
  bodies or from its database. Where it reads a path, that path stays as
  strict as the server needs it, and the client documents its fallback.
  Examples: the index stamp (the next request's `expected`), `MediaID`, the
  Home suggestion enrollment (read back from the database). The rule is per
  path: a path only responses carry may tolerate an unknown value even when
  its element type is shared, as the capabilities' `supported_sorts` does
  with `SortBy`, because the tolerance is a pre-pass in client-core and the
  type's Deserialize stays as it is.
- **A response-only path is as tolerant as the Android client it replaces.**
  Unknown keys are ignored. An unknown value Android reads as a string, or
  maps to a fallback, reads the same way: Home's row source and Channels
  configuration as unsupported, an unknown suggestions version as
  unsupported, an episode state as unwatched, a next-episode reason as
  unknown, and an index sort or filter mode as not offered (dropped from the
  capabilities, as Android's `LibraryIndexCapabilities` drops them: `SortBy`
  is closed and request bodies share it, so failing the read would disable
  sorting on every installed client). An unknown value where Android's enum
  is strict fails the read: Home's row kind, row state and catalog status, an
  item's media kind, watch state and playback hint.
- **Known divergences from Android**, until Android switches. Android's
  parity tests list each one for Home, the index and its capabilities
  (`Divergence` in `ClientCoreParity.kt`); the watch reads have no parity
  test yet. More tolerant:
  - a null progress percentage (the server's answer for a zero duration)
    reads as unknown, where Android's decoder fails; an absent one reads as
    unknown too, where Android reads 0;
  - the UUIDs Android checks are read in any spelling the `uuid` crate
    parses and re-emitted canonical, where Android requires canonical
    lowercase;
  - Android's lexical bounds on Home, index and index capabilities bodies
    (`HomeJsonBounds`: depth 16, 64 keys, 2048 elements on Home, 32 KiB
    strings, no duplicate key) are not mirrored, so only the byte bounds
    apply, and a duplicate key inside `data` keeps its last value on the
    families that read the JSON first (Home and its capabilities, the index
    capabilities);
  - `CatalogIndexHandle.decode` checks neither the normalized query nor the
    observation proof, nor that both are absent exactly when the session may
    read no library, where Android's `validateAllForCollection` checks all
    three. `decode_answer` checks them as Android does. On one library's read
    Android checks the normalized query and no proof, and so does
    `decode_answer`;
  - `decode_answer` compares the normalized query once the server's type
    has read it, so an echo that leaves out a key whose value is null (an
    absent filter or range, `expression`, `search`, the secondary sort) is
    the same query, where Android compares the JSON and refuses it. The
    server always writes those nulls;
  - an index capabilities `max_members` above Android's `Int` range is read,
    where Android's decode fails.

  Stricter: where Android's decoder fills in a missing field (0, false, an
  empty list or map, none) or keeps any string, `ferrex-client-core`
  requires what the server's type requires, and the read fails. Among these:
  - a Home or Home capabilities body without `status`, or with a null one,
    which Android's Home transport reads (its envelope's status is optional);
    every client-core decode requires `"status": "success"`;
  - a progress answer without `position`, `duration` or `is_completed`;
  - a series status without a count, its `seasons` or a season's
    `episodes`, a season without `key` or `is_completed`, an in-progress
    episode without `progress`, or a season or episode map key that is not
    a number (Android drops that entry);
  - a next episode, alone or in a series status, without `reason`;
  - Home suggestions of version 1 without `recommended_row_keys`, and row
    sources of version 1 without their bounds (Android refuses suggestions
    without `enrollment` too);
  - an item's `poster_iid` or `backdrop_iid`, a resume channel ID, or a
    non-collection row's `collection_id` that is not a UUID (Android keeps
    those as strings it never parses), and an `evaluated_at` that is not an
    RFC 3339 time;
  - a Home capabilities `server_id` that is not a UUID: an error, where
    Android reads Home as unsupported;
  - a suggestions or row-sources version above `u32`, and more than 256
    recommended row keys;
  - an unknown key in the index's stamp, observation or observation
    authority, which are strict request types the server reads back
    (`expected`, `expected_observation`); Android ignores it;
  - on one library's read, an observation whose authority `server_id` is
    not a UUID: neither side checks the proof there, but client-core still
    reads the observation as the server's type, where Android's `validate`
    never looks at it (and its authority keeps `server_id` as a string);
  - on one library's read, an answer at another stamp than the request's
    `expected`: `decode_answer` finds a `Mismatch`, as on the all-libraries
    read, where Android's `validate` does not compare them. Android's library
    request (`LibraryCatalogRequest.create`) never sends `expected`, so this
    changes nothing for it today;
  - a 409 `catalog_index_preparing` whose body lacks `error.status`: a
    Conflict with no code instead of a retry after 1 s, because Preparing is
    read only from the server's exact body;
  - index capabilities without `supported_sorts`, `supported_filter_modes`
    or `max_members`, with a negative `max_members`, or with a
    `schema_version` above `u16`, where Android fills in empty lists or 0, or
    reads the number as an `Int`, and offers no index read;
  - a null `card_summaries_v1` or `home_row_windows_v1`, flags the index
    does not use: both are booleans of the server's type, so client-core's
    capabilities read fails, where Android's `LibraryIndexCapabilities` has
    neither field, ignores both keys and offers every read the rest allows.

  The server writes none of the stricter cases. Different, not stricter:
  client-core classifies a refusal by status (`Unauthorized`, `Forbidden`,
  `Busy` with `Retry-After` as delay-seconds for a 429 or 503 even with an
  empty body, as the server's rate limiter sends) and gives the server's
  reason token as its code (`Conflict` `index_changed`), where Android's index
  transport hands its caller only a failure message ("not understood" for an
  empty body) and reads `Retry-After` only on the preparing answer. Above a
  `max_members` of 100,000 both offer only the library read, and client-core
  reports `max_members` as 100,000 where Android keeps the server's value;
  Android's `validate` bounds an answer by the smaller of the two, so either
  way a library answer carries at most 100,000 keys.
- **The tolerance lives in `ferrex-client-core`'s decode**, applied to the JSON
  before the server's type reads it. It is never added to `ferrex-api-types`,
  whose Deserialize impls the server and the desktop player share.

`crates/ferrex-client-core/src/wire_contract/strict.rs` lists every path where
an unknown key or variant fails a decode or changes what it yields, classified
as shared, response-only and strict, or tolerated, with the host's fallback.
Each root's `fixtures/<root>/shape.txt` repeats its entries.

### Drift test

`wire_contract` is a unit test in `ferrex-client-core`, because the landing
gate runs only library and binary unit tests. Its corpus is
`crates/ferrex-client-core/fixtures/<root>/`, one directory per decoder entry
point. It checks five things:

1. **Fixtures.** Each `<name>.json` is rendered from `ferrex-api-types` values,
   with object keys and set-like arrays sorted so `HashMap` and `HashSet` order
   never shows. Beside it, `<name>.projection.txt` pins what the decoder hands
   a host. A changed, missing or orphaned file fails.
2. **Archives.** Regenerating moves a changed fixture to `archive/` first.
   Every archive must still decode, and a fixture must stay a key-and-type
   superset of its newest archive with the same `schema_version`.
3. **Shape.** `shape.txt` is generated by probing the decoder: for every JSON
   path, its type, whether the decoder requires it and takes null, what an
   unknown key, variant or string does there, and each enum's variants. Enum
   registries guard their lists with exhaustive matches, so a variant added to
   a registered response enum fails to compile until the registry lists it,
   and then changes the snapshot. Fixtures use full struct literals, so a field
   added to a response struct fails to compile until the fixture names it,
   except where the fixture calls the constructor the server's handler calls
   (`HomeSuggestions::new`, `ApiErrorBody::new`): a field that constructor
   leaves unset is one the server does not send either. A field changes the
   snapshot only once a fixture gives it a value: an `Option` left `None` and
   skipped when serialising never reaches the wire. So some fixture must set
   every optional field the server can send.
4. **Strict paths.** The paths where an unknown key or variant fails or
   changes the decode must equal the strict-path table.
5. **Copies.** The iOS client test bundle cannot read `crates/`, so
   `mobile/ios/AppTests/Data/ClientCoreCorpus/ClientCoreCorpus.swift` embeds
   every fixture answer. The test renders that file from the fixtures and
   fails, naming the answers that moved, when the committed copy differs.
   The landing gate runs it only on a change under `crates/`. A change to
   `mobile/ios/AppTests/` alone runs only the client suite, whose
   `ClientCoreCorpusTests` compares each literal with the hash beside it in
   the same file, so a hand edit of the copy that also updates its hash
   lands, and the next client-core change fails here with a drift it did not
   cause. Android's parity tests read the fixtures in place, so there is no
   Android copy.

Regenerate with
`FERREX_WIRE_CONTRACT_WRITE=1 cargo test -p ferrex-client-core --lib wire_contract -- --nocapture`
and review the diff: it rewrites the fixtures, then the iOS copy from them. A
check slot keeps its own copy of the tree, so the writer also prints every file
between `==== WIRE_CONTRACT` marker lines, each with its path from the crate's
directory.

The test does not catch a change in what a handler chooses to send, and it bans
no dependencies: a unit test cannot see the workspace's resolved features.
Three ferrex-server tests turn client-core's restatements of the server into
checks. `infra::errors` classifies the server's own `AppError` refusals and the
watch handlers' text answers with client-core; `handlers::native_capabilities`
parses each Home read client-core chooses from the server's capabilities with
the Home handler's own query extractor; and `handlers::media::catalog_indices`
reads the index capabilities handler's answer with client-core (nothing the
server prepares may be dropped) and compares it with the corpus answer. The
landing gate leaves ferrex-server's tests out, so run them by hand:
`cargo test -p ferrex-server --lib client_core`. A fourth, the route test
`client_core_index_routes`, needs PostgreSQL: it sends client-core's index
requests to the real handler (every offered sort, both scopes, each kind, every
filter, a session that may read no library) and checks each answer with
`decode_answer`, so client-core's restatement of the server's query
normalization and of the observation's hashes is checked against the server:
`cargo test -p ferrex-server --test client_core_index_routes`.

## Versions, optional fields and capabilities

API path version, capability schema version, remote protocol, content lease
version and product release version are separate. Support is negotiated from
these contracts, never inferred from a server release string. This foundation
supports remote protocol **1**. An unknown protocol/version is explicitly
unsupported. A missing optional capability means
unavailable; it does not authorize an optimistic request or
advertising an output capability the native player cannot execute. A 404 from
an optional capability endpoint disables that feature. A 401/403 invalidates
or refreshes authority through the connection lifecycle; it is not an old
server fallback. No arbitrary minimum product SemVer is asserted.

The remote serde model accepts unknown object fields, treats missing optional
fields as absent, applies other defaults only where `serde(default)` specifies
them, and rejects unknown enum variants. (Browse responses follow the response
tolerance rules above instead.)
Native callers use generated typed models and Rust's decoder/encoder; Swift
must not maintain a second Codable definition of these remote frames. Text is
bounded to 1024 UTF-8 bytes, history to 64 receipts, session queue to 64 items,
outputs to two, and members to one. The transport frame budget is 64 MiB. This
budget is a byte-safety limit, not permission to truncate a roster. Native
adapters must enforce it while receiving, before allocating a complete frame.

Content verification v2 sends `x-ferrex-content-lease: 2` and one fresh
32-character lowercase hexadecimal `x-ferrex-verification-nonce`. Rust's
existing access-lease and connection-lifecycle rules evaluate the echoed nonce,
server time and receipt times and persist downgrade requirements. A native
adapter supplies actual receipt times after decoding; it must not invent a
new lease by copying an old expiry or treating a successful TCP connection as
verification.

## Shared behavior and host effects

Use the existing presentation FFI for resume/EOF thresholds (`start_choice`,
`episode_watch`), play-intent resolution, occurrence-keyed queue windows,
content access, connection lifecycle, and persisted collection mutations.
Absence of saved progress is different from a failure to fetch it. A follower
cannot commit the leader's queue transition or watch progress. Native EOF is
an observation tied to the current media/session/occurrence; a timer reaching
an expected duration is not EOF. Queue transitions continue to use the
existing ordinary/companion playback authorities; this foundation does not
introduce another server playback protocol or claim a complete Swift player.

`ferrex-remote-core` supplies the authoritative remote models and the follower
acquisition implementation. The native boundary uses `RemoteContext` (stable
server identity, account, authority epoch, connection generation) and
`FollowContext` (plus session, owner revision, item and command). The lifecycle
mints authority and connection generations; untrusted frames cannot supply
those facts. Delayed socket replies or native callbacks with another context
are ignored inside the boundary. The native effect executor checks the same
context immediately before acting; queued effects cannot outlive revocation.

Roster application requires a matching authenticated Welcome, boot and a
strictly newer revision. Roster pages contain at most 256 devices and expose
total/offset/has_more. Every page request carries the boot and revision; if the
snapshot changed, restart the read. Keep the whole roster in Rust and never
merge two generations into one view.

Follower acquisition consumes actual fresh player observations mapped onto
the measured server clock. It returns mute/seek/play/pause/rate/fade effects.
Use the exported `RemoteClockHandle` for the existing bounded four-timestamp
clock mapping; boot and connection fences reject stale pongs. Its estimates
and `future` scheduling anchor are not native player observations. Timeline
projection and state-publication decisions are also exported from Rust.
Learning survives only as output latency facts; command ownership does not.
Do not pass expected server position as a native sample. Timer-only calls
cannot earn alignment proof, and stale callbacks cannot change a replacement
command. A completed acquisition can be best effort (`proven=false`); never
label it synchronized. The adapter emits factual State before the matching
Follow result on the same ordered link. A load-ready or seek acknowledgement
alone is insufficient. Cancel the handle on authority or command replacement.

## Watch parties on the remote link

A device-bound link advertises `Hello.party_version = 2` and uses
`Intent::Party` after an authenticated Welcome. The server negotiates version 1
with older clients. They keep the single-title contract and cannot join a
version 2 room. A current client can join a version 1 room. A missing or
unrecognized Welcome version disables parties. Only requesting or participating
links receive party events. The ordinary playback session, account roster,
private queue, output ownership and handoff receipts retain their meanings.

A room has up to ten authenticated screens, including several devices on one
account. Use `Open` to invite people while browsing, or `Create` to pause at
the host’s current movie or episode. The host shares a six-character code.
Other devices on the same account may discover the room by device name.
Only the current host receives the code. Keep it out of logs, history and
persisted preferences. Members share display names, platform labels,
room-local seat IDs, host status and readiness. Device names stay private
to the account.

Each screen needs `media:stream` and either `sync:create` as host or
`sync:join` as viewer. The server resolves the exact typed item and file at
admission, on reconnect, every minute and at each programme change.
Include disconnected seats within their grace period in the access check.
An asynchronous selection must still match the audience when it commits.
Each player obtains its own stream and records ordinary progress.

The server owns the programme. A room with no media has a paused clock and
no occurrence. Every new play has a unique occurrence, even on a repeat.
`Find` returns private pages of up to twelve results. Any participant can
append to the 32-entry queue. Each entry has its own ID. Titles a new viewer
cannot access stay hidden. Only the host can reorder or remove entries
against the current queue revision, start a selection or stop playback for
everyone. Stop drops the current occurrence and channel, retaining the queue,
members and code. End closes the room.

A channel choice names a saved definition and revision on the selecting
account. On tune, copy the remaining finite lineup or the protected personal
turn and available forecast. Keep the cursor in the room. Recheck the
definition, owner’s presence and audience access at each turn. Channel IDs,
tickets and personal cursor writes stay out of the shared playback path.
The rest of the party queue follows the channel. A blocked advance returns
the room to idle and retains the queue.

Use `PartyClient` for pending requests, cancellation and reconnect under the
same authority. Fence loads by account, link generation, room, occurrence
and exact target. Back sends `Watching(false)` for that occurrence. It
releases this screen’s renderer. When every screen
is browsing, pause the shared clock at the last position. `Watch` waits for a
matching `Watching` acknowledgment before opening the new delivery. Cancel
retires that request, so a late acknowledgment cannot reopen the player.
A new occurrence loads on every member screen, including
browsing screens. Only native end-of-file for the current occurrence can
trigger automatic advance. `Finished` names the revision at which the title
ended, also if it is sent after a reconnect. If somebody used the controls
since, the end counts only if the title is over by the shared clock too.
Otherwise that screen is browsing, on a channel only while another one watches.
A newer seek, pause, stop or explicit selection supersedes a pending advance.

Play, pause and absolute seek compare the transport revision and establish a
new anchor on the remote server clock. The host may restrict controls or
transfer hosting. Ordinary remote control uses the target member’s permission.
Leave before handing playback off. Audio, subtitles, gain and volume stay
local. Screen health describes playback and never changes the transport.
Buffering on one screen leaves the other screens running. A screen that
loses the control connection keeps its authorized output at normal speed
if the room was playing. It can reclaim its seat on the same boot within
30 seconds. Apply the latest state on return, including a pause, a changed
occurrence or the end of the party. Loss of authority still stops playback.
Host departure promotes an eligible screen, preferring
one still connected. A room ends when empty, without an eligible successor
or after 24 hours.

Rooms outlast the server. The hub reports each changed room, and each playing
room once a minute. The shell stores them in `watch_parties` without waiting,
and writes every room once more as the server stops. A new server restores the
rows before it admits a connection and holds every seat for two minutes. A
device that asks for the same code or channel meanwhile gets its seat back. One
that asks for another room gives the held seat up. So does one that asks for
nothing within 30 seconds of its connection.

A restored clock stands at the last stored place. The first returning screen
that is past that place sets it, no further than the film could have come since.
Without such a screen it starts there once a screen reports that it shows the
film. A group on a presented channel waits for the same device to present it
again, by its return or by opening the channel anew. Somebody else who opens
that channel, or the same account that opens another private channel, waits up to
30 seconds for the first screen of the group to return. Then the group ends.

From party version 8 on, a client that meets another boot keeps its output and
sends `Return` instead of `Resume`. Feed `PartyInput::Place` before every
`Welcome`. The client repeats the end of a title that led to nothing before the
restart. A restored room can have lower counters than the client remembers.
`PartyStep.restart` says once what became of the party. `Kept` changes nothing
for the player and is no news to the viewer. `Lost` releases the player without
a pause and opens no panel, and the viewer learns that the party has ended. A
newer client takes the second path with an earlier server. An earlier client
still pauses, and its seat is free as soon as it connects.

Playback goes on through a restart, so do not announce one. Say that the server
is restarting, or that playback waits for it, only while the picture stands
still or a title cannot begin. Take the words back as soon as it plays.

Every API answer names the same boot in `X-Ferrex-Boot`. An app that closes its
link while nobody is in a party learns of a restart from it.

An access check has three answers. Only a refusal takes a seat away. A check
that fails or takes too long is repeated every five seconds, and the seat
stays for up to five minutes. A party or a group on a channel that cannot look
up its next title asks again every second, through any screen that is
connected, and stops after 30 seconds. On a presented channel nobody loses a
seat because the presenter is away for a moment, or has gone on before its
player reports the next title. That group ends 18 seconds after the last report.

Each ordinary viewing keeps its authenticated device, delivery, revision and
command receipts. The ledger records one qualifying completion per account
per occurrence. Only creation adopts an already playing delivery. Joiners and
new occurrences open fresh deliveries. During replacement, carry the pending
load through retirement of the previous delivery and installation of its
successor only while the exact attempt, target and renderer still match.
Associate Begin with the same play
before and after its commit. A retry of a departed delivery stays with its
previous play. A delayed observation for a prior solo
viewing stays with that viewing, even for the same file. If a transition beats
a terminal HTTP observation, the server recognizes the exact departed delivery
for 30 seconds. This association is in memory. The ledger still honors a
committed receipt after the window. A clock or seat alone earns no progress.

Feed `PartyFollower` fresh observations from that screen only. A paused join
or deliberate jump can briefly use handoff acquisition. During playback,
withdraw temporary corrections on starvation, stale samples or an uncertain
clock. Wait for sustained native progress before correcting drift again.
Use the contiguous buffer ahead when available. Back off on a low buffer
and allow it to refill before skipping ahead.
Fine outputs adjust speed by at most 3% while audible, then measure again at
normal speed. A large miss can trigger one seek followed by a cooldown.
Coarse players follow by play, pause and seek and report best effort. Send
readiness changes for the current transport revision. Restore temporary rate
and gain on every exit, including failed load, link loss and authority replacement.

## Retry, uncertain outcomes and recovery

Persist the original operation identity and exact payload before sending a
mutation. Retrying an ambiguous send retains that identity; minting a fresh ID
would create a second operation. A transport failure after dispatch is not
proof of rejection or completion. Reconcile through that protocol's outcome
or remembered-receipt mechanism. HTTP method alone is not an idempotency
contract: even a GET playback ticket creates a credential, and asking how to
play a film again after a lost answer opens another stream. The question names
the one it `replaces`, and the server ends what nobody fetches from.

A server that restarts is away for about a minute, and an episode can end just
then. So playback asks again by itself after no answer or half of one. The
desktop also does so after 401, 408, 425, 429 and 5xx other than 501. The other
apps tell the viewer of such an answer instead.
Send the same prepared request after pauses of a few seconds, and at once when
the connection is back. The next title begins after the last report of the
previous one is decided, so both outlast the outage. Offer the viewer a retry
only after two minutes. A refusal counts at once and is not repeated.

A proxy in front of the server answers 502, 503 or 504 while the server is
away, and so does the local end of a direct connection. The server itself puts
`X-Ferrex-Boot` in every API answer. Such a status without the header therefore
means that nobody answered: report it to the connection lifecycle like a lost
connection, and still give the answer to the caller. Once the lifecycle says
`AuthorityRestored`, a page reads again what it could not read. It repeats
neither a refusal nor a write on its own.

A channel keeps playing while a checkpoint has no answer. The command that
nobody answered goes out again as it was, before any other, and the next title
waits for it. A receipt for it can say `directive_current: false` with no
directive after a pause, an exit or the last title. That confirms the command.

Remote intents keep the original `IntentKey` (authenticated controller plus
UUID), independently of socket/hub restarts. Play session identity is derived
by Rust's `play_session` from that key. Per-boot command IDs remain separate.
`IntentWait` owns the original deadline: Accepted and retransmission do not
extend it. Only a matching factual Loading report can extend the load bound.
The native wait handle retains the original intent payload and provides the
same `frame` after reconnect, without extending the deadline or changing ID.
Consume terminal callbacks once, preserve immutable receipts, and never
reinterpret a timeout as proof that a native effect did not occur. After
restart, reconcile a persisted pending intent under its original identity;
never reuse a previous process's monotonic timestamps as the new clock.

`remember_execution` records actual native execution and excludes intermediate
prepare/follow/discard phases from whole-operation completion. Native adapters
must retain command receipts independently and apply the existing ownership
checks before execution. Persisted recovery belongs to the identity/lifecycle
host port. The shared boundary does not write secrets or execute network,
player or storage effects itself.

### Watch history, progress and collection edits

Keep recoverable writes under the verified server identity and UUID,
account, device, login scope and access grant. Recheck live authority before
each send and before showing an answer. Token renewal and a library scan
can preserve a grant. A different account, server, policy or permitted
library set cannot inherit it. Store no credentials in the journal.
Serialize dependent actions on the same title, including manual changes
and playback. A deferred retry on one title need not stop another.

The [watch API](../crates/ferrex-api-types/src/domain/watch/mod.rs) and
[watch handlers](../crates/ferrex-server/src/handlers/users/watch_status_handlers.rs)
use these paths under `/api/v1/`.

| Action | Request | Recovery rule |
| --- | --- | --- |
| Begin ordinary playback | `POST watch/viewings` | Keep the logical movie or episode, command UUID and resume or replay intent. Retain the returned device, canonical media and delivery binding intact. |
| Report a confirmed sample | `POST watch/viewings/{viewing_id}/observations` | Give each observation a command UUID. Match its receipt to that UUID, viewing and event sequence. Advance the expected viewing revision from the receipt. |
| Read a global badge | `POST watch/global/query` | Request version 2. Keep the item's revision with the reviewed state. Read ordinary progress separately for Resume. |
| Mark watched or unwatched | `POST watch/commands` | Send a version 1 command with the reviewed item revision. Require a committed receipt matching the action and item. A revision conflict requires a fresh review. |
| Check ordinary progress | `GET media/{id}/progress` | A successful response with `data: null` confirms absence. An ordinary completion can instead have zero position and duration. |
| Clear progress | `DELETE watch/progress/{media_id}` | Compare a fresh read with the reviewed row before sending. A 204 confirms success. After possible delivery, read back and ask for review if a row remains. |

The [watch ledger](../crates/ferrex-core/src/database/repositories/watch_status/ledger.rs)
can return a remembered result for the original command. Reuse the entire
request after a lost reply. A superseded Begin can require reconciliation.
A changed delivery, revision or engine generation cannot be repaired by
minting a new observation ID. Stop and EOF close the delivery. Marking
unwatched clears ordinary state while preserving past completion counts.

A library rescan can change the canonical movie or episode behind a logical
ID without changing the displayed revision. Before sending a queued mark,
use the global query to verify the original canonical key. Keep the reviewed
revision even if the new read shows a higher one. The ledger looks up the
original command receipt before comparing revisions. If the key changes
after possible delivery, keep the result unresolved until the original
title can be verified. The command has no canonical key condition, so a
mapping change between verification and commit remains possible.

Identified writes require initialized watch state and a canonical key.
Keep an initialization refusal pending. A legacy progress POST has no
equivalent receipt. The [PIN route policy](../crates/ferrex-server/src/handlers/users/auth/pin_session_policy.rs)
allows ordinary progress reads and clear, but omits the identified viewing,
global query and command routes and collection edits.

Clear can remove ordinary completion. It has no command ID, revision
condition or receipt. A shelf refresh can fail after the deletion commits.
A preflight read cannot exclude concurrent changes before DELETE, and a
readback cannot distinguish two identical rows or establish who removed one.

For [collection authoring](../crates/ferrex-server/src/handlers/collection_authoring.rs),
retain the operation UUID, kind, optional collection UUID and exact JSON
bytes for `create_browse`, `update_browse` or `save_edits`. Let the shared
codec correlate the payload hash and result. After an uncertain submission
use `GET collections/authoring-capabilities`. By default, look for a receipt
with `GET collections/authoring-operations/{operation_id}`. A missing
receipt can leave the edit unresolved indefinitely. Only when
`terminal_operation_resolution_v1` is advertised can the client read
`GET collections/authoring-operations/{operation_id}/outcome` and offer
`POST collections/authoring-operations/{operation_id}/resolve`. The latter
can commit the original edit or record a terminal rejection. Require a
fresh user decision for that POST. Never infer consent from reconnect,
relaunch or a status check.

## Evidence boundaries

The existing `fixtures/remote` corpus is used by Rust and Android. The client
data layer's corpus is `crates/ferrex-client-core/fixtures`, rendered from
the server's types with serde_json as the handlers render them. The iOS client
test bundle embeds it (`AppTests/Data/ClientCoreCorpus`, kept equal to the
fixtures by `wire_contract`) and decodes it through the exports and the Swift
reads that use them; Android's parity tests read it in place. The Swift and
Kotlin contract tests of the exports themselves (`mobile/ios/Tests/ClientContracts`,
`mobile/android/connectivity-ffi`) embed small hand-written bodies in the
handlers' shape. Foreign
bindings and Swift replay must consume that corpus, including omitted/unknown
fields and failed acquisition traces, rather than generating Swift expectations
from Swift logic. Source checks, foreign binding compilation, simulator runs,
and physical playback synchronization are distinct evidence. Passing a replay
never establishes AVPlayer timing, background delivery or physical iPhone
synchronization.
