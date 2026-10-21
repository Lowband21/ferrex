@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionParameters

/** A retained view cannot control an expired/replaced execution, or replay a completed channel ticket. */
internal open class FencedPlaybackPlayer(player: Player, private val canControl: () -> Boolean,
    private val dispatch: (PlaybackControl) -> Unit,
) : ForwardingPlayer(player) {
    private fun submit(control: PlaybackControl) { if (canControl()) dispatch(control) }
    override fun play() = submit(PlaybackControl.SetPlaying(true))
    override fun pause() = submit(PlaybackControl.SetPlaying(false))
    override fun setPlayWhenReady(playWhenReady: Boolean) = submit(PlaybackControl.SetPlaying(playWhenReady))
    override fun seekTo(positionMs: Long) = submit(PlaybackControl.Seek(positionMs))
    override fun seekTo(mediaItemIndex: Int, positionMs: Long) = submit(PlaybackControl.Seek(positionMs, mediaItemIndex))
    override fun seekBack() = submit(PlaybackControl.SeekBack)
    override fun seekForward() = submit(PlaybackControl.SeekForward)
    override fun setVolume(volume: Float) = submit(PlaybackControl.Volume(volume))
    override fun setTrackSelectionParameters(parameters: TrackSelectionParameters) = submit(PlaybackControl.Tracks(parameters))
}
