@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.TrackSelectionParameters

/** A retained view cannot control an expired/replaced execution, or replay a completed channel ticket. */
internal open class FencedPlaybackPlayer(private val source: Player, private val canControl: () -> Boolean,
    private val dispatch: (PlaybackControl) -> Unit,
    private val replay: () -> Boolean = { false },
    private val queueEnabled: (PlaybackControl) -> Boolean = { false },
    private val queueCurrent: () -> Boolean = canControl,
    private val canPause: () -> Boolean = canControl,
) : ForwardingPlayer(source) {
    private val queueListeners = linkedSetOf<Player.Listener>()
    private var announcedCommands: Player.Commands? = null
    override fun addListener(listener: Player.Listener) {
        queueListeners += listener
        super.addListener(listener)
    }
    override fun removeListener(listener: Player.Listener) {
        queueListeners -= listener
        super.removeListener(listener)
    }
    /** Native playlists have one item; publish owner-derived command changes to Media3 controls. */
    internal fun refreshQueueCommands() {
        val commands = availableCommands
        if (commands == announcedCommands) return
        announcedCommands = commands
        val events = Player.Events(androidx.media3.common.FlagSet.Builder()
            .add(Player.EVENT_AVAILABLE_COMMANDS_CHANGED).build())
        queueListeners.toList().forEach { listener ->
            listener.onAvailableCommandsChanged(commands)
            listener.onEvents(this, events)
        }
    }
    private fun submit(control: PlaybackControl) { if (canControl()) dispatch(control) }
    private fun replayEnded() = source.playbackState == Player.STATE_ENDED && replay()
    override fun play() = playWhenReady(true)
    override fun pause() = playWhenReady(false)
    override fun setPlayWhenReady(playWhenReady: Boolean) = playWhenReady(playWhenReady)
    private fun playWhenReady(playing: Boolean) {
        if ((!playing || !replayEnded()) && canPause()) dispatch(PlaybackControl.SetPlaying(playing))
    }
    override fun seekToDefaultPosition() { if (!replayEnded()) submit(PlaybackControl.SeekDefault()) }
    override fun seekToDefaultPosition(mediaItemIndex: Int) {
        if (mediaItemIndex == source.currentMediaItemIndex && replayEnded()) return
        submit(PlaybackControl.SeekDefault(mediaItemIndex))
    }
    // Source/playlist lifetime belongs to the service and server-issued preparations.
    override fun prepare() {}
    override fun release() {}
    override fun getAvailableCommands(): Player.Commands = source.availableCommands.buildUpon().apply {
        val previous = queueCurrent() && queueEnabled(PlaybackControl.Previous)
        val next = queueCurrent() && queueEnabled(PlaybackControl.Next)
        if (previous) { add(Player.COMMAND_SEEK_TO_PREVIOUS); add(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM) }
        else { remove(Player.COMMAND_SEEK_TO_PREVIOUS); remove(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM) }
        if (next) { add(Player.COMMAND_SEEK_TO_NEXT); add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM) }
        else { remove(Player.COMMAND_SEEK_TO_NEXT); remove(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM) }
    }.build()
    override fun isCommandAvailable(command: Int): Boolean = availableCommands.contains(command)

    private fun navigate(control: PlaybackControl) { if (queueCurrent() && queueEnabled(control)) dispatch(control) }
    internal fun jumpToQueue(key: String): Boolean {
        val control = PlaybackControl.QueueJump(key)
        if (!queueCurrent() || !queueEnabled(control)) return false
        dispatch(control)
        return true
    }
    override fun seekToNext() = navigate(PlaybackControl.Next)
    override fun seekToNextMediaItem() = navigate(PlaybackControl.Next)
    override fun seekToNextWindow() = navigate(PlaybackControl.Next)
    override fun next() = navigate(PlaybackControl.Next)
    override fun seekToPrevious() = navigate(PlaybackControl.Previous)
    override fun seekToPreviousMediaItem() = navigate(PlaybackControl.Previous)
    override fun seekToPreviousWindow() = navigate(PlaybackControl.Previous)
    override fun seekTo(positionMs: Long) = submit(PlaybackControl.Seek(positionMs))
    override fun seekTo(mediaItemIndex: Int, positionMs: Long) = submit(PlaybackControl.Seek(positionMs, mediaItemIndex))
    override fun seekBack() = submit(PlaybackControl.SeekBack)
    override fun seekForward() = submit(PlaybackControl.SeekForward)
    override fun setVolume(volume: Float) = submit(PlaybackControl.Volume(volume))
    override fun setTrackSelectionParameters(parameters: TrackSelectionParameters) = submit(PlaybackControl.Tracks(parameters))
    // Media3's visible speed menu calls setPlaybackParameters; it must fence just like a seek.
    override fun setPlaybackParameters(playbackParameters: PlaybackParameters) = submit(PlaybackControl.Parameters(playbackParameters))
    override fun setPlaybackSpeed(speed: Float) {
        if (canControl() && speed.isFinite() && speed > 0) setPlaybackParameters(source.playbackParameters.withSpeed(speed))
    }
}
