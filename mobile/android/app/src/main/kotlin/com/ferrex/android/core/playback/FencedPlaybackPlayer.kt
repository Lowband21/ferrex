@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionParameters

/** A retained view cannot control an expired/replaced execution, or replay a completed channel ticket. */
internal class FencedPlaybackPlayer(player: Player, private val canControl: () -> Boolean) : ForwardingPlayer(player) {
    override fun play() { if (canControl()) super.play() }
    override fun pause() { if (canControl()) super.pause() }
    override fun setPlayWhenReady(playWhenReady: Boolean) { if (canControl()) super.setPlayWhenReady(playWhenReady) }
    override fun seekTo(positionMs: Long) { if (canControl()) super.seekTo(positionMs) }
    override fun seekTo(mediaItemIndex: Int, positionMs: Long) { if (canControl()) super.seekTo(mediaItemIndex, positionMs) }
    override fun seekBack() { if (canControl()) super.seekBack() }
    override fun seekForward() { if (canControl()) super.seekForward() }
    override fun setVolume(volume: Float) { if (canControl()) super.setVolume(volume) }
    override fun setTrackSelectionParameters(parameters: TrackSelectionParameters) { if (canControl()) super.setTrackSelectionParameters(parameters) }
}
