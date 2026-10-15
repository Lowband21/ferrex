@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import com.ferrex.android.core.playback.ChannelExecutionContext
import com.ferrex.android.core.playback.PlaybackContextKind
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.android.core.channels.channelJson
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.serialization.encodeToString
import kotlin.math.roundToInt

/** Exact issued context and distinct mutable reporter seed; only a fresh Applied result may install it. */
internal data class ServiceIssuedPlaybackContext(val issued: PlaybackContext, val initialViewingRevision: Long) : com.ferrex.android.core.playback.PlaybackContext {
    init { issued.validate(); require(initialViewingRevision >= 0) }
    override val kind get() = when (issued) {
        is PlaybackContext.Ordinary -> PlaybackContextKind.Ordinary
        is PlaybackContext.FiniteChannel -> PlaybackContextKind.FiniteChannel
        is PlaybackContext.PersonalChannel -> PlaybackContextKind.PersonalChannel
    }
}
internal fun com.ferrex.android.core.playback.PlaybackContext.toReceiverWireContext(): PlaybackContext? = when (this) {
    is ServiceIssuedPlaybackContext -> issued
    is ChannelExecutionContext -> when (val context = receiverSourceContext()) {
        is ChannelPlaybackContext.Finite -> PlaybackContext.FiniteChannel(context.modeRevision, context.sessionRevision,
            connectedJson.decodeFromString<ChannelPlaybackTicket>(connectedJson.encodeToString(context.ticket)))
        is ChannelPlaybackContext.Personal -> PlaybackContext.PersonalChannel(context.modeRevision, context.sessionRevision,
            connectedJson.decodeFromString<PersonalChannelPlaybackTicket>(connectedJson.encodeToString(context.ticket)))
    }
    else -> null // Legacy ordinary routes have no issued viewing binding; never fabricate one.
}
internal data class ReceiverTrackAddress(val type: Int, val group: Int, val track: Int, val override: TrackSelectionOverride)

/** One enrolled scope projects actual local engine facts, without another player or progress writer. */
internal class ReceiverNativeSnapshotOwner(
    private val host: PlaybackSessionHost,
    val scope: ReceiverExecutionScope,
    facts: ReceiverEnrollmentFacts,
    processScope: CoroutineScope,
    // Retain across authority reenrollment when native owner/generation is unchanged.
    private val positions: ReceiverActualPosition = host.receiverActualPositions,
    private val idleOrdinaryStartAvailable: () -> Boolean = { false },
    /** Private actual source witness, distinct from the optional last server-published sequence. */
    actualPredecessor: ReceiverOrdinarySourceClosure? = null,
    private val idleChannelStartAvailable: (ContextKind) -> Boolean = { false },
    actualEndedPredecessor: ReceiverSnapshot? = null,
    private val eofBoundaryAvailable: () -> Boolean = { false },
    private val transferAvailable: (PlaybackContext?) -> Boolean = { false },
    actualQuiescedPredecessor: ReceiverSnapshot? = null,
    private val nextEpisodeAvailable: () -> Boolean = { false },
    actualChannelPredecessor: ReceiverSnapshot? = null,
    private val channelSourceNowAvailable: (ContextKind) -> Boolean = { false },
    private val channelNextSourceAvailable: (ContextKind) -> Boolean = { false },
    private val freshNextTargetAction: Action? = null,
    private val freshNextTargetAvailable: () -> Boolean = { false },
    private val ordinaryChannelNowAvailable: (ContextKind) -> Boolean = { false },
) {
    private val localMutationSequence = host.localMutationSequence
    private var sequence = maxOf(facts.snapshotSequence ?: 0L, actualPredecessor?.source_snapshot?.sequence ?: 0L,
        actualEndedPredecessor?.sequence ?: 0L, actualQuiescedPredecessor?.sequence ?: 0L, actualChannelPredecessor?.sequence ?: 0L) // null fact explicitly means no prior published snapshot.
    private var last: ReceiverSnapshot? = null
    private var addresses = emptyMap<String, ReceiverTrackAddress>()
    private var closed = false
    private var pendingStartedFence: ReceiverFence? = null
    private var allocationWithheld = actualChannelPredecessor != null
    private var sourceContinuationWithheld = actualQuiescedPredecessor != null
    private val freshNextSource = actualPredecessor?.source_snapshot ?: actualChannelPredecessor
    private var freshNextTargetGeneration: Long? = null
    private val monitor: Job
    init {
        actualChannelPredecessor?.let { require(actualPredecessor == null && actualEndedPredecessor == null && actualQuiescedPredecessor == null &&
            scope.predecessorClosureWitness != null && it.state == RuntimeState.Paused && it.context.isChannelSource() && it.position != null &&
            it.fence.incarnation == scope.incarnation && it.fence.controlEpoch == scope.controlEpoch) }
        require(freshNextTargetAction == null || when (freshNextTargetAction) {
            Action.NextEpisode -> actualPredecessor != null && ordinaryNextSource(actualPredecessor.source_snapshot.context)
            Action.NextItem, Action.NextTurn -> actualChannelPredecessor != null &&
                freshNextTargetAction.channelManualNextContext(actualChannelPredecessor.context) != null
            else -> false
        })
        actualPredecessor?.let { require(scope.predecessorClosureWitness != null && it.source_snapshot.fence.incarnation == scope.incarnation &&
            it.source_snapshot.fence.controlEpoch == scope.controlEpoch) }
        actualEndedPredecessor?.let { require(actualPredecessor == null && scope.predecessorClosureWitness != null && it.state == RuntimeState.Ended &&
            it.position != null && it.fence.incarnation == scope.incarnation && it.fence.controlEpoch == scope.controlEpoch) }
        actualQuiescedPredecessor?.let { require(actualPredecessor == null && actualEndedPredecessor == null && scope.predecessorClosureWitness != null &&
            it.state == RuntimeState.Paused && it.position != null && it.fence.incarnation == scope.incarnation && it.fence.controlEpoch == scope.controlEpoch) }
        require(facts.endpoint == scope.endpoint && facts.receiver.incarnation == scope.incarnation && facts.controlEpoch == scope.controlEpoch)
        capture(null, confirmed = false) // Initial factual projection is available before the enrollment factory returns.
        monitor = processScope.launch(start = CoroutineStart.UNDISPATCHED) {
            combine(host.engine, host.state, host.updates) { _, _, _ -> Unit }.collect { capture(null, confirmed = false) }
        }
    }
    fun close() { closed = true; monitor.cancel() }
    fun snapshot(): ReceiverSnapshot? = last?.takeIf {
        !closed && !host.audioDecoderRecoveryPending && pendingStartedFence == null && host.localMutationSequence == localMutationSequence && it.fence.localGeneration == host.nativeGeneration && it.context == host.context?.toReceiverWireContext()
    }
    fun withholdAllocation() { allocationWithheld = true }
    fun confirmCanonicalIdle(expected: ReceiverFence): Boolean {
        val actual = snapshot() ?: return false
        if (closed || pendingStartedFence != null || actual.fence != expected || actual.context != null || actual.state != RuntimeState.Idle || actual.position != null) return false
        allocationWithheld = false
        return true
    }
    /** Actual private snapshot remains available for Authorize; periodic publication waits for correlated Started. */
    fun publicSnapshot(): ReceiverSnapshot? = if (allocationWithheld || sourceContinuationWithheld) null else snapshot()
    fun confirmTransferredSourceIdle(source: ReceiverSnapshot): Boolean {
        val actual = capture(null, confirmed = false) ?: return false
        if (scope.predecessorClosureWitness == null || actual.context != null || actual.state != RuntimeState.Idle ||
            actual.fence.incarnation != source.fence.incarnation || actual.fence.controlEpoch != source.fence.controlEpoch ||
            actual.fence.localGeneration <= source.fence.localGeneration || actual.sequence <= source.sequence) return false
        sourceContinuationWithheld = false
        return true
    }
    fun captureAllocation(): ReceiverSnapshot? {
        val actual = capture(null, confirmed = false) ?: return null
        val source = freshNextSource
        if (freshNextTargetAction != null && source != null && freshNextTargetGeneration == null && allocationWithheld &&
            scope.predecessorClosureWitness != null && host.player != null && actual.context == null && actual.position == null &&
            actual.state == RuntimeState.Idle && actual.fence.localGeneration > source.fence.localGeneration && actual.sequence > source.sequence) {
            freshNextTargetGeneration = actual.fence.localGeneration
            return capture(null, confirmed = false)
        }
        return actual
    }
    fun beginPreparedStart(expected: ExpectedPlayback): Boolean {
        val current = snapshot() ?: return false
        if (current.context != null || current.state != RuntimeState.Idle || current.fence != expected.fence ||
            current.sequence < expected.snapshotSequence || pendingStartedFence != null) return false
        pendingStartedFence = expected.fence
        return true
    }
    fun completedPreparedStart(player: Player, expected: ExpectedPlayback, prepared: PlaybackContext): ReceiverSnapshot? {
        if (pendingStartedFence != expected.fence || host.player !== player || host.nativeGeneration != expected.fence.localGeneration ||
            host.context?.toReceiverWireContext() != prepared || host.localMutationSequence != localMutationSequence) return null
        return capture(player, confirmed = true)?.takeIf { it.fence == expected.fence && it.context == prepared &&
            it.state in setOf(RuntimeState.Playing, RuntimeState.Paused) && it.sequence > expected.snapshotSequence }
    }
    /** Only an exact current server Observed reply opens passive publication; GET/recovered facts cannot call this. */
    fun confirmStarted(packet: ReceiverObservedPacket, receipt: CommandReceipt): Boolean {
        return publishStarted(packet, receipt.executionId, receipt.observed, receipt.execution == Execution.Observed)
    }
    fun confirmBoundaryStarted(packet: ReceiverObservedPacket, receipt: QueueBoundaryReceipt): Boolean =
        publishStarted(packet, receipt.executionId, receipt.observed, receipt.state == QueueBoundaryState.Started)
    fun confirmTransferStarted(packet: ReceiverObservedPacket, receipt: TransferReceipt): Boolean =
        publishStarted(packet, receipt.destinationExecutionId, receipt.observed, receipt.state == TransferState.DestinationStarted && receipt.ownershipCommitted)
    private fun publishStarted(packet: ReceiverObservedPacket, executionId: WireUuid?, observed: ObservedEffect?, confirmed: Boolean): Boolean {
        if (closed || pendingStartedFence != packet.snapshot.fence || host.nativeGeneration != packet.snapshot.fence.localGeneration ||
            host.localMutationSequence != localMutationSequence || !confirmed || executionId != packet.execution_id || observed != packet.effect) return false
        pendingStartedFence = null
        allocationWithheld = false
        last = packet.snapshot
        val channel = host.context as? ChannelExecutionContext
        if (channel?.confirmReceiverStarted() == true) {
            host.refreshReceiverContext(host.launchId, channel)
            capture(null, confirmed = false)
        }
        return true
    }
    fun address(id: String): ReceiverTrackAddress? = addresses[id]

    /** Completion stays paired to this original scope, even if its HTTP authority has retired. */
    fun completed(player: Player, expected: ExpectedPlayback): ReceiverSnapshot? {
        if (host.localMutationSequence != localMutationSequence || host.player !== player || host.nativeGeneration != expected.fence.localGeneration ||
            host.context?.toReceiverWireContext() != expected.context) return null
        return capture(player, confirmed = true)?.takeIf { it.fence == expected.fence && it.context == expected.context }
    }
    private fun capture(expectedPlayer: Player?, confirmed: Boolean): ReceiverSnapshot? {
        if (host.audioDecoderRecoveryPending) return null
        if (host.localMutationSequence != localMutationSequence) { last = null; addresses = emptyMap(); return null }
        if (!confirmed && pendingStartedFence != null) return null // A passive event cannot bind empty -> prepared context.
        val nativeGeneration = host.nativeGeneration
        val actual = host.player
        if (expectedPlayer != null && actual !== expectedPlayer) return null
        val runtimeContext = host.context
        val context = runtimeContext?.toReceiverWireContext()
        if (runtimeContext != null && context == null) { last = null; addresses = emptyMap(); return null }
        val state = if (context == null) RuntimeState.Idle else when (actual?.playbackState) {
            Player.STATE_READY -> if (actual.isPlaying) RuntimeState.Playing else if (!actual.playWhenReady) RuntimeState.Paused else RuntimeState.Loading
            Player.STATE_ENDED -> RuntimeState.Ended
            Player.STATE_IDLE -> if (actual.playerError != null) RuntimeState.Failed else RuntimeState.Loading
            else -> RuntimeState.Loading
        }
        val position = positions.retained(nativeGeneration).let { previous ->
            if (confirmed && actual != null && context != null && actual.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED)) {
                positions.sampled(nativeGeneration, actual.currentPosition.coerceAtLeast(0),
                    actual.duration.takeIf { it >= 0 && it != C.TIME_UNSET })
            } else previous
        }.takeIf { context != null }
        val commands = actual?.availableCommands
        fun available(command: Int) = commands?.contains(command) == true
        val tracks = mutableMapOf<String, ReceiverTrackAddress>()
        fun trackList(type: Int): List<Track> {
            if (!available(Player.COMMAND_GET_TRACKS)) return emptyList()
            val result = mutableListOf<Track>()
            actual!!.currentTracks.groups.forEachIndexed { groupIndex, group ->
                if (group.type == type) for (trackIndex in 0 until group.length) {
                    if (!group.isTrackSupported(trackIndex) || result.size >= 64) continue
                    val format = group.getTrackFormat(trackIndex)
                    // The complete current native address belongs to this generation, never a title/media surrogate.
                    val digest = receiverSha256((group.mediaTrackGroup.id + ":" + format.toString()).toByteArray()).take(24)
                    val id = "$nativeGeneration:$type:$groupIndex:$trackIndex:$digest"
                    fun text(value: String, limit: Int) = value.filterNot(Char::isISOControl).take(limit).ifEmpty { "Track ${trackIndex + 1}" }
                    result += Track(id, text(format.label ?: format.language ?: "Track ${trackIndex + 1}", 64), format.language?.let { text(it, 8) })
                    tracks[id] = ReceiverTrackAddress(type, groupIndex, trackIndex, TrackSelectionOverride(group.mediaTrackGroup, trackIndex))
                }
            }
            return result
        }
        val audio = trackList(C.TRACK_TYPE_AUDIO); val subtitle = trackList(C.TRACK_TYPE_TEXT)
        fun selected(list: List<Track>): String? = list.firstOrNull { track ->
            val address = tracks.getValue(track.id)
            actual!!.currentTracks.groups[address.group].isTrackSelected(address.track)
        }?.id
        addresses = tracks
        val idleContexts = if (context == null) buildList {
            if (idleOrdinaryStartAvailable()) add(ContextKind.Ordinary)
            for (kind in listOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel)) if (idleChannelStartAvailable(kind)) add(kind)
        } else emptyList()
        val replacementContexts = when {
            context.isChannelSource() -> ContextKind.entries.filter(channelSourceNowAvailable)
            context is PlaybackContext.Ordinary && state in setOf(RuntimeState.Playing, RuntimeState.Paused) ->
                listOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel).filter(ordinaryChannelNowAvailable)
            else -> emptyList()
        }
        val actions = buildList {
            if (idleContexts.isNotEmpty() || replacementContexts.isNotEmpty() || context is PlaybackContext.Ordinary && idleOrdinaryStartAvailable()) add(ActionKind.PlaySelected)
            if (context != null && eofBoundaryAvailable()) { add(ActionKind.QueueMove); add(ActionKind.QueueRemove) }
            if (ordinaryNextSource(context) && nextEpisodeAvailable() && idleOrdinaryStartAvailable() &&
                state in setOf(RuntimeState.Playing, RuntimeState.Paused)) add(ActionKind.NextEpisode)
            if (context.isChannelSource() && state in setOf(RuntimeState.Playing, RuntimeState.Paused) && channelNextSourceAvailable(context!!.contextKind()))
                add(if (context is PlaybackContext.FiniteChannel) ActionKind.NextItem else ActionKind.NextTurn)
            if (context == null && position == null && state == RuntimeState.Idle && actual != null && allocationWithheld &&
                nativeGeneration == freshNextTargetGeneration && freshNextTargetAction != null && freshNextTargetAvailable())
                add(freshNextTargetAction.actionKind())
            if (transferAvailable(context) && (context == null || state in setOf(RuntimeState.Playing, RuntimeState.Paused))) add(ActionKind.Transfer)
            if (context != null && actual != null && state in setOf(RuntimeState.Playing, RuntimeState.Paused)) {
                if (available(Player.COMMAND_PLAY_PAUSE)) { add(ActionKind.Play); add(ActionKind.Pause) }
                if (position != null && available(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) add(ActionKind.Seek)
                if (available(Player.COMMAND_GET_VOLUME) && available(Player.COMMAND_SET_VOLUME)) { add(ActionKind.SetVolume); add(ActionKind.SetMuted) }
                if (available(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)) {
                    if (audio.isNotEmpty()) add(ActionKind.SelectAudio)
                    if (subtitle.isNotEmpty()) add(ActionKind.SelectSubtitle)
                }
            }
        }
        check(sequence < Long.MAX_VALUE)
        return ReceiverSnapshot(1, ReceiverFence(scope.incarnation, scope.controlEpoch, nativeGeneration), ++sequence,
            context, state, position,
            actual?.volume?.takeIf { available(Player.COMMAND_GET_VOLUME) }?.let { PlayerVolume((it * 1000).roundToInt().coerceIn(0,1000), host.muted) },
            audio, subtitle, selected(audio), selected(subtitle), ReceiverCapabilities(if (context == null) idleContexts else
                (listOfNotNull(context?.contextKind()) + replacementContexts).distinct(), actions))
            .also { it.validate(); last = it }
    }
}
