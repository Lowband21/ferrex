# Native client foundation contract

This boundary is deliberately smaller than a full client SDK. Native adapters
own authenticated transport, Keychain/storage, suspend-inclusive clocks and media
players. Rust owns protocol decoding and playback decisions. Endpoint handlers
and their Rust DTOs remain authoritative; the table below defines the foundation
slice, not a replacement for every Ferrex API. The browse data the clients read
is the client data layer, described after it.

## Formats and authority

| Endpoint | Format and purpose | Authority |
| --- | --- | --- |
| `GET /api/v1/setup/status` | Setup status, auth FlatBuffers table where negotiated | Public setup only; never grants content access |
| `POST /api/v1/auth/device/login` | JSON `ApiResponse<DeviceAuthToken>`; native password sign-in | Password and the client's stable device identity; see device-bound sessions below |
| `POST /api/v1/auth/refresh` | Rotating session refresh, JSON (FlatBuffers `AuthToken` where negotiated) | Original refresh credential; keeps the login's device session; lifecycle owns single flight and durable publication |
| `GET /api/v1/native-capabilities` | JSON `ApiResponse<NativeCapabilities>`; its Home part is decoded by `ferrex-client-core` (client data layer) | Current authenticated account |
| `GET /api/v1/users/me/content-access` | JSON snapshot envelope, optional v2 verification lease | Current authenticated account and authorized corpus |
| `POST /api/v1/users/me/content-access/verify` | JSON snapshot request; JSON `ApiResponse<bool>` | Current authenticated account |
| `GET /api/v1/stream/{id}/ticket` | JSON playback credential response; with `transport=cookie_v1`, a renewable native cookie grant | Current session with access to that media |
| `POST /api/v1/stream/{id}/plan` | JSON playback-plan v1 request/response | Current session and media access; experimental server feature |
| `POST /api/v1/stream/{id}/transcode` | JSON start request/response | Same authority; capacity and media support may refuse |
| `DELETE /api/v1/stream/{id}/transcode/{session}` | Cancel that owned transcode session | Current authorized owner |
| `GET /api/v1/remote` | WebSocket JSON, `ClientFrame` / `ServerFrame` | A device-bound session's device identity, not client-supplied account claims; other sessions get 403 |

Native password sign-in is device login (PIN login and TV authorization also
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
sessions, and refresh keeps the device session; a password-only
`/api/v1/auth/login` session has none and is refused by the remote channel and
enrolment.

The route constants live in `ferrex-api-types/src/api/routes.rs`; the remote upgrade
is registered in the server's v1 router. Media planning lives in
`ferrex-model/src/playback_plan.rs`. Streaming credential transport is defined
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

## Client data layer

Each browse-data family has one decoder. Where it is `ferrex-client-core`,
neither app calls its exports yet: iOS adopts them in later changes, and
Android keeps its Kotlin decoders until it switches (below).

| Family | Wire | Decoded by |
| --- | --- | --- |
| Libraries, batches, bundles, detail records, images, auth token | FlatBuffers from `mobile/shared/schemas` | Each client natively, from the shared schema; the server computes library diffs |
| Home and the capabilities that choose its read; the library catalog index; a detail page's watch reads (item progress, series watch status, next episode) | JSON | `ferrex-client-core`, exported through `ferrex-connect-ffi` |
| Search, collections, channels, account, administration | JSON | `ferrex-client-core` as each family moves; still decoded per client today |
| Foundation JSON (the table above: sign-in, refresh, content access, stream ticket, plan and transcode) and `users/me`, media query and reference resolution | JSON | FerrexFoundation's Swift decoders and Android's own, for now; whether they move is undecided |
| Remote WebSocket | JSON | `ferrex-remote-core` |

`ferrex-client-core` is sans-IO. Hosts own transport, byte budgets, caches and
clocks; they pass a response's HTTP status, its `Retry-After` header as
received, and its body, and read projections back. It decodes with
`ferrex-api-types`, the server's own serde types, so a shape change is a
compile error on one side rather than drift between hand-written decoders. Only
projections cross to native code, never the serde types: UUIDs as canonical
lowercase strings, times as `i64` milliseconds, and collections in windows of
at most 256 items (Home's rows whole, channel IDs, index keys, a series'
seasons and episodes).

Each decoder takes the request it answers (Home's chosen read, the item or
series asked for) and checks the answer against it. What needs the session
(the server ID, the account's authority, the libraries it may read) the caller
checks; each decoder's documentation lists both halves. A refusal is a typed
`ResponseError`: its code is the server's reason token from `error.code`, or
from `error.message` when that is a token, and prose never crosses. Text
bodies, such as the watch handlers' refusals, are classified by status alone.

Android moves to a family after iOS: a Kotlin parity test against the corpus
first, then one revertible commit that switches to Rust and deletes the Kotlin
decoder.

### Response tolerance

The remote protocol rejects unknown enum variants (below), because both ends
ship it together through `ferrex-remote-core`. Browse responses differ: an
installed client must keep reading a newer server. Their tolerance follows
these rules:

- **It never loosens what the server accepts.** Every landing deploys the
  server, and the server deserialises some response types too, as request
  bodies or from its database. Such a shared type stays as strict as the
  server needs it, and the client documents its fallback. Examples: the index
  stamp (the next request's `expected`), `MediaID`, the Home suggestion
  enrollment (read back from the database).
- **A response-only type is as tolerant as the Android client it replaces.**
  Unknown keys are ignored. An unknown value Android reads as a string, or
  maps to a fallback, reads the same way: Home's row source and Channels
  configuration as unsupported, an unknown suggestions version as
  unsupported, an episode state as unwatched, a next-episode reason as
  unknown. An unknown value where Android's enum is strict fails the read:
  Home's row kind, row state and catalog status, an item's media kind, watch
  state and playback hint.
- **Known divergences from Android**, until Android switches. More tolerant:
  - a null progress percentage (the server's answer for a zero duration)
    reads as unknown, where Android's decoder fails; an absent one reads as
    unknown too, where Android reads 0;
  - the UUIDs Android checks are read in any spelling the `uuid` crate
    parses and re-emitted canonical, where Android requires canonical
    lowercase;
  - Android's lexical bounds on Home-shaped bodies (`HomeJsonBounds`: depth
    16, 64 keys, 2048 elements, 32 KiB strings, no duplicate key) are not
    mirrored, so only the byte bounds apply, and a duplicate key inside
    `data` keeps its last value on the families that read the JSON first.

  Stricter: where Android's decoder fills in a missing field (0, false, an
  empty list or map, none) or keeps any string, `ferrex-client-core`
  requires what the server's type requires, and the read fails. Among these:
  - a progress answer without `position`, `duration` or `is_completed`;
  - a series status without a count, its `seasons` or a season's
    `episodes`, a season without `key` or `is_completed`, an in-progress
    episode without `progress`, or a season or episode map key that is not
    a number (Android drops that entry);
  - a next episode, alone or in a series status, without `reason`;
  - Home suggestions of version 1 without `enrollment` or
    `recommended_row_keys`, and row sources of version 1 without their
    bounds;
  - an item's `poster_iid` or `backdrop_iid` or a resume channel ID that is
    not a UUID, and an `evaluated_at` that is not an RFC 3339 time;
  - a suggestions or row-sources version above `u32`, and more than 256
    recommended row keys.

  The server writes none of the stricter cases.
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
point. It checks four things:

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

Regenerate with
`FERREX_WIRE_CONTRACT_WRITE=1 cargo test -p ferrex-client-core --lib wire_contract -- --nocapture`
and review the diff. A check slot keeps its own copy of the tree, so the writer
also prints every file between `==== WIRE_CONTRACT` marker lines.

The test does not catch a change in what a handler chooses to send, and it bans
no dependencies: a unit test cannot see the workspace's resolved features. Two
ferrex-server tests turn client-core's restatements of the server into checks.
`infra::errors` classifies the server's own `AppError` refusals and the watch
handlers' text answers with client-core, and `handlers::native_capabilities`
parses each Home read client-core chooses from the server's capabilities with
the Home handler's own query extractor. The landing gate leaves ferrex-server's
tests out, so run them by hand: `cargo test -p ferrex-server --lib client_core`.

## Versions, optional fields and capabilities

API path version, capability schema version, remote protocol, content lease
version and product release version are separate. Support is negotiated from
these contracts, never inferred from a server release string. This foundation
supports remote protocol **1** and the existing playback-plan version **1**.
An unknown protocol/version is explicitly unsupported. A missing optional
capability means unavailable; it does not authorize an optimistic request or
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

## Retry, uncertain outcomes and recovery

Persist the original operation identity and exact payload before sending a
mutation. Retrying an ambiguous send retains that identity; minting a fresh ID
would create a second operation. A transport failure after dispatch is not
proof of rejection or completion. Reconcile through that protocol's outcome
or remembered-receipt mechanism. HTTP method alone is not an idempotency
contract: even a GET playback ticket creates a credential, and a lost
transcode-start reply does not authorize creating unlimited sessions.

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

## Evidence boundaries

The existing `fixtures/remote` corpus is used by Rust and Android. The client
data layer's corpus is `crates/ferrex-client-core/fixtures`, rendered from
the server's types with serde_json as the handlers render them. Its Swift and
Kotlin contract tests embed hand-written bodies in the handlers' shape,
because the iOS test bundle copies only the remote and presentation corpora.
Foreign
bindings and Swift replay must consume that corpus, including omitted/unknown
fields and failed acquisition traces, rather than generating Swift expectations
from Swift logic. Source checks, foreign binding compilation, simulator runs,
and physical playback synchronization are distinct evidence. Passing a replay
never establishes AVPlayer timing, background delivery or physical iPhone
synchronization.
