---
title: Story replay and portable edit protocol
description: Build player controls for protected replays and exchange versioned scene instructions between libraries.
sidebar:
  order: 8.5
  label: Story and portable edits
---

[Story](/start/story/) has three independent clocks. The movie or episode
owns ordinary watch progress. Protected replays run briefly on a private
clock. A full edit has a durable position on its own timeline. Replay
frames never establish that a viewer has watched the source.

## Server opt-in

Story is experimental. Set `experimental.story = true` in `ferrex.toml`
or enable **Settings → Experimental → Story** in the server console.
The default is off. While off, all Story routes return 404 and the
authenticated content access response includes `x-ferrex-story: off`
so clients can hide shortcuts before opening a video. Older servers
omit the hint. A successful source request still determines availability
during playback. Switching it off cancels preparation and expires temporary
replays. It preserves viewer choices, played ranges and saved edits.
Re-enable the service for a viewer who needs to export or erase their data.

## Player integration

Use the current device login and content grant. All paths below begin
with `/api/v1/story`. JSON replies use the usual `ApiResponse.data`
envelope. The Rust wire types live in `ferrex-api-types/src/api/types/story`.

A full login can read `GET /settings` and turn off Story from account
settings even after losing library or streaming access. Both `GET` and
`PUT` return the account's `enabled` flag. Keep the confirmation bound
to that login and server. A failed write can have an uncertain result.
Check the status again before offering another change.

1. Call `GET /source/{file_id}` for the exact file playing. Hide Story on
   older servers that lack this route. The reply includes `enabled`,
   `can_manage`, `pause_context`, `tools` and an opaque `revision`. Do not reuse a revision across
   users, servers or enrollments.
   Compare the opaque `file_revision` across enrollment changes. The
   account revision may rotate on a confirmed toggle only if both file
   revisions are present and equal. A changed file revision, even
   during that toggle, means the video must be reopened.
   If the server rejects a previously valid revision, stop collecting
   until playback reopens. The old decoder might still hold a different
   version of the file.
2. With a full login, send `PUT /settings` with `{"enabled":true}` after
   consent. Reload the source. Disabling Story deletes the viewer's
   coverage, recovery points and saved edits, including checkpoints. Ask before erasing.
3. Observe successive, confirmed positions while the original is
   playing. Split the evidence on any discontinuity, seek, buffering,
   backgrounding or change of rate. Send `POST /coverage` with
   `file_id`, `revision` and an array of `spans`. Each span contains
   `start_ms` and `end_ms`, including its start and excluding its end.
   Send at most 32 spans of 100 to 120,000 ms per request. A missing
   observation leaves a gap. The server trusts the viewer's own client
   to report playback accurately. History is never a permission grant.
4. Pause the original, keep its exact file, position, track preferences,
   rate and prior pause state, and finish the last report. Send
   `POST /preview` with the file, revision, `position_ms` and a mode
   of `callback`, `recap`, `thread` or `recent`. A thread can take an optional
   `query` and the previous page's `next_offset`. Keep the playhead and
   query fixed across pages. `language` prefers a dialogue track and
   `audio_language` requires a matching program soundtrack for every
   clip in a personal preview. Use the observed language, including an
   automatic selection. Do not carry a stream number across files.
   With no language tag the file default still applies. If the language
   changes during preparation, discard the result. A missing match
   returns `audio_unavailable` with no reel. A saved edit window with
   an unavailable requested language returns 422.
   With a null `reel`, the server may supply a `reason`. For
   `no_coverage`, suggest watching with Story on. For `no_dialogue`,
   offer a recap. For `no_recent_line` with usable dialogue, suggest
   playing through a line and retrying within 15 seconds. Check the
   current track before suggesting this. A personal `callback` with `no_match`
   may include `suggestions` as described below. Otherwise keep the
   player in place. None of these distinguishes skipped material from
   a scene that does not exist.
5. When `reel` is present, load a separate decoder. Request bytes from
   `GET /reels/{id}` with one inclusive HTTP range, for example
   `Range: bytes=0-32767`, capped at 512 KiB and the reel's final byte.
   Require a matching `206`, range, length and MP4 content type. Never
   pass the user's bearer token to an untrusted renderer or follow a
   redirect to another origin. The initial reel is valid for up to ten
   minutes. Recheck access periodically even if all bytes are buffered.
6. Discard all late work after Back, a changed load, sign-out or a
   replacement grant. At the end of the replay, restore only the same
   ordinary selection. Keep temporary decoder events out of the ordinary
   EOF handler, history writer, queue and transfer machinery.

The desktop player keeps the original native worker paused throughout
the detour. Its generation, event sequence and viewing binding remain
intact. A temporary worker borrows the presentation surface for one
window. Vulkan releases the paused renderer’s images before lending the
surface and checks the device and color profile again on return.

A playback PIN can use an enrolled account's protected replays. Managing
Story and opening or modifying saved edits require full sign-in.
An unavailable or changed source, a revoked grant, an administrative
stop or expired media should end the replay. After a server restart,
resolve a new source and request a new reel. Never retry a failed reel
read against the full source URL.

## Manual replay and finding a place

Offer **Find my place** only after a positive `X-Ferrex-Story-Tools: 1`
on this login's authenticated content access response. Use `tools` on
the current Story source for **Replay exchange**. Treat an absent flag
as false. The operator gate, stream permissions, source checks and
administrative stops apply to both. Neither control turns on Story
history. Both are local solo playback actions.

### Replay exchange

Send `POST /exchange` with `file_id`, `revision`, `from_ms`,
`position_ms`, optional caption `language` and optional `audio_language`.
Bound the request to at most 30 seconds of consecutive foreground
playback on this decoder. End at the last confirmed playing sample
at or before the pause. Drop the local window on a seek or loss of
visibility. Never submit it as a coverage report for an unenrolled viewer.

The result has the preview shape. Accept only one continuous clip on
that clock. Omit trailing silence after the last completed line, keeping
a short reaction. Inspect `reason` on a miss. Distinguish a quiet stretch
(`no_dialogue` or `no_recent_line`) from `no_text_track`,
`dialogue_disabled`, `subtitle_unavailable` or `audio_unavailable`.
Offer ordinary rewind and a way back. Reserve a retry for temporary
errors. An exchange isn’t a source for a saved edit.

Park the original before starting a protected decoder. Select captions
and wait for confirmation before releasing its clock. Avoid displaying a
menu over the subtitles. Return on Back or end of replay with the
parent's original running state, audio and subtitle selections.

### Silent pictures

On phones use the title’s overflow menu. Opening the page or the menu
doesn’t request previews. Start reading when the viewer chooses **Find
my place**, and show the instructions before revealing any picture.
Keep **Cancel** available while loading. A retry stays in the picker.

1. Resolve the primary detail action against the current account, file
   and detail visit. Keep an optional old resume point in memory for this
   viewing. Use only the same library, series and regular episode order.
   On a fresh series, offer an explicit forward pass by episode.
2. `GET /anchor/{file_id}` returns an optional `anchor` containing
   `file_id`, `file_revision` and `position_ms`. Check the selected
   edition and resume limit. The point can be in an earlier episode.
   Treat a missing point as ordinary. Only an enrolled profile can
   replace it with `POST /anchor` using `file_id`, the current account
   `revision` and `position_ms`. Coalesce deliberate local gestures.
   Exclude automatic playback, stop and remote synchronization.
3. `POST /places` accepts `file_id`, optional `language` and optional
   exclusive `limit_ms`. Cap the resume file at its saved position.
   The response has `file_id`, `file_revision`, `duration_ms` and up to
   480 ordered `marks`. A mark has `start_ms`, `still_ms` and a kind of
   `chapter`, `dialogue` or `interval`. Its picture precedes the next
   mark and the exclusive limit. The server can select a nearby indexed
   keyframe in this interval without moving the playback entrance. It
   uses the file’s existing inspection, checks presentation time and
   falls back to a precise read if decoding the keyframe misses. A timed
   step makes no claim about where a narrative scene begins.
4. For a picture, `POST /still` with `file_id`, `file_revision` and
   `position_ms` set to `still_ms`. Expect raw `image/jpeg`, up to
   512 KiB and 960 × 540. Keep a small memory buffer for this visit.
   The players decode up to three pictures ahead in order. Reuse an
   in-flight read on a step and request only the final mark on slider
   release. Never put a frame in the artwork cache. Discard late reads
   on a visit or account change. Retire old pictures on a changed file
   or access refusal, even on a speculative read. During a scan, advance
   only after the preceding picture has been visible for its full
   interval. Stop at episode boundaries during a pass through moments.
5. On the first unfamiliar picture step back one, then await explicit
   confirmation. Only **Play from here** sends `POST /recover` with
   the selected mark’s `start_ms` as `position_ms` and the same file
   and file revision. Require the verified point in the reply before
   initiating ordinary playback. Cancellation while browsing has no
   write path.

For enrolled accounts the recovery transaction replaces the single
per-title anchor and masks previously played time at and after the
selected point from normal Story evidence. Alternate cuts and later
episodes are included. Fresh coverage restores only the intervals
actually replayed. The request leaves ordinary history intact. Starting
the selected video then follows the usual progress rules.

## Pause suggestions

Use `pause_context` on the **source** as a capability flag. If it’s
absent, keep the existing manual controls and skip the new requests.
A suggestion while Story is off can invite the user to opt in. It must
never enroll them, collect intervals or read dialogue.

For a settled solo pause with Story on, flush the last played interval
and send `POST /context` with the same body as a personal `callback`
preview. Omit `query`, keep `offset` zero and use the actual playhead
and track preferences. Debounce brief pauses. Keep the result private
and short-lived. Discard it when the location, language, consent, grant
or file changes. Keep the preference for hiding these cards on the
device. Opening Story explicitly can still ask for context.

The response describes this particular pause. It contains no URL,
replay ID or durable authorization. This read has its own bounded
reservations and never starts a conversion. A manual preview checks
the viewer, file, eligible material and current position again.

- `line` is the last complete spoken line near this position. `earlier`
  is a quote from the actual matching setup. Show its original
  `source_ms`, and `season` and `episode` when present. No quote exceeds
  120 characters or 384 UTF-8 bytes. An authored link can be ready
  without text. Keep phrases, queries and quotes out of diagnostics.
- `callback`, `recap` and `thread` carry a miss reason or null if a
  candidate exists. `thread` describes inference with an empty query.
  A typed query can still work when `can_search` is true. Use
  `suggestions` for ambiguous callbacks and `threads` to browse.
  A pause card needs a saved link, a specific
  match from another episode, or a one-visit option with no coverage.
  Consider an inferred match only if the current line ends in a
  question and the earlier line is a statement. Require the same
  two-word thread, another shared content word and at least two
  distinct content words absent from the last three fully watched
  lines within 15 seconds. This offers a source without claiming it
  answers the question. Reject partial lookups
  and clipped quotes. Omit one-visit additions from matching on pause.
  This text filter cannot verify narrative significance. After one
  automatic offer, reserve further lookups for explicit requests.
  Keep short repeats and loose matches available in the menu.
  For an inferred match show only the episode, time and actions.
  A highlighted name can give away a connection even if the viewer
  already saw both scenes. **Read line** reveals the earlier quote and
  phrase on request, using the existing response. Validate the pause
  again before revealing it. Clear the reveal on a seek or resume.
- `dialogue` describes the current file only. Distinguish
  `no_coverage`, `no_track`, `unsupported`, `disabled`, `restricted`
  and `no_lines` when explaining an empty action. Leave manual actions
  available on a timeout, `unavailable` or an unrecognized response.
- `pause_thread` is an optional zero-based index in `threads.phrases`.
  Only promote an earlier quote with a valid index, both lines and a
  complete ordinary search. An absent index means that the search is
  for manual use only. The server withholds it for a one-visit lookup,
  same-episode repetition, close echoes and a phrase on its own.
- `earlier_unavailable` means an earlier lookup was incomplete. Offer
  a retry. Keep search, browsing and previously inconclusive matches
  available. A verified current-file gap or missing track still
  explains why a replay or current-line action cannot work.
- `recent_ms` is zero when a repeat would be unsafe. Otherwise send
  `mode: "recent"` in a preview. This uses one to twelve seconds at
  the end of continuous playback of the current file. A report can
  lag by at most 1.5 seconds. It resolves only the current file and
  skips subtitle reads. Personal recaps also omit subsecond cuts.

### A viewer can confirm earlier viewing

A full login on an enrolled account can give a limited confirmation.
Start unconfirmed on every new visit. Never turn an ordinary resume
point or a watched flag into reported playback.

- When `can_include_earlier` is true, ask before adding
  `include_earlier: true` to a context, callback, recap or thread
  request. After confirmation the server may include up to six earlier
  regular episodes of the same series and library, ordered by season
  and episode number. Ambiguous copies and shared files are excluded.
  The server resolves authorized files and durations. The current
  episode still requires recorded playback, including for recent replay.
  `includes_earlier` indicates whether extra material was usable.
  Fully covered episodes need no confirmation. For long, complete
  episodes without text, a recap can sample a late scene instead of
  the final seconds, which often contain credits. This heuristic
  leaves 10% of the duration or three minutes, whichever is shorter.
  It never moves a direct repeat or an in-progress movie recap.
  Clear that choice and any associated suggestions and pagination on
  withdrawal or when leaving the video.
- When `can_recap_movie` is true, present the actual paused time and
  ask whether the viewer has seen the film through it. Only a separate
  confirmation can submit a single `movie_so_far` preview, with no
  query, offset or episode option. Any scene before that position may
  appear, including previously skipped scenes.

Neither path writes coverage or ordinary progress. Both use the
original cut, a private replay and the same revocation checks.
They cannot seed an edit or expand a shared replay. The caller must
reconfirm for a different visit. A PIN session cannot opt into either.

### Entry from a title page

Bind an explicit **Catch me up** action to its local solo title,
account, grant and ordinary playback attempt. Use the existing Resume
selection or the next episode at the beginning. An explicit later
episode may offer a recap if earlier regular episodes exist, even with
no play history. An automatic series target requires prior progress.
Neither choice grants access to skipped scenes. Start that video
paused. Wait for the installed decoder to confirm the intended
position before requesting an ordinary personal recap. A different
selection, a user seek or a replaced login cancels that intent. No
Story lookup is needed to draw the title page. Empty coverage and
missing consent leave the player paused for a choice. Enrollment and
the temporary inclusion of unrecorded scenes need separate decisions.

## How scene selection works

The story repository resolves the authorized library and file, current
episode identity, enrollment and local filesystem stamp. It intersects
the current file with the playhead. Only earlier episodes from the same
series and library can contribute additional evidence. Each file keeps
its own multirange. A scene or caption that crosses a hole is ineligible.

To browse, send a preview request to `POST /threads` with mode `thread`,
no query and offset zero. Display the returned `phrases` only while
the account and source stay current. Send the chosen phrase as the
query in `POST /preview`.

A missed callback can offer literal searches from the last three
lines of dialogue within 15 seconds. Each term also occurs in
an earlier eligible scene. For scripts that can omit spaces, a
suggestion can contain two or three consecutive characters. A
suggestion makes no claim about why the term appeared there.

```json
{
  "reel": null,
  "reason": "no_match",
  "suggestions": { "phrases": ["envelope", "station"] }
}
```

Show these choices only for that combination of mode, reason and
absent reel. Accept one to three distinct nonblank labels of up to
96 UTF-8 bytes with no control characters. Never log the words.
If the viewer chooses one, start a `thread` at offset zero using
the word as its query. Back clears the choices. Shared replays
never return suggestions.

A personal replay may include `moments`, one per clip. A moment covers
the time from the previous `until_ms` (initially zero) to its own
exclusive `until_ms`, on the replay clock. Show the clip's `source_ms`
as a fixed timestamp on the original clock, with `season` and `episode`
if both are present. Never look up a title or fetch the source to build
this label. An absent list is valid. A nonempty list must strictly
advance and end at `duration_ms`. Intermediate boundaries use the first
whole millisecond of the next rendered scene. For example, a 750 ms
cut puts the next picture at frame 23 of a 30 fps replay. Seek to
767 ms. Copying the replay into an edit preserves the original 750 ms.

For a personal replay, locate the first moment whose `until_ms` is
greater than the current replay time. To advance, seek the temporary
player to that boundary if another scene follows. To go back, seek to
the start of the preceding scene, or zero from the first scene. Keep
the pause state. Never seek to `source_ms`. With no moments, a shared
replay or a full edit, leave these controls out.

When subtitle search is enabled, the server reads whole lines from
active, current tracks inside played intervals. For files with no
transcript record, `subtitles.story.embedded` and
`subtitles.search.embedded` allow an on-demand read of embedded text.
This covers up to eight recent files within six seconds. The language
allow-list, line limits and redaction rules apply. It writes no index
and skips files with invalidated or purged tracks. Before showing a
line on pause, the server applies current redaction rules to indexed
text too. A settings change expires replays using temporary text or the
corresponding filtered index results. Full edits only use indexed captions.

The selector considers up to 64 files, 256 spans, 16,000 cues
and 4 MiB of dialogue. It looks for repeated names, phrases and pairs
of nearby words, even in a different order. A few English inflections
can match in pairs. Explicit searches still match the words you enter.
For a direct English identity question, prefer an unambiguous introduction
in previously played dialogue. Match a whole first name or both names.
The player shows the actual exchange. It has no cast list or face index.
Otherwise, a callback uses the first and latest earlier setup. A
name alone must point to a single scene. If one matching scene
contains a complete declaration of a name change or
code name, a callback can also include one earlier scene using the other
name. Both names must be capitalized and the declaration must fit one
played line. The selector recognizes a few English forms. It skips
questions, competing names and ambiguous earlier occurrences. It never
recursively follows a chain or stores an alias in the catalogue.
A thread follows occurrences in order.

A personal recap uses one uninterrupted stretch of recent playback.
It looks back at most 32 spoken cues and two minutes from the last
complete line in that stretch. Two adjacent lines take priority over a
lone closing line. A distinctive phrase inside the chosen clip can
bring in a single unambiguous earlier use. To cross into another file,
require independent support inside both clips. Count three distinct
shared content words or six shared characters for compact scripts.
A tie across files leaves one clip. Inside one film, up to three
additional links can follow different phrases. An unrelated file ending
never earns a cut by recency alone. Without readable dialogue, the
fallback is one recent stretch. Shared recaps still use the common
intervals and the group selection policy. The server calls no external
model. This matching can miss paraphrases and visual references.

The clip compiler rechecks the sources and exact intervals. Each section
contains at most 12 clips, 90 seconds and 48 MiB of media. A busy server
can decline compilation. Repeating a request can reuse encoded bytes
from an unexpired private replay for that login. The server first
selects scenes and checks access again. The file revisions, evidence,
cut points, audio language and captions must all agree. Each response
has a new lease. Shared replays use a separate buffer.

Backup and restore preserve enrollment, intervals, edit
instructions and checkpoints. They do not transfer open reels. After a
restore, a changed file stamp still makes previous evidence ineligible.

## Portable instructions

A `.ferrex.json` document contains a version, editions and instructions.
Indices start at zero. The example uses illustrative digests. Use an
export or `POST /edits/draft` to get real digests for your own media.

```json
{
  "version": 1,
  "editions": [
    {
      "work": { "kind": "episode", "series_tmdb_id": 3917, "season": 1, "episode": 1 },
      "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "duration_ms": 45000
    },
    {
      "work": { "kind": "episode", "series_tmdb_id": 3917, "season": 1, "episode": 2 },
      "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      "duration_ms": 60000
    }
  ],
  "instructions": {
    "scenes": [
      { "source": 0, "start_ms": 5000, "end_ms": 10500 },
      { "source": 0, "start_ms": 18000, "end_ms": 20000 },
      { "source": 1, "start_ms": 9000, "end_ms": 14000 }
    ],
    "order": [0, 2],
    "links": [
      { "trigger": 2, "requires": [1], "replay": [0] }
    ]
  }
}
```

The cut plays scenes 0 and 2 for 10.5 seconds. The separate link offers
scene 0 for up to 15 seconds after scene 2 finishes. The viewer also
has to have seen scene 1. A protected replay requires complete coverage
of all three. An empty `order` makes a callback-only collection.

- Write UTF-8 JSON with unique field names and whole numbers. Use
  milliseconds for times. Omit optional lists or send an empty list.
  A trigger cannot appear in its own `requires` or `replay` list.
  A file without a catalogue number can use `{"kind":"unknown"}` for
  the work and an explicit local binding for an exact copy.
- A manifest can reference up to 64 editions, 512 scenes, 512 entries
  in the order, 128 links and 12 hours of ordered playback. Each scene
  lasts at least 500 ms. A link can replay up to 12 scenes totaling
  90 seconds. Keep the document under 256 KiB.
- Supply local `sources` as an ordered array of `{file_id, revision}`
  bindings alongside `instructions` for a draft. Export only the
  manifest returned by the server. Treat identifiers and fingerprints
  as private information about the title.
- Send the manifest to `POST /edits/inspect`. An optional array of
  local file IDs in `files` resolves ambiguous copies. A catalogue match
  suggests a file. The server requires an exact SHA-256 and duration
  match for that edition. If two candidates exist, one must match
  exactly and the other must be a different cut. Two identical copies
  are ambiguous because they have separate playback histories. With
  three or more copies, specify the file explicitly.
- For a different cut, `POST /edits/align` compares local copies of the
  same work. Send `manifest`, the edition index in `source` and the
  target binding in `target`. An optional `original` file ID identifies
  the matching original. Show each proposed change for review. A gap,
  ambiguous match or visual match without audio leaves `revised` empty.
  Each comparison accepts up to 256 intervals totaling at most eight
  hours. Each local copy must fit within four hours and 900,000 frames.
  Matching never copies playback evidence between editions.
- Save with `POST /edits` using a private `name`, the `manifest` and
  verified `sources`. A viewer can keep 32 edits. Use
  `GET /edits?file_id=…` to list for one video, `GET /edits/{id}` to
  export and `DELETE /edits/{id}` to remove one.
- To combine cuts on the same server, list accessible edits with
  `GET /edits`. Call `GET /edits/{id}/scenes` for a local draft.
  Map bindings to your new source indices and append the referenced
  scenes in `order`. This route omits links. It contains local bindings,
  so keep its response out of export files.
- To reuse the most recent personal replay, request
  `GET /edits/from-replay/{id}` with the reel ID during its lease. This
  returns a local draft from the exact intervals that played. It uses
  the same login and permission checks as the replay, plus a full login.
  No new planning or hashing is needed to copy the scenes. A shared
  replay, an edit window or a clip beneath the edit minimum cannot be
  copied. Leave the current draft unchanged if the request fails.

## Continuing a full edit

Opening the full cut can reveal unseen material. Require a separate
explicit choice. Call `POST /edits/{id}/window` with `include_unseen`
set to true, the edit's `expected_revision` and an absolute `start_ms`
on its own timeline. The reply may include less than 500 ms of preroll
when resuming near a cut. The same language options apply as for previews.

Persist `position_ms`, `reel_id` and `expected_revision` to
`PUT /edits/{id}/checkpoint`. The server checks the leased time window
and returns the new revision. Serialize writes and prefetches. A stale
writer gets a conflict and must reread the saved edit. Fetch the next
section at `next_ms`. Only confirmed playback updates the checkpoint.
The player can read both the current and the following section under
separate leases. A retry at the same boundary preserves the preceding
section, so a lost prefetch reply cannot prevent a final checkpoint
there. Fetch at most one section ahead.

To offer scene starts, walk the manifest's `instructions.order` in
order, including repeats. The first occurrence starts at zero. Add each
scene's length to find the next start. Compare the sum with the saved
duration before displaying the choices.

## A shared replay

While a party is paused, each screen sends `POST /together` with
`action` set to `join`, its `room` and room `revision`, `file_id`,
`source_revision`, `position_ms` and the same `selection` of
`callback` or `recap`. The server snapshots the exact active screens,
logins, socket admissions and paused occurrence. Reconnecting a screen
requires a fresh vote. It needs every vote within 45 seconds.
It intersects each viewer's watched times before choosing dialogue or
clips. Private callbacks and names never enter group selection.

Subsequent requests carry `id` and one of `poll`, `ready` or `leave`
as the action. Poll while waiting or preparing. During `loading`, open
the reel paused. Send `ready` on each pulse while the decoder is parked
and ready. During loading a `poll` withdraws readiness and a readiness
signal expires after three seconds. Refresh about every 400 ms. The
server checks each login and its host or guest permission again before
publishing a start time. In `playing`, follow `start_us` on the server clock.
Continue polling throughout playback. Stop on `no_match`, `ended`, a
different clock, a failed request or any change of room, login or grant.
Ten seconds without a heartbeat, leaving the replay, seeking or changing
the group can end it for everyone. The original party stays paused.

## Verification

The `story_navigation` server integration tests create their own short
videos and subtitle cues. Use a [disposable database](/developer/sqlx-postgres-workflow/)
and an FFmpeg build with libx264 and AAC. The tests create and drop test
databases through the disposable administrator connection.

```bash
./scripts/dev/sqlx-db.sh migrate
source .env.sqlx
DATABASE_URL="$DATABASE_URL_ADMIN" SQLX_OFFLINE=true cargo test --locked -p ferrex-server --test story_navigation
DATABASE_URL="$DATABASE_URL_ADMIN" SQLX_OFFLINE=true cargo test --locked -p ferrex-server --test story_navigation -- --ignored --exact hd_replay_preparation --nocapture
cargo test --locked -p ferrex-core --lib application::story:: -- --nocapture --include-ignored
cargo test --locked -p ferrex-transcode --lib story::
cargo test --locked -p ferrex-player-ui --features mpv --lib ::story::
./scripts/dev/story-playback.sh
./scripts/dev/sqlx-db.sh stop
```

The optional HD measurement generates a 1080p test pattern. It reports
preparation time for a 12-second replay, the time to request the same
scenes again and the time to read every byte through the test server.
It also requests all pieces out of order while preparing another cut
and checks that the earlier lease still works.
It excludes generating the film and opening the original.

The playback script requires libmpv. It builds the desktop test binary
separately and connects it to a short-lived HTTP server. The trial uses
an original two-episode exchange, a ticketed HTTP stream for the current
episode, a native decoder with null outputs and temporary client storage.
Both files default to Japanese. The English program audio changes
stream index between files. The trial checks English before and after
the detour. A separate HTTP test checks the decoded tone in each clip
and refuses a missing dub or one present only as commentary.
It seeks, sends an ordinary progress update, chooses a literal search
after an ambiguous line, plays a more specific callback, changes
captions and moves between scenes in a paused thread, returns early and
plays a saved edit across two windows.
It compares ordinary database records across the detours, then sends
another progress update and Stop on the same delivery. It does not test
physical displays, speakers or remote hardware.

A second trial launches two desktop processes with different users.
The test server holds their admitted WebSockets and supplies each
player with its own room snapshot and an initial clock sample. Both
decoders request a recap over HTTP, park until the common start and
play the five seconds both viewers have seen. The guest returns early.
The trial compares the first moving positions, checks that both original
decoders return paused and verifies that neither screen can read the
shared replay afterwards.

The core tests measure retrieval on synthetic dialogue. Half the questions
have no answer. For a requested callback, a correct replay must include
the entire labelled setup and no other scene. Precision counts correct
answers among returned callbacks. Recall counts them among all labelled
setups. Across the five controlled sets, the regression test requires
at least 90% precision and 45% recall. It also checks each set separately.

The same fixtures score unsolicited quotes and cross-episode recap cuts
separately. Neither may select a known distractor. An inferred cut has
to include the whole labelled exchange and return to the latest one.
Reversing the order of older episodes must keep the result stable.
A correct retrieval can still be obvious or unhelpful. Use independent
viewer review to judge that.

| Fixture | What it measures |
| --- | --- |
| `callbacks.tsv` and `holdout.tsv` | 104 initial cases and 100 independently written cases with two possible earlier scenes. The answer must be the same with the earlier scenes swapped. |
| `exchanges.tsv` | 100 conversations with two or three lines per scene, including cases where several speakers supply the clues. |
| `chapters.tsv` and `listener.tsv` | Two sets of 100 questions in ten fictional series each. Each question has ten earlier scenes with recurring characters and places. The answer must survive reversing their order. |

For the two-candidate suites, the tests also replace skipped lines
and future dialogue while keeping the played material fixed. The
replay, the reason for an empty result and the thread suggestions
must stay the same. The optional search measurement counts additional
setups reachable by choosing one of the offered words. It requires the
whole earlier exchange and no distractor. This is an upper bound on
what someone could find manually. It does not count as an automatic hit.

One further measurement puts all 200 earlier conversations from
`exchanges.tsv` into a single twenty-episode history before asking the
same questions. The labels do not cover every new pairing, so interpret
that measurement separately. Another times selection with 16,000 cues.
These tests cannot establish whether a real audience will find the
edit useful.
