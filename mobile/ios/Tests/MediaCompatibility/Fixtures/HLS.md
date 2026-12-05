# Server-packaged HLS acceptance input

Run the existing real server packaging test through `ferrex-dev check` with
`FERREX_MEDIA_FIXTURES_OUT` set to a fresh absolute directory inside the check:

```sh
SQLX_OFFLINE=true cargo test --locked -p ferrex-server --lib \
  infra::transcoding::metadata::tests::real_remux_and_audio_conversion_master_matches_packaged_codecs \
  -- --include-ignored --nocapture
```

The test synthesizes an 18-second H.264 High level 3.0 source with three audio
tracks: English FLAC, Spanish AC3 and German EAC3. The production negotiation,
`Session::measured_playlist`, rendition playlists and `Session::asset` produce
the exported files. Video is copied; FLAC becomes AAC; AC3/EAC3 are copied. All
packaged video/audio fragments are decoded before export. Existing directories
are refused to avoid replacing prior evidence.

`server-hls-index.m3u8` is the entrypoint. All child names are flat and relative,
so an isolated authenticated fixture can serve them under one scoped media path.
The export does not contain credentials or a production URL. `server-hls.json`
records the source description/hash, negotiated plan, FFmpeg version and every
playlist/segment hash. Retain the queue receipt alongside the archive to establish
the exact source revision and execution environment.

To include this export in the iOS hash-pinned media corpus, add its files to the
existing `matrix/` directory and append its `cases` entries to `matrix.json`.
Also hash `server-hls.json` itself as another case. Rebuild the tar archive and
supply its new SHA-256 through `apple-test --media-fixtures URL
--media-fixtures-sha256 HASH`. Do not mutate a previously published archive.
The native fixture must verify real pixel output, timeline continuity across
both segment boundaries, audio selection, and forward/backward seeking.

Export success and FFmpeg decoding are server evidence. They do not establish
AVPlayer compatibility, physical audio channels, HDR output, or device energy.
