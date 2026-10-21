package com.ferrex.android.core.companion

import android.os.Handler
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import java.util.concurrent.CompletionException

/**
 * Player boundary for the runtime owner's ONE MediaSession. It creates no service, session, decoder,
 * audio-focus owner or Activity scope. Runtime swaps this Player into its service-owned session.
 * Transport receipts never mask observed position/playWhenReady, including while a command is pending.
 */
@UnstableApi
class CompanionRemotePlayer(
    private val controller: CompanionController,
    serviceScope: CoroutineScope,
    looper: Looper,
    private val nowMillis: () -> Long,
) : SimpleBasePlayer(looper) {
    private val handler = Handler(looper)
    private var closed = false
    private val subscription: Job = serviceScope.launch {
        controller.state.collect { handler.post { if (!closed) invalidateState() } }
    }

    override fun getState(): State = observedState()

    // SimpleBasePlayer otherwise optimistically publishes the requested pause/seek/volume.
    override fun getPlaceholderState(suggestedPlaceholderState: State): State = observedState()

    private fun observedState(): State {
        val s = controller.state.value
        val now = nowMillis()
        val selected = s.selection
        val actual = s.observation?.takeIf { selected != null && it.receiver == selected.target.key }
        val retained = s.pendingMoveSource()?.takeIf { actual?.sessionId == null }
        val observation = retained ?: actual
        val usable = selected != null && selected.authority == s.authority && selected.validUntilMillis > now &&
            selected.target.eligibleUntilMillis > now && s.targets.any { it.key == selected.target.key && it.eligibleUntilMillis > now } &&
            observation != null && s.observationFresh && observation.freshUntilMillis > now
        val commands = Player.Commands.Builder()
            .add(Player.COMMAND_GET_CURRENT_MEDIA_ITEM).add(Player.COMMAND_GET_TIMELINE)
            .add(Player.COMMAND_GET_METADATA).add(Player.COMMAND_RELEASE)
        fun available(command: CompanionCommand) = !closed && CompanionController.canRequest(s, command, now)
        if (available(CompanionCommand.Stop)) commands.add(Player.COMMAND_STOP)
        if (available(CompanionCommand.Play) || available(CompanionCommand.Pause)) commands.add(Player.COMMAND_PLAY_PAUSE)
        if (observation?.durationMillis != null && available(CompanionCommand.Seek(observation.positionMillis ?: 0))) {
            commands.add(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)
        }
        // BasePlayer's final seekToNext needs another timeline item (or a live window). The
        // server owns semantic Episode/Item/Turn advancement; request(Next) carries that exact
        // action through the existing host bridge without inventing a second playlist item.
        if (observation?.volume != null) commands.add(Player.COMMAND_GET_VOLUME)
        if (observation?.volume?.let { available(CompanionCommand.Volume(it)) } == true) commands.add(Player.COMMAND_SET_VOLUME)
        val builder = State.Builder().setAvailableCommands(commands.build())
        if (observation == null || observation.sessionId == null) return builder.build()
        val identity = listOfNotNull(observation.subtitle?.takeIf { it.isNotBlank() }, observation.title).joinToString(" · ")
        val item = MediaItem.Builder().setMediaId(observation.sessionId)
            .setMediaMetadata(MediaMetadata.Builder().setTitle(identity).setArtist(s.destination?.label)
                .setSubtitle(s.destination?.label).setDescription(observation.subtitle).build()).build()
        val data = MediaItemData.Builder(observation.sessionId).setMediaItem(item)
            .setIsSeekable(available(CompanionCommand.Seek(observation.positionMillis ?: 0)))
            .setIsDynamic(false)
        observation.durationMillis?.takeIf { it <= Long.MAX_VALUE / 1000 }?.let { data.setDurationUs(it * 1000) }
        val playbackState = if (retained != null) Player.STATE_BUFFERING else if (!usable) Player.STATE_IDLE else when (observation.status) {
            CompanionPlaybackStatus.Idle, CompanionPlaybackStatus.Failed -> Player.STATE_IDLE
            CompanionPlaybackStatus.Loading, CompanionPlaybackStatus.Seeking -> Player.STATE_BUFFERING
            CompanionPlaybackStatus.Ended -> Player.STATE_ENDED
            CompanionPlaybackStatus.Playing, CompanionPlaybackStatus.Paused -> Player.STATE_READY
        }
        return builder.setPlaylist(listOf(data.build())).setCurrentMediaItemIndex(0)
            .setPlaybackState(playbackState)
            .setPlayWhenReady(retained == null && usable && observation.status == CompanionPlaybackStatus.Playing, Player.PLAY_WHEN_READY_CHANGE_REASON_REMOTE)
            // Fixed observed position: never extrapolate disconnected viewing or fabricate seek completion.
            .setContentPositionMs(PositionSupplier.getConstant(observation.positionMillis ?: C.TIME_UNSET))
            .setContentBufferedPositionMs(PositionSupplier.getConstant(observation.positionMillis ?: C.TIME_UNSET))
            .setVolume(observation.volume ?: 1f).build()
    }

    override fun handleStop(): com.google.common.util.concurrent.ListenableFuture<*> = dispatch(CompanionCommand.Stop)

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> =
        dispatch(if (playWhenReady) CompanionCommand.Play else CompanionCommand.Pause)

    override fun handleSetVolume(volume: Float): ListenableFuture<*> = dispatch(CompanionCommand.Volume(volume))

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        val command = if (seekCommand == Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM && mediaItemIndex == 0 && positionMs != C.TIME_UNSET)
            CompanionCommand.Seek(positionMs) else null
        return command?.let(::dispatch) ?: Futures.immediateFailedFuture<Unit>(IllegalStateException("Seek unavailable"))
    }

    /**
     * Local enqueue result only, never a transport receipt or execution result. Read controller.state
     * for immutable pending/uncertain/observed command status; no synthetic Media3 track indices.
     */
    fun request(command: CompanionCommand): ListenableFuture<*> {
        verifyApplicationThread()
        return dispatch(command)
    }

    /** Actual context-specific action for the existing host's notification/session controls. */
    fun nextCommand(): CompanionCommand.Next? {
        verifyApplicationThread()
        if (closed) return null
        val state = controller.state.value
        return state.observation?.next?.let(CompanionCommand::Next)
            ?.takeIf { CompanionController.canRequest(state, it, nowMillis()) }
    }

    private fun dispatch(command: CompanionCommand): ListenableFuture<*> {
        if (closed) return Futures.immediateFailedFuture<Unit>(IllegalStateException("Remote player released"))
        val receipt = controller.request(command)
        // Media3 suppresses invalidateState while a handle future is pending. Only local dispatch
        // belongs to this future; transport uncertainty remains in the service-owned controller.
        if (receipt.isCompletedExceptionally) {
            try { receipt.join() }
            catch (failure: CompletionException) {
                return Futures.immediateFailedFuture<Unit>(failure.cause ?: failure)
            }
        }
        return Futures.immediateVoidFuture()
    }

    override fun handleRelease(): ListenableFuture<*> {
        closed = true
        subscription.cancel()
        // Releasing this adapter neither stops a remote target nor clears the service-owned controller.
        return Futures.immediateVoidFuture()
    }
}
