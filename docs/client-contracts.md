# Native client foundation contract

This boundary is deliberately smaller than a full client SDK. Native adapters
own authenticated transport, Keychain/storage, suspend-inclusive clocks and media
players. Rust owns protocol decoding and playback decisions. Endpoint handlers
and their Rust DTOs remain authoritative; the table below defines the foundation
slice, not a replacement for every Ferrex API.

## Formats and authority

| Endpoint | Format and purpose | Authority |
| --- | --- | --- |
| `GET /api/v1/setup/status` | Setup status, auth FlatBuffers table where negotiated | Public setup only; never grants content access |
| `POST /api/v1/auth/device/login` | JSON `ApiResponse<DeviceAuthToken>`; native password sign-in | Password and the client's stable device identity; see device-bound sessions below |
| `POST /api/v1/auth/refresh` | Rotating session refresh, JSON (FlatBuffers `AuthToken` where negotiated) | Original refresh credential; keeps the login's device session; lifecycle owns single flight and durable publication |
| `GET /api/v1/native-capabilities` | JSON `ApiResponse<NativeCapabilities>` | Current authenticated account |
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
them, and rejects unknown enum variants.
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

The existing `fixtures/remote` corpus is used by Rust and Android. Foreign
bindings and Swift replay must consume that corpus, including omitted/unknown
fields and failed acquisition traces, rather than generating Swift expectations
from Swift logic. Source checks, foreign binding compilation, simulator runs,
and physical playback synchronization are distinct evidence. Passing a replay
never establishes AVPlayer timing, background delivery or physical iPhone
synchronization.
