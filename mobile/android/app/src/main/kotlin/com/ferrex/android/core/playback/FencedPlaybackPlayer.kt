@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.TrackSelectionParameters

/** Project the server's channel controls to both Media3 and the notification.
 * A stale or reconnecting screen still owns its volume and tracks. */
internal data class ChannelControls(val occurrence: String, val shared: Boolean,
    val previous: Boolean = false, val next: Boolean = false) {
    fun allows(control: PlaybackControl) = when (control) {
        is PlaybackControl.Tracks, is PlaybackControl.Volume, is PlaybackControl.Muted -> true
        is PlaybackControl.Parameters, is PlaybackControl.QueueJump -> false
        PlaybackControl.Previous -> shared && previous
        PlaybackControl.Next -> shared && next
        else -> shared
    }
}

/** A retained view cannot control an expired/replaced execution, or replay a completed channel ticket. */
internal open class FencedPlaybackPlayer(private val source: Player, private val canControl: () -> Boolean,
    private val dispatch: (PlaybackControl) -> Unit,
    private val replay: () -> Boolean = { false },
    private val queueEnabled: (PlaybackControl) -> Boolean = { false },
    private val queueCurrent: () -> Boolean = canControl,
    private val canPause: () -> Boolean = canControl,
    private val channelControls: () -> ChannelControls? = { null },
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
    private fun allowed(control: PlaybackControl) = channelControls()?.allows(control) != false
    private fun submit(control: PlaybackControl) { if (canControl() && allowed(control)) dispatch(control) }
    private fun replayEnded() = channelControls() == null && source.playbackState == Player.STATE_ENDED && replay()
    override fun play() = playWhenReady(true)
    override fun pause() = playWhenReady(false)
    override fun setPlayWhenReady(playWhenReady: Boolean) = playWhenReady(playWhenReady)
    private fun playWhenReady(playing: Boolean) {
        val control = PlaybackControl.SetPlaying(playing)
        if (allowed(control) && (!playing || !replayEnded()) && canPause()) dispatch(control)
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
        channelControls()?.let { group ->
            remove(Player.COMMAND_SET_SPEED_AND_PITCH)
            if (!group.shared) {
                remove(Player.COMMAND_PLAY_PAUSE)
                remove(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)
                remove(Player.COMMAND_SEEK_TO_DEFAULT_POSITION)
                remove(Player.COMMAND_SEEK_TO_MEDIA_ITEM)
                remove(Player.COMMAND_SEEK_BACK)
                remove(Player.COMMAND_SEEK_FORWARD)
            }
        }
        val previous = canNavigate(PlaybackControl.Previous)
        val next = canNavigate(PlaybackControl.Next)
        if (previous) { add(Player.COMMAND_SEEK_TO_PREVIOUS); add(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM) }
        else { remove(Player.COMMAND_SEEK_TO_PREVIOUS); remove(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM) }
        if (next) { add(Player.COMMAND_SEEK_TO_NEXT); add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM) }
        else { remove(Player.COMMAND_SEEK_TO_NEXT); remove(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM) }
    }.build()
    override fun isCommandAvailable(command: Int): Boolean = availableCommands.contains(command)

    private fun canNavigate(control: PlaybackControl) = queueCurrent() && allowed(control) && queueEnabled(control)
    private fun navigate(control: PlaybackControl) { if (canNavigate(control)) dispatch(control) }
    internal fun jumpToQueue(key: String): Boolean {
        val control = PlaybackControl.QueueJump(key)
        if (!canNavigate(control)) return false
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
        if (channelControls() == null && canControl() && speed.isFinite() && speed > 0) setPlaybackParameters(source.playbackParameters.withSpeed(speed))
    }
}
