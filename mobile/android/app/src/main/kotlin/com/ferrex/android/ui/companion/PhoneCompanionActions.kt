package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*
import java.util.concurrent.CompletableFuture
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class PhonePlayChoice(val target: CompanionStartTarget, val destination: String, val currentTitle: String?,
    val nowAvailable: Boolean, val nextAvailable: Boolean, internal val fence: CompanionReadFence,
    internal val source: CompanionObservation)
data class PhoneTransferChoice(val from: CompanionPairEndpoint, val to: CompanionPairEndpoint,
    val replacesPlayback: Boolean, internal val fence: CompanionReadFence)

/** Controlled actions for approved future leaves. Closing a choice never cancels/forgets a dispatched intent. */
class PhoneCompanionActions(private val gateway: CompanionGateway, private val nowMillis: () -> Long) {
    private val mutablePlay = MutableStateFlow<PhonePlayChoice?>(null)
    val playChoice: StateFlow<PhonePlayChoice?> = mutablePlay.asStateFlow()
    private val mutableTransfer = MutableStateFlow<PhoneTransferChoice?>(null)
    val transferChoice: StateFlow<PhoneTransferChoice?> = mutableTransfer.asStateFlow()

    fun chooseDestination(key: ReceiverKey): Boolean {
        closeChoices()
        return gateway.chooseDestination(key)
    }
    /** Busy target shows explicit Now/Next/Cancel before either new playback intent is dispatched. */
    fun stagePlay(target: CompanionStartTarget): Boolean {
        gateway.tick()
        val fence = gateway.controller.readFence() ?: return false
        val state = gateway.controller.state.value
        val now = CompanionController.canRequest(state, CompanionCommand.PlayItem(target, Placement.Now), nowMillis())
        val next = CompanionController.canRequest(state, CompanionCommand.PlayItem(target, Placement.Next), nowMillis())
        if (!now && !next) return false
        mutablePlay.value = PhonePlayChoice(target, state.destination?.label ?: return false,
            state.observation?.takeIf { it.sessionId != null }?.title, now, next, fence, state.observation ?: return false)
        return true
    }
    fun choosePlacement(placement: Placement): CompletableFuture<CompanionReceipt>? {
        val choice = playChoice.value ?: return null
        val current = gateway.controller.state.value.observation
        if (choice.fence != gateway.controller.readFence() || current == null ||
            current.receiver != choice.source.receiver || current.sessionId != choice.source.sessionId ||
            current.sessionRevision != choice.source.sessionRevision || current.controlEpoch != choice.source.controlEpoch ||
            current.localGeneration != choice.source.localGeneration || current.contextKind != choice.source.contextKind) {
            mutablePlay.value = null; return null
        }
        val command = CompanionCommand.PlayItem(choice.target, placement)
        if (!CompanionController.canRequest(gateway.controller.state.value, command, nowMillis())) return null
        mutablePlay.value = null
        return gateway.request(command)
    }
    /** Explicit pair choices acquire authority without selecting either endpoint as normal Play destination. */
    suspend fun stageTransfer(from: ReceiverKey, to: ReceiverKey): Boolean {
        if (from == to) return false
        val fence = gateway.controller.readFence() ?: return false
        val source = gateway.acquirePairEndpoint(from) ?: return false
        val destination = gateway.acquirePairEndpoint(to) ?: return false
        if (gateway.controller.readFence() != fence) return false
        val busy = destination.observation.sessionId != null
        val command = CompanionCommand.Transfer(destination.selection, source.selection, source.observation, busy, busy)
        if (!CompanionController.canRequest(gateway.controller.state.value, command, nowMillis())) return false
        mutableTransfer.value = PhoneTransferChoice(source, destination, busy, fence)
        return true
    }
    fun confirmTransfer(replaceBusyDestination: Boolean): CompletableFuture<CompanionReceipt>? {
        val choice = transferChoice.value ?: return null
        if (choice.fence != gateway.controller.readFence()) { mutableTransfer.value = null; return null }
        if (choice.replacesPlayback && !replaceBusyDestination) return null
        val command = CompanionCommand.Transfer(choice.to.selection, choice.from.selection, choice.from.observation,
            choice.replacesPlayback, replaceBusyDestination)
        if (!CompanionController.canRequest(gateway.controller.state.value, command, nowMillis())) return null
        mutableTransfer.value = null
        return gateway.request(command)
    }
    fun request(command: CompanionCommand): CompletableFuture<CompanionReceipt> = gateway.request(command)
    fun checkStatus(operationId: String? = null): Boolean = gateway.checkStatus(operationId)
    suspend fun checkHistory(): Boolean = gateway.reconcileHistory()
    fun closeChoices() { mutablePlay.value = null; mutableTransfer.value = null }
}
