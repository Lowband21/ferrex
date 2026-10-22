package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*
import java.util.concurrent.CompletableFuture
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first

data class PhonePlayChoice(val target: CompanionStartTarget, val destination: String, val currentTitle: String?,
    val nowAvailable: Boolean, val nextAvailable: Boolean, internal val fence: CompanionReadFence,
    internal val source: CompanionObservation, val title: String? = null, internal val actionFence: CompanionActionFence? = null,
    internal val recovery: CompanionChannelRecoveryOrigin? = null, internal val queueReturn: CompanionQueueReturnFrame? = null,
    internal val queuedRecovery: CompanionQueuedPlaybackRecoveryFrame? = null,
    internal val transferRecovery: CompanionTransferRecoveryFrame? = null, internal val playbackRecovery: CompanionPlaybackRecoveryFrame? = null)
data class PhoneSeparateStartChoice(val destination: CompanionTarget, val source: String, val title: String?,
    internal val target: CompanionStartTarget?, internal val fence: CompanionReadFence,
    internal val blockedPlay: CompanionPendingOperation? = null)
data class PhoneTransferChoice(val from: CompanionPairEndpoint, val to: CompanionPairEndpoint,
    val replacesPlayback: Boolean, internal val fence: CompanionReadFence)
data class PhoneTransferDraft(val from: ReceiverKey? = null, val to: ReceiverKey? = null,
    /** Explicitly starts a new draft without clearing the completed operation or replaying it. */
    val afterOperationId: String? = null)
data class PhoneTransferResult(val operationId: String, val source: String, val destination: String, val title: String?) {
    companion object {
        fun from(state: CompanionState, draft: PhoneTransferDraft): PhoneTransferResult? {
            val pending = state.operation ?: return null
            val operation = pending.operation
            val transfer = operation.command as? CompanionCommand.Transfer ?: return null
            if (pending.status != CompanionOperationStatus.Observed || operation.authority != state.authority ||
                operation.generation != state.generation || draft.afterOperationId == operation.id ||
                pending.transferCompletion?.matches(operation, pending.serverSequence) != true) return null
            val source = transfer.source ?: operation.selection
            val observation = transfer.sourceObservation ?: operation.expectedObservation
            val title = observation?.let { listOfNotNull(it.subtitle, it.title).filter(String::isNotBlank).joinToString(" · ").takeIf(String::isNotBlank) }
            return PhoneTransferResult(operation.id, source.target.label, transfer.destination.target.label, title)
        }
    }
}

/** Retain beside the existing Gateway. Closing a sheet never forgets a dispatched intent. */
class PhoneCompanionActions(private val gateway: CompanionGateway, private val nowMillis: () -> Long) {
    private val mutablePlay = MutableStateFlow<PhonePlayChoice?>(null)
    val playChoice: StateFlow<PhonePlayChoice?> = mutablePlay.asStateFlow()
    private val mutableSeparateStart = MutableStateFlow<PhoneSeparateStartChoice?>(null)
    val separateStartChoice: StateFlow<PhoneSeparateStartChoice?> = mutableSeparateStart.asStateFlow()
    private val mutableTransfer = MutableStateFlow<PhoneTransferChoice?>(null)
    val transferChoice: StateFlow<PhoneTransferChoice?> = mutableTransfer.asStateFlow()
    private val transferGeneration = AtomicLong()
    private val mutableDraft = MutableStateFlow(PhoneTransferDraft())
    val transferDraft: StateFlow<PhoneTransferDraft> = mutableDraft.asStateFlow()
    private val mutablePreparing = MutableStateFlow(false)
    val transferPreparing: StateFlow<Boolean> = mutablePreparing.asStateFlow()
    private val mutableTransferProblem = MutableStateFlow<String?>(null)
    val transferProblem: StateFlow<String?> = mutableTransferProblem.asStateFlow()

    fun chooseDestination(key: ReceiverKey): Boolean {
        closeChoices()
        return gateway.chooseDestination(key)
    }
    /** Device choice moves the followed session. Merely inspecting uses chooseDestination instead. */
    suspend fun choosePlaybackDevice(key: ReceiverKey): Boolean {
        val shown = gateway.controller.state.value
        if (key == shown.destination?.key) return true
        val source = shown.observation
        if (source?.sessionId == null && source?.status == CompanionPlaybackStatus.Idle && shown.observationFresh)
            return chooseDestination(key)
        if (shown.destination == null) return chooseDestination(key)
        if (source == null || !shown.observationFresh || source.status !in setOf(CompanionPlaybackStatus.Playing, CompanionPlaybackStatus.Paused)) {
            val destination = shown.targets.singleOrNull { it.key == key && it.eligibleUntilMillis > nowMillis() } ?: return false
            mutableSeparateStart.value = PhoneSeparateStartChoice(destination, shown.destination.label, source?.title?.takeIf(String::isNotBlank),
                source?.let(gateway::separateStartTarget), gateway.controller.readFence() ?: return false)
            return true
        }
        if (!stageTransfer(source.receiver, key)) return false
        val choice = mutableTransfer.value ?: return false
        if (choice.replacesPlayback) return true
        return confirmTransfer(choice, false) != null
    }
    /** The original rejection supplies the blocker CAS; this never reads or retries that old operation. */
    fun stageBlockedSeparateStart(pending: CompanionPendingOperation): Boolean {
        val frame = gateway.captureSeparatePlayback(pending) ?: return false
        val state = gateway.controller.state.value
        val original = pending.operation.command as? CompanionCommand.PlayItem ?: return false
        closeChoices()
        mutableSeparateStart.value = PhoneSeparateStartChoice(state.selection?.target ?: return false,
            state.selection.target.label, null, original.target, frame.choice, pending)
        return true
    }
    /** Consent starts a new choice for the cached authorized media; it never resumes the unreachable source. */
    suspend fun confirmSeparateStart(choice: PhoneSeparateStartChoice): Boolean {
        if (mutableSeparateStart.value !== choice || gateway.controller.readFence() != choice.fence) return false
        if (choice.blockedPlay != null) {
            val separate = gateway.captureSeparatePlayback(choice.blockedPlay) ?: return false
            val displayed = CompanionActionFence.capture(gateway.controller.state.value) ?: return false
            val command = CompanionCommand.PlayItem(choice.target ?: return false, Placement.Now, separatePlayback = separate)
            val submitted = gateway.request(CompanionDisplayedCommand(command, displayed), choice.fence) { mutableSeparateStart.value === choice }
            if (submitted.isCompletedExceptionally) return false
            mutableSeparateStart.value = null
            return true
        }
        val generation = transferGeneration.incrementAndGet()
        mutableSeparateStart.value = null
        if (!gateway.chooseDestination(choice.destination.key)) return false
        if (choice.target == null) return true // Explicitly choose where the next Play goes when no media identity is retained.
        mutablePreparing.value = true
        try {
            val ready = withTimeoutOrNull(5_000) {
                gateway.controller.state.first { it.destination?.key == choice.destination.key && it.observationFresh &&
                    it.observation?.receiver == choice.destination.key && it.selection != null }
            } ?: return false
            if (generation != transferGeneration.get() || ready.authority != choice.fence.authority) return false
            val fence = CompanionActionFence.capture(ready) ?: return false
            return stageDisplayedPlay(choice.target, fence, choice.title)
        } finally { if (generation == transferGeneration.get()) {
            mutablePreparing.value = false
            if (mutablePlay.value == null) mutableTransferProblem.value = "Could not confirm separate playback. Check the selected device, then use Play when it is ready."
        } }
    }
    /** Busy target shows explicit Now/Next/Cancel before either new playback intent is dispatched. */
    fun stagePlay(target: CompanionStartTarget, title: String? = null): Boolean {
        val displayed = CompanionActionFence.capture(gateway.controller.state.value) ?: return false
        return stageDisplayedPlay(target, displayed, title)
    }
    /** Composition-safe eligibility for the original displayed target/frame; reads cached state only. */
    fun canStageDisplayedPlay(target: CompanionStartTarget, displayed: CompanionActionFence): Boolean =
        gateway.displayedPlayAvailability(target, displayed).available
    /** Board/Details Play carries the destination frame rendered beside that Play entry. */
    fun stageDisplayedPlay(target: CompanionStartTarget, displayed: CompanionActionFence, title: String? = null): Boolean {
        return stageDisplayedPlay(target, displayed, title, null)
    }
    /** Explicit recovery reuses the approved placement sheet; channels remain Now only. */
    fun stageDisplayedChannelRecovery(origin: CompanionChannelRecoveryOrigin, displayed: CompanionActionFence, title: String? = null): Boolean =
        stageDisplayedPlay(origin.target, displayed, title, origin)
    fun stageDisplayedQueueReturnResume(target: CompanionStartTarget, displayed: CompanionActionFence, title: String? = null): Boolean {
        val frame = gateway.captureDisplayedQueueReturn(target, displayed) ?: return false
        return stageDisplayedPlay(target, displayed, title, null, frame)
    }
    suspend fun stageDisplayedResolvedQueueReturn(displayed: CompanionActionFence,
        origin: CompanionRetiredWaitingOrigin? = null, title: String? = null): Boolean {
        val frame = gateway.resolveDisplayedQueueReturn(displayed, origin) ?: return false
        if (frame.acceptedHead) return false // Accepted head uses its actual queue entry, independent of this identity read.
        return stageDisplayedPlay(frame.factualTarget ?: return false, displayed, title, null, frame)
    }
    fun stageDisplayedQueuePlaybackResume(target: CompanionStartTarget, displayed: CompanionActionFence, title: String? = null): Boolean {
        val frame = gateway.captureDisplayedQueuePlaybackResume(target, displayed) ?: return false
        return stageDisplayedPlay(target, displayed, title, null, frame)
    }
    /** Never automatic: Root binds this only after the exact Backend return-identity policy is admitted. */
    fun stageDisplayedRetiredQueuePlaybackResume(origin: CompanionRetiredWaitingOrigin, target: CompanionStartTarget,
        displayed: CompanionActionFence, title: String? = null): Boolean {
        val frame = gateway.captureDisplayedRetiredQueuePlaybackResume(origin, target, displayed) ?: return false
        return stageDisplayedPlay(target, displayed, title, null, frame)
    }
    fun stageDisplayedQueuedPlaybackRecovery(origin: CompanionQueuedPlaybackRecoveryOrigin, displayed: CompanionActionFence, title: String? = null): Boolean {
        val frame = gateway.captureDisplayedQueuedRecovery(origin, displayed) ?: return false
        return stageDisplayedPlay(origin.target, displayed, title, null, null, frame)
    }
    fun stageDisplayedTransferRecovery(origin: CompanionTransferRecoveryOrigin, displayed: CompanionActionFence,
        title: String? = null, explicitRetiredCarry: Boolean = false): Boolean {
        val frame = gateway.captureDisplayedTransferRecovery(origin, displayed, explicitRetiredCarry) ?: return false
        return stageDisplayedPlay(origin.target, displayed, title, null, transferRecovery = frame)
    }
    fun stageDisplayedPlaybackRecovery(origin: CompanionPlaybackRecoveryOrigin, displayed: CompanionActionFence,
        title: String? = null, explicitRetiredCarry: Boolean = false): Boolean {
        val frame = gateway.captureDisplayedPlaybackRecovery(origin, displayed, explicitRetiredCarry) ?: return false
        return stageDisplayedPlay(origin.target, displayed, title, null, playbackRecovery = frame)
    }
    /** Caller visibly opted into restoring the proved old queue; normal retry never enables this implicitly. */
    fun stageDisplayedRetiredQueuedPlaybackRecovery(origin: CompanionQueuedPlaybackRecoveryOrigin, displayed: CompanionActionFence, title: String? = null): Boolean {
        val frame = gateway.captureDisplayedQueuedRecovery(origin, displayed, explicitRetiredCarry = true) ?: return false
        return stageDisplayedPlay(origin.target, displayed, title, null, null, frame)
    }
    private fun stageDisplayedPlay(target: CompanionStartTarget, displayed: CompanionActionFence, title: String?, recovery: CompanionChannelRecoveryOrigin?,
        queueReturn: CompanionQueueReturnFrame? = null, queuedRecovery: CompanionQueuedPlaybackRecoveryFrame? = null,
        transferRecovery: CompanionTransferRecoveryFrame? = null, playbackRecovery: CompanionPlaybackRecoveryFrame? = null): Boolean {
        gateway.tick()
        val state = gateway.controller.state.value
        val nowCommand = CompanionCommand.PlayItem(target, Placement.Now, recovery, queueReturn, queuedRecovery, transferRecovery, playbackRecovery)
        if (!displayed.matches(state, nowCommand)) {
            return false
        }
        val fence = displayed.readFence
        val availability = gateway.displayedPlayAvailability(target, displayed, recovery, queueReturn, queuedRecovery, transferRecovery, playbackRecovery)
        val now = availability.now
        val next = availability.next
        if (!now && !next) {
            com.ferrex.android.core.diagnostics.DiagnosticLog.info("CompanionStart",
                "stage rejected reason=${availability.problem?.reasonCode ?: availability.problem?.kind} " +
                    "device=${displayed.receiver.deviceSessionId} incarnation=${displayed.receiver.incarnation} " +
                    "generation=${displayed.localGeneration} epoch=${displayed.controlEpoch} " +
                    "selection=${displayed.readFence.selectionSequence} original=${availability.blockingOperationId}")
            return false
        }
        mutablePlay.value = PhonePlayChoice(target, state.destination?.label ?: return false,
            state.observation?.takeIf { it.sessionId != null }?.let { listOfNotNull(it.subtitle, it.title).joinToString(" · ") },
            now, next, fence, state.observation ?: return false, title, displayed, recovery, queueReturn, queuedRecovery, transferRecovery, playbackRecovery)
        return true
    }
    fun choosePlacement(placement: Placement): CompletableFuture<CompanionReceipt>? {
        val choice = playChoice.value ?: return null
        return choosePlacement(choice, placement)
    }
    fun choosePlacement(choice: PhonePlayChoice, placement: Placement): CompletableFuture<CompanionReceipt>? {
        if (mutablePlay.value !== choice) return null
        if (!current(choice)) { mutablePlay.value = null; return null }
        val command = CompanionCommand.PlayItem(choice.target, placement, choice.recovery, choice.queueReturn, choice.queuedRecovery, choice.transferRecovery, choice.playbackRecovery)
        if (!placementAvailable(placement)) return null
        val result = gateway.request(CompanionDisplayedCommand(command, choice.actionFence ?: return null), choice.fence) { mutablePlay.value === choice }
        mutablePlay.compareAndSet(choice, null)
        return result
    }
    fun placementAvailable(placement: Placement): Boolean {
        val choice = playChoice.value ?: return false
        val command = CompanionCommand.PlayItem(choice.target, placement, choice.recovery, choice.queueReturn, choice.queuedRecovery, choice.transferRecovery, choice.playbackRecovery)
        val frame = choice.actionFence ?: return false
        val available = gateway.displayedPlayAvailability(choice.target, frame, choice.recovery, choice.queueReturn, choice.queuedRecovery, choice.transferRecovery, choice.playbackRecovery)
        return current(choice) && frame.matches(gateway.controller.state.value, command) &&
            if (placement == Placement.Now) available.now else available.next
    }
    private fun current(choice: PhonePlayChoice): Boolean {
        val current = gateway.controller.state.value.observation
        return choice.fence == gateway.controller.readFence() && current != null &&
            current.receiver == choice.source.receiver && current.sessionId == choice.source.sessionId &&
            current.sessionRevision == choice.source.sessionRevision && current.controlEpoch == choice.source.controlEpoch &&
            current.localGeneration == choice.source.localGeneration && current.contextKind == choice.source.contextKind
    }
    /** Explicit pair choices acquire authority without selecting either endpoint as normal Play destination. */
    suspend fun stageTransfer(from: ReceiverKey, to: ReceiverKey): Boolean {
        if (from == to) return false
        val fence = gateway.controller.readFence() ?: return false
        val generation = transferGeneration.incrementAndGet()
        mutableTransfer.value = null; mutablePreparing.value = true; mutableTransferProblem.value = null
        fun current() = transferGeneration.get() == generation && gateway.controller.readFence() == fence
        fun failed(reason: String, message: String) = if (current()) transferPreparationFailed(reason, message) else false
        try {
            val source = withTimeoutOrNull(5_000) { gateway.acquirePairEndpoint(from) } ?: return failed("source_read_unavailable",
                "Playback on the source device could not be confirmed. Refresh its controls and try again.")
            if (!current()) return false
            val destination = withTimeoutOrNull(5_000) { gateway.acquirePairEndpoint(to) } ?: return failed("destination_read_unavailable",
                "The destination could not be confirmed. Refresh devices and try again.")
            if (!current()) return false
            if (CompanionCapability.Transfer !in source.observation.capabilities) return failed("source_transfer_unavailable",
                "The source is not ready to move playback. Refresh its controls and try again.")
            if (CompanionCapability.Transfer !in destination.observation.capabilities) return failed("destination_transfer_unavailable",
                "The destination is not ready to receive playback. Refresh devices, or open its controls to check playback.")
            val busy = destination.observation.sessionId != null
            if (!busy && (destination.observation.oneOffs.isNotEmpty() || destination.observation.continuation != null)) {
                mutableTransferProblem.value = "This device has an upcoming queue. View its controls to clear it before moving playback."
                return false
            }
            val command = capturedTransferCommand(source, destination, busy)
            if (!CompanionController.canRequest(gateway.controller.state.value, command, nowMillis())) return failed("pair_not_admitted",
                "Playback or device access changed while preparing the move. Refresh devices and try again.")
            mutableTransfer.value = PhoneTransferChoice(source, destination, busy, fence)
            return true
        } finally {
            if (transferGeneration.get() == generation) {
                mutablePreparing.value = false
                if (mutableTransfer.value == null && current() && mutableTransferProblem.value == null)
                    mutableTransferProblem.value = "Could not confirm both devices. Playback stays selected here. Check devices and try again."
            }
        }
    }
    private fun transferPreparationFailed(reason: String, message: String): Boolean {
        mutableTransferProblem.value = message
        com.ferrex.android.core.diagnostics.DiagnosticLog.info("CompanionTransfer", "stage=pair_prepare reason=$reason")
        return false
    }
    fun setTransferDraft(draft: PhoneTransferDraft) {
        transferGeneration.incrementAndGet()
        mutableTransfer.value = null; mutablePreparing.value = false; mutableTransferProblem.value = null
        mutableDraft.value = draft
    }
    /** Presentation only: retain the completed intent and require a fresh pair review for another transfer. */
    fun beginNewTransfer(result: PhoneTransferResult): Boolean {
        if (PhoneTransferResult.from(gateway.controller.state.value, mutableDraft.value) != result) return false
        setTransferDraft(PhoneTransferDraft(afterOperationId = result.operationId))
        return true
    }
    fun confirmTransfer(replaceBusyDestination: Boolean): CompletableFuture<CompanionReceipt>? {
        val choice = transferChoice.value ?: return null
        return confirmTransfer(choice, replaceBusyDestination)
    }
    fun confirmTransfer(choice: PhoneTransferChoice, replaceBusyDestination: Boolean): CompletableFuture<CompanionReceipt>? {
        if (mutableTransfer.value !== choice) return null
        if (choice.fence != gateway.controller.readFence()) { mutableTransfer.value = null; return null }
        if (choice.replacesPlayback && !replaceBusyDestination) return null
        val command = capturedTransferCommand(choice.from, choice.to, replaceBusyDestination)
        if (!CompanionController.canRequest(gateway.controller.state.value, command, nowMillis())) return null
        val result = gateway.request(command, choice.fence) { mutableTransfer.value === choice }
        mutableTransfer.compareAndSet(choice, null)
        return result
    }
    fun request(displayed: CompanionDisplayedCommand): CompletableFuture<CompanionReceipt> = gateway.request(displayed)
    fun checkStatus(operationId: String? = null): Boolean = gateway.checkStatus(operationId)
    suspend fun checkHistory(): Boolean = gateway.reconcileHistory()
    fun closeChoices() {
        transferGeneration.incrementAndGet()
        mutablePlay.value = null; mutableTransfer.value = null; mutableSeparateStart.value = null; mutablePreparing.value = false
        mutableTransferProblem.value = null; mutableDraft.value = PhoneTransferDraft()
    }
}
