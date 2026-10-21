package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** Foundation injects a full admitted snapshot/clock capture; the feature owns mapping and readback. */
class ConnectedOperationTransport(
    private val serviceScope: CoroutineScope,
    private val client: ConnectedCompanionClient,
    /** Supplied only by the exact released transfer adapter; the generic command wire has no Transfer action. */
    private val transfer: CompanionOperationTransport? = null,
    private val capture: (CompanionOperation) -> SubmitCommand?,
) : CompanionOperationTransport {
    private val reading = ConcurrentHashMap.newKeySet<String>()
    override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        if (operation.command is CompanionCommand.Transfer) {
            if (transfer == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)) else transfer.submit(operation, complete)
            return
        }
        // Capture synchronously once. A later readback must never call this factory again.
        val request = runCatching { capture(operation) }.getOrNull()
        if (operation.authority != client.authority || request == null || request.operationId.value != operation.id) {
            complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected, failure = companionProblem("playback_changed"))); return
        }
        serviceScope.launch {
            deliver(operation.id, submitCommand(operation, request), complete, readback = false)
        }.invokeOnCompletion { error -> if (error != null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown,
            failure = companionProblem("connection_lost", uncertain = true))) }
    }

    /** Content/queue adapters prepare their specific consent; all starts share delivery and reconciliation. */
    private suspend fun submitCommand(operation: CompanionOperation, request: SubmitCommand): CompanionHttpResult<CommandReceipt> {
        val play = operation.command as? CompanionCommand.PlayItem
        val receiver = operation.selection.target.key
        play?.separatePlayback?.let { frame ->
            return prepared(client.prepareSeparatePlayback(SubmitSeparatePlayback(request, frame.blockerOperationId, frame.blockerSequence, true), frame), client::submit)
        }
        play?.playbackRecovery?.let { frame ->
            val intent = SubmitPlaybackRecovery(request, frame.origin.operationId, frame.origin.sequence, frame.queue.revision, frame.retiredQueueRevision)
            return prepared(client.preparePlaybackRecovery(intent, frame.origin, receiver, frame.queue), client::submitPlaybackRecovery)
        }
        play?.transferRecovery?.let { frame ->
            val intent = SubmitTransferRecovery(request, frame.origin.operationId, frame.origin.sequence, frame.queue.revision, frame.retiredQueueRevision)
            return prepared(client.prepareTransferRecovery(intent, frame.origin, receiver, frame.queue), client::submitTransferRecovery)
        }
        play?.queuedRecovery?.let { frame ->
            val intent = SubmitQueuedPlaybackRecovery(request, frame.origin.operationId, frame.origin.sequence, frame.queue.revision, frame.retiredQueueRevision)
            val preparation = if (frame.retiredQueueRevision == null) client.prepareQueuedPlaybackRecovery(intent, frame.origin, receiver, frame.queue)
                else client.prepareRetiredQueuedPlaybackRecovery(intent, frame.origin, receiver, frame.queue)
            return prepared(preparation, client::submitQueuedPlaybackRecovery)
        }
        play?.queueReturn?.let { frame ->
            val revision = operation.expectedQueueRevision ?: return invalidCapture()
            val intent = SubmitQueueReturnResume(request, revision, frame.retiredWaiting?.locator())
            val preparation = if (frame.retiredWaiting != null) client.prepareRetiredQueuePlaybackResume(intent, frame.retiredWaiting, receiver, frame.queue)
                else if (frame.acceptedHead) client.prepareQueuePlaybackResume(intent, receiver, frame.queue)
                else client.prepareQueueReturnResume(intent, receiver, frame.queue)
            return prepared(preparation, client::submitQueueReturnResume)
        }
        play?.recovery?.let { origin ->
            val revision = operation.expectedQueueRevision ?: return invalidCapture()
            return prepared(client.prepareChannelRecovery(SubmitChannelRecovery(request, origin.operationId, origin.sequence, revision), origin, receiver), client::submitChannelRecovery)
        }
        return prepared(client.prepare(request, receiver), client::submit)
    }
    private suspend fun <T> prepared(result: CompanionHttpResult<T>, submit: suspend (T) -> CompanionHttpResult<CommandReceipt>): CompanionHttpResult<CommandReceipt> = when (result) {
        is CompanionHttpResult.Success -> submit(result.value)
        is CompanionHttpResult.Failure -> result
    }
    private fun invalidCapture() = CompanionHttpResult.Failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched, code = "playback_changed")

    override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        if (operation.command is CompanionCommand.Transfer) {
            if (transfer == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) else transfer.readback(operation, complete)
            return
        }
        if (operation.authority.recoveryScope != client.authority.recoveryScope) { complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)); return }
        if (!reading.add(operation.id)) return
        serviceScope.launch {
            // Exact durable identity is shared by normal, separate and domain-specific starts.
            // A retained command is factual input, never permission to resubmit it.
            val recovered = when (val read = client.recoverCommandFacts(WireUuid(operation.id))) {
                is CompanionHttpResult.Success -> read.value
                is CompanionHttpResult.Failure -> { deliver(operation.id, read, complete, readback = true); return@launch }
            }
            val result = recovered?.let { client.readback(it) } ?: CompanionHttpResult.Failure(
                CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly, code = "operation_record_unavailable")
            deliver(operation.id, result, complete, readback = true)
        }.invokeOnCompletion { error ->
            reading.remove(operation.id)
            if (error != null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown))
        }
    }
    private fun deliver(id: String, result: CompanionHttpResult<CommandReceipt>, complete: (CompanionReceipt) -> Unit, readback: Boolean) {
        val status = when (result) {
            is CompanionHttpResult.Success -> when (result.value.execution) {
                Execution.Pending, Execution.Authorized -> CompanionOperationStatus.Accepted
                Execution.Observed -> CompanionOperationStatus.Observed
                Execution.FailedBeforeEffect, Execution.Cancelled -> CompanionOperationStatus.Rejected
                Execution.Superseded -> CompanionOperationStatus.Superseded
                Execution.Expired -> if (result.value.executionId == null) CompanionOperationStatus.Rejected else CompanionOperationStatus.Unknown
                Execution.Unknown -> CompanionOperationStatus.Unknown
            }
            is CompanionHttpResult.Failure -> if (!readback && result.delivery in setOf(CompanionDelivery.NotDispatched, CompanionDelivery.Rejected))
                CompanionOperationStatus.Rejected else CompanionOperationStatus.Unknown
        }
        val uncertain = status == CompanionOperationStatus.Unknown
        val problem = when (result) {
            is CompanionHttpResult.Failure -> result.playbackProblem(uncertain)
            is CompanionHttpResult.Success -> if (status in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Unknown, CompanionOperationStatus.Superseded))
                companionProblem(result.value.reason, uncertain) else null
        }
        complete(CompanionReceipt(id, status, (result as? CompanionHttpResult.Success)?.value?.sequence, failure = problem))
    }
}

/** Never reconstructs binding/ticket/policy from neutral display fields. Supply the exact admitted context. */
fun captureConnectedCommand(operation: CompanionOperation, expected: ExpectedPlayback, issuedAt: String, expiresAt: String): SubmitCommand? {
    if (expected.fence.incarnation.value != operation.selection.target.key.incarnation) return null
    val observed = operation.expectedObservation
    if (observed != null && (expected.snapshotSequence != observed.sequence || expected.fence.controlEpoch != observed.controlEpoch ||
            expected.fence.localGeneration != observed.localGeneration)) return null
    val expectedSessionId = when (val context = expected.context) {
        is PlaybackContext.Ordinary -> context.binding.viewingId.value
        is PlaybackContext.FiniteChannel -> context.ticket.sessionId.value
        is PlaybackContext.PersonalChannel -> context.ticket.sessionId.value
        null -> null
    }
    if (operation.expectedSessionId != expectedSessionId) return null
    val action: Action = when (val command = operation.command) {
        CompanionCommand.Play -> Action.Play
        CompanionCommand.Pause -> Action.Pause
        CompanionCommand.Stop -> return null // Stop is a bounded live input with a separate native-closure report.
        is CompanionCommand.Seek -> Action.Seek(command.positionMillis)
        is CompanionCommand.Next -> when (command.kind) { CompanionNext.Episode -> Action.NextEpisode; CompanionNext.Item -> Action.NextItem; CompanionNext.Turn -> Action.NextTurn }
        is CompanionCommand.Volume -> { if (!command.value.isFinite() || command.value !in 0f..1f) return null; Action.SetVolume((command.value * 1000).roundToInt()) }
        is CompanionCommand.Mute -> Action.SetMuted(command.muted)
        is CompanionCommand.AudioTrack -> Action.SelectAudio(command.id)
        is CompanionCommand.SubtitleTrack -> Action.SelectSubtitle(command.id)
        is CompanionCommand.PlayItem -> {
            val target = command.target.wireTarget()
            Action.PlaySelected(target, if (command.placement == Placement.Now) com.ferrex.android.core.companion.wire.Placement.Now else com.ferrex.android.core.companion.wire.Placement.Next)
        }
        is CompanionCommand.RemoveOneOff -> Action.QueueRemove(WireUuid(command.id), operation.expectedQueueRevision ?: return null)
        is CompanionCommand.MoveOneOff -> Action.QueueMove(WireUuid(command.id), command.beforeId?.let(::WireUuid), operation.expectedQueueRevision ?: return null)
        is CompanionCommand.Transfer -> return null // Exact paired SubmitTransfer goes through the separate admitted adapter.
    }
    return SubmitCommand(1, WireUuid(operation.id), issuedAt, expiresAt, WireUuid(operation.selection.grantId), operation.selection.grantRevision, expected, action)
}
private fun CompanionStartIntent.wire() = if (this == CompanionStartIntent.Resume) StartIntent.Resume else StartIntent.ReplayFromBeginning
internal fun CompanionStartTarget.wireTarget(): StartTarget = when (this) {
    is CompanionStartTarget.Movie -> StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Movie, WireUuid(mediaId)), intent.wire())
    is CompanionStartTarget.Episode -> StartTarget.OrdinaryMedia(MediaId(MediaId.Kind.Episode, WireUuid(mediaId)), intent.wire())
    is CompanionStartTarget.FiniteChannel -> StartTarget.FiniteChannel(WireUuid(channelId))
    is CompanionStartTarget.PersonalChannel -> StartTarget.PersonalChannel(WireUuid(channelId))
}
