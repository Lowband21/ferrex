package com.ferrex.android.core.companion

import java.util.UUID
import java.util.concurrent.CompletableFuture
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Implement only after root reviews connected-playback-v1. No automatic retries or HTTP assumptions. */
interface CompanionOperationTransport {
    fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit)
    fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit)
}

data class CompanionReadFence(val authority: CompanionAuthority, val generation: Long, val selectionSequence: Long)

/** Service-owned state. Activity recreation may subscribe again, but must not recreate this owner. */
class CompanionController(
    private val transport: CompanionOperationTransport,
    private val nowMillis: () -> Long,
    private val newOperationId: () -> String = { UUID.randomUUID().toString() },
) {
    private val lock = Any()
    private val mutable = MutableStateFlow(CompanionState())
    val state: StateFlow<CompanionState> = mutable.asStateFlow()
    private var selectionSequence = 0L
    private var pendingCompletion: CompletableFuture<CompanionReceipt>? = null
    internal var moveStopRequest: ((CompanionPendingOperation) -> CompletableFuture<CompanionReceipt>)? = null
    internal var liveRequest: ((CompanionCommand, Long) -> CompletableFuture<CompanionReceipt>)? = null
    internal fun publishLiveGrant(grant: CompanionSelection) = synchronized(lock) {
        val selection = state.value.selection ?: return@synchronized
        if (selection.authority == grant.authority && selection.target.key == grant.target.key && selection.liveConnectionId != null)
            mutable.value = state.value.copy(selection = selection.copy(grantId = grant.grantId, grantRevision = grant.grantRevision))
    }

    /** Atomic projection from the authenticated subscription. No grant or journal
     * is synthesized and changing a title does not change the destination fence. */
    internal fun publishLive(targets: List<CompanionTarget>, selected: CompanionTarget?, connectionId: String?,
        observation: CompanionObservation?) = synchronized(lock) {
        val authority = state.value.authority ?: return@synchronized
        val changed = selected != null && state.value.destination?.key != selected.key
        if (changed) {
            // A new running target cannot inherit the old invocation's UI or
            // completion callback. Keep its factual history for readback.
            detachPending()
            selectionSequence++
        }
        val s = state.value
        val previous = s.selection?.takeIf { it.target.key == selected?.key }
        val selection = selected?.takeIf { connectionId != null }?.let {
            CompanionSelection(authority, it, previous?.grantId.orEmpty(), previous?.grantRevision ?: 0,
                Long.MAX_VALUE, it.capabilities, connectionId)
        }
        mutable.value = s.copy(targets = targets, liveConnected = connectionId != null, destination = selected?.let { DestinationIntent(it.key, it.label) } ?: s.destination,
            selectionSequence = selectionSequence, selection = selection,
            destinationStatus = if (selection != null) DestinationStatus.Selected else if (s.destination != null) DestinationStatus.Unavailable else DestinationStatus.None,
            observation = observation ?: s.observation.takeUnless { changed }, observationFresh = selection != null && observation != null,
            operation = if (changed) null else s.operation, controlFailure = if (changed) null else s.controlFailure, problem = null)
    }

    fun bindAuthority(authority: CompanionAuthority?) = synchronized(lock) {
        if (state.value.authority == authority) return@synchronized
        supersedePending()
        selectionSequence++
        val previous = state.value
        val retained = previous.destination.takeIf { authority != null && previous.authority?.recoveryScope == authority.recoveryScope }
        mutable.value = CompanionState(authority = authority, generation = previous.generation + 1,
            destination = retained, destinationStatus = if (retained == null) DestinationStatus.None else DestinationStatus.Unavailable,
            selectionSequence = selectionSequence)
    }

    fun readFence(): CompanionReadFence? = synchronized(lock) {
        state.value.authority?.let { CompanionReadFence(it, state.value.generation, selectionSequence) }
    }

    /** Transport supplies only same-account running receivers. Iced modes never become two targets. */
    fun publishTargets(fence: CompanionReadFence, targets: List<CompanionTarget>): Boolean = synchronized(lock) {
        if (!current(fence)) return@synchronized false
        val eligible = targets.filter { it.eligibleUntilMillis > nowMillis() }
        // Conflicting duplicate identities fail closed rather than silently selecting an arbitrary owner.
        if (eligible.map { it.key.deviceSessionId }.distinct().size != eligible.size) return@synchronized false
        val selected = state.value.selection
        val renewedPresence = selected?.let { selection -> eligible.singleOrNull { it.key == selection.target.key } }
        mutable.value = state.value.copy(targets = eligible,
            selection = if (selected != null && renewedPresence != null) selected.copy(target = renewedPresence) else selected)
        expireLocked()
        true
    }

    /** Gateway derives these IDs from saved Resume intents with factual issued successor executions. */
    internal fun publishConsumedRepairOrigins(fence: CompanionReadFence, ids: Set<String>): Boolean = synchronized(lock) {
        if (!current(fence)) return@synchronized false
        mutable.value = state.value.copy(consumedRepairOrigins = state.value.consumedRepairOrigins + ids)
        true
    }

    /** Call only from an explicit human choice, including for the local phone participant. */
    fun chooseDestination(key: ReceiverKey): CompanionReadFence? = synchronized(lock) {
        expireLocked()
        val target = state.value.targets.singleOrNull { it.key == key } ?: return@synchronized null
        detachPending()
        selectionSequence++
        mutable.value = state.value.copy(destination = DestinationIntent(key, target.label), selectionSequence = selectionSequence,
            destinationStatus = DestinationStatus.Selecting, selection = null, observation = null, observationFresh = false, operation = null, problem = null)
        readFence()
    }

    /** A late selection response cannot replace a newer human choice or revive an old incarnation. */
    fun publishSelection(fence: CompanionReadFence, selection: CompanionSelection): Boolean = synchronized(lock) {
        if (!current(fence) || selection.authority != fence.authority || state.value.destination?.key != selection.target.key || !eligible(selection)) return@synchronized false
        mutable.value = state.value.copy(selection = selection, destinationStatus = DestinationStatus.Selected, problem = null)
        true
    }

    fun selectionUnavailable(fence: CompanionReadFence): Boolean = synchronized(lock) {
        if (!current(fence)) return@synchronized false
        loseSelectionLocked()
        true
    }

    fun publishObservation(fence: CompanionReadFence, observation: CompanionObservation): Boolean = synchronized(lock) {
        expireLocked()
        val selected = state.value.selection ?: return@synchronized false
        if (!current(fence) || observation.receiver != selected.target.key || !eligible(selected) ||
            observation.freshUntilMillis <= nowMillis() || observation.observedAtMillis > nowMillis() ||
            observation.positionMillis?.let { it < 0 } == true || observation.durationMillis?.let { it < 0 } == true ||
            observation.localGeneration < 1 || observation.sequence < 1 || observation.volume?.let { !it.isFinite() || it !in 0f..1f } == true ||
            observation.sequence < (state.value.observation?.sequence ?: -1)) return@synchronized false
        val previous = state.value.observation
        if (previous?.sequence == observation.sequence) return@synchronized previous == observation
        if (previous != null && (observation.localGeneration < previous.localGeneration ||
                (observation.localGeneration == previous.localGeneration && observation.controlEpoch < previous.controlEpoch))) return@synchronized false
        val pending = state.value.operation
        if (pending != null && observation.causedByOperationId != pending.operation.id && (pending.operation.expectedSessionId != observation.sessionId ||
                (pending.operation.expectedControlEpoch ?: observation.controlEpoch) < observation.controlEpoch ||
                pending.operation.expectedObservation?.localGeneration != observation.localGeneration)) {
            supersedePending()
            record(pending.copy(status = CompanionOperationStatus.Superseded))
        }
        mutable.value = state.value.copy(observation = observation, observationFresh = true)
        true
    }

    fun publishDisplay(fence: CompanionReadFence, receiver: ReceiverKey, sessionId: String?, title: String, subtitle: String?): Boolean = synchronized(lock) {
        if (!current(fence)) return@synchronized false
        val observation = state.value.observation ?: return@synchronized false
        if (observation.receiver != receiver || observation.sessionId != sessionId) return@synchronized false
        mutable.value = state.value.copy(observation = observation.copy(title = title, subtitle = subtitle))
        true
    }

    fun publishQueue(fence: CompanionReadFence, receiver: ReceiverKey, sessionId: String?, revision: Long,
                     entries: List<CompanionOneOff>, continuation: CompanionContinuation? = null, boundaryPending: Boolean = false): Boolean = synchronized(lock) {
        if (!current(fence) || entries.map { it.id }.distinct().size != entries.size) return@synchronized false
        val observation = state.value.observation ?: return@synchronized false
        if (observation.receiver != receiver || observation.sessionId != sessionId || revision < observation.queueRevision) return@synchronized false
        if (revision == observation.queueRevision && entries.map { it.id } != observation.oneOffs.map { it.id }) return@synchronized false
        mutable.value = state.value.copy(observation = observation.copy(queueRevision = revision, oneOffs = entries, continuation = continuation, queueBoundaryPending = boundaryPending))
        true
    }

    /** Use for an explicitly chosen source; the command's destination is a separately reviewed grant. */
    fun request(command: CompanionCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> =
        captureRequest(command, null, expectedChoice, stillChosen)
    fun request(displayed: CompanionDisplayedCommand, expectedChoice: CompanionReadFence? = null, stillChosen: () -> Boolean = { true }): CompletableFuture<CompanionReceipt> =
        captureRequest(displayed.command, displayed.fence, expectedChoice, stillChosen)
    private fun captureRequest(command: CompanionCommand, displayed: CompanionActionFence?, expectedChoice: CompanionReadFence?, stillChosen: () -> Boolean): CompletableFuture<CompanionReceipt> = synchronized(lock) {
        expireLocked()
        val s = state.value
        if ((displayed != null && (!current(displayed.readFence) || !displayed.matches(s, command))) ||
            (expectedChoice != null && !current(expectedChoice)) || !runCatching(stillChosen).getOrDefault(false))
            return@synchronized failedFuture(IllegalStateException("Displayed companion context changed"))
        if (command == CompanionCommand.Stop && s.activeMoveOwner() != null) {
            val pending = requireNotNull(s.activeMoveOwner())
            if (!canRequest(s, command, nowMillis())) return@synchronized failedFuture(IllegalStateException("Move owner unavailable"))
            val future = moveStopRequest?.invoke(pending) ?: return@synchronized failedFuture(IllegalStateException("Move owner unavailable"))
            val fence = readFence()
            mutable.value = state.value.copy(controlFailure = null)
            future.thenAccept { receipt -> synchronized(lock) {
                if (fence != null && current(fence)) mutable.value = state.value.copy(controlFailure = receipt.failure)
            } }
            return@synchronized future
        }
        if (command.isOrdinaryControl() && s.selection?.liveConnectionId != null) {
            if (!canRequest(s, command, nowMillis())) return@synchronized failedFuture(IllegalStateException("Live control unavailable"))
            val future = liveRequest?.invoke(command, displayed?.localGeneration ?: s.observation?.localGeneration ?: 0)
                ?: return@synchronized failedFuture(IllegalStateException("Live connection unavailable"))
            val fence = readFence()
            val priorNotice = s.operation
            mutable.value = state.value.copy(controlFailure = null)
            future.thenAccept { receipt -> synchronized(lock) {
                if (fence != null && current(fence)) {
                    val latest = state.value
                    // A successful current control supersedes a previous terminal notice, not its journal history.
                    // Never hide an unsettled move or a newer invocation that arrived before this acknowledgement.
                    val dismiss = receipt.status == CompanionOperationStatus.Observed && latest.operation === priorNotice &&
                        priorNotice?.status in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Superseded, CompanionOperationStatus.Observed)
                    mutable.value = latest.copy(controlFailure = receipt.failure, operation = if (dismiss) null else latest.operation)
                }
            } }
            return@synchronized future
        }
        val selected = (command as? CompanionCommand.Transfer)?.source ?: s.selection
        if (selected == null || s.operationJournal.count { it.status in unsettled && it.operation.id !in s.consumedRepairOrigins &&
                (it.operation.selection.target.key == selected.target.key ||
                    (it.operation.command as? CompanionCommand.Transfer)?.destination?.target?.key == selected.target.key) } >= 64 || !canRequest(s, command, nowMillis())) {
            return@synchronized failedFuture(IllegalStateException("Companion command unavailable"))
        }
        val observation = (command as? CompanionCommand.Transfer)?.sourceObservation ?: s.observation
        val id = runCatching(newOperationId).getOrElse { return@synchronized failedFuture(it) }
        val operation = CompanionOperation(id, requireNotNull(s.authority), s.generation, selected,
            observation?.sessionId, observation?.sessionRevision, observation?.controlEpoch, observation?.queueRevision, command, observation, selectionSequence, s.destination?.key)
        val completion = CompletableFuture<CompanionReceipt>()
        pendingCompletion = completion
        mutable.value = s.copy(problem = null)
        record(CompanionPendingOperation(operation, CompanionOperationStatus.Sending))
        // The boundary must enqueue work without blocking. A synchronous failure is uncertain, not a rejection.
        try { transport.submit(operation) { receipt -> acceptReceipt(operation, receipt) } }
        catch (_: Exception) { acceptReceipt(operation, CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) }
        completion
    }

    /**
     * Call only for the reviewed transfer's confirmed destination_started_observed completion.
     * Acceptance/preparation/source pause and generic command receipts never follow a destination.
     */
    fun publishCompletedTransfer(operationId: String, destinationObservation: CompanionObservation): Boolean = synchronized(lock) {
        expireLocked()
        val s = state.value
        val pending = s.operationJournal.singleOrNull { it.operation.id == operationId } ?: return@synchronized false
        val operation = pending.operation
        val transfer = operation.command as? CompanionCommand.Transfer ?: return@synchronized false
        val destination = transfer.destination
        if (pending.status in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Superseded) ||
            s.authority != operation.authority || s.generation != operation.generation || selectionSequence != operation.selectionSequence ||
            s.destination?.key != operation.normalDestination ||
            destination.authority != s.authority || !eligible(destination) || destinationObservation.receiver != destination.target.key ||
            destinationObservation.freshUntilMillis <= nowMillis() || destinationObservation.observedAtMillis > nowMillis() ||
            destinationObservation.sequence < 1 || destinationObservation.localGeneration < 1 || destinationObservation.positionMillis?.let { it < 0 } == true ||
            destinationObservation.durationMillis?.let { it < 0 } == true ||
            destinationObservation.volume?.let { !it.isFinite() || it !in 0f..1f } == true) return@synchronized false
        pendingCompletion?.complete(CompanionReceipt(operationId, CompanionOperationStatus.Observed))
        pendingCompletion = null
        record(pending.copy(status = CompanionOperationStatus.Observed))
        selectionSequence++
        mutable.value = state.value.copy(destination = DestinationIntent(destination.target.key, destination.target.label), selectionSequence = selectionSequence,
            destinationStatus = DestinationStatus.Selected, selection = destination, observation = destinationObservation,
            observationFresh = true, problem = null)
        true
    }

    /** Explicit readback of the original immutable operation. Never resubmits, even on absent receipts. */
    fun readback(operationId: String? = null): Boolean = synchronized(lock) {
        expireLocked()
        val pending = if (operationId == null) state.value.operation else state.value.operationJournal.singleOrNull { it.operation.id == operationId }
        if (pending == null || pending.status !in unsettled || pending.operation.authority != state.value.authority) return@synchronized false
        try { transport.readback(pending.operation) { receipt -> acceptReceipt(pending.operation, receipt) } }
        catch (_: Exception) { acceptReceipt(pending.operation, CompanionReceipt(pending.operation.id, CompanionOperationStatus.Unknown)) }
        true
    }

    /** Service heartbeat/timer calls this even with no UI visible; expiration never picks another device. */
    fun expire() = synchronized(lock) { expireLocked() }

    fun retrySelection(): CompanionReadFence? = synchronized(lock) {
        val intent = state.value.destination ?: return@synchronized null
        chooseDestination(intent.key)
    }

    private fun acceptReceipt(operation: CompanionOperation, receipt: CompanionReceipt) = synchronized(lock) {
        expireLocked()
        val s = state.value
        val pending = s.operationJournal.singleOrNull { it.operation == operation } ?: return@synchronized
        if (s.authority != operation.authority || s.generation != operation.generation ||
            pending.operation != operation || receipt.operationId != operation.id ||
            pending.status !in unsettled || receipt.status == CompanionOperationStatus.Sending ||
            (pending.status == CompanionOperationStatus.Accepted && receipt.status == CompanionOperationStatus.Unknown && receipt.serverSequence == null)) return@synchronized
        receipt.serverSequence?.let { sequence ->
            if (sequence <= 0 || pending.serverSequence?.let { sequence < it || sequence == it && receipt.status != pending.status } == true)
                return@synchronized
        }
        val transferCompletion = receipt.transferCompletion?.takeIf {
            receipt.status == CompanionOperationStatus.Observed && it.matches(operation, receipt.serverSequence)
        }
        record(pending.copy(status = receipt.status, serverSequence = receipt.serverSequence ?: pending.serverSequence,
            transferCompletion = transferCompletion, failure = receipt.failure, moveOwner = receipt.moveOwner ?: pending.moveOwner),
            currentOperation = s.operation?.operation == operation)
        if (s.operation?.operation == operation && receipt.status == CompanionOperationStatus.Unknown)
            mutable.value = state.value.copy(problem = "Outcome unknown. Check status before another command.")
        else if (s.operation?.operation == operation && receipt.serverSequence != null)
            mutable.value = state.value.copy(problem = null)
        // Acceptance settles the local invocation, but never fabricates an observation or watch progress.
        if (s.operation?.operation == operation) { pendingCompletion?.complete(receipt); pendingCompletion = null }
    }

    private fun current(fence: CompanionReadFence): Boolean =
        state.value.authority == fence.authority && state.value.generation == fence.generation && selectionSequence == fence.selectionSequence

    private fun eligible(selection: CompanionSelection): Boolean = selection.validUntilMillis > nowMillis() &&
        selection.authority == state.value.authority && state.value.targets.any { it.key == selection.target.key && it.eligibleUntilMillis > nowMillis() }

    private fun expireLocked() {
        val s = state.value
        if (s.selection != null && !eligible(s.selection)) {
            loseSelectionLocked()
        } else if (s.observationFresh && s.observation?.freshUntilMillis?.let { it <= nowMillis() } == true) {
            // Emit a real StateFlow transition even if grant/presence outlive the observation.
            // Media3 caches getState(), so checking the clock only while rebuilding is insufficient.
            mutable.value = s.copy(observationFresh = false)
        }
    }

    private fun loseSelectionLocked() {
        detachPending()
        selectionSequence++
        mutable.value = state.value.copy(selection = null, selectionSequence = selectionSequence, observationFresh = false, destinationStatus = if (state.value.destination == null)
            DestinationStatus.None else DestinationStatus.Unavailable,
            operation = state.value.operation,
            problem = "Selected destination unavailable. Choose or reconnect explicitly.")
    }

    private fun record(value: CompanionPendingOperation, currentOperation: Boolean = true) {
        val all = state.value.operationJournal.filterNot { it.operation.id == value.operation.id } + value
        val retained = all.filter { it.status in unsettled } + all.filter { it.status !in unsettled }.takeLast(64)
        val journal = retained.distinctBy { it.operation.id }
        mutable.value = state.value.copy(operationJournal = journal, operation = if (currentOperation) value else state.value.operation)
    }

    private fun detachPending() {
        val current = state.value.operation
        if (current != null && current.status == CompanionOperationStatus.Sending) {
            record(current.copy(status = CompanionOperationStatus.Unknown))
        }
        current?.let { pendingCompletion?.complete(CompanionReceipt(it.operation.id,
            if (it.status == CompanionOperationStatus.Sending) CompanionOperationStatus.Unknown else it.status)) }
        pendingCompletion = null
    }

    private fun supersedePending() {
        val operation = state.value.operation?.operation
        if (operation != null) pendingCompletion?.complete(CompanionReceipt(operation.id, CompanionOperationStatus.Superseded))
        pendingCompletion = null
    }

    companion object {
        private val unsettled = setOf(CompanionOperationStatus.Sending, CompanionOperationStatus.Accepted, CompanionOperationStatus.Unknown)
        private fun <T> failedFuture(error: Throwable) = CompletableFuture<T>().also { it.completeExceptionally(error) }

        fun canRequest(s: CompanionState, command: CompanionCommand, now: Long): Boolean {
            if (command == CompanionCommand.Stop) s.activeMoveOwner()?.moveOwner?.let { owner ->
                return s.liveConnected == true && s.targets.any { it.key == owner.receiver && it.eligibleUntilMillis > now }
            }
            if (command.isOrdinaryControl() && s.selection?.liveConnectionId != null) {
                val observation = s.observation ?: return false
                val selection = s.selection
                if (s.authority != selection.authority || !s.observationFresh || observation.receiver != selection.target.key ||
                    s.targets.none { it.key == selection.target.key && it.eligibleUntilMillis > now }) return false
                val capability = when (command) {
                    CompanionCommand.Play -> CompanionCapability.Play
                    CompanionCommand.Pause -> CompanionCapability.Pause
                    CompanionCommand.Stop -> CompanionCapability.Stop
                    is CompanionCommand.Seek -> CompanionCapability.Seek
                    is CompanionCommand.Volume -> CompanionCapability.Volume
                    is CompanionCommand.Mute -> CompanionCapability.Mute
                    is CompanionCommand.AudioTrack -> CompanionCapability.AudioTrack
                    is CompanionCommand.SubtitleTrack -> CompanionCapability.SubtitleTrack
                    else -> return false
                }
                return capability in observation.capabilities && when (command) {
                    is CompanionCommand.Seek -> command.positionMillis >= 0 && observation.durationMillis?.let { command.positionMillis <= it } != false
                    is CompanionCommand.Volume -> command.value.isFinite() && command.value in 0f..1f
                    is CompanionCommand.AudioTrack -> observation.audioTracks.any { it.id == command.id }
                    is CompanionCommand.SubtitleTrack -> command.id == null || observation.subtitleTracks.any { it.id == command.id }
                    else -> true
                }
            }
            val selection = (command as? CompanionCommand.Transfer)?.source ?: s.selection ?: return false
            val separate = (command as? CompanionCommand.PlayItem)?.separatePlayback
            val recovery = (command as? CompanionCommand.PlayItem)?.recovery
            val transferRepair = (command as? CompanionCommand.PlayItem)?.transferRecovery
            val playbackRepair = (command as? CompanionCommand.PlayItem)?.playbackRecovery
            fun originalOnly(p: CompanionPendingOperation): Boolean {
                if (p.status != CompanionOperationStatus.Unknown) return false
                if (recovery != null) return p.operation.id == recovery.operationId.value && p.operation.selection.target.key.deviceSessionId == recovery.receiverDeviceSessionId.value
                if (transferRepair != null) return p.operation.id == transferRepair.origin.operationId.value &&
                    (p.operation.command as? CompanionCommand.Transfer)?.destination?.target?.key?.deviceSessionId == transferRepair.origin.receiver.deviceSessionId
                return playbackRepair != null && p.operation.id == playbackRepair.origin.operationId.value &&
                    p.operation.selection.target.key.deviceSessionId == playbackRepair.origin.receiver.deviceSessionId
            }
            if (recovery != null && s.operation != null && !originalOnly(s.operation)) return false
            if (selection.validUntilMillis <= now || s.authority == null || selection.authority != s.authority ||
                s.targets.none { it.key == selection.target.key && it.eligibleUntilMillis > now } ||
                s.operationJournal.any { (it.operation.selection.target.key == selection.target.key ||
                    (it.operation.command as? CompanionCommand.Transfer)?.destination?.target?.key == selection.target.key ||
                    command is CompanionCommand.Transfer && (it.operation.selection.target.key == command.destination.target.key ||
                        (it.operation.command as? CompanionCommand.Transfer)?.destination?.target?.key == command.destination.target.key)) && it.status in unsettled &&
                    it.operation.id !in s.consumedRepairOrigins && !originalOnly(it) }) return false
            val currentTarget = s.targets.singleOrNull { it.key == selection.target.key && it.eligibleUntilMillis > now } ?: return false
            val offered = currentTarget.channelRecovery
            if (offered != null && separate == null && (recovery == null || offered.operationId != recovery.operationId || offered.sequence != recovery.sequence ||
                    offered.targetFailure != recovery.targetFailure || offered.target != recovery.target)) return false
            val offeredTransfer = currentTarget.transferRecovery
            if (offeredTransfer != null && separate == null && (transferRepair == null || offeredTransfer.operationId != transferRepair.origin.operationId ||
                offeredTransfer.sequence != transferRepair.origin.sequence || offeredTransfer.targetFailure != transferRepair.origin.targetFailure)) return false
            val candidate = (command as? CompanionCommand.Transfer)?.sourceObservation ?: s.observation
            val pair = (command as? CompanionCommand.Transfer)?.frame
            if (pair != null && (pair.source.selection != selection || pair.destination.selection != command.destination ||
                    pair.source.observation != candidate || pair.destination.observation.receiver != command.destination.target.key ||
                    pair.destination.observation.freshUntilMillis <= now)) return false
            val observation = candidate?.takeIf { it.receiver == selection.target.key && it.freshUntilMillis > now &&
                ((command is CompanionCommand.Transfer && command.sourceObservation != null) || s.observationFresh) }
            val capability = when (command) {
                CompanionCommand.Play -> CompanionCapability.Play
                CompanionCommand.Pause -> CompanionCapability.Pause
                    CompanionCommand.Stop -> CompanionCapability.Stop
                is CompanionCommand.Seek -> CompanionCapability.Seek
                is CompanionCommand.Next -> when (command.kind) { CompanionNext.Episode -> CompanionCapability.NextEpisode; CompanionNext.Item -> CompanionCapability.NextItem; CompanionNext.Turn -> CompanionCapability.NextTurn }
                is CompanionCommand.Volume -> CompanionCapability.Volume
                is CompanionCommand.Mute -> CompanionCapability.Mute
                is CompanionCommand.AudioTrack -> CompanionCapability.AudioTrack
                is CompanionCommand.SubtitleTrack -> CompanionCapability.SubtitleTrack
                is CompanionCommand.PlayItem -> if (command.placement == Placement.Now) CompanionCapability.PlayNow else CompanionCapability.PlayNext
                is CompanionCommand.RemoveOneOff -> CompanionCapability.RemoveOneOff
                is CompanionCommand.MoveOneOff -> CompanionCapability.MoveOneOff
                is CompanionCommand.Transfer -> CompanionCapability.Transfer
            }
            // A transfer validates both endpoints through authenticated reads.
            // The live directory only projects capabilities for the followed player.
            val sourceCapabilities = pair?.source?.observation?.capabilities ?: currentTarget.capabilities
            if (capability !in selection.allowed || capability !in sourceCapabilities && !(capability == CompanionCapability.PlayNow && playbackRepair != null)) return false
            if (observation == null || capability !in observation.capabilities) return false
            if (observation.queueBoundaryPending && (command is CompanionCommand.RemoveOneOff || command is CompanionCommand.MoveOneOff ||
                command is CompanionCommand.PlayItem && command.placement == Placement.Next)) return false
            return when (command) {
                is CompanionCommand.Seek -> observation?.positionMillis != null && command.positionMillis >= 0 && observation.durationMillis?.let { command.positionMillis <= it } == true
                is CompanionCommand.Volume -> command.value.isFinite() && command.value in 0f..1f && observation?.volume != null
                is CompanionCommand.Mute -> observation?.muted != null
                is CompanionCommand.Next -> observation?.next == command.kind && when (command.kind) {
                    CompanionNext.Episode -> observation.contextKind == CompanionContextKind.OrdinaryEpisode
                    CompanionNext.Item -> observation.contextKind == CompanionContextKind.FiniteChannel
                    CompanionNext.Turn -> observation.contextKind == CompanionContextKind.PersonalChannel
                }
                is CompanionCommand.AudioTrack -> observation?.audioTracks?.any { it.id == command.id } == true
                is CompanionCommand.SubtitleTrack -> command.id == null || observation?.subtitleTracks?.any { it.id == command.id } == true
                is CompanionCommand.PlayItem -> listOfNotNull(command.recovery, command.queueReturn, command.queuedRecovery, command.transferRecovery, command.playbackRecovery, command.separatePlayback).size <= 1 &&
                    (separate == null || command.placement == Placement.Now && separate.authority == s.authority && separate.receiver == selection.target.key &&
                        separate.choice.authority == s.authority && separate.choice.generation == s.generation && separate.choice.selectionSequence == s.selectionSequence &&
                        separate.expected.fence.incarnation.value == selection.target.key.incarnation && separate.expected.fence.localGeneration == observation.localGeneration &&
                        separate.expected.fence.controlEpoch == observation.controlEpoch && separate.queueRevision == observation.queueRevision &&
                        observation.status == CompanionPlaybackStatus.Idle && observation.sessionId == null && observation.oneOffs.isEmpty() &&
                        observation.continuation == null && !observation.queueBoundaryPending) &&
                    (transferRepair == null || command.placement == Placement.Now && command.target == transferRepair.origin.target &&
                        transferRepair.authority == s.authority && transferRepair.receiver == selection.target.key && transferRepair.queue.revision == observation.queueRevision &&
                        !transferRepair.queue.boundaryPending && observation.status == CompanionPlaybackStatus.Idle && observation.sessionId == null &&
                        transferRepair.expected.fence.controlEpoch == observation.controlEpoch && transferRepair.expected.fence.localGeneration == observation.localGeneration) &&
                    (playbackRepair == null || command.placement == Placement.Now && command.target == playbackRepair.origin.target &&
                        playbackRepair.authority == s.authority && playbackRepair.receiver == selection.target.key && playbackRepair.queue.revision == observation.queueRevision &&
                        !playbackRepair.queue.boundaryPending && observation.status == CompanionPlaybackStatus.Idle && observation.sessionId == null &&
                        playbackRepair.expected.fence.controlEpoch == observation.controlEpoch && playbackRepair.expected.fence.localGeneration == observation.localGeneration) &&
                    (command.queuedRecovery == null || command.placement == Placement.Now && command.target == command.queuedRecovery.origin.target &&
                        command.queuedRecovery.authority == s.authority && command.queuedRecovery.receiver == selection.target.key &&
                        command.queuedRecovery.queue.revision == observation.queueRevision && !command.queuedRecovery.queue.boundaryPending &&
                        !observation.queueBoundaryPending && observation.status == CompanionPlaybackStatus.Idle && observation.sessionId == null &&
                        command.queuedRecovery.expected.fence.controlEpoch == observation.controlEpoch &&
                        command.queuedRecovery.expected.fence.localGeneration == observation.localGeneration) &&
                    (command.queueReturn == null || command.placement == Placement.Now && command.queueReturn.authority == s.authority &&
                        command.queueReturn.receiver == selection.target.key && command.queueReturn.queue.revision == observation.queueRevision &&
                        !observation.queueBoundaryPending &&
                        observation.status == CompanionPlaybackStatus.Idle && observation.sessionId == null &&
                        command.queueReturn.expected.fence.controlEpoch == observation.controlEpoch && command.queueReturn.expected.fence.localGeneration == observation.localGeneration &&
                        command.queueReturn.matchesTarget(command.target) &&
                        if (command.queueReturn.retiredWaiting != null) {
                            command.queueReturn.retiredWaiting.scope == s.authority?.recoveryScope &&
                                command.queueReturn.retiredWaiting.receiver.deviceSessionId == selection.target.key.deviceSessionId &&
                                command.queueReturn.retiredWaiting.receiver.incarnation != selection.target.key.incarnation &&
                                command.queueReturn.queue.entries.isEmpty() && command.queueReturn.queue.continuation == null &&
                                observation.oneOffs.isEmpty() && observation.continuation == null && command.queueReturn.matchesTarget(command.target)
                        } else when (command.target) {
                            is CompanionStartTarget.FiniteChannel -> !command.queueReturn.acceptedHead && command.queueReturn.queue.entries.isEmpty() && observation.oneOffs.isEmpty() && observation.continuation == CompanionContinuation.FiniteChannel
                            is CompanionStartTarget.PersonalChannel -> !command.queueReturn.acceptedHead && command.queueReturn.queue.entries.isEmpty() && observation.oneOffs.isEmpty() && observation.continuation == CompanionContinuation.PersonalChannel
                            is CompanionStartTarget.Movie, is CompanionStartTarget.Episode -> command.queueReturn.acceptedHead &&
                                command.queueReturn.queue.entries.firstOrNull()?.entryId?.value == observation.oneOffs.firstOrNull()?.id &&
                                observation.oneOffs.firstOrNull()?.available == true && runCatching { command.target.wireTarget() == command.queueReturn.queue.entries.first().target }.getOrDefault(false)
                        }) && (command.recovery == null || command.placement == Placement.Now && command.target == command.recovery.target &&
                    command.recovery.scope == s.authority?.recoveryScope && command.recovery.receiverDeviceSessionId.value == selection.target.key.deviceSessionId &&
                    observation.sessionId == null && observation.status == CompanionPlaybackStatus.Idle && observation.queueRevision > 0 &&
                    observation.continuation == null && !observation.queueBoundaryPending) && when (val target = command.target) {
                    is CompanionStartTarget.Movie -> target.mediaId.isNotBlank()
                    is CompanionStartTarget.Episode -> target.mediaId.isNotBlank()
                    is CompanionStartTarget.FiniteChannel -> command.placement == Placement.Now && target.channelId.isNotBlank()
                    is CompanionStartTarget.PersonalChannel -> command.placement == Placement.Now && target.channelId.isNotBlank()
                }
                is CompanionCommand.RemoveOneOff -> observation?.oneOffs?.any { it.id == command.id } == true
                is CompanionCommand.MoveOneOff -> command.id != command.beforeId && observation?.oneOffs?.any { it.id == command.id } == true &&
                    (command.beforeId == null || observation.oneOffs.any { it.id == command.beforeId })
                is CompanionCommand.Transfer -> command.destination.authority == s.authority && command.destination.target.key != selection.target.key &&
                    command.destination.validUntilMillis > now && (!command.destinationBusy || command.replaceBusyDestination) &&
                    CompanionCapability.Transfer in command.destination.allowed &&
                    CompanionCapability.Transfer in (pair?.destination?.observation?.capabilities ?: command.destination.target.capabilities) &&
                    s.targets.any { it.key == command.destination.target.key && it.eligibleUntilMillis > now &&
                        (pair != null || CompanionCapability.Transfer in it.capabilities) }
                else -> true
            }
        }
    }
}
