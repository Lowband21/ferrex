# Ferrex Android audio decoding

This is the audio-only AndroidX Media3 FFmpeg extension from upstream **1.5.1**,
matching the application's Media3 version. The four Java files come from that
tag. The internal decoder adds a standalone lint opt-in annotation and skips an
empty sample that FFmpeg would otherwise reject, ending playback. If its
constructor fails, it stops the decode thread that SimpleDecoder already started.
The JNI source has four local fixes. TrueHD reset captures the requested PCM
format before releasing its old codec context. When a decoder such as AC-3
changes channel layout or sample format mid-stream (5.1 to 2.0 at the credits),
the resampler is rebuilt for the new input and keeps the PCM output format
already given to the audio sink; a frame at a different sample rate is skipped.
When a packet decodes to more PCM than the output buffer holds, the grown
buffer is filled after the frames already decoded instead of over them.
The resampler reads every channel plane through `extended_data`, so planar
audio with more than eight channels (ambisonic Opus, Vorbis) does not read past
the eight `AVFrame.data` pointers.
Gradle refuses a Media3 version mismatch; update those sources deliberately when
upgrading Media3.
No experimental FFmpeg video renderer is bundled.

`native-config.json` pins FFmpeg **6.1.6**, its official source checksum, Android
NDK **28.2.13676358**, API 28 and all four ABIs. `preBuild` invokes
`scripts/build-native.py` to download and verify the source and build static
audio-only libraries into one JNI library per ABI. It includes DTS/DTS-HD
(`dca`, including XLL), AC-3, E-AC-3/JOC, TrueHD/MLP, AAC, FLAC, ALAC, Opus,
Vorbis and MP3. There are no encoders, demuxers, network protocols or video
decoders. Build outputs and download caches live in the ignored `build/` tree;
they must not be committed. Missing decoders or JNI libraries must not silently
produce a successful compatibility release.

The build uses the host's available CPU count, strips unused native symbols and
verifies 16 KB ELF alignment. Android Gradle Plugin 8.7.3 supplies modern APK
native-library packaging. Consumer rules preserve the JNI names, the
`growOutputBuffer` callback and the renderer constructor located by Media3's
reflection. Apache and LGPL notices are packaged as application assets. The
source archive and build recipe allow rebuilding/relinking the native module.

From the repository root, a declarative Nix environment is available:

```sh
nix-shell mobile/android/decoder-ffmpeg/shell.nix --run \
  './mobile/shared/codegen/generate-kotlin.sh && cd mobile/android && ./gradlew :app:assembleMobileDebug :app:assembleTvDebug'
```

An existing SDK may instead supply `ANDROID_HOME` plus `ANDROID_NDK_HOME` at the
pinned NDK. Python 3.12 or newer and make are required. The pinned FFmpeg source
is downloaded once over HTTPS and verified before extraction; the native script
supports `--offline` after that download. CI installs the pinned NDK. The
compiler heap can be increased locally for the large application; do not
change shared build parallelism to compensate for a small JVM heap.

## Player integration

`FerrexRenderersFactory` adds `FfmpegAudioRenderer` after the standard audio
renderer, with standard video rendering. Unsupported audio is decoded locally
to PCM using the same media item, extractor, transport, timeline and AudioTrack
sink. Android's route mixer handles speaker/Bluetooth downmix; all channels,
including centre dialogue, are retained until mixing. TV passthrough and
multichannel PCM remain available when supported. There is no additional lossy
audio encode. Software PCM fallback does not promise Atmos/DTS:X object rendering.

For a device that advertises audio support but then fails, `AudioDecoderRecovery`
offers one owner-authorized retry for an actual current platform audio decoder
initialization/decoding error. It changes that MIME's renderer eligibility and
reprepares the same ExoPlayer/item at the same position and paused/playing state.
It never fetches a ticket, writes an SDK operation, changes route identity or
allocates a new native generation. The Runtime owner must fence the native
mutation and provide current session authorization before each effect.
Network, output-sink, video, DRM, unsupported-software and stale errors remain
on the existing error path. Both helpers reset only on a genuinely new prepared
item, never during that decoder retry.

The active redesign Runtime owner reserves the shared player/lifecycle seam.
This lane delivers the helpers and module with an owner-applied hook proposal
in `docs/developer/native-migration/handoffs/android-audio-ffmpeg.md`; it does
not independently change that owner's shared lifecycle/controller/journal.

## Focused checks

`AudioDecoderRecoveryTest` checks paused-state/position/item preservation, one
retry, unrelated failures, stale callbacks and authority loss during Stop.
`AudioDecoderInstrumentation` exercises the packaged JNI decoder on generated
centre-only 5.1 DTS, AC-3, E-AC-3 and TrueHD packets at 48 kHz and checks output
PCM/channel count and decoder availability. It also decodes an AC-3 stream that
drops from 5.1 to 2.0 mid-stream and requires every frame to stay 6-channel PCM
with both sections audible. Regenerate the tiny synthetic
fixtures with `scripts/generate-smoke-fixtures.py` (requires host FFmpeg/ffprobe).
The packet-length files reproduce the extractor boundary, including DTS encoder
priming silence. These fixtures contain no library media.
The TrueHD case flushes the same decoder and decodes again, comparing the
decoded PCM byte-for-byte to verify reset preserves the output format. Pass
`-e truehd_reset_only true` to the instrumentation command to run that path alone.

```sh
cd mobile/android
./gradlew :decoder-ffmpeg:assembleDebugAndroidTest
adb -s YOUR_ISOLATED_EMULATOR install -r decoder-ffmpeg/build/outputs/apk/androidTest/debug/decoder-ffmpeg-debug-androidTest.apk
adb -s YOUR_ISOLATED_EMULATOR shell am instrument -w \
  androidx.media3.decoder.ffmpeg.test/androidx.media3.decoder.ffmpeg.AudioDecoderInstrumentation
```

Require the instrumentation's explicit `PASS` output; Android's instrumentation
shell command can return zero even when the test reports failure. Generated
decoder checks and package alignment do not establish physical speaker output,
Bluetooth routing, TV passthrough, battery use or the user's DTS-HD MA track.
