---
title: Playback markers and ordinary watch state
description: Bind optional navigation, late Resume and reviewed endings to the same playable file.
sidebar:
  label: Playback markers
  order: 8.6
---

See [the desktop controls](/start/openings-and-credits/) and
[reviewing a file](/operator/playback-markers/) for the viewer and
operator workflows.

## Two revisions

The selected file owns the presentation clock. A movie or episode ID
alone cannot choose a cut. `playback_marker_sources` rejects unavailable
files, disabled libraries, non-video collections and shared episode files
without an unambiguous clock. A private file observation includes the
path, size and, on Unix, device, inode and nanosecond modification and
change times. Check the observation again before publishing or opening
an edit.

The playback map has an opaque revision for optimistic editing and
response validation. The underlying file, media identity and duration
have a separate source revision. A metadata correction can change a
future viewing's finish point without invalidating the physical clock
for an already open delivery. Replacing the file retires that clock.
Timing corrections from a different cut cannot take effect on its
replacement.

## Evidence and publication

The regular scanner can stage a bounded chapter table before a catalog
ID exists. Thorough playback inspection can do the same from its open
header. Preserve the distinction between a known empty table and an
unknown table. Never add the private titles to public playback facts.

New and changed video rows enqueue coalesced work. Existing libraries
can be enrolled explicitly. A worker claims one row using
`FOR UPDATE SKIP LOCKED`. It releases the connection while inspecting
the file and can publish only with its current token. Replacement,
cancellation or lease expiry fences stale work. A failed job has four
attempts. A pause or interruption for playback preserves that budget.
Renewal runs alongside the publisher so it cannot block a transaction
that holds the same row. If one end of an episode fails, the other can
be reused on a retry of the same file observation. The normal playback
path never waits for a detector.

A season request carries the selected file, series and positive season
number. The server checks membership again in the same SQL statement
that schedules or cancels work. The season cost uses all eligible cuts
in that library, including files hidden by the current search.

## Scan progress

The web and desktop consoles use the same **Playback markers** page.
Library reads and maintenance replies return a snapshot. While that page
is visible, the console polls
`GET /api/v1/admin/playback-markers/libraries/{library_id}/status`.
The optional `files` parameter is a comma-separated list of up to 50 file
IDs. The handler checks library management permission and current access
to the requested library. It returns queue totals and only the visible
jobs plus the current file in that library. An active phase requires both
a recent worker observation and a matching unexpired claim. Lease tokens,
server paths, details from other libraries and decoder output stay private.

A poll does not reprice the catalog or acquire a decoder. It normally runs
every three seconds during work, less often while blocked or idle.
Separate request numbers fence late replies after a page change. The
console refreshes the full page on completion, once a minute while busy
and at most every five minutes when the queue stays idle. Request
timestamps distinguish consecutive scans with identical counts.
A draft, preview or open confirmation defers replacement of the page.

Use `failed=true` on the library request to filter file rows without
changing the total. The `pause` maintenance action takes a `paused` boolean
and changes only the pause setting. The `configure` action preserves the
current pause when an administrator saves a form opened before another
operator intervened. Earlier clients use `settings` for both operations.
The `retry_failed` action preserves
published results and active leases. The latest explicit library, season
and file requests each retain a total and a count of committed successes.
A success increments that count in the same transaction that removes the
matching job. Superseded or cancelled jobs leave a gap. The migration
counts only the remaining part of requests that predate this accounting.

## Interpreting evidence

A saved file map, including an explicit empty list, takes precedence
over the sidecar. A sidecar list takes precedence over named chapters.
Without an override, additional analysis can flag a possible intrusion
into an apparent roll. Uncertainty can withhold a shortcut. It cannot
certify a new destination. Treat the **observed** interval, **guarded**
interior and **permission** to use that interior as separate facts.

The Linux worker reads checked descriptors. It compares an episode
against at most eight nearby witnesses or examples per window. Each
episode gets one vote. New descriptors wake a bounded set of neighbors,
and cached rematches never enqueue another rematch. The disposable
feature cache is accounted in bytes per library. Pinned examples and
review decisions are separate from that cache. A transferred opening
requires a reviewed source, an independent verification on the target,
a live approval and library opt-in. A stale master or a reassignment to
another season suspends its transfers, including those already cached.
Inferred late scenes and rolls remain in **Playback markers**. Named credits can
extend the search for unexpected action or sound inside the existing
analysis window, including before the first legible text. No audio
sample or raw image is stored in a playback map.

## Ordinary client protocol

1. Start an identified solo viewing with
   `POST /api/v1/watch/viewings?cue_file_id={file}` and the usual
   `BeginOrdinaryViewingRequest`. Supply the selected physical file.
   The server validates its relationship to the media. Never send a
   proposed cutoff. A client omitting the selector retains existing
   progress semantics. For a protected cached bookmark, append
   `&cue_resume_ms={position}`. The server checks the stored sample,
   file, physical revision and current progress. An automatic Resume
   requires the exact value in `cue_resume_ms`. For a completed item the
   same request can return `cue_last_ms` instead. Only an explicit
   **Play from last position** may use that value. Reject a response
   with both fields. A missing confirmation leaves the presentation
   at its normal start. A file-aware start includes
   `completion_recorded` for that viewing and `item_revision` after
   retiring any earlier delivery. The item revision guards manual
   Finish. A receipt that has already counted the viewing disarms it,
   including after a quality switch or app restart.
2. Fetch `GET /api/v1/stream/{file}/cues?session={session}` separately
   from opening playback. It can return `204`. Check the version, file,
   session, generation, duration and every interval before using an
   answer. Discard a late response after a quality switch, replacement
   or handoff. Details may omit the session. Request `scenes=true`
   only after an explicit reveal. A playback session captures the
   source revision at creation. Converted sessions and stopped players
   cannot use the session route. A replacement with the same duration
   cannot expose a new map to an old decoder.
3. All times are integer milliseconds from the playable origin. A
   prompt is active in `[from_ms, until_ms)`. Its destination is
   `to_ms`. Manual actions have at least 800 ms of lead-in before the
   protected material, with at least two seconds to gain. The generated
   safe interior already includes its guards. A jump does not extend
   watched time or start the next item.
4. Keep reporting confirmed positions using the existing viewing
   observation endpoint. An issued seek, interpolated position or
   pending restart cannot establish completion. A paused player can
   renew its mapped delivery using
   `POST /api/v1/watch/viewings/{viewing_id}/renew` with the issued
   `OrdinaryViewingBinding`. Renewal has no position and contributes
   no progress. Release with Stop or real EOF.

### Autoplay and replays

An ordinary local handoff can still have the previous renderer attached
while the new episode starts. Only its selected successor may bind a new
viewing during that interval. The desktop TV layout can use a bound finish
without showing prompts. The initial seek stays empty until the server
confirms a protected position, including when output ownership changes.

The previous ending and an independent extra scene can each borrow the
presenter. While a scene opens or plays, keep the episode link and suspend
its return shortcut. While the previous ending is open, cancel automatic
skips and reject delayed scene actions. The pictures for a previous ending
exclude known jump interiors even when the user has hidden prompts. A late
scene can follow a credit roll, so keep collecting outside those interiors.
If the presenter fails to reattach, reopen the explicitly chosen paused
frame only when its file still matches.

## Optional timing reports

After a confirmed jump the viewer can send
`POST /api/v1/stream/{file}/cues` with `session`, `revision`, `offer_id`
and `issue`. The only issues are `too_early`, `too_late` and
`missed_scene`. The server resolves the offered interval again on the
same authenticated playback. It rejects stale or fabricated offers.
A process-local counter limits each account to six requests per minute.

Store the kind, offered start, destination, issue and whether the jump
was generated. Do not retain the reporter or playback ID with a report.
Duplicate issues coalesce. New issues rotate the edit revision. A
missed scene holds generated placement on the affected file until a
reviewer resolves it. A report cannot edit an authored interval,
change a delivery’s finish point or count a watch. Source replacement
clears the old reports.

## Finish and Resume

Let `P` be the configured completion percentage applied to this file's
duration. Apply the first supported decision.

| Evidence | Finish |
| --- | --- |
| Reviewed remainder with a checked endpoint | The reviewed time |
| Located scene with a known end | The later of `P` and the last scene end |
| Named roll starting in the last fifth, continuous through EOF except for labelled previews, without contrary evidence | The earlier of `P` and the start of that roll |
| Unsupported clock, unlocated hint or missing evidence | `P` |

The watch writer makes this decision once per sample. The old database
trigger that independently promoted every position above 95% could
discard pending progress, even during Undo or a transfer to another
catalog ID. The watch endings migration removes that trigger. Restoring
an existing record keeps its original classification.

A server with custom settings supplies `resume_policy` alongside
`in_progress` and `completed` in the watch state. Ratios are fractions
and times are seconds. Omission means the shared defaults. Desktop
converts these values to basis points and milliseconds before applying
the usual start rule. The fallback still checks the minimum time left.
For a cold Home card outside the default limits, the server can confirm
an ordinary, unbound point only if it matches the current direct bookmark
for that selection and satisfies the configured rule. This cannot recover
a finished position or bypass the revision check on a mapped point.

Clearing the map does not withdraw a real stop on the same edition. A
returning viewer can still verify that position against the current file.
An open viewing keeps its original decision through a retry. A new one
without a usable ending applies the percentage from its first confirmed
sample. A different source revision invalidates the old seek.

A confirmed rewind can reopen Resume before closure. A pending
`InProgressItem` with `ending_file_id` is still pending even inside
the final minute. Display the real fraction and respect the selected
file. Do not apply a second completion percentage in a UI projection.

A reviewed link can put the same ID in both `completed` and
`in_progress`. Use the shared status for the watched badge and for
excluding finished episodes from Next Up. Honor a pending, file-bound
Resume on the selected edition even if another edition supplied a badge.
Only the viewer's own playback on a later episode can displace a stop
in the credits. Keep the earlier bookmark in details. Finishing the
selected cut clears its pending point. Joining or separating editions
cannot move a bookmark, a scene or an opening across files.

Stop, replacement, real EOF or expiry close the viewing. Only closure
can record its historical completion. Command receipts, device and
delivery identity, monotonic sample order and watch revision protect
against retries and delayed observations. The server checks dormant
viewings every minute, with a ten-minute inactivity limit. An explicit
Finish uses the existing manual watch command and Undo contract.

## Verification

The PostgreSQL integration tests `playback_markers` and `watch_endings`
in `ferrex-core` cover the worker, edit and watch contracts.
`ferrex-server/tests/playback_sessions/markers.rs` uses FFmpeg to build
a disposable chaptered Matroska presentation. It exercises the actual
HTTP permissions, review, cue delivery and final-minute checkpoints.
The HTTP tests also compare an identical stop at 90% on an identified
and a legacy delivery, discover two silent returns between rolls and
verify the same opening at three offsets in a synthetic season. The
transcode and player crates have deterministic detector, timing and
control tests. Synthetic cases establish behavior on those inputs.
Assess false jumps and missed scenes against independently labelled
editions before broadening automatic publication.
