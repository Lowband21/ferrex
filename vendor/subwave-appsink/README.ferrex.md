# Ferrex appsink repair

This is the unmodified source of only `subwave_appsink` at commit `ccccb555752fd38da94160919251f0b8830c5d4b`, except for the recorded repair in `src/video_player.rs`. `UPSTREAM.json` lists the original source hashes. The original MIT and Apache licenses and acknowledgments are retained.

The standalone manifest expands upstream workspace dependencies; Cargo uses Ferrex’s lockfile and only this package is replaced through the root patch. `subwave_core`, unified and Wayland remain at the original Git revision.

A start at a saved position creates a paused pipeline and waits for its real asynchronous seek completion. The old widget only drained that completion when already playing. The redraw condition now also allows `pending_play_after_seek`; the existing completion branch still refuses autoplay after an explicit user pause. No extra Play command, seek hint or synthesized completion is introduced.

The opt-in continuous native regression is in `crates/ferrex-player-app/src/screenshot/channel_decoder_tests.rs`. It checks real seek completion with explicit pause before the next video redraw, then a subsequent normal Resume and Stop. Results are recorded in the decoder002 study; compilation alone does not establish those outcomes.
