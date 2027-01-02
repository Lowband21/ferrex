# Broadcast TV API and verification

Use the [operator guide](src/content/docs/operator/live-tv.md) for setup and the [versioned Rust types](../crates/ferrex-api-types/src/api/types/broadcast.rs) for field definitions. The broadcast guide has real airing times and server-owned capture. Personal [Channels](channels-api.md) have independent playback sessions and lineup progress. A live screen does not make a party or a watch-history entry.

## Requests

The control surface requires the connected account's usual authenticated session, library grants and video permission. Replies use the standard JSON envelope. Times are Unix seconds in UTC. Ranges include the start and exclude the end.

| Method and path | Result |
| --- | --- |
| `GET /api/v1/live/guide` | A `Guide` with server time, matching channels and source health. The default window begins 30 minutes before the request and lasts four hours. Use `start`, `end`, `q`, `channel`, `favourites`, `show_hidden`, `offset` and `limit`. Request at most seven days and 100 channels per page. A nonempty search without dates looks ahead seven days and returns up to 32 matches per station. Empty programmes still permit tuning. When `initializing` is true, at least one visible source is loading its first lineup or schedule. Show the available rows immediately and refresh after a few seconds. Load Recordings when `recordings_available` is true, even if the live lineup is empty. |
| `GET /api/v1/live/recordings` | A `Recorder` with personal bookings, playable shared editions, accessible destinations and disk status. |
| `POST /api/v1/live/recordings` | One `Command` in a full session. Returns an updated `Recorder`. Fetch the guide again after editing a channel preference. |
| `POST /api/v1/live/screens` | A channel or growing recording `Tune` opens one `Screen`. Opening another replaces this account's earlier screen. |
| `POST /api/v1/live/screens/{id}` | Renew the screen without a body. Returns `Reception` with a rolling window, end flag and optional problem. Renew even while paused. |
| `DELETE /api/v1/live/screens/{id}` | Release the tune. Returns HTTP 204. The last consumer releases the source. A server recording can keep the source open. |
| `GET /api/v1/admin/live-tv` | Administrator view of the [setup forms](../crates/ferrex-console/src/broadcast.rs), omitting upstream addresses and credentials. |
| `PUT /api/v1/admin/live-tv` | One reviewed change with the revision returned by the last read. On a conflict, reload and review. The change stays on disk until applied or the server restarts. |
| `POST /api/v1/admin/live-tv/activate` | Send only `{"revision":"…"}` to activate the reviewed generation. This closes live players and refreshes lineups. The server refuses a stale revision, a change of disk, a capture in progress or a viable booking due within four minutes. A conflict alone leaves the settings available for repair. |
| `POST /api/v1/admin/live-tv/stations` | Find stations by source and name or number while editing guide matches. Replies include station IDs and display labels. |

When opening Channels, use `GET /api/v1/live/guide?limit=0&channel=00000000-0000-0000-0000-000000000000`. A zero limit returns source status and recording access with no stations or programme requests. The nil station also matches nothing on older servers that round the limit up to one. Read the result for the current login only, independently of the personal channel list.

| Guide response | Shortcuts in Channels |
| --- | --- |
| Version 1 with at least one source, even while loading or out of tuner slots | Live TV and Recordings |
| Version 1 with no sources and `recordings_available: true` | Recordings |
| Otherwise, including unavailable or unsupported responses | None |

For Xtream, both the Live TV settings and the [provider audience](src/content/docs/operator/sources.md#decide-who-may-watch) apply to guide requests, tunes, active delivery and capture. Even a shared feed needs at least one authorized consumer before it can reconnect. Existing local recordings keep their library permissions.

A guide or recorder with `read_only: true` is for viewing. Hide scheduling, editing, channel preferences and cleanup controls. A full login may still lack recording rights on individual sources. Read `can_record` from each source and from the live player independently.

Each source reports `in_use` across the account. Show `streams` as a maximum only for positive values. A null maximum means no limit was reported. Zero means the source is loading or unavailable. Check `initializing` and `problem` before offering a retry.

A recording marked `shared: true` is a read-only edition already accessible to the viewer in a recording library. Open its `media` through ordinary playback. Only the recording owner sees the rule, padding, retention controls and diagnostic messages. Shared rows have a nil rule UUID and programme times. They leave the shared list on deletion, filing or loss of access to the source or library. Shared status is independent of synchronization and gives no permission to distribute a recording.

When present, `shelf` gives a personal viewing order. Each group identifies a published series or a standalone item. Its `lead` and each edition’s `id` refer to recordings in the same response. Use `resume` to decide whether to show a progress bar and calculate its fraction from `position_ms` and the recording’s `duration_ms`. A watched edition can have a newer resume point. Prefer Resume in that case. Keep growing recordings and any playable rows absent from the groups accessible. Avoid grouping by display title or caching these results across accounts.

A response to scheduling or revising a rule can include `saved_rule`. Use it to find that rule’s next booking or conflict in the response. A rule without a matching programme can still be saved. The field is absent on an ordinary read.

A schedule command uses a fresh request UUID per user action. Reuse the same UUID and payload for transport retries. A matching active rule is acknowledged even after the selected airing leaves the guide. Ferrex keeps the request ID for at least 24 hours after the rule ends or is cancelled. Refresh before making a different booking. The request does not choose an owner, server path or upstream address.

```json
{
  "op": "schedule",
  "request": "54a123b8-d8cb-4a9a-9408-4e5aba61d51b",
  "channel": "399b6ca6-c263-46a4-91fe-f8737f4fc5fd",
  "schedule": {
    "kind": "series",
    "programme": "49b08bbb-05db-47d7-a203-d9beee254266",
    "new_only": true
  },
  "options": {
    "before": 60,
    "after": 120,
    "priority": 10,
    "keep_latest": 3
  }
}
```

- Replace the example channel and programme with IDs returned by the guide. Other `kind` values are `now` with optional `seconds`, `programme` with an airing ID and `timer` with `title`, `start` and `end`. A repeating timer includes `weekdays`, numbered Monday 1 to Sunday 7, and an IANA `zone`. The first start defines its local time, and the end defines its elapsed duration.
- Larger priority wins among upcoming recordings. Active recordings keep their slots. The forecast counts overlapping padded intervals per source and shares eligible channels. When a conflict has `overlaps`, these are IDs of this account’s other bookings that use a tuner at the first contested instant. The actual provider may still refuse a tune.
- `choices` pairs two of the viewer’s future bookings. Show the `record` and `skip` titles, stations and padded times before sending `{"op":"record_instead","choice":…}` with the exact pair. Each side identifies the recording, programme and interval reviewed. Return its opaque `revision` unchanged so an episode correction in the same time slot invalidates the comparison. The server rejects a stale pair, a protected skip, an interrupted or started capture, and a switch that would still conflict or displace another scheduled airing. On success the skipped occurrence is `cancelled`, both rules are unchanged and `retry` remains available until the airing ends. After a lost response, refresh the recorder before taking another action. Older servers omit `choices`.
- Use `revise` with a rule and the complete options. For a series, include `new_only` to change the filter, or leave it out to preserve it. Use `cancel_rule` to stop future expansion. The `cancel` command targets one occurrence. `protect` takes a recording ID and a Boolean `protected`, `retain` takes a recording and a library, and `delete`, `restore` and `retry` each take a recording ID. A `preference` command sets the channel's `favourite`, `hidden` and optional `order` together. A positive `order` inserts a station into the viewer's pinned list, with 1 at the front. Positions beyond the last pin append. Use `null` to restore the source order. Pins precede unpinned stations across sources.
- Offer only the recorder's `destinations` filtered by source ID and film or series type. Filing and rule destinations require permission to record on the source and either `libraries:update` or a source-specific filing grant. Ferrex checks again on completion, including the destination's audience.
- A completed item has a `media` reference. Launch the ordinary film or episode by its stable item ID. Resolve the current library, series and file again after filing. A retained recording cannot be deleted by a recorder command.

## Decoder boundaries

Send `{"kind":"channel","channel":"…"}` or `{"kind":"recording","recording":"…"}` to open a tune. Resolve the returned manifest **only against this Ferrex connection**. Use the private decoder transport for direct connections. The HLS playlist and relative segments have a scoped URL credential. Never send a login bearer to the decoder, persist the URL, expose it to other screens or log the query string. Reject a different authority, path or screen. Control requests continue to require the signed-in account. The server rechecks the login and permissions on delivery and closes screens after 100 seconds without a renewal. Once a screen observes loss of library access, it stays closed even if the grant is restored. Open a new screen after access returns.

Use `start_at_beginning` on a growing recording. A live guide tune starts near the most recent available segment. Players without a sliding seek API can append `&cursor=N` to the playlist URL. N is a monotonic position in milliseconds from the start of the tune. Clamp it to the current window from `start_ms` through `start_ms + duration_ms`, and reopen the manifest on the existing screen. The cursor selects a whole segment. Repeated playlist refreshes advance as older segments expire.

On renewals, `first_ms` is the Unix time in milliseconds of the oldest buffered frame. Prefer the decoder’s presentation date when available. A live response may include `air`, with station information, server time in seconds, recording permission and a bounded list of nearby listings. Compare the playing frame’s time with each half-open interval. Show just the station during a gap. `own_recording` describes only the signed-in viewer, and can be absent while the schedule is busy. Wait for an explicit false before offering a new capture. A quick recording targets the current live programme, even when a viewer is watching an earlier one.

For XMLTV without a stop time, the next listing can supply the end. Programmes and playback listings mark this with `end_inferred: true`. The default is false. Label the end as estimated and omit precise countdowns or percentages for these airings.

When the guide advertises `checks_airing`, send the reviewed listing as `expected_airing` alongside `schedule` for a `programme`, `series` or `now` command. A live player uses the current `air` listing for `now`. Include `start`, `end`, `title`, and any `subtitle`, `season`, `episode` and `end_inferred` fields. Omit `expected_airing` on manual timers. The server uses the supplied fields only to verify the guide. A change returns HTTP 409 without creating a booking. Refresh the guide and ask the viewer to confirm the new airing. A retry of an accepted command still returns its original rule. When no listing is available, offer an hour and send `seconds: 3600` in the schedule.

For a growing recording, send the decoder's elapsed time from the first segment as the optional query parameter `position_ms` on screen renewal and close. For example, closing with `DELETE /api/v1/live/screens/{id}?position_ms=36412` reports 36.412 seconds. Omit the parameter while positioning the player or if the clock is unavailable. Fetching segments or dragging a seek control should never count as viewing.

The recording keeps its latest observation until the file is available. The server then uses that file's duration and the account's ordinary watch rules. Renewals from a still-open screen can continue to report positions until another viewing or manual change advances the edition's watch state. The server ignores live-channel clocks and positions beyond the recording window.

## Reproduce the checks

Use the development shell with PostgreSQL tools, FFmpeg with libx264 and FFprobe available. From the repository root, run the following command.

```sh
bash scripts/dev/live-tv.sh
```

The script starts a private Unix-socket PostgreSQL cluster under a fresh temporary path, creates separate test databases, and destroys its own cluster on exit. It uses synthetic guide data, temporary storage and loopback HTTP. No external playlist or tuner is required. The route test takes about two and a half minutes after compilation.

| Coverage | Fixture |
| --- | --- |
| Playlist from disk and HTTP, XMLTV, Dispatcharr-style paths, receiver discovery and channel listing | `infra::broadcast::tests` |
| Two playlists with the same station names and identifiers, 300 stations, 10,800 listings, paging, search, inferred ends and hidden favourites | `broadcast_routes::lineups` |
| HLS media and master playlists, split audio, direct transport, continuity, redirects and forbidden origins | `infra::broadcast::feed`, `tuner` and `network` |
| Duplicate and new evidence, weekday and daylight changes, guide moves, overlapping timers, quota and Trash | `infra::broadcast::schedule` |
| Multiple audio streams, one live tune shared with capture, interrupted files and permanent protections | `infra::broadcast::capture` and `disk` |
| Root grants, filing during a grant change, stable publication, history, concurrent progress changes, multiple editions, exclusion from remote sharing before and after filing, and recovery after source removal | `infra::broadcast::catalogue` |
| Private recording access, archive recovery, reset, closed-by-default roots and backup notifications | `backup_restore`, `keep` and `infra::broadcast::host` |
| One admin login and limit for Xtream, the same film offer and byte range through the authenticated playback route with Live TV enabled and disabled, mutual exclusion at one stream, live reuse by a recorder, rule filing, retrying a rolled-back watch update and revocation across provider shutdown, viewer restrictions, idle players and shared tunes | `one_provider_login_and_one_stream_allowance_for_live_and_on_demand` |
| Authenticated setup, storage conflict repair, unattended restart, emulated HDHomeRun, busy tuner, mid-capture interruption and position recovery, closing a growing recording and resuming the finished episode on another device, HLS frame comparisons at rewind and live cursors, recordings-only access, history and shared playback | `crates/ferrex-server/tests/broadcast_routes.rs` |

For the libmpv path use `FERREX_TEST_NULL_OUTPUT=1 cargo test --locked -p ferrex-player-playback --features mpv,test-support --lib broadcast_hls_opens -- --ignored`. The desktop guide tests use `cargo test --locked -p ferrex-player-ui --features mpv --lib channels::broadcast::` with a Vulkan-capable renderer, including Mesa's software driver. Run the desktop tests under `TZ=Europe/London` to cover a calendar step over both clock changes. Include `broadcast_remote_returns_to_the_selected_programme_after_a_rule_draft` as a second test filter to exercise TV navigation through a real layout.

To follow a recording from unattended capture through playback on two screens, run the focused check with libmpv available.

```sh
bash scripts/dev/live-tv.sh --screens
```

The second login requests the filed episode through its ordinary playback ticket. The test passes the video, edition identity and resume point to two native players on one host. Only the first player starts at the saved 36 seconds. The other reads over loopback HTTP and joins through the device controls. The test checks timing, removing a screen and recovery with and without a saved session during a simulated server restart. Playback uses null audio and video outputs. The script removes the recording with the temporary database.

Rust, Android and iPhone read the same [series example](../crates/ferrex-api-types/fixtures/broadcast/series.json) to check guide identity, an active episode, a completed one, its 12:14 resume point, its filing request and the same edition seen by a view-only account.

Android’s `BroadcastTest` runs for mobile and TV. `Media3BroadcastTest` uses Media3 to parse [the same playlists](../crates/ferrex-server/tests/fixtures/broadcast/) that `decoder_playlists_keep_the_same_target_when_a_long_part_expires` checks against the server. It checks the programme clock, start offset, discontinuity and subtitle alignment. `PhoneChannelRenderTest` exercises a Monday–Friday timer, Resume and Start over for the same edition, and a read-only household edition from a retired source. `TvRowViewportTest.broadcastGuideAndSeriesEditorReturnToTheSameStationWithoutTuning` exercises remote focus, Back and an abandoned tune. `GrowingBroadcastTest` uses ExoPlayer's HLS loader and transport extractor over loopback and a test audio sink. It follows a recording that grows during pause, seeks back, crosses a clock reset and jumps to the edge. The iPhone simulator suite includes `BroadcastTests` for the control requests and `PlaybackAuthenticationAcceptanceTests` for decoded pictures, a growing playlist, pause, rewind and Jump to live.

To regenerate the silent AAC segment used by the Android loader test, run the following from the repository root.

```sh
ffmpeg -nostdin -v error -f lavfi -i anullsrc=channel_layout=mono:sample_rate=32000 \
  -map_metadata -1 -t 2 -c:a aac -threads 1 -pat_period 0.5 -sdt_period 1 \
  -muxdelay 0 -f mpegts -y crates/ferrex-server/tests/fixtures/broadcast/silent.ts
```

### Checks that need equipment

Synthetic services verify requests, access checks and file handling. A physical receiver, a running Dispatcharr instance, a provider subscription and real device decoders each have distinct behavior. For a hardware pass, record the model, software version, codecs and connection mode. Keep private URLs and account details out of reports.

1. On a receiver with scanned channels, verify the advertised tuner count, an unencrypted local station and its guide. Occupy one tuner with another authorized application. Confirm the failure is visible and reception recovers when a slot opens.
2. On a Dispatcharr instance compare the M3U and emulated receiver views of one profile. Verify guide matching with the external URL the proxy advertises. Check the additional origins actually needed by the profile.
3. With a provider that permits both live and on-demand access, verify that both consumers share one account limit and a simultaneous recording and live viewer on one channel need only one slot when sharing is enabled.
4. On desktop, TV mode, Android phone, Android TV and iPhone, exercise switching, a long pause, rewind, Jump to live and starting an active capture at its beginning. Try a station with alternate languages and subtitles, then try conversion on a device that lacks the broadcast codec.
5. Stop all clients before the next airing. Play the result, resume on a second device and start synchronized playback. File the recording permanently, check progress again and confirm it survives a retention pass.
