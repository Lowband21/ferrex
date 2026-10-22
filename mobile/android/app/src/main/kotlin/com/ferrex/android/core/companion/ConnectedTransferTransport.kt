package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.diagnostics.DiagnosticLog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** Factual confirmation only, driven by the Gateway's existing retained service update loop. */
interface CompanionTransferCompletionPort { fun reconcileDestinationFollow() }

/** The exact transfer adapter for the existing controller/router. No second controller or journal. */
class ConnectedTransferTransport(private val scope: CoroutineScope, private val client: ConnectedCompanionClient,
    private val capture: (CompanionOperation) -> SubmitTransfer?,
    private val confirmed: suspend (CompanionOperation, TransferReceipt) -> Boolean,
    private val followCurrent: (CompanionOperation) -> Boolean,
    private val captureReliable: (CompanionOperation, SubmitTransfer) -> SubmitReliableTransfer? = { _, _ -> null }) : CompanionOperationTransport, CompanionTransferCompletionPort {
    private fun diagnostic(message: String) {
        DiagnosticLog.info("CompanionTransfer", message)
        if (com.ferrex.android.BuildConfig.DEBUG) runCatching { android.util.Log.d("FerrexTransfer", message) }
    }
    private val readbackActive = AtomicBoolean()
    private data class PendingFollow(val operation: CompanionOperation, val receipt: TransferReceipt,
        val startedAtNanos: Long = System.nanoTime())
    private val pendingFollow = AtomicReference<PendingFollow?>()
    override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        val request = runCatching { capture(operation) }.getOrNull()
        if (operation.command !is CompanionCommand.Transfer || operation.authority != client.authority || request?.operationId?.value != operation.id) {
            diagnostic("stage=capture result=rejected")
            complete(CompanionReceipt(operation.id, CompanionOperationStatus.Rejected,
                failure = companionProblem(if ((operation.command as? CompanionCommand.Transfer)?.destinationBusy == true) "destination_busy" else "playback_changed"))); return
        }
        scope.launch {
            val frame = operation.command.frame
            val reliable = if (request.version == 2) captureReliable(operation, request) else null
            val prepared = if (request.version == 2) {
                if (reliable == null) CompanionHttpResult.Failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
                else client.prepareReliableTransfer(reliable, frame?.source?.selection?.target?.key, frame?.destination?.selection?.target?.key)
            } else client.prepareTransfer(request, frame?.source?.selection?.target?.key, frame?.destination?.selection?.target?.key)
            val result = when (prepared) {
                is CompanionHttpResult.Success -> client.submitTransfer(prepared.value)
                is CompanionHttpResult.Failure -> prepared
            }
            deliver(operation, result, complete, false)
        }.invokeOnCompletion { if (it != null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)) }
    }
    override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
        if (operation.command !is CompanionCommand.Transfer || operation.authority.recoveryScope != client.authority.recoveryScope) {
            complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)); return
        }
        if (!readbackActive.compareAndSet(false, true)) return
        scope.launch {
            val original = (client.recoverTransfers() as? CompanionHttpResult.Success)?.value?.singleOrNull { it.operationId.value == operation.id }
            if (original == null) { complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown)); return@launch }
            val result = if (original.originalAuthSessionId.value == client.authority.serverAuthSessionId) client.transferFacts(original)
                else when (val facts = client.retiredTransferFacts(original)) {
                    is CompanionHttpResult.Success -> CompanionHttpResult.Success(facts.value.receipt)
                    is CompanionHttpResult.Failure -> facts
                }
            deliver(operation, result, complete, true)
        }.invokeOnCompletion {
            readbackActive.set(false)
            if (it != null) complete(CompanionReceipt(operation.id, CompanionOperationStatus.Unknown))
        }
    }
    private suspend fun deliver(operation: CompanionOperation, result: CompanionHttpResult<TransferReceipt>,
        complete: (CompanionReceipt) -> Unit, readback: Boolean) {
        when (result) {
            is CompanionHttpResult.Failure -> {
                val code = result.code?.takeIf { it.length <= 96 && it.matches(Regex("[a-z0-9_]+")) } ?: "unknown"
                diagnostic("stage=${if (readback) "readback" else "submit"} reason=${result.reason} delivery=${result.delivery} status=${result.status} code=$code")
            }
            is CompanionHttpResult.Success -> diagnostic("stage=${if (readback) "readback" else "submit"} state=${result.value.state}")
        }
        var status = when (result) {
            is CompanionHttpResult.Success -> when (result.value.state) {
                TransferState.Accepted, TransferState.SourcePauseAuthorized, TransferState.SourcePausedObserved,
                TransferState.DestinationStartAuthorized -> CompanionOperationStatus.Accepted
                TransferState.SourcePauseUnknown, TransferState.DestinationStartUnknown -> CompanionOperationStatus.Unknown
                TransferState.DestinationStarted -> CompanionOperationStatus.Observed
                TransferState.Cancelled -> CompanionOperationStatus.Rejected
                TransferState.Superseded -> CompanionOperationStatus.Superseded
                TransferState.Expired -> when {
                    result.value.controllerAuthorityRetired() -> CompanionOperationStatus.Superseded
                    result.value.sourceExecutionId == null -> CompanionOperationStatus.Rejected
                    else -> CompanionOperationStatus.Unknown
                }
            }
            is CompanionHttpResult.Failure -> if (!readback && result.delivery in setOf(CompanionDelivery.NotDispatched, CompanionDelivery.Rejected))
                CompanionOperationStatus.Rejected else CompanionOperationStatus.Unknown
        }
        val receipt = (result as? CompanionHttpResult.Success)?.value
        receipt?.reliable?.compensation?.state?.let { compensation -> status = when (compensation) {
            CompensationState.Authorized -> CompanionOperationStatus.Accepted
            CompensationState.Unknown -> CompanionOperationStatus.Unknown
            CompensationState.Observed -> CompanionOperationStatus.Observed
        } }
        val transfer = operation.command as? CompanionCommand.Transfer
        val source = transfer?.source ?: operation.selection
        val completion = if (receipt != null && transfer != null && receipt.operationId.value == operation.id &&
            receipt.state == TransferState.DestinationStarted && receipt.ownershipCommitted && receipt.observed is ObservedEffect.Started &&
            receipt.sourceIncarnation.value == source.target.key.incarnation &&
            receipt.destinationIncarnation.value == transfer.destination.target.key.incarnation)
            CompanionTransferCompletion(operation.id, receipt.sequence, source.target.key, transfer.destination.target.key) else null
        val problem = when (result) {
            is CompanionHttpResult.Failure -> result.playbackProblem(status == CompanionOperationStatus.Unknown)
            is CompanionHttpResult.Success -> if (status in setOf(CompanionOperationStatus.Rejected, CompanionOperationStatus.Unknown, CompanionOperationStatus.Superseded))
                companionProblem(receipt?.reason ?: if (receipt?.state == TransferState.Expired) "transfer_expired" else null, status == CompanionOperationStatus.Unknown) else null
        }?.let { if (receipt?.controllerAuthorityRetired() == true) it.copy(recovery = CompanionRecoveryAction.ChooseDevice) else it }
        val owner = receipt?.reliable?.session?.let { session ->
            val key = listOfNotNull(source.target.key, transfer?.destination?.target?.key).singleOrNull { it.incarnation == session.ownerIncarnation.value }
            key?.let { CompanionMoveOwner(session.fence(), it, receipt.state == TransferState.DestinationStarted ||
                receipt.reliable.compensation?.state == CompensationState.Observed, receipt.reliable.compensation != null) }
        }
        complete(CompanionReceipt(operation.id, status, receipt?.sequence, completion, problem, owner))
        if (result is CompanionHttpResult.Success && result.value.state == TransferState.DestinationStarted && followsCurrent(operation)) {
            val pending = PendingFollow(operation, result.value)
            pendingFollow.set(pending)
            confirmFollow(pending)
        }
    }
    private fun followsCurrent(operation: CompanionOperation): Boolean = client.isCurrent() && runCatching { followCurrent(operation) }.getOrDefault(false)
    private suspend fun confirmFollow(pending: PendingFollow) {
        if (pendingFollow.get() !== pending) return
        if (System.nanoTime() - pending.startedAtNanos >= 30_000_000_000L) { pendingFollow.compareAndSet(pending, null); return }
        if (!followsCurrent(pending.operation)) { pendingFollow.compareAndSet(pending, null); return }
        // A transient failed destination GET preserves canonical Observed and retries only this fact.
        val followed = confirmed(pending.operation, pending.receipt)
        if (followed || !followsCurrent(pending.operation)) pendingFollow.compareAndSet(pending, null)
    }
    override fun reconcileDestinationFollow() {
        val pending = pendingFollow.get() ?: return
        if (!followsCurrent(pending.operation)) { pendingFollow.compareAndSet(pending, null); return }
        if (!readbackActive.compareAndSet(false, true)) return
        scope.launch { confirmFollow(pending) }.invokeOnCompletion { readbackActive.set(false) }
    }
}
