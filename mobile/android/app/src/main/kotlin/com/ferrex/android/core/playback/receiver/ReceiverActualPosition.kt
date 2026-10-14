package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.ConfirmedPosition

/** Actual native samples survive transient gaps and control-epoch changes in one engine generation. */
internal class ReceiverActualPosition {
    private var generation: Long? = null
    private var eventSequence = 0L
    private var last: ConfirmedPosition? = null
    fun retained(nativeGeneration: Long): ConfirmedPosition? {
        if (generation != nativeGeneration) { generation = nativeGeneration; last = null }
        return last
    }
    fun sampled(nativeGeneration: Long, positionMs: Long, durationMs: Long?): ConfirmedPosition {
        retained(nativeGeneration)
        require(positionMs >= 0 && (durationMs == null || durationMs >= 0) && eventSequence < Long.MAX_VALUE)
        return ConfirmedPosition(++eventSequence, positionMs, durationMs).also { last = it }
    }
}
