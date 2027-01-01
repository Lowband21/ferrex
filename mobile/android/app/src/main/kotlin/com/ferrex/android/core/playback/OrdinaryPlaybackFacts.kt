@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.os.SystemClock
import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.playback.receiver.Media3NativeQueue

/** One fresh native query; requested positions and retained receiver snapshots are excluded. */
internal data class OrdinaryPlaybackFacts(val launch: Long, val logicalId: String, val sampledUs: Long,val requestedUs: Long,
    val uncertaintyUs: Long, val positionUs: Long?, val playing: Boolean, val paused: Boolean,
    val loading: Boolean, val rendered: Boolean, val rate: Float, val volume: Float, val failure: String?,
    val durationUs: Long? = null, val bufferedUs: Long? = null)

internal suspend fun PlaybackSessionHost.sampleOrdinaryPlayback(): OrdinaryPlaybackFacts? {
    val route=activeRoute ?: return null
    val launch=launchId
    val actual=player ?: return null
    val sent=SystemClock.elapsedRealtimeNanos()/1000
    // Positive delivery orders this query after the ordinary setter on the actual playback queue.
    try {
        (actual as? ExoPlayer)?.let { Media3NativeQueue.after(it).join() }
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        // An ordinary Stop/replacement can retire the queried playback queue.
        // It supplies no fresh fact and must not kill the retained sampler loop.
        return null
    }
    if (launchId!=launch || player!==actual || activeRoute!=route) return null
    val sampled=SystemClock.elapsedRealtimeNanos()/1000
    val ready=actual.playbackState==Player.STATE_READY
    val position = if (ready) actual.currentPosition.coerceAtLeast(0) else null
    val buffered = if (position != null && actual is ExoPlayer) {
        actual.bufferedPosition.takeIf { it >= position }?.minus(position)
    } else null
    return OrdinaryPlaybackFacts(launch,route.logicalMediaId,sent+(sampled-sent)/2,sent,(sampled-sent+1)/2,
        position?.times(1000),
        actual.isPlaying,ready && !actual.playWhenReady,!ready && !ordinaryRenderingObserved,ordinaryRenderingObserved,
        actual.playbackParameters.speed,reportedVolume(actual.volume),(state.value as? PlaybackPlayerState.Error)?.failure?.message,
        actual.duration.takeIf { ready && it != androidx.media3.common.C.TIME_UNSET && it > 0 }?.times(1000),
        buffered?.times(1000))
}
/** Where the film is, and whether it moves. Without more of it the last picture stands, also while
 * the player waits for the server to open the film again. */
internal fun PlaybackSessionHost.place(): Pair<Long, Boolean>? {
    val actual = player ?: return null
    if (activeRoute == null || !ordinaryRenderingObserved) return null
    val interrupted = (state.value as? PlaybackPlayerState.Loading)?.reconnecting == true
    if (!interrupted && actual.playbackState != Player.STATE_READY && actual.playbackState != Player.STATE_BUFFERING) return null
    return actual.currentPosition.coerceAtLeast(0) to actual.isPlaying
}
internal fun PlaybackSessionHost.setOrdinaryRate(rate: Float): Boolean = dispatchControl(
    PlaybackControl.Parameters(PlaybackParameters(rate)),origin=PlaybackInputOrigin.Receiver)
