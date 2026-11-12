package com.ferrex.android.core.playback

internal data class VideoReadiness(val frameSinceMs: Long? = null, val surfaceSinceMs: Long? = null)
internal data class VideoReadinessStep(val state: VideoReadiness, val failure: PlaybackFailure? = null)

/** Paused Prepare owes exactly the same visible frame as a playing load. */
internal object VideoReadinessPolicy {
    fun reduce(previous: VideoReadiness, nowMs: Long, hasVideo: Boolean, selected: Boolean,
        ready: Boolean, surface: Boolean, rendered: Boolean, codec: String? = null): VideoReadinessStep {
        if (!hasVideo || !selected || rendered) return VideoReadinessStep(VideoReadiness())
        if (!surface) {
            val since = previous.surfaceSinceMs ?: nowMs
            return VideoReadinessStep(VideoReadiness(surfaceSinceMs = since),
                if (nowMs - since >= 20_000) PlaybackFailure(PlaybackFailureKind.Output,
                    "The video output is not ready. Reopen playback to try again.") else null)
        }
        if (!ready) return VideoReadinessStep(VideoReadiness())
        val since = previous.frameSinceMs ?: nowMs
        return VideoReadinessStep(VideoReadiness(frameSinceMs = since),
            if (nowMs - since >= 8_000) PlaybackFailure(PlaybackFailureKind.VideoDecoder,
                "No picture: the video decoder${codec?.let { " ($it)" }.orEmpty()} did not produce a frame within 8 seconds.") else null)
    }
}
