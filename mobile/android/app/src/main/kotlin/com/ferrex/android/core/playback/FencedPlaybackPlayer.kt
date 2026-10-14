@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionParameters

/** A retained view cannot control an expired/replaced execution, or replay a completed channel ticket. */
internal class FencedPlaybackPlayer(player: Player, private val canControl: () -> Boolean,
    private val beforeControl: () -> Unit = {},
) : ForwardingPlayer(player) {
    private fun mutate(effect: () -> Unit) { if (canControl()) { beforeControl(); effect() } }
    override fun play() = mutate { super.play() }
    override fun pause() = mutate { super.pause() }
    override fun setPlayWhenReady(playWhenReady: Boolean) = mutate { super.setPlayWhenReady(playWhenReady) }
    override fun seekTo(positionMs: Long) = mutate { super.seekTo(positionMs) }
    override fun seekTo(mediaItemIndex: Int, positionMs: Long) = mutate { super.seekTo(mediaItemIndex, positionMs) }
    override fun seekBack() = mutate { super.seekBack() }
    override fun seekForward() = mutate { super.seekForward() }
    override fun setVolume(volume: Float) = mutate { super.setVolume(volume) }
    override fun setTrackSelectionParameters(parameters: TrackSelectionParameters) = mutate { super.setTrackSelectionParameters(parameters) }
}
