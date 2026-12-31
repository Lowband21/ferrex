# Channels API

For viewing and editing, see [Channels](https://docs.ferrexmedia.org/start/channels/). For integration, start with [authoring](#authoring), [playback](#playback) or [client recovery](#client-recovery-and-device-local-handoff). See the [router](../crates/ferrex-server/src/routes/v1.rs) for the registered endpoints.

For a broadcast tuner, guide, recording schedule or timeshifted screen, use the [broadcast TV API](broadcast-api.md). The rest of this page describes personal and finite channels.

Reading, previewing and saving leave playback and watch progress unchanged. Channel playback starts after an acknowledged start or resume command.

## Visibility and playback

New channels and existing programmes start private. The owner can change
visibility without replacing a definition, creating a viewing session or
changing anyone's watch history. Readers can play a channel. Only its owner
can change its programming, artwork, archive status and audience.

- `GET /api/v1/channels/{id}/visibility` returns the saved audience and its
  own revision. Use that revision for audience changes, independently of
  programming and playback revisions.
- `PUT /api/v1/channels/{id}/visibility` uses the same
  [visibility request](collections-api.md#user-collection-visibility) as
  collections. Private and Public clear the selection. Shared replaces it
  with one or more other active accounts. Listing people and saving a Shared
  selection both require `users:share_with`. Channels also accept
  `channel_progress` (`shared` or `individual`). Omission preserves a
  published choice and defaults to shared when publishing a private
  channel. GET on a private channel returns the suggested choice. Existing
  publications retain individual progress until changed.
- The directory and list/detail definitions include `access` with
  `visibility`, `channel_progress` and `is_owner`. For a negotiated definition, look inside
  `definition`. List and detail responses may include `access.shared_bookmark`
  with the authorized `title` and `position_ms`. The directory already shows
  this in its current programme. A shared channel's per-account session is
  retained for individual playback. Do not use it as the group's preview.
  These fields do not identify a server account. An inaccessible
  channel is omitted from lists and returns 404 on direct lookup.

Public includes future accounts on this server. Each viewer must have the
necessary library grants. A finite channel publishes its accepted lineup.
Its original authoring inputs, source evidence, resume points and diagnostic
messages stay private. A personal channel checks live sources with the
reader's access. Individual schedules use the reader's watch state. A
shared schedule uses only the group's own turns and saved place. Make
each source collection available to every viewer.

Opening another person's channel creates no stored playback state.
Removing a viewer ends their participation. Archiving the channel ends
live playback for every screen and cancels pending joins.
Saved progress remains theirs if the owner grants access again.

### Joining live playback

On a link with party protocol 4 or later, request `WatchChannel` with the channel
ID and `alone: false`. Match the reply to that request before launching.
The server checks the current audience and media grants. Joining by channel
does not expose an invitation code or grant access to a device. Copies
added to an invitation party continue to use the party queue.

- `ChannelReady` returns the request to the local channel controller. It
  cannot authorize an unconfirmed move. The first viewer of a published
  individual channel or a legacy private player sends `ChannelPlayback` from the installed
  renderer. Guests follow its clock and never take the source ticket or
  change their own channel sessions. `alone: true` starts an individual
  session outside the group. After reconnecting, the presenter sends
  `ResumeChannel` with the current output for a fresh access check.
  `ChannelDetached` retires that broadcast.
- `Joined` with `programme.live` opens the exact file through the ordinary
  party player. This includes the first viewer when progress is shared
  and private screenings started with party protocol 6.
  Pass the admitted `programme.occurrence` as the `channel_occurrence`
  query parameter on `POST /api/v1/watch/viewings`, including retries.
  A stale or missing occurrence fails with `watch_channel_play_changed`.
  The server derives the policy from the authenticated screen and play.
  Use the room revision for transport. Send `ChannelStep` with the current
  occurrence and revision for previous or next. Guests following a
  published individual channel have no transport or navigation authority.
- `Refused` with `NoProgramme` means the shared schedule has no playable
  title yet. Leave personal playback untouched. The next explicit Play
  checks live sources for new titles.
- The shared run has its own durable occurrence and position. Library
  history follows the source policy at the time each viewer starts.
  Independent sources suppress library writes, including late playback
  observations after leaving the group. A room membership alone never
  marks a title watched.

### Private channels and devices

Use `party_protocol()` from the shared remote library in Hello. With party
protocol 6, a normal private Play by a host-capable account starts one
room. Each device has its own seat, including the first. The owner can
control playback from any of these seats. The party snapshot's `shared`
flag refers to transport permissions. The channel continues to use its
account session, with the source's existing library or independent policy.

The authenticated roster supplies a device group. Use `device_controls`
for both display and command validation. A destination needs a routing
version at least as high as the group's required version. The server
checks the current occurrence and exact file on Add and Move. Only a
matching device prompt can admit a routed player to a private channel.
An invitation or direct room lookup cannot do that. Move leaves the
source playing until the destination reports sync. A departure keeps
the room clock, occurrence and channel delivery while another eligible
screen remains. One registered renderer at a time checkpoints the account
session. A late Stop cannot overwrite a successor's position.

For navigation, use `live_channel_command` with the latest snapshot.
It binds the current room, occurrence and revision. The hub checks those
fields and the same action on receipt. The optional `next_turn` flag
offers `NextTurn` only while the current personal turn can be suspended.
A new screen can recover a committed step without advancing twice.

A v4 or v5 screen can still join an existing programme with Play. A v5
native presenter, explicit solo choice, or user without hosting permission
uses the local path. A standalone channel transfer retains its launch
and ownership checks.

### Play, move and solo playback

Home and the guide use the same **Play** decision. A private channel can
have multiple screens on its owner's account. Shared and public channels
also admit other accounts with current channel and file access. Join a
live presentation in its current state, including a paused presentation.
Shared progress always uses the group. The rest of this section covers
local players that receive an explicit `ChannelReady` decision.

A saved selection remembers a place even when its player has gone away.
With party protocol 5, the server also tracks the current player. After
checking for a live programme, use the matching `ChannelReady` reply
once.

- If this device already owns the selection, use the usual local command.
- For another device's selection and `idle: true`, send `acquire_idle`
  with the target channel, device, original command ID and expected
  revisions. The server rechecks the player under the same lock that
  changes ownership. An expired selection can resume at its saved cursor
  without prompting. A returning player or a concurrent start can still
  reject the request. Refresh and check for a group again.
- While another player is starting or reconnecting, show **Checking
  playback…**. The server checks for a new sample from that launch and
  gives a returning presenter priority. A confirmed active screen that
  cannot be joined can be moved with **Move playback here**. Check again
  with `alone: false` so the new player can host. Only a confirmed move
  can issue `take_over` against a live player.
- **Play on my own** requests `alone: true`. It keeps playback outside
  the group and grants no takeover permission. An older server omitting
  `idle` has never authorized an idle claim. A timeout, lost link or
  refusal grants no local start. Retry an uncertain command with its
  identical ID and body.

The server reserves a new ticket for 45 seconds during preparation.
A second screen can wait through this opening period. A cancelled or
abandoned opening triggers another access check. Waiting for an output,
checking access and rechecking presence share a 55-second budget. The
client stops waiting after 60 seconds and ignores late replies.
Once attached, the player renews its 24-second window every four seconds,
including on pause. Presenters already send their directive ID as
`ChannelOutput.launch`. Solo players send only `ChannelPulse` with
channel and directive IDs over the authenticated link. They disclose
no clock, position or media title. The server checks account, device,
channel, current generation and launch. A retained personal pause
keeps that launch while retiring the executable ticket. Exit and failed
delivery release the reservation. A lost process expires automatically.
A sample cannot create a reservation, change a revision or write history.

An older client can still join a broadcast using protocol 4. It does not
send a separate heartbeat for solo playback. Upgrade both screens for
reliable detection of a paused solo player. Old saved selections without
an associated player can be claimed after a fresh server check.

## Programme review in the clients

A guide row identifies a channel the account can access. Opening it reads the definition and
the saved viewing session, then resolves the referenced titles within the
current account's library grant. A current occurrence takes priority over a
preview. The guide can show a saved position without claiming a player is
still active. Home cards follow the same rule.

There are two kinds of programme.

- A **personal channel** rotates through sources. Its current turn is
  committed. Later turns are a forecast that can change with watch state,
  library availability and source revisions. Advertised episode selections
  belong to a canonical series with independent progress, including when a
  collection also supplies that series. Submit selections with their
  revisions for a new preview. A server that lacks the selection extension
  can only receive the ordinary preview when there are no selection edits.
- A **lineup** is finite. Its saved definition, the concrete order in an
  existing session and the user's pending changes to upcoming occurrences
  are distinct. A repeat of the same movie can have a different occurrence
  ID. Keep the occurrence ID through review, reordering and removal.

### Proposed lineups

A new authoring surface can use the same review and save flow as a manual
lineup. When the server advertises `proposal_authoring`, send the proposal
ID, its fixed library and policy, and the user's title for preview. The
handler resolves the signed-in user's accepted Lab selection and supplies
the IDs, locks and provenance to `preview_resolved`. Display the server's
result and save with its preview ID and a command ID after confirmation.
This review grants no playback authority.

- Preserve the source and provenance. A client that cannot edit a rule
  losslessly can still display the programme and offer a rename. Replacing
  the source requires a separate, explicit choice.
- Keep the original request bound to its saved definition during replacement.
  Clear the earlier preview. Send only the new manual selection or filter to
  review, without borrowing proposal IDs, provenance or locks. Restoring the
  source keeps the edited title and requires a fresh review of the original
  selection. The existing run retains its own required occurrences.
- On refresh, compare the library scope, source, policy and provenance.
  Match required selections by `source_media_id`. The episodes contributed
  by a required series may change, but the new lineup must include that
  series and keep all its episodes protected.
- In an active run, match by occurrence ID. A required occurrence can
  move but cannot be removed.

Channel Lab keeps review state per proposal for the signed-in page.
Preview requires a saved selection. A pending preview is invalidated when
the user edits the selection. A sent save retains its command ID and
preview ID even if a refinement starts or the preview later expires.
After an acknowledgement, retry verification with reads of the definition
and initial session. Signing out clears proposals and pending review state.

### Availability and expiry

Each personal forecast row belongs to one turn. Preserve its order,
progress policy and source. The scheduler marks a turn `partial` when
there are too few eligible episodes or the preview limit cuts it short.
Only the final turn with `has_more` can have reached that limit. A partial
turn alone never promises another episode.

For display, a withdrawal in either the committed turn or its adjacent
navigation record applies to the whole occurrence. Preserve its place,
suppress its identity and avoid local metadata and artwork lookup. A
different occurrence of the same movie remains independent.

Finite preview expiration uses Unix seconds. Personal preview expiration
uses Unix milliseconds. Native countdowns and save checks must use one
unit consistently. Expiry prevents a new save. A previous send with an
uncertain outcome still needs its original receipt or an authoritative read.

## Authoring

Authenticated routes use the normal `ApiResponse<T>` envelope and `ferrex_api_types::api::types::channels` DTOs. Owner identity comes exclusively from authentication.

- `GET /api/v1/channels/capabilities` describes supported limits. First version supports repeat `stop`, selected-channel-only advancement, one active device, explicit takeover (`takeover_supported: true`), and device-local channel handoff.
- `GET /api/v1/channels` and `GET /api/v1/channels/{id}` read definitions available to this account.
- `POST /api/v1/channels/preview` accepts a `ChannelPreviewRequest` with a title, primary `library_id`, optional `additional_library_ids`, source and policy. Sources are typed media IDs, executable collection filters or a server-validated proposal.
- `POST /api/v1/channels` accepts `{preview_id, command_id}`. The stored owner-bound preview expires after 30 minutes. Save copies its exact accepted concrete lineup; availability changes require another preview rather than silently substituting content. Identical request retries return the original result; reusing a command ID with changed payload is a conflict.
- `PUT /api/v1/channels/{id}` accepts `{preview_id, command_id, expected_revision}`. It changes the definition while an existing session remains pinned. Explicit Start of an inactive channel can adopt a newer definition, guarded by `expected_definition_revision`; Resume keeps its saved lineup.
- `POST /api/v1/channels/{id}/archive` accepts `{expected_revision, archived}`. Exit an active channel before archiving it. Archived definitions and session history remain stored.

Manual/filter scopes may span movie and TV libraries. The existing collection evaluator validates filters; unsupported operations such as `RandomStable` remain rejected. Series selections expand to available unwatched episodes, with in-progress entries first and otherwise season/episode order; specials are excluded. Round-robin expansion preserves a mixed selection instead of filling the lineup with the first series. Explicit episode selections stay exact. The limit is 50 concrete entries. Unknown durations remain unknown; no wall-clock airtime is invented.

The trusted proposal adapter additionally binds immutable authoring provenance and locked logical selections into the preview hash. The HTTP request cannot supply authoritative canonical rows. Locks propagate to episodes expanded from a locked series; tail edits can reorder them but cannot omit them. First Lab proposals remain single-library until their accepted authority explicitly supports more scopes.

## Playback

`GET /api/v1/channel-mode` returns mode and sessions, and `GET /api/v1/channels/{id}/session` returns one saved session. Restoring these responses never loads media. A persisted `playing` state records the last accepted command, not proof a player is alive; after restart the desktop requires explicit Resume.

`POST /api/v1/channel-mode/commands` accepts a command ID, expected mode/session revisions, optional expected definition revision, stable device ID, and tagged command. The command set depends on channel kind and negotiated capabilities.

With `item_navigation_version` 1, `PreviousItem` and `NextItem` address a delivery by ticket. On a personal channel, Previous follows delivered history and creates a new viewing. Next moves past one title without crediting completion. `SkipTurn` suspends the remainder for a later turn, even if the current title is the last one. Only the server decides where to continue.

A personal session reports `item_replay: true` while playback is retracing earlier deliveries. During replay, use `NextItem` to move forward. The server rejects `SkipTurn` until the schedule resumes. The flag is omitted outside replay. On older servers a `next_item` outside the current turn can also identify a replay. A replay may have no visible successor. Never use a forecast as a substitute for an actual navigation target.

Only an acknowledged `ChannelPlaybackTicket` can drive a channel load. Its directive ID is stable in the receipt; local delivery deduplicates it. Server generation and local engine generation are distinct. `lease_epoch` is optional and absent in v1. Ownership changes use the existing generation. The private renderer deadline only governs idle acquisition. Command device identity must match the authenticated device session's persisted client UUID; a payload cannot impersonate another active device. Legacy sessions without that mapping need device-aware sign-in before playback commands. Confirmed observations retain ticket, local generation and sequence; requested seek offsets are never recorded as if observed.

If a reply is lost, retry the same command ID, ticket and outgoing observation. Wait for the original action to settle before offering a second skip. An immediate retry returns the committed command receipt. Once later commands or logout supersede that receipt's mode, retry returns a conflict requiring refresh; it cannot reissue a stale load directive or roll the client back. The original receipt remains stored and its command ID cannot be reused.

Switch freezes the outgoing confirmed cursor. A123 → B60 → A resumes A at 123 seconds, independent of wall time. EOF follows the concrete mixed lineup, never the ordinary next-episode selector. EOF plus final watch observation, next occurrence, revisions and command receipt commit together. Duplicate/stale observations cannot advance another item. User Skip and Unavailable advance without manufacturing watch completion. Failed load pauses for retry/skip and writes no progress.

Pause/Switch/Exit can reuse the exact last acknowledged observation to apply a control without a second watch write. A different position at the same sequence is rejected. Existing ordinary watch policy is reused, including its below-threshold rewind behavior; channels do not define a second completion policy.

`ApplyUpcoming` accepts an ordered subset of future occurrence IDs and the session revision seen by the editor. It retains current/completed entries and position, preserves locked membership, and creates a new immutable lineup version. The persisted `has_started` flag keeps the current occurrence protected even after Exit clears its ticket. Empty channels cannot start; repeat-off exhaustion stops. Explicit Start after exhaustion begins a new occurrence cycle from zero; Resume does not silently repeat. Unavailable upcoming content enters a visible needs-attention state with an explicit skip option; v1 has no background retry loop or automatic replenishment.

Exit clears device ownership and fences late callbacks. Same-device process restart can explicitly resume its saved cursor. An ordinary Start or Resume from another device receives `channel_playback_owned_by_another_device`. The guarded `acquire_idle {channel_id}` and explicit `take_over {channel_id}` commands move ownership at the last acknowledged cursor. Each freezes the old owner, fences its ticket using the existing mode generation, retains occurrence and viewing identity and issues a fresh ticket to the new owner. Start and Resume never take ownership implicitly. Account-wide logout must call `PostgresChannelRepository::release_user_in_transaction` inside the auth revocation transaction when composing the lanes; the standalone `release_user` wrapper is also provided. This freezes the last acknowledged cursor, fences tickets and clears ownership without inventing a final watch observation. The independent channel lane does not change auth handlers.

A failed delivery may leave the selected session in `NeedsAttention` with
a current ticket. The iPhone guide can offer a confirmed skip for this
case. The read returns no executable directive. The private skip operation
checks the current grant, owning device, generation and session before
preparing a command with no playback observation. Only its correlated
response can authorize a load. Item navigation permits skipping a single
failed title. Setting aside the whole turn is available only outside a
replay. Without a usable ticket, refresh the channel or exit.

## Channel cards and Resume

A Home read with `sources_version=2&channel_resume_version=1` can return
`channel_slots` alongside `continue_channel_ids`. The latter still names
the channels in Resume order. Each slot supplies a channel ID, title, kind, session
ID and revision, saved position and optional duration in milliseconds.
`continue_index` gives the zero-based display index in the mixed Resume row.
Fill the remaining positions with the row’s media items in order. The row
limit applies to the combined list. When a channel appears in both Resume and
the optional Channels shelf, both use one slot. A shelf-only slot has a null
index. On older servers that omit slots, clients retain the original ID order.

When the owner chooses a channel poster or backdrop, its slot can include
the authorized artwork variant, image source and crop. The shelf uses the
poster and Resume uses the backdrop. If either is absent, the corresponding
card can use programme artwork. The slot never includes a playback ticket
or a pending upload.

Confirmed viewing updates channel recency. Saving a definition, issuing a
ticket, refreshing a forecast and replaying a receipt leave it unchanged.
Normal channel playback contributes to library watch progress and watched
counts. Direct movie positions and series episode choices have separate
Resume state. Independent sources retain their own progress policy.
For shared progress the slot shows the group bookmark. A confirmed sample
adds that channel to the viewer’s Resume row. Following another viewer on
an individual channel leaves the guest’s own channel slot untouched.

Slots carry no playback authority. Request summaries only for visible IDs
and use saved progress only when the summary’s session and revision match.
Opening a channel or starting playback still goes through the channel APIs.

## Storage and composition

Migration `016_channels.sql` adds private definitions/session aggregates, immutable lineup versions, expiring previews, per-owner mode and durable receipts. It does not convert collections or touch existing auth/watch rows. Do not renumber applied migrations; `015` is reserved for optional extracted r3 storage and `017` for Lab if needed.

The channel repository owns transactions and canonical metadata. `application::channels` is the pure transition boundary. `ferrex-model::channels` owns shared wire ticket/observation identity. Desktop API/client and authoring UI depend on that surface. The desktop bridge in `crates/ferrex-player-ui/src/domains/ui/channels/playback_bridge.rs` now delivers acknowledged tickets through `PlayChannelDirective` to the production playback path, guarded by the current channel epoch and active ticket. The desktop decoder fixture exercises native playback with generated clips and an isolated channel authority. The upcoming-edit fixture rejects playback commands while exercising changes to a run. Use a live account and target device to assess server and device behavior together.

Focused acceptance sources are `crates/ferrex-core/tests/channel_runtime.rs` (exact mixture, freezing, stale events, recovery, locks and failed loads), `channel_repository.rs` (real PostgreSQL persistence/ownership/idempotency/rollback), plus server route and client-controller tests. Run heavy checks only through the project build guard, with disposable database/XDG state; never point these fixtures at a real library or authentication database. The implementation handoff records executed commands and integration limits.

## Client recovery and device-local handoff

A watched threshold can update history while the episode is still playing.
Only the playback engine can report a natural end. For a channel, check the
decoder clock before normalizing a final sample to the duration or notifying
a connected controller. If both times are available and more than two
seconds remain, keep the same item available for retry. The tolerance covers
the gap between the final decoded frame and the container end. Never infer
an ending from a catalogue estimate, a seek target or elapsed wall time.

Android retains the launch and retries from the first short sample. On
explicit exit from a personal channel, it confirms the last checkpoint
when available, reports the failure, then releases the ticket. Each step
requires its own acknowledgement and the same delivery. Stop on a lost
receipt or a change of owner. Desktop and iPhone send `LoadFailed` without
an ending sample. An interrupted personal session
in `NeedsAttention` retains its current occurrence and viewing when
resumed or taken over, even after a late checkpoint. Exit still returns a
paused session and retires the ticket. The server remembers the interrupted
occurrence privately until the next successful delivery, including across
a switch to a different channel. Resuming from an ordinary saved position
can still advance when five seconds or 1% of the title remains. A zero
position always means the title still needs to play.

Playing checkpoints are throttled to ten seconds, with an additional confirmed sample on pause and completed seek. A failed Checkpoint is droppable and never reserves the next control. CompleteItem, SkipTurn, finite Advance and Exit retry the exact command ID and immutable payload after 1, 2 and 4 seconds; a final failure exposes Retry / Skip / Exit inside the player. Error envelopes preserve `error.code`, `message`, HTTP `status` and `delivery`. `channel_retry` / `watch_retry` are rejected HTTP 503; an unconfirmed transport/commit remains uncertain. Android reconciles uncertain or restored records against mode/session revisions, and provides Discard and reload.

A remote Move of a standalone channel carries `Session.channel {channel_id,kind,title}`. The source executes Exit with its last captured observation, then the destination executes its own local channel Resume, preserving paused/playing intent and obtaining a fresh ticket. The remote wire never carries a ticket or turns the current item into ordinary playback. Cancellation suppresses the exact remote command's late native install; any committed cancelled channel is released without stopping a newer unrelated local player. Ordinary playback remains independent of channel ownership.


## Confirmed bulk watch marks

The personal capability advertises `bulk_watch_commands: true` beside
`manual_watch_commands`. `POST /api/v1/watch/bulk/preview` resolves
`{version:1,watched,scope}` without a watch mutation. `POST /api/v1/watch/bulk`
accepts `{version:1,command_id,watched,scope,expected_resolved}` and returns
`{resolved,changed,unchanged,ordinary_watch_revision}`. Scope uses `kind` plus
`id` for `series`/`season`, or `ids:[MediaID]` for `items` (1–500 input items).
Only permitted, available targets participate; episode copies are deduplicated.
Series excludes Specials; an explicitly selected Specials season includes its
available episodes. A changed resolved count rejects with
`watch_bulk_scope_changed`, requiring a new preview and confirmation. The count
binds cardinality, not immutable catalog membership. Every native bulk action
confirms that count, and unwatched explains that saved progress is cleared.

The whole target set, ordinary writes, canonical events/projection and exact
request/result receipt share one transaction and command ID. Retry preserves the
original ID/body. Known rollback retry exhaustion returns `watch_retry`, HTTP
503, delivery `rejected`. Bulk watched skips ordinary completed targets;
unwatched clears progress/completion and preserves lifetime counts. Bulk has no
Undo. Legacy series routes use the same atomic resolver. System shelves become
stale after the commit; other devices update on their next fetch.

Fresh native bulk actions require the capability for the current account/server
binding. An already-dispatched unconfirmed command keeps its exact recovery
request if capability information is temporarily absent. Aggregate Mark unwatched
remains available even when stored positions fall below Resume eligibility;
preview supplies the actual changed/no-op counts without changing Resume policy.
Desktop Ctrl/Shift and phone long-press selections resolve only their selected
Series through bounded authorized metadata/bundle reads, or current qualified
retained details, before preview. Expansion is complete, deduplicated and capped
at 500 concrete Items; selection/account changes discard delayed results. No
whole-library sync is required. Ten-foot unconfirmed recovery has a pinned footer
focus target reachable after Account in the top navigation; Back/Down returns to
content and Activate retries the retained request.
