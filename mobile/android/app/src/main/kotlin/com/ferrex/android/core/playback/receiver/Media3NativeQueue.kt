@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.receiver

import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.PlayerMessage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext

/** Created on the application looper after setters; delivered on ExoPlayer's actual playback queue. */
internal class Media3NativeQueue private constructor(private val message: PlayerMessage) {
    suspend fun join() {
        // No timeout/cancel on the message. A cancelled observer cannot produce a completed barrier.
        val delivered = withContext(NonCancellable + Dispatchers.IO) { message.blockUntilDelivered() }
        check(delivered) { "Media3 did not positively deliver the native queue barrier" }
    }
    companion object {
        fun after(player: ExoPlayer) = Media3NativeQueue(
            player.createMessage { _, _ -> }.setLooper(player.playbackLooper).send(),
        )
    }
}
