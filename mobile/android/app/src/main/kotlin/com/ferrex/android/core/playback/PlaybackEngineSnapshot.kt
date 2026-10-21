@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Player

/**
 * Queried player state sampled at a real event. sampledPositionMs may still be Media3's masked seek
 * offset, so it is NOT the connected protocol's ConfirmedPosition. Passive events do not consume
 * control revisions. The transport must supply actual seek/output witnesses before advertising seek.
 */
internal data class PlaybackEngineSnapshot(
    val launchId: Long,
    val context: PlaybackContext?,
    val eventSequence: Long,
    val sampledPositionMs: Long?,
    val durationMs: Long?,
    val playing: Boolean,
    val playWhenReady: Boolean,
    val playbackState: Int,
    val volume: Float?,
    val muted: Boolean,
    val tracks: List<PlaybackTrackGroupSnapshot>,
    val commands: Set<Int>,
) {
    companion object {
        fun capture(id: Long, context: PlaybackContext?, sequence: Long, player: Player, muted: Boolean): PlaybackEngineSnapshot {
            val positionKnown = player.playbackState == Player.STATE_READY || player.playbackState == Player.STATE_ENDED
            val commands = player.availableCommands.let { set -> (0 until set.size()).map { set[it] }.toSet() }
            return PlaybackEngineSnapshot(
                id, context, sequence,
                player.currentPosition.coerceAtLeast(0).takeIf { positionKnown },
                player.duration.takeIf { positionKnown && it > 0 && it != C.TIME_UNSET },
                player.isPlaying, player.playWhenReady, player.playbackState,
                player.volume.takeIf { Player.COMMAND_GET_VOLUME in commands }, muted,
                if (Player.COMMAND_GET_TRACKS in commands) player.currentTracks.toPlaybackTrackGroupSnapshots() else emptyList(),
                commands,
            )
        }
    }
}
