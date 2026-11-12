@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.TrackSelectionParameters

// The existing Media3 phone menu's supported rates; pitch has no product control.
private val LOCAL_PLAYBACK_SPEEDS = setOf(0.25f, 0.5f, 0.75f, 1f, 1.25f, 1.5f, 2f)

/** Inputs from screens, platform media controls and remote delivery share these native semantics. */
internal sealed interface PlaybackControl {
    data class SetPlaying(val playing: Boolean) : PlaybackControl
    data class Seek(val positionMs: Long, val mediaItemIndex: Int? = null) : PlaybackControl
    data class SeekDefault(val mediaItemIndex: Int? = null) : PlaybackControl
    data object SeekBack : PlaybackControl
    data object SeekForward : PlaybackControl
    data object Previous : PlaybackControl
    data object Next : PlaybackControl
    data class QueueJump(val key: String) : PlaybackControl
    data class Volume(val level: Float) : PlaybackControl
    data class Muted(val muted: Boolean) : PlaybackControl
    data class Tracks(val parameters: TrackSelectionParameters) : PlaybackControl
    data class Parameters(val parameters: PlaybackParameters) : PlaybackControl

    val changesSource: Boolean get() = when (this) {
        is SetPlaying -> playing
        is Volume, is Muted -> false
        else -> true
    }

    fun supportedBy(player: Player): Boolean {
        // These replace an ordinary source through its existing owner. Media3
        // deliberately has one item, so native playlist commands are irrelevant.
        if (this is Previous || this is Next || this is QueueJump) return true
        val command = when (this) {
            is SetPlaying -> Player.COMMAND_PLAY_PAUSE
            is Seek -> Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM
            is SeekDefault -> Player.COMMAND_SEEK_TO_DEFAULT_POSITION
            SeekBack -> Player.COMMAND_SEEK_BACK
            SeekForward -> Player.COMMAND_SEEK_FORWARD
            Previous, Next, is QueueJump -> return true
            is Volume, is Muted -> Player.COMMAND_SET_VOLUME
            is Tracks -> Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS
            is Parameters -> Player.COMMAND_SET_SPEED_AND_PITCH
        }
        if (!player.isCommandAvailable(command)) return false
        return when (this) {
            is Seek -> positionMs >= 0 && (mediaItemIndex == null || mediaItemIndex == player.currentMediaItemIndex) &&
                (player.duration <= 0 || positionMs <= player.duration)
            is SeekDefault -> mediaItemIndex == null || mediaItemIndex == player.currentMediaItemIndex
            is Volume -> level.isFinite() && level in 0f..1f
            is Muted -> player.isCommandAvailable(Player.COMMAND_GET_VOLUME)
            is Parameters -> parameters.speed.isFinite() && parameters.speed in 0.01f..8f && parameters.pitch == 1f
            else -> true
        }
    }

    /** A setter is submission only. The caller separately establishes native observation. */
    fun applyTo(player: Player, volume: (Float) -> Unit = { player.volume = it }, muted: (Boolean) -> Unit = {}) {
        when (this) {
            is SetPlaying -> player.playWhenReady = playing
            is Seek -> player.seekTo(positionMs)
            is SeekDefault -> if (mediaItemIndex == null) player.seekToDefaultPosition() else player.seekToDefaultPosition(mediaItemIndex)
            SeekBack -> player.seekBack()
            SeekForward -> player.seekForward()
            Previous, Next, is QueueJump -> error("Queue input must be submitted to the playback owner")
            is Volume -> volume(level)
            is Muted -> muted(this.muted)
            is Tracks -> player.trackSelectionParameters = parameters
            is Parameters -> player.playbackParameters = parameters
        }
    }
}

/** Only platform/screen input creates a human intent. Server delivery keeps its captured authority. */
internal enum class PlaybackInputOrigin { Local, Receiver }

/** Admission and setter delivery are distinct from actual playback observation. */
internal enum class PlaybackControlResult { Applied, Rejected, EffectUnknown }
