# Android playback QA matrix (LOW-353)

This matrix is the final Android/TV gate for the ticketed Media3 playback, watch progress, and track-selection stack. Automated fake coverage should pass before any hardware run; phone and TV manual results must be updated from real devices before promoting the Android lane beyond `dev`.

## Automated gate coverage

- `PlaybackFoundationTest` covers ticket fetch/stream URL redaction, first play preparation, server-resume vs start-over routing, progress writes for pause/exit/end, session expiry, ticket auth retry, server-unreachable retry, missing-file/offline-library recovery, and diagnostic redaction.
- `PlaybackTrackOptionsTest` covers no-track, multiple-audio, unsupported-audio, subtitle off/on, labels, capability warnings, and redacted track diagnostics.
- `TvPlaybackOverlayReducerTest` covers D-pad show controls, TV Back/exit sequencing, picker dismissal/selection, playback-stop recovery focus, and auto-hide behavior without Compose hardware dependencies.

## Manual phone/TV matrix

| Scenario | Automated/fake evidence | Phone manual result | TV manual result | Expected recovery/pass criteria |
| --- | --- | --- | --- | --- |
| First play | Ticket fetch and `Ready` state in `PlaybackFoundationTest` | Pending hardware QA | Pending hardware QA | Playback opens from detail/cache entry without exposing session tokens and starts rendering. |
| Resume | Server resume lookup in `PlaybackFoundationTest` | Pending hardware QA | Pending hardware QA | Resume starts at server watch position when no explicit start was chosen. |
| Start-over | Start-over skip-resume test in `PlaybackFoundationTest` | Pending hardware QA | Pending hardware QA | Playback starts at 0s and does not reuse stale watch position. |
| Pause | Periodic/progress write path in `PlaybackFoundationTest` | Pending hardware QA | Pending hardware QA | Pause keeps screen recoverable and commits current watch progress. |
| Back/exit | Exit progress write plus TV reducer Back tests | Pending hardware QA | Pending hardware QA | Back returns to detail/home without requiring app-data wipe and saves progress when duration is known. |
| Ended/completed | `onPlaybackEnded` progress test | Pending hardware QA | Pending hardware QA | End of media commits completion position and returns to a usable details/home state. |
| Watched/unwatched refresh | Progress commit callback exercised in `PlaybackFoundationTest` | Pending hardware QA | Pending hardware QA | Detail/home watch badges refresh after progress/completion changes. |
| Session expiry | Ticket/resume/progress 401/403 recovery tests | Pending hardware QA | Pending hardware QA | Show Sign-in expired with Retry, Sign out and Back; a stream refusal never silently closes the player. Definite account/server/sign-out or library permission loss ends the session. |
| Ticket expiry/retry | Stream auth retry-with-fresh-ticket test | Pending hardware QA | Pending hardware QA | Expired playback ticket retries once with a fresh ticket at the same position, then keeps a visible recovery panel. |
| Server unreachable | Ticket network retry-limit test | Pending hardware QA | Pending hardware QA | Shows retry/change-server/sign-out recovery after bounded retry attempts. |
| Missing file/offline library | 404/503 recovery test | Pending hardware QA | Pending hardware QA | Shows retry/change-server/sign-out recovery copy without clearing app data. |
| No tracks | Empty audio/text option tests | Pending hardware QA | Pending hardware QA | Playback stays usable; TV reports no audio/subtitle tracks and subtitles still offer Off. |
| Multiple audio | Multi-group audio option test | Pending hardware QA | Pending hardware QA | TV picker lists each audio stream with language/codec/channel details. |
| Unsupported audio | Capability-warning audio option test | Pending hardware QA | Pending hardware QA | Unsupported streams are disabled or warned; exceeds-capability streams remain selectable for device fallback. |
| Subtitles off/on | Subtitle Off/selected text tests | Pending hardware QA | Pending hardware QA | Off disables text tracks and selectable subtitle tracks can be re-enabled. |
| TV focus/Back behavior | TV overlay reducer tests | Not applicable | Pending hardware QA | Hidden controls restore safe focus before exit; pickers close before Back exits playback. |

## Known gaps and follow-up recommendations

- Physical/manual phone and Android TV playback were not executed in this workspace because no usable attached device or TV remote target was available. Recommended follow-up: run this matrix on a physical phone and Android TV against a seeded Ferrex server before promoting Android builds out of `dev`.
- Unsupported-audio behavior is fake-covered through Media3 track support snapshots; hardware verification still needs media fixtures with unsupported and exceeds-capability codecs on representative devices.

## E1 ordinary paused-session recovery — S25 / Android 15

All rows below are **pending separately approved physical runtime acceptance**. No personal-device installation, process-kill command or service restart was run for this source pass. Use the ordinary local player; record the starting title, paused position and caller frame. Every return must reopen the same player paused at that position, with a visible frame and Back returning to the caller. A retained UI place is restored through fresh ordinary admission, never a saved stream ticket.

| Exact scenario | Source/JVM evidence | S25 result | Expected resource/restore behavior |
| --- | --- | --- | --- |
| Pause → Home → return after 1 minute | Host lifecycle / restore tests | Pending approval | Same paused player and place. |
| Pause → Home → return after 5 minutes | Host lifecycle / restore tests | Pending approval | Same paused player and place. |
| Pause → Home → return after 15 minutes | Host lifecycle / restore tests | Pending approval | Same paused player and place. |
| Pause → Home → return after 45 minutes | Invisible expiry + ordinary restoration tests | Pending approval | After 30 invisible paused minutes decoder/network/foreground service release; return restores paused at the saved place. |
| Pause → keep the player visible for 45 minutes | Visible expiry exclusion test | Pending approval | No paused expiry while the player is visible. |
| Pause → screen off → return after 15 minutes | Background checkpoint path | Pending approval | Same paused player and place, frame visible. |
| Pause → swipe Ferrex from recents → reopen | Durable player-place slot + fresh ordinary admission | Pending approval | Same paused item/position and caller; no autoplay. |
| Pause → Home → `adb shell am kill <package>` → reopen | Cold slot / admission fixture | Pending approval | Same paused item/position and caller; no autoplay. Kill command requires the later device-runtime approval. |
| Temporary authority/grant lapse while paused → authority restored | Authority lapse/loss host test | Pending approval | Player/place retained throughout; no terminal write under an invalid identity. |
| Sign out / switch account / switch server / affirmative library permission removal | Definite-loss reason dispatch | Pending approval | End once with an explicit diagnostic reason; saved player cleared. |
| Lost heartbeat response → background checkpoint → network returns | Original-observation auto-retry test | Pending approval | Same command ID/body retries before subsequent writes; progress resumes. |

For **any failure**, retain `adb shell dumpsys activity exit-info <package>` together with logcat and the diagnostics ZIP. Record actual package/build/revision, elapsed absence and observed position. Do not infer a process-death cause from navigation alone.

## E2 / D4 feedback, streaming and output — Shield and S25

| Exact scenario | Source/JVM evidence | Shield result | S25 result / pass criteria |
| --- | --- | --- | --- |
| UHD remux, wired LAN, 30 minutes | Transfer sampler + bounded memory-class buffer | Pending approval | Pending approval; any stall shows Buffering/Connection problem within 1 s, never a misleading Play glyph. |
| Ordinary bitrate title, 30 minutes | Same production Media3 configuration | Pending approval | Pending approval; retain diagnostics ZIP. |
| Pull network for 10 seconds mid-item, then restore | 400 ms buffering + 5 s no-bytes reducer; load retry policy | Pending approval | Connection problem appears, same playback recovers without a user action. |
| No bytes for 30 seconds without a load error | One automatic fresh connection/ticket; bounded second wait | Pending approval | One auto-reconnect, then explicit network failure if still no data. |
| Throughput under 1.2 × known file bitrate for 10 seconds | Reducer bandwidth trace | Pending approval | Shows measured required/delivered Mbps; no invented bitrate when metadata is absent. |
| 401 / ordinary 403 / 403 + `X-Media-Error: file-inaccessible` / 404 / 410 | Typed HTTP fixture / fail-fast policy | Pending approval | Auth panel vs inaccessible/missing/unavailable file remain distinct; Back always exits. |
| Unsupported video + supported audio: local Play and remote Play/Move (M13) | Media3 Tracks fixture + video-only render readiness | Pending approval | Pending approval; codec named; audio cannot report successful video rendering. |
| Selected video, Ready and attached output, no first frame for 8 seconds (playing and Prepare-paused) | Video readiness deadline fixture | Pending approval | Typed No picture failure; remote Prepare rejects using the same local text. |
| Back while Loading / Ready / Error, then remote Load resend (M13) | E unconditional Back; D owns adapter cached receipt tests | Pending approval | Pending approval; player leaves and never reopens from the cancelled Load. |
| Hold/repeat TV seek presses | 300 ms coalesced native seek | Pending approval | Pending approval; one final seek, accurate target; buffering does not open controls. |
| Diagnostics export during a stall | Separate 3600-entry playback ring + 1 s samples | Pending approval | ZIP `logs/playback-log.txt` contains position, buffered-ahead, loading/buffering, dropped frames, bytes, byte rate and available bitrate; debug logcat mirrors samples. |

Source/JVM evidence is not physical device, decoder, foreground-service-demotion or long-play acceptance. Record exact device/build/stream and attach the samples before claiming a Shield stall cause.
