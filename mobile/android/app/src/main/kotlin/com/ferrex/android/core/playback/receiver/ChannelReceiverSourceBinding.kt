package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.ConnectedCompanionClient
import com.ferrex.android.core.companion.CompanionServiceClock
import com.ferrex.android.core.companion.CompanionHttpResult
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ChannelRuntimeControllerBinding
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

/** Same retained channel controller and receiver transaction. No SDK ID/CAS, actor, player or reporter is created here. */
internal class ChannelReceiverSourceBinding(
    val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val channels: ChannelRuntimeControllerBinding,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
    private val sourceCommitted: (ChannelSourceAction) -> Unit,
    private val sourceCaptureReady: suspend (ChannelSourceAction) -> Boolean = { false },
) {
    private data class SourceKey(val context: ChannelPlaybackContext, val sample: ChannelSourceSample)
    private class Eof(val key: SourceKey, val wireContext: PlaybackContext, val kernel: ServiceReceiverEofBinding) {
        var original: ChannelSourceAction? = null
        var normalDeadline: Long? = null
    }
    private val eof = linkedMapOf<SourceKey, Eof>()
    private val operations = linkedMapOf<ChannelSourceOperationKey, Eof>()
    private val notified = linkedSetOf<ChannelSourceOperationKey>()
    private class Checkpoint(val operationId: WireUuid, val executionId: WireUuid, val purpose: ReceiverChannelCheckpointPurpose, val context: ChannelPlaybackContext,
        val snapshot: ReceiverSnapshot, val sample: ChannelSourceSample) {
        var original: ChannelSourceAction? = null
        var canonical: TransferReceipt? = null
        var cancelled: TransferReceipt? = null
        val cancellationAcknowledged = kotlinx.coroutines.CompletableDeferred<Unit>()
        var suspended: CommandReceipt? = null
        var pendingSuspension: CommandReceipt? = null
    }
    private val checkpoints = linkedMapOf<WireUuid, Checkpoint>()
    var lastFailure: String? = null
        private set
    init {
        val authority = client.authority
        require(authority.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && authority.accountId == endpoint.accountId.value &&
            authority.serverAuthSessionId == endpoint.serverAuthSessionId.value && authority.controllerDeviceSessionId == endpoint.deviceSessionId.value &&
            authority.controllerClientDeviceId == endpoint.clientDeviceId.value)
    }
    fun handles(context: ChannelPlaybackContext): Boolean = context.binding.let {
        it.origin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && it.route.identity.serverId == endpoint.serverId.value &&
            it.route.identity.accountId == endpoint.accountId.value && it.deviceId == endpoint.clientDeviceId.value
    }
    fun available(context: ChannelPlaybackContext): Boolean {
        val session = currentSession() ?: return false
        val state = channels.controller.admittedState()
        val originalEof = state.pending?.let { pending ->
            operations[ChannelSourceOperationKey(pending.scope, pending.mutation.operationId)]?.let { live ->
                live.key.context == context && live.original?.mutation?.body == pending.mutation.body &&
                    pending.source?.phase in setOf(ChannelSourcePhase.Captured, ChannelSourcePhase.External)
            }
        } == true
        return handles(context) && client.isCurrent() && channels.sourceContextCurrent(context) && session.scope.endpoint == endpoint &&
            session.executor === supervisor.currentExecutor() && session.executor.acceptsFreshScope(session.scope) &&
            state.recoveryRestored && (state.pending == null || originalEof) && !state.sending && state.failure == null
    }
    private fun sourceCurrent(context: ChannelPlaybackContext) = handles(context) && client.isCurrent() && channels.sourceContextCurrent(context)
    private fun eofCurrent(context: ChannelPlaybackContext) = sourceCurrent(context) && channels.sourceEnded(context)
    fun originalEofRequest(original: ChannelSourceAction): SubmitQueueBoundary? = operations[original.key]?.let { live ->
        live.kernel.originalSourceRequest?.takeIf { it.operationId.value == original.source.operationId &&
            it.eof.toString() == original.identifiedObservationJson }
    }
    private fun unconfirmed(code: String) = ApiResult.NetworkError(code).also { lastFailure = code }
    private fun result(value: ChannelResult<Unit>): ApiResult<Unit> = when (value) {
        is ChannelResult.Success -> ApiResult.Success(Unit).also { lastFailure = null }
        is ChannelResult.Failure -> unconfirmed(value.error.code ?: "Channel source result is unconfirmed")
    }
    suspend fun eof(context: ChannelPlaybackContext, sample: ChannelSourceSample): ApiResult<Unit> {
        if (!eofCurrent(context)) return unconfirmed("Channel source changed")
        val key = SourceKey(context, sample)
        val live = eof[key] ?: run {
            if (eof.size >= 256) return unconfirmed("Channel source recovery capacity reached")
            val wire = channels.sourceWireContext(context) ?: return unconfirmed("Channel source identity is unavailable")
            Eof(key, wire, ServiceReceiverEofBinding(endpoint, client, supervisor, currentSession, clock, nowMillis)).also { eof[key] = it }
        }
        if (live.original == null) {
            val captured = channels.sourcePort.captureSource(context, sample, ChannelSourcePurpose.Eof, live.kernel.operationId.value)
            if (captured is ChannelResult.Failure) return unconfirmed(captured.error.code ?: "Original channel EOF is unconfirmed")
            live.original = (captured as ChannelResult.Success).value
            operations[requireNotNull(live.original).key] = live
            if (!channels.retainReceiverSource(requireNotNull(live.original).key, this)) return unconfirmed("Original source outcome owner changed")
        }
        return continueEof(live)
    }
    private suspend fun continueEof(live: Eof): ApiResult<Unit> {
        val original = live.original ?: return unconfirmed("Original channel EOF is unavailable")
        if (!eofCurrent(live.key.context)) return unconfirmed("Original channel source authority changed")
        val forced = channels.sourcePort.forceSourceDispatched(original)
        if (forced is ChannelResult.Failure) return unconfirmed(forced.error.code ?: "Original channel EOF force is unconfirmed")
        val (position, duration) = when (val sample = live.key.sample) {
            is ChannelSourceSample.Finite -> sample.observation.position_ms to sample.observation.duration_ms
            is ChannelSourceSample.Personal -> sample.observation.position_ms to sample.observation.duration_ms
        }
        val identified = connectedJson.parseToJsonElement(original.identifiedObservationJson).jsonObject
        return when (val response = live.kernel.decide(identified, live.wireContext, position, duration)) {
            is CompanionHttpResult.Failure -> unconfirmed(response.code ?: response.reason.name)
            is CompanionHttpResult.Success -> when (val decision = response.value) {
                is ReceiverServiceEofDecision.FirstNormalOwner -> {
                    val first = requireNotNull(live.kernel.lastReceipt)
                    val deadline = decision.decision.deadlineMonotonicMillis
                    live.normalDeadline = deadline
                    result(channels.sourcePort.delegateSourceEof(original, connectedJson.encodeToString(first),
                        claimNormalOwner = { body -> decision.decision.claimNormalOwner(body) { eofCurrent(live.key.context) && nowMillis() < deadline } },
                        stillSourceCurrent = { eofCurrent(live.key.context) && nowMillis() < deadline }))
                }
                is ReceiverServiceEofDecision.CanonicalFact -> {
                    if (!decision.receipt.eofAccepted) unconfirmed("Only the original first decision may delegate normal channel EOF")
                    else result(channels.sourcePort.acceptCanonicalSource(original, connectedJson.encodeToString(decision.receipt)) { source, body ->
                        val receipt = runCatching { connectedJson.decodeFromString<QueueBoundaryReceipt>(body) }.getOrNull()
                        source.key == original.key && receipt == live.kernel.lastReceipt && receipt?.eofAccepted == true &&
                            receipt.expected.context == live.wireContext && receipt.operationId.value == source.source.operationId
                    })
                }
            }
        }
    }
    suspend fun onOutcome(outcome: ChannelSourceOutcome) {
        if (outcome is ChannelSourceOutcome.NormalAcknowledged) {
            checkpoints.values.singleOrNull { it.cancelled != null && it.original?.key == outcome.original.key &&
                it.original?.mutation?.body == outcome.original.mutation.body }?.let { checkpoint ->
                checkpoint.cancellationAcknowledged.complete(Unit)
                return
            }
        }
        when (outcome) {
            is ChannelSourceOutcome.CanonicalCommitted -> {
                checkpoints.values.singleOrNull { it.purpose in setOf(ReceiverChannelCheckpointPurpose.SelectedNow, ReceiverChannelCheckpointPurpose.ManualNext) &&
                    it.original?.key == outcome.original.key && it.original?.mutation?.body == outcome.original.mutation.body }?.let { checkpoint ->
                    val fact = runCatching { connectedJson.decodeFromString<CommandReceipt>(outcome.factJson) }.getOrNull()
                    if (fact != null && fact == checkpoint.pendingSuspension) checkpoint.suspended = fact
                }
                if (client.isCurrent() && notified.size < 256 && notified.add(outcome.original.key)) sourceCommitted(outcome.original)
                val live = operations[outcome.original.key] ?: return
                val receipt = runCatching { connectedJson.decodeFromString<QueueBoundaryReceipt>(outcome.factJson) }.getOrNull() ?: return
                if (receipt != live.kernel.lastReceipt || !receipt.eofAccepted || !client.isCurrent()) return
                live.kernel.canonicalEofCommitted(receipt)
            }
            is ChannelSourceOutcome.NormalAcknowledged -> {
                val live = operations[outcome.original.key] ?: return
                if (eofCurrent(live.key.context) && live.normalDeadline?.let { nowMillis() < it } == true)
                    outcome.continuation?.let { channels.launchReceiverSourceContinuation(live.key.context, it) }
            }
        }
    }
    suspend fun retryOriginal(original: ChannelSourceAction): ApiResult<Unit> {
        val pending = channels.sourcePort.sourceRecovery()
        if (pending?.key == original.key && (pending.mutation.body != original.mutation.body ||
                pending.source.purpose != original.source.purpose || pending.source.operationId != original.source.operationId))
            return unconfirmed("Original channel source identity changed")
        if (pending?.key == original.key && pending.mutation.body == original.mutation.body &&
            pending.source.phase in setOf(ChannelSourcePhase.NormalDelegated, ChannelSourcePhase.Canonical)) {
            return if (channels.controller.retryPending()) ApiResult.Success(Unit) else unconfirmed("Original channel settlement is unavailable")
        }
        val checkpoint = checkpoints.values.singleOrNull { value ->
            value.operationId.value == original.source.operationId && ChannelJournalScope.from(value.context.binding) == original.key.scope &&
                pending?.key == original.key && pending.mutation.body == original.mutation.body &&
                original.source.purpose == (if (value.purpose == ReceiverChannelCheckpointPurpose.ManualNext && value.context is ChannelPlaybackContext.Personal)
                    ChannelSourcePurpose.SkipTurn else ChannelSourcePurpose.Checkpoint)
        }
        if (checkpoint != null && pending?.source?.phase in setOf(ChannelSourcePhase.Captured, ChannelSourcePhase.External)) {
            if (checkpoint.original != null && checkpoint.original?.mutation?.body != original.mutation.body)
                return unconfirmed("Original source capture identity changed")
            return if (sourceCaptureReady(original)) ApiResult.Success(Unit) else unconfirmed("Original source capture remains unconfirmed")
        }
        // A failed initial local force can leave the sole controller's original ID/body pending
        // before capture returns its live action. Rejoin only this process's retained EOF/sample.
        val live = operations[original.key] ?: eof.values.singleOrNull {
            it.original == null && it.kernel.operationId.value == original.source.operationId && pending?.key == original.key &&
                pending.mutation.body == original.mutation.body && pending.source.purpose == ChannelSourcePurpose.Eof
        } ?: return unconfirmed("Original channel source is factual only")
        if (live.original == null) return eof(live.key.context, live.key.sample)
        if (live.original?.mutation?.body != original.mutation.body) return unconfirmed("Original channel source identity changed")
        if (live.kernel.lastNativeRecord == null && live.kernel.lastReceipt?.state == QueueBoundaryState.LoadAuthorized) {
            return if (live.kernel.retryOriginalPreparedTarget()) ApiResult.Success(Unit) else unconfirmed("Original prepared target remains unconfirmed")
        }
        return continueEof(live)
    }
    suspend fun captureServiceCheckpoint(operationId: WireUuid, executionId: WireUuid, snapshot: ReceiverSnapshot,
        purpose: ReceiverChannelCheckpointPurpose): JsonObject? {
        val context = channels.currentReceiverSourceContext() ?: return null
        if (!sourceCurrent(context) || channels.sourceWireContext(context) != snapshot.context || snapshot.state != RuntimeState.Paused) return null
        val live = checkpoints[executionId] ?: run {
            if (checkpoints.size >= 256) return null
            val sample = channels.captureReceiverCheckpoint(executionId, snapshot) ?: return null
            Checkpoint(operationId, executionId, purpose, context, snapshot, sample).also { checkpoints[executionId] = it }
        }
        if (live.operationId != operationId || live.context != context || live.snapshot != snapshot || live.purpose != purpose) return null
        if (live.original == null) {
            val sourcePurpose = if (purpose == ReceiverChannelCheckpointPurpose.ManualNext && context is ChannelPlaybackContext.Personal)
                ChannelSourcePurpose.SkipTurn else ChannelSourcePurpose.Checkpoint
            val result = channels.sourcePort.captureSource(context, live.sample, sourcePurpose, operationId.value)
            if (result is ChannelResult.Failure) return null
            live.original = (result as ChannelResult.Success).value
            if (!channels.retainReceiverCheckpoint(executionId, this) || !channels.retainReceiverSource(requireNotNull(live.original).key, this)) return null
        }
        val original = requireNotNull(live.original)
        if (channels.sourcePort.forceSourceDispatched(original) is ChannelResult.Failure) return null
        return connectedJson.parseToJsonElement(original.identifiedObservationJson).jsonObject
    }
    suspend fun confirmCheckpointCancelled(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val live = checkpoints[closure.executionId] ?: return false
        val source = live.original ?: return false
        if (live.purpose != ReceiverChannelCheckpointPurpose.Transfer || runCatching { receipt.validateFor(original) }.isFailure ||
            receipt.ownershipCommitted || receipt.state != TransferState.Cancelled || !receipt.sourceOwnershipVerifiedAtClose || receipt.operationId != live.operationId ||
            receipt.sourceExecutionId != live.executionId || closure.snapshot != live.snapshot ||
            connectedJson.parseToJsonElement(source.identifiedObservationJson) != closure.heartbeat) return false
        if (live.cancelled == null) {
            live.cancelled = receipt
            val result = channels.sourcePort.delegateCancelledTransfer(source, connectedJson.encodeToString(receipt),
                claimNormalOwner = { it == source.identifiedObservationJson }, stillSourceCurrent = { sourceCurrent(live.context) })
            if (result is ChannelResult.Failure) { live.cancelled = null; return false }
        } else if (live.cancelled != receipt) return false
        else if (!live.cancellationAcknowledged.isCompleted && !channels.controller.retryPending()) return false
        return kotlinx.coroutines.withTimeoutOrNull(5000) { live.cancellationAcknowledged.await(); true } == true
    }
    suspend fun confirmCheckpointOwnership(original: SubmitTransfer, receipt: TransferReceipt, closure: ReceiverTransferSourceClosure): Boolean {
        val live = checkpoints[closure.executionId] ?: return false
        val source = live.original ?: return false
        if (live.purpose != ReceiverChannelCheckpointPurpose.Transfer || runCatching { receipt.validateFor(original) }.isFailure || !receipt.ownershipCommitted || receipt.operationId != live.operationId ||
            receipt.sourceExecutionId != live.executionId || closure.snapshot != live.snapshot ||
            connectedJson.parseToJsonElement(source.identifiedObservationJson) != closure.heartbeat ||
            !transferContextCompatible(original.source.expected.context, closure.snapshot.context)) return false
        live.canonical?.let { return it.operationId == receipt.operationId && it.sourceExecutionId == receipt.sourceExecutionId && it.ownershipCommitted }
        val result = channels.sourcePort.acceptCanonicalSource(source, connectedJson.encodeToString(receipt)) { action, body ->
            val fact = runCatching { connectedJson.decodeFromString<TransferReceipt>(body) }.getOrNull()
            action.key == source.key && fact == receipt && fact.ownershipCommitted && fact.sourceExecutionId == closure.executionId
        }
        if (result is ChannelResult.Failure) return false
        live.canonical = receipt
        if (client.isCurrent() && notified.size < 256 && notified.add(source.key)) sourceCommitted(source)
        return true
    }
    suspend fun confirmCheckpointSuspended(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (record.authorizationKind != ReceiverAuthorizationKind.ChannelSource || record.channelSourceFact != receipt || record.sourceClosureJson == null) return false
        val closure = runCatching { connectedJson.decodeFromString<ReceiverChannelSourceClosure>(record.sourceClosureJson) }.getOrNull() ?: return false
        val live = checkpoints[record.executionId] ?: return false
        val original = live.original ?: return false
        if (live.purpose !in setOf(ReceiverChannelCheckpointPurpose.SelectedNow, ReceiverChannelCheckpointPurpose.ManualNext) || live.operationId != record.operationId || live.snapshot != closure.sourceSnapshot || live.executionId != closure.sourceExecutionId ||
            connectedJson.parseToJsonElement(original.identifiedObservationJson) != closure.checkpoint ||
            runCatching { validateChannelSourceSuspension(connectedJson.decodeFromString(record.permitJson), requireNotNull(record.originalExpected), closure, receipt) }.isFailure) return false
        live.suspended?.let { return it == receipt }
        if (live.pendingSuspension != null && live.pendingSuspension != receipt) return false
        live.pendingSuspension = receipt // Already validated against the forced source record, retained for the same local force repair.
        val settled = channels.sourcePort.acceptCanonicalSource(original, connectedJson.encodeToString(receipt)) { source, body ->
            source.key == original.key && runCatching { connectedJson.decodeFromString<CommandReceipt>(body) == receipt }.getOrDefault(false)
        }
        if (settled is ChannelResult.Failure) return false
        live.suspended = receipt
        if (client.isCurrent() && notified.size < 256 && notified.add(original.key)) sourceCommitted(original)
        lastFailure = null
        return true
    }
}
