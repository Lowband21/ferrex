# Media compatibility acceptance

AVPlayer is the first candidate. A local-decoder fallback remains required for
library formats it cannot preserve. Fixture generation, server decoding, Swift
compilation and Simulator playback are separate evidence from real iPhone
acceptance. None establishes full library coverage by itself.

## Reproduce the synthetic matrix

From a queue workspace, using the queue's pinned FFmpeg environment:

```sh
/home/lowband/dev/ferrex-local/bin/ferrex-dev check -- python3 \
  mobile/ios/Tests/MediaCompatibility/Fixtures/generate.py \
  --output /tmp/ferrex-media-matrix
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

## Current boundaries

The version-1 planner does not express codec level, per-codec channel limits,
HDR subtype/profile or subtitle presentation capabilities. Advertise only
measured device support; do not advertise all HDR based on one successful clip.
Explicit server track selection currently forces a segmented plan. Non-direct
HDR and selected subtitles remain refused. AAC conversion accepts only the
server's explicit channel-layout/sample-rate combinations. A local fallback is
required where these limitations would exclude intended library media.

The experimental HLS master currently has a fixed bandwidth and no CODECS.
It must not be marked Apple-authoring compliant. Replace these using the actual
packaged codec configurations and measured rendition bandwidth; a guessed
profile, level or bitrate is not a fix. Full VOD measurement and demand-driven
segment generation need a deliberate packaging strategy before acceptance.

Apple's [HLS authoring specification](https://developer.apple.com/streaming/hls-authoring-specification-for-apple-devices.html)
requires CODECS and resolution declarations and specifies declared-versus-measured
bandwidth tolerances. Its supported subtitle delivery formats include WebVTT
and text-profile IMSC1; those do not establish ASS/PGS preservation.
