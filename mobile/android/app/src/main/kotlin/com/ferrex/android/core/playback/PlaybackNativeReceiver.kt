@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import kotlinx.coroutines.flow.StateFlow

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

internal sealed interface NativePlaybackAction {
    data class SetPlaying(val playing: Boolean) : NativePlaybackAction
    data class Seek(val positionMs: Long) : NativePlaybackAction
    data class SetMuted(val muted: Boolean) : NativePlaybackAction
    data class SetVolume(val volume: Float) : NativePlaybackAction
    data class SelectTrack(val type: Int, val group: Int?, val track: Int?) : NativePlaybackAction
}

internal enum class NativeDispatchResult { Dispatched, AlreadyConsumed, Rejected, Unsupported, CapacityReached }

/**
 * Called only after the companion owner durably authorizes and journals the full permit.
 * This adapter supplies no network semantics, fake viewing identities, queue or completion writer.
 * Dispatched is never Observed; the transport must correlate subsequent actual engine readback.
 */
internal class PlaybackNativeReceiver(private val host: PlaybackSessionHost) {
    private val consumed = mutableSetOf<String>()
    /** Wakeup stream only; publication/readback must use currentSnapshot to fence scope immediately. */
    val snapshots: StateFlow<PlaybackEngineSnapshot?> get() = host.engine
    fun currentSnapshot(): PlaybackEngineSnapshot? = host.currentEngineSnapshot()

    fun execute(
        executionId: String,
        operationId: String,
        launchId: Long,
        context: PlaybackContext,
        action: NativePlaybackAction,
        isAuthorized: () -> Boolean,
    ): NativeDispatchResult {
        if (executionId in consumed || operationId in consumed) return NativeDispatchResult.AlreadyConsumed
        if (consumed.size >= 512) return NativeDispatchResult.CapacityReached
        if (executionId.isBlank() || operationId.isBlank() || !isAuthorized() || !host.acceptsExecution(launchId, context)) return NativeDispatchResult.Rejected
        val player = host.player ?: return NativeDispatchResult.Rejected
        // Media3 1.5.1 masks requested seek positions immediately. A confirmed seek witness is not
        // supplied by Player.onEvents, so this receiver does not release connected seek yet.
        if (action is NativePlaybackAction.Seek) return NativeDispatchResult.Unsupported
        val command = when (action) {
            is NativePlaybackAction.SetPlaying -> Player.COMMAND_PLAY_PAUSE
            is NativePlaybackAction.Seek -> Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM
            is NativePlaybackAction.SetVolume, is NativePlaybackAction.SetMuted -> Player.COMMAND_SET_VOLUME
            is NativePlaybackAction.SelectTrack -> Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS
        }
        if (!player.isCommandAvailable(command)) return NativeDispatchResult.Unsupported
        if ((action is NativePlaybackAction.SetVolume || action is NativePlaybackAction.SetMuted) &&
            !player.isCommandAvailable(Player.COMMAND_GET_VOLUME)) return NativeDispatchResult.Unsupported
        val trackOverride = if (action is NativePlaybackAction.SelectTrack) {
            if (action.type != C.TRACK_TYPE_AUDIO && action.type != C.TRACK_TYPE_TEXT) return NativeDispatchResult.Unsupported
            if (action.group == null && action.track == null && action.type == C.TRACK_TYPE_TEXT) null
            else {
                val group = action.group?.let { player.currentTracks.groups.getOrNull(it) } ?: return NativeDispatchResult.Unsupported
                val track = action.track ?: return NativeDispatchResult.Unsupported
                if (group.type != action.type || track !in 0 until group.length || !group.isTrackSupported(track)) return NativeDispatchResult.Unsupported
                TrackSelectionOverride(group.mediaTrackGroup, track)
            }
        } else null
        if (action is NativePlaybackAction.Seek && (action.positionMs < 0 || player.duration <= 0 || action.positionMs > player.duration)) return NativeDispatchResult.Unsupported
        if (action is NativePlaybackAction.SetVolume && (!action.volume.isFinite() || action.volume !in 0f..1f)) return NativeDispatchResult.Unsupported
        // Check again immediately before effect and consume even if a setter throws; never blind replay.
        if (!isAuthorized() || !host.acceptsExecution(launchId, context)) return NativeDispatchResult.Rejected
        consumed += executionId
        consumed += operationId
        when (action) {
            is NativePlaybackAction.SetPlaying -> player.playWhenReady = action.playing
            is NativePlaybackAction.Seek -> player.seekTo(action.positionMs)
            is NativePlaybackAction.SetVolume -> host.setVolume(action.volume)
            is NativePlaybackAction.SetMuted -> host.setMuted(action.muted)
            is NativePlaybackAction.SelectTrack -> player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                .clearOverridesOfType(action.type)
                .setTrackTypeDisabled(action.type, trackOverride == null)
                .apply { if (trackOverride != null) addOverride(trackOverride) }
                .build()
        }
        return NativeDispatchResult.Dispatched
    }
}
