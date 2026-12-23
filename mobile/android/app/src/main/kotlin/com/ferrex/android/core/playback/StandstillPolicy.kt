package com.ferrex.android.core.playback

internal data class Standstill(val positionMs: Long = -1, val sinceMs: Long = 0)
internal data class StandstillStep(val state: Standstill, val failure: PlaybackFailure? = null)

/** Media3 can say that it plays while nothing moves, and never report an error: when a stream breaks off right after
 * a jump, the little sound that did arrive is too short to start the output, and the clock waits for the output. */
internal object StandstillPolicy {
    /** [lost] is what failed to load last, when nothing has arrived since. */
    fun reduce(previous: Standstill, nowMs: Long, playing: Boolean, positionMs: Long, lost: PlaybackFailure?): StandstillStep {
        if (!playing || positionMs != previous.positionMs) return StandstillStep(Standstill(positionMs, nowMs))
        // Without a known reason the output may only be slow: a TV that changes its picture mode is mute for seconds.
        val patienceMs = if (lost != null) 3_000 else 15_000
        if (nowMs - previous.sinceMs < patienceMs) return StandstillStep(previous)
        return StandstillStep(Standstill(), lost ?: PlaybackFailureMapper.unknown())
    }
}
