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
    private val originals = ConcurrentHashMap<String, PreparedConnectedCommand>()
    override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        if (operation.command is CompanionCommand.Transfer) {
            if (transfer == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)) else transfer.submit(operation, complete)
            return
        }
        // Capture synchronously once. A later readback must never call this factory again.
        val request = runCatching { capture(operation) }.getOrNull()
        if (operation.authority != client.authority || request == null || request.operationId.value != operation.id) {
            complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)); return
        }
        serviceScope.launch {
            val separate = (operation.command as? CompanionCommand.PlayItem)?.separatePlayback
            if (separate != null) {
                val intent = SubmitSeparatePlayback(request, separate.blockerOperationId, separate.blockerSequence, true)
                val result = when (val prepared = client.prepareSeparatePlayback(intent, separate)) {
                    is CompanionHttpResult.Success -> client.submit(prepared.value)
                    is CompanionHttpResult.Failure -> prepared
                }
                deliver(operation.id, result, complete, false); return@launch
            }
            val playbackRecovery = (operation.command as? CompanionCommand.PlayItem)?.playbackRecovery
            if (playbackRecovery != null) {
                val origin = playbackRecovery.origin
                val intent = SubmitPlaybackRecovery(request, origin.operationId, origin.sequence, playbackRecovery.queue.revision, playbackRecovery.retiredQueueRevision)
                val result = when (val prepared = client.preparePlaybackRecovery(intent, origin, operation.selection.target.key, playbackRecovery.queue)) {
                    is CompanionHttpResult.Success -> client.submitPlaybackRecovery(prepared.value)
                    is CompanionHttpResult.Failure -> prepared
                }
                deliver(operation.id, result, complete, false); return@launch
            }
            val transferRecovery = (operation.command as? CompanionCommand.PlayItem)?.transferRecovery
            if (transferRecovery != null) {
                val origin = transferRecovery.origin
                val intent = SubmitTransferRecovery(request, origin.operationId, origin.sequence, transferRecovery.queue.revision, transferRecovery.retiredQueueRevision)
                val result = when (val prepared = client.prepareTransferRecovery(intent, origin, operation.selection.target.key, transferRecovery.queue)) {
                    is CompanionHttpResult.Success -> client.submitTransferRecovery(prepared.value)
                    is CompanionHttpResult.Failure -> prepared
                }
                deliver(operation.id, result, complete, false); return@launch
            }
            val queuedRecovery = (operation.command as? CompanionCommand.PlayItem)?.queuedRecovery
            if (queuedRecovery != null) {
                val queue = queuedRecovery.queue; val origin = queuedRecovery.origin
                val intent = SubmitQueuedPlaybackRecovery(request, origin.operationId, origin.sequence, queue.revision, queuedRecovery.retiredQueueRevision)
                val prepared = if (queuedRecovery.retiredQueueRevision == null) client.prepareQueuedPlaybackRecovery(intent, origin, operation.selection.target.key, queue)
                    else client.prepareRetiredQueuedPlaybackRecovery(intent, origin, operation.selection.target.key, queue)
                val result = when (prepared) {
                    is CompanionHttpResult.Success -> client.submitQueuedPlaybackRecovery(prepared.value)
                    is CompanionHttpResult.Failure -> prepared
                }
                deliver(operation.id, result, complete, false)
                return@launch
            }
            val queueReturn = (operation.command as? CompanionCommand.PlayItem)?.queueReturn
            if (queueReturn != null) {
                val intent = SubmitQueueReturnResume(request, operation.expectedQueueRevision ?: run {
                    complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)); return@launch
                }, queueReturn.retiredWaiting?.locator())
                val prepared = if (queueReturn.retiredWaiting != null) client.prepareRetiredQueuePlaybackResume(intent, queueReturn.retiredWaiting, operation.selection.target.key, queueReturn.queue)
                    else if (queueReturn.acceptedHead) client.prepareQueuePlaybackResume(intent, operation.selection.target.key, queueReturn.queue)
                    else client.prepareQueueReturnResume(intent, operation.selection.target.key, queueReturn.queue)
                val result = when (prepared) {
                    is CompanionHttpResult.Success -> client.submitQueueReturnResume(prepared.value)
                    is CompanionHttpResult.Failure -> prepared
                }
                deliver(operation.id, result, complete, false)
                return@launch
            }
            val origin = (operation.command as? CompanionCommand.PlayItem)?.recovery
            if (origin != null) {
                val intent = SubmitChannelRecovery(request, origin.operationId, origin.sequence, operation.expectedQueueRevision ?: run {
                    complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected)); return@launch
                })
                val preparedRecovery = client.prepareChannelRecovery(intent, origin, operation.selection.target.key)
                val result = when (preparedRecovery) {
                    is CompanionHttpResult.Success -> client.submitChannelRecovery(preparedRecovery.value)
                    is CompanionHttpResult.Failure -> preparedRecovery
                }
                deliver(operation.id, result, complete, readback = false)
                return@launch
            }
            val prepared = client.prepare(request, operation.selection.target.key)
            if (prepared !is CompanionHttpResult.Success) {
                deliver(operation.id, prepared as CompanionHttpResult.Failure, complete, readback = false); return@launch
            }
            originals[operation.id] = prepared.value
            val result = client.submit(prepared.value)
            deliver(operation.id, result, complete, readback = false)
        }.invokeOnCompletion { error -> if (error != null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) }
    }
    override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        if (operation.command is CompanionCommand.Transfer) {
            if (transfer == null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) else transfer.readback(operation, complete)
            return
        }
        if (operation.authority.recoveryScope != client.authority.recoveryScope) { complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)); return }
        if (!reading.add(operation.id)) return
        serviceScope.launch {
            val original = originals[operation.id]
            val result = if (original != null) client.readback(original) else {
                val recovered = (client.recover() as? CompanionHttpResult.Success)?.value?.singleOrNull { it.operationId.value == operation.id }
                if (recovered == null) { complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)); return@launch }
                client.readback(recovered)
            }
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
        if (status in setOf(CompanionOperationStatus.Observed, CompanionOperationStatus.Rejected, CompanionOperationStatus.Superseded)) originals.remove(id)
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
