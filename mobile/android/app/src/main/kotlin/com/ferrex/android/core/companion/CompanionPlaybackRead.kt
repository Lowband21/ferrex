package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.PlaybackSession
import com.ferrex.android.core.companion.wire.ReceiverSnapshot
import com.ferrex.android.core.companion.wire.SessionPlaybackProjection

/** Local monotonic exchange bounds are retained without assuming symmetric network delay. */
data class ReceivedSessionPlayback(val projection: SessionPlaybackProjection,
    val sentAtUs: Long, val receivedAtUs: Long) {
    init { require(sentAtUs >= 0 && receivedAtUs >= sentAtUs) }
}

/** One coherent native/session read. Only older servers need the compatibility pair of reads. */
data class CompanionPlaybackRead(val observation: ReceiverSnapshot?, val session: PlaybackSession?,
    val received: ReceivedSessionPlayback? = null)
