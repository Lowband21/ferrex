package com.ferrex.android.core.playback

/** The pictures of a film since it began to play, and in which of the last ten seconds most of them were left out. */
internal data class PicturePace(val sinceMs: Long? = null, val before: Int = 0, val shown: Int = 0, val missed: Int = 0, val late: Int = 0)

/** [tooFast]: how many pictures a second the film has, once hardly any second of it shows most of them. */
internal data class PicturePaceStep(val state: PicturePace, val tooFast: Double? = null)

/** A decoder can promise more than it does. Media3 leaves out the pictures that come too late, and never reports an error. */
internal object PicturePacePolicy {
    private const val SECONDS = 10
    private const val LATE_SECONDS = 8

    /**
     * About once a second. [playing] is false for a film that nobody sees, or that runs faster than it was made.
     * [shown] and [missed] count since the decoder began.
     */
    fun reduce(previous: PicturePace, nowMs: Long, playing: Boolean, shown: Int, missed: Int): PicturePaceStep {
        val all = shown + missed
        if (!playing || previous.sinceMs == null || all < previous.shown + previous.missed)
            return PicturePaceStep(PicturePace(nowMs, all, shown, missed))
        val late = if (missed - previous.missed > shown - previous.shown) 1 else 0
        val state = previous.copy(shown = shown, missed = missed, late = (previous.late shl 1 or late) and ((1 shl SECONDS) - 1))
        if (state.late.countOneBits() < LATE_SECONDS) return PicturePaceStep(state)
        return PicturePaceStep(state, (all - state.before) * 1_000.0 / (nowMs - previous.sinceMs).coerceAtLeast(1))
    }
}
