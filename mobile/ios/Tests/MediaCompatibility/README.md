# Media compatibility acceptance

AVPlayer is the first candidate. A local-decoder fallback remains required for
library formats it cannot preserve. Fixture generation, server decoding, Swift
compilation and Simulator playback are separate evidence from real iPhone
acceptance. None establishes full library coverage by itself.

## Reproduce the synthetic matrix

Run this payload through the assigned `legion-queue check` in the pinned
FFmpeg environment. The output belongs in the queue's temporary workspace.

```sh
python3 mobile/ios/Tests/MediaCompatibility/Fixtures/generate.py \
  --output "$(mktemp -d)/matrix"
```

The output directory must be new. For an Apple runner use its queue-supported
check entry point, the same generator and a fresh output path. `matrix.json`
records hashes, encoder versions, probed stream metadata and unexecuted physical
acceptance. The program fails if an encoder is missing; do not silently omit a
case. Keep binaries and device results outside the product repository. These
small synthetic files are generated from patterns/tones and carry no library
content or credentials.

The matrix covers direct MP4, Matroska remux, stereo conversion, PCM 5.1,
AC-3/E-AC-3, DTS/TrueHD, alternate audio, text/ASS subtitles and 10-bit HDR10/HLG
signaling. Six surround tones identify the channels; verify the actual probed
layout, since codecs have different layout conventions. Two alternate tracks
use 440 and 880 Hz. Subtitle cues span segment boundaries. HDR patterns verify
signaling only, not correct display luminance or grading. Add licensed reference
media for the formats in `external_media_required`, including bitmap subtitles,
Dolby Vision, dynamic HDR metadata and lossless/object audio.

## Matched audio on the simulator

The regular engineering suite runs `testMatchedAudioComparisonAcrossBothPlayers`
against a synthetic authenticated loopback server. When the full matrix is
staged, it uses the two AAC files above. On a run without the archive,
`MatchedAudioFixture` generates an 18-second MP4 with moving H.264 video and
440 Hz left and 880 Hz right. It copies the compressed packets to Matroska.
A separate test decodes two seconds of the generated AAC to verify the level
and frequency of each channel. The clips exist only in the test host.
The same pair exercises recovery after activation refusal, fallback, access
checks, end-of-file progress and sign-out.

The matched test requires AVPlayer and VLCKit to play for eight seconds each.
It checks selection, decoded frames, display evidence, local buffer activity
and the scope of the playback cookie on the loopback server. The test checks
that each observation appears in the recorder's playback log and that private
fixture values stay out. It prints elapsed milliseconds and saves the logs as
XCTest attachments named `matched-primary-playback-log` and
`matched-local-playback-log`.

The paced playback check remuxes the generated packets with 64 KiB of EBML
padding per video frame. It sends each range in 384 KiB pieces at 100 ms
intervals. The test starts paused, checks the first clock reading, plays,
pauses and changes speed before resuming. Its `paced-local` output reports
distinct samples, maximum clock gap in microseconds, the longest interval
between main actor wakeups, playback pace, displayed pictures and range
count. Neither interval may reach the 500 ms stall threshold during the
two-second measurement. Padding exercises delivery across
many ranges without simulating the decode cost of high-resolution video.

A separate control encodes zero samples as an AAC track, verifies both decoded
channels are silent from seconds 2 to 4, then copies the packets to Matroska.
It checks whether VLCKit can report both counters advancing while playing this
silent track.

The three full-matrix tests still require the hash-pinned archive. The short
comparison establishes neither full format coverage nor audible output.

## Two-player listening comparison

This iPhone sound check needs a build that shows the active engine or a fixture
test that checks it. Use only the synthetic fixtures. The generator
copies the same AAC packets into both containers, with a 440 Hz tone on the
left and 880 Hz on the right. Keep the same output and comfortable volume.

1. From Home, open Libraries and start `direct-aac.mp4` from the beginning.
   Tap the waveform button to open **Playback details**. Confirm that
   **Player** says **AVPlayer**.
   Listen from 2 to 8 seconds and record **heard**, **silent** or **uncertain**.
2. Close the player and repeat with `remux-aac.mkv`. Confirm VLCKit. If the
   engine is unknown or both clips used the same player, the comparison is
   incomplete.
3. Repeat the pair without relaunching to compare first and repeated loads.
   Optionally check `video.mp4` as the control with no audio track.

Read **Ready**, **Playing** and **Layer ready** or **Picture displayed**
before closing each item. All three times start at Play. Compare them
individually. AVPlayer can have a frame ready for display before it plays.
VLCKit can display a frame while it prepares the paused item. If the audio
session reports a failure, note that result before retrying Play.

Keep the listener's result separate from starting, displaying video, selecting
an audio track and advancing decoder or output counters. Even a stream of
encoded silence can advance counters. Report only the engine, bounded timings,
sound facts and listening result. Omit raw logs, screenshots, media names,
identifiers, addresses, credentials and device or route details. The separate
lab acceptance record below does not belong in a playback diagnostic.

## Physical run protocol

1. Record the exact accepted revision, app build/signing provenance, iPhone
   model/OS, audio route, display settings, Mac and server CPU/GPU, FFmpeg
   version, network transport and fixture hashes. Use the authenticated asset
   adapter supplied by the playback-auth foundation; never put credentials in
   reports or use undocumented AVURLAsset header options.
2. Record the advertised capability payload, selected source stream indexes,
   server plan/refusal and actual player backend. A successful plan is not
   proof of playback. For local fallback record its exact build and decoder
   versions. Refusals must retain their reason and selected tracks.
3. For each supported case measure request-to-first-observed-video time,
   readiness and stalls. Observe playback for the entire synthetic clip;
   additionally use a representative long file for at least 20 minutes.
   Capture native access/error logs with URLs and credentials redacted.
4. Seek to 12 s before first playback, back to 1 s, then across the 6 s boundary.
   Compare observed video, audio and cue times. Change audio at 5 s and 11 s;
   confirm the intended tone/language, unchanged position and channel mapping.
   Toggle subtitles and check both cues after forward/backward seeks. A text
   conversion that loses styling, signs or bitmap content fails preservation.
5. Transition direct → remux/conversion → direct, then stop while buffering.
   Verify actual end events, next-episode media identity, old-session teardown,
   stale callback rejection, cancellation and recovery from refused media.
   Repeat alongside another active session and at server capacity.
6. Validate HDR using licensed reference material and actual display behavior,
   including transfer characteristics, static/dynamic metadata and Dolby Vision
   profile. Do not equate a 10-bit pixel format or `hdr: true` with correctness.
7. Record steady playback duration, stalls, dropped frames where available,
   thermal-state changes, battery start/end, screen brightness and audio route.
   Use Instruments energy profiling on the physical device. Capture per-session
   server wall/CPU time, GPU utilization, bytes read/written, startup delay,
   peak cache size and worker count. State measurement tools and sampling rate;
   absence of instrumentation is `not_measured`, never zero cost.

Every result needs `pass`, `fail`, `refused`, `not_run` or `not_measured` per
observation and source/simulator/physical provenance. Record stdout/assertions,
visual/audio reviewer observations and retained artifacts in the companion task
directory. The baseline stays incomplete until required physical cases pass
and any remaining coverage tradeoff is explicitly resolved with the owner.

## Executable native matrix

`LocalPlaybackAcceptanceTests` consumes the generated matrix as a hash-pinned
archive staged by `build.py apple-test --media-fixtures URL
--media-fixtures-sha256 SHA256`. Serve only this synthetic archive from an
isolated fixture service; never expose library files or account credentials.
`local_engine.py` bounds archive download/extraction and verifies each media
file against the generator manifest. The Xcode test target receives
`GeneratedCorpus/matrix` as a resource. A missing corpus is an explicit skip,
which fails the final foundation acceptance gate.

The local-engine test uses actual decoded-video/audio and displayed-frame
counters, completes each clip, seeks forward/backward, changes available
tracks, replaces episodes and verifies revocation clears the render surface.
The AVPlayer test requires decoded pixel buffers, not merely item readiness.
Retained XCTest attachments contain fixture identity, startup/complete-clip
elapsed time and decoder counters. These are simulator measurements when run
on the worker; they do not establish physical audio, HDR, thermal or energy
quality. Subtitle selection observations do not replace visual cue/style
inspection in the physical protocol above.

## Engine and rendition boundaries

The primary path remains AVPlayer. The local VLCKit adapter receives a bounded,
seekable byte stream controlled by Ferrex; libVLC receives no credential URL or
cookie jar. The authority owner must invalidate the transport before retiring
its route/account. Automatic track selection uses the shared Rust policy and
media-generation-scoped native IDs; physical output-fit evidence is supplied
by the host, never inferred from codec support.

Clients may provide `local_capabilities` to the opt-in planning endpoint. A
compatible primary direct/remux/audio-only plan stays primary. If that path
refuses a source or would convert video, a compatible local engine receives
the original source, including HDR and subtitle tracks. The response `engine`
identifies the choice. A local plan cannot turn into server-only transcoding.
Explicit original-source track indexes must be mapped to current native track
identities and confirmed against the engine. Never apply an index from another
media generation or flatten ASS/bitmap subtitles to plain text.

The demand-generated HLS master derives RFC 6381 CODECS from packaged AVC/HEVC,
AAC, AC-3 and E-AC-3 initialization data. It measures actual container bytes in
start/middle/tail segments for each rendition; presentations with at most three
segments are completely measured. BANDWIDTH combines video with the largest
playable alternate audio rate, while CODECS includes every advertised audio
format. The master labels complete versus sampled measurement explicitly.
Sampling reuses the existing worker/cache limits and has a bounded deadline;
it adds startup work but does not eagerly encode a whole movie. RFC 8216 permits
representative-period estimates before all segments have been encoded. Long
VOD sampling is not a claim that Apple's full-VOD bandwidth tolerance has been
measured for every title; retain that distinction in acceptance results.

The version-1 capability model still lacks HDR subtype/Dolby Vision profile
and per-codec channel limits. Physical capability advertisement must reflect
measured device/route support. Original-source delivery preserves encoded
metadata, but does not by itself prove that a display or audio route reproduces
it correctly. Unsupported source/route combinations remain explicit.
