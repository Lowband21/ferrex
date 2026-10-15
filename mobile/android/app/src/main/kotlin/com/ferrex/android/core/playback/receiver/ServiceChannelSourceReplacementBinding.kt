package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString

internal enum class ChannelReplacementRecoveryStage { SourceCapture, ContinueTarget, FirstResult, RejectedQueue, Observation, TargetFacts }

/** The existing receiver loop delegates busy Channel Now here. Both phases use its sole native executor. */
internal class ServiceChannelSourceReplacementBinding(
    private val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
    private val targetInstalled: () -> Unit,
) {
    private val serial = Mutex()
    private class Live(val original: CommandDelivery) {
        var latest = original.receipt
        var acknowledged = false
        var sourceAttempted = false
        var sourceSession: ServiceReceiverSession? = null
        var sourceCaptured: ReceiverAuthorizationSnapshot? = null
        var sourceBody: String? = null
        var sourcePermit: ExecutionPermit? = null
        var sourceRecord: ReceiverExecutionRecord? = null
        var closed: ReceiverClosedChannelSource? = null
        var sourceSettled = false
        var targetAttempted = false
        var targetSession: ServiceReceiverSession? = null
        var targetCaptured: ReceiverAuthorizationSnapshot? = null
        var targetBody: String? = null
        var request: ReceiverChannelReplacementRequest? = null
        var firstResult: ReceiverChannelReplacementFirstResult? = null
        var pendingPrepared: FreshChannelSourceAuthorization? = null
        var targetPermit: ExecutionPermit? = null
        var targetRecord: ReceiverExecutionRecord? = null
        var targetPublished = false
        var queueRejection: CompanionHttpResult.Failure? = null
    }
    private val live = linkedMapOf<WireUuid, Live>()
    var lastFailure: CompanionHttpResult.Failure? = null
        private set
    var lastReceipt: CommandReceipt? = null
        private set
    init {
        val authority = client.authority
        require(authority.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && authority.accountId == endpoint.accountId.value &&
            authority.serverAuthSessionId == endpoint.serverAuthSessionId.value && authority.controllerDeviceSessionId == endpoint.deviceSessionId.value &&
            authority.controllerClientDeviceId == endpoint.clientDeviceId.value)
    }
    private fun fail(code: String, delivery: CompanionDelivery = CompanionDelivery.Uncertain) =
        CompanionHttpResult.Failure(CompanionHttpFailure.Unavailable, delivery, code = code).also { lastFailure = it }
    private fun active() = client.isCurrent()
    private fun sessionCurrent(session: ServiceReceiverSession) = active() && session === currentSession() &&
        session.executor === supervisor.currentExecutor() && session.executor.acceptsFreshScope(session.scope)

    suspend fun onDelivery(delivery: CommandDelivery): CommandReceipt? = serial.withLock {
        val selected = delivery.receipt.action as? Action.PlaySelected
        val next = delivery.receipt.action.channelManualNextContext(delivery.receipt.expected.context) != null
        if (!active() || !delivery.receipt.expected.context.isChannelSource() || selected?.placement != Placement.Now && !next) {
            fail("channel_now_source_unavailable", CompanionDelivery.NotDispatched); return@withLock null
        }
        val value = live[delivery.receipt.operationId] ?: run {
            if (live.size >= 256) { fail("channel_now_live_capacity", CompanionDelivery.NotDispatched); return@withLock null }
            Live(delivery).also { live[delivery.receipt.operationId] = it }
        }
        if (value.original.payloadDigest != delivery.payloadDigest || !admit(value, delivery.receipt)) return@withLock null
        if (value.targetPublished && value.firstResult?.noLoadOutcome != null) return@withLock value.latest
        withContext(NonCancellable) {
            if (!value.acknowledged) {
                when (val result = client.acknowledgeReceiverDelivery(value.original)) {
                    is CompanionHttpResult.Failure -> { lastFailure = result; return@withContext }
                    is CompanionHttpResult.Success -> if (!admit(value, result.value)) return@withContext
                }
                value.acknowledged = true
            }
            if (!value.sourceAttempted && value.latest.execution == Execution.Pending && nowMillis() < clock.deadline(value.original.receipt.expiresAt))
                startSource(value)
            else readFacts(value)
        }
        value.latest.also { lastReceipt = it }
    }
    private suspend fun admit(value: Live, receipt: CommandReceipt): Boolean = try {
        val original = value.original.receipt; val prior = value.latest
        val canonicalNoLoad = value.firstResult?.let { first ->
            first.permitJson == null && first.noLoadOutcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention) &&
                receipt == first.receipt() && value.request?.let { runCatching { first.validate(it) }.isSuccess } == true
        } == true
        require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == original.operationId && receipt.expected == original.expected &&
            receipt.action == original.action && receipt.acceptedAt == original.acceptedAt && receipt.expiresAt == original.expiresAt &&
            (receipt.observedWitnessPresent() || canonicalNoLoad))
        if (receipt.sequence == prior.sequence) require(receipt == prior)
        if (receipt.sequence > prior.sequence) {
            if (prior.executionId != null && receipt.executionId != prior.executionId)
                require(receipt.advancesChannelSourceReplacement(prior) || receipt.advancesChannelNext(prior))
            require(prior.execution != Execution.Observed || receipt.execution == Execution.Observed && receipt.observed == prior.observed)
            value.latest = receipt
        }
        value.targetRecord?.takeIf { it.executionId == value.latest.executionId }?.let { record ->
            require(requireNotNull(value.targetSession).executor.mergeFactualReceipt(record.executionId, value.latest) != null)
        }
        lastReceipt = value.latest
        true
    } catch (_: Exception) { fail("channel_now_fact_identity_changed"); false }

    private suspend fun startSource(value: Live) {
        val source = currentSession()?.takeIf { it.scope.endpoint == endpoint && sessionCurrent(it) }
            ?: run { fail("channel_now_source_session_unavailable", CompanionDelivery.NotDispatched); return }
        if (value.sourceBody == null) {
            if (source.refreshPosition() == null) { fail("channel_now_source_sample_unavailable", CompanionDelivery.NotDispatched); return }
            val captured = source.authorizationSnapshot() ?: return
            value.sourceSession = source; value.sourceCaptured = captured
            value.sourceBody = connectedJson.encodeToString(AuthorizeCommand(value.original.payloadDigest, captured.snapshot))
        }
        if (source !== value.sourceSession) { fail("channel_now_original_source_replaced", CompanionDelivery.NotDispatched); return }
        val captured = requireNotNull(value.sourceCaptured); val body = requireNotNull(value.sourceBody)
        if (source.captureChannelSourceAuthorization(value.original, captured, body) == null) {
            fail("channel_now_source_request_not_forced", CompanionDelivery.NotDispatched); return
        }
        value.sourceAttempted = true
        val sourceResult = if (value.original.receipt.action.channelManualNextContext(value.original.receipt.expected.context) != null)
            client.authorizeChannelNextSource(value.original, captured.snapshot) else client.authorizeChannelSourceNow(value.original, captured.snapshot)
        when (val result = sourceResult) {
            is CompanionHttpResult.Failure -> { lastFailure = result; return }
            is CompanionHttpResult.Success -> {
                val fresh = result.value
                if (fresh.authorizationJson != body) { fail("channel_now_source_request_changed"); return }
                value.sourcePermit = fresh.permit
                val record = source.enqueueFreshChannelSource(fresh, captured, clock.deadline(fresh.permit.expiresAt)).await()
                value.sourceRecord = record
                if (record?.sourceClosureJson == null) { fail("channel_now_source_native_unknown"); return }
            }
        }
        continueClosedSource(value)
    }
    private suspend fun continueClosedSource(value: Live) {
        if (value.closed == null) value.closed = supervisor.closeChannelSource(value.sourceRecord?.executionId ?: return)
            ?: run { fail("channel_now_source_drain_unconfirmed"); return }
        startTarget(value)
    }
    private suspend fun startTarget(value: Live) {
        val closed = value.closed ?: return
        if (!active() || value.targetAttempted || nowMillis() >= clock.deadline(value.original.receipt.expiresAt)) return
        val nextScope = closed.closed.scope.copy(predecessorClosureWitness = closed.closed.witnessId)
        var session = currentSession()?.takeIf { it.scope == nextScope && sessionCurrent(it) }
        if (session == null) {
            when (val result = client.enrollment(nextScope.incarnation)) {
                is CompanionHttpResult.Failure -> { lastFailure = result; return }
                is CompanionHttpResult.Success -> if (!supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, result.value))) {
                    fail("channel_now_successor_not_enrolled"); return
                }
            }
            session = currentSession()?.takeIf { it.scope == nextScope && sessionCurrent(it) }
        }
        val target = session ?: run { fail("channel_now_successor_session_unavailable"); return }
        if (value.targetCaptured == null) {
            if (target.allocateChannelReplacement(closed) == null) { fail("channel_now_private_allocation_unavailable"); return }
            val captured = target.authorizationSnapshot() ?: return
            // Retain the allocation before a fallible queue read, so retry cannot allocate another player.
            value.targetSession = target; value.targetCaptured = captured
        }
        if (value.targetSession !== target) { fail("channel_now_original_target_replaced", CompanionDelivery.NotDispatched); return }
        val captured = requireNotNull(value.targetCaptured)
        if (value.targetBody == null) {
            val queue = when (val result = client.ownQueue(ReceiverKey(endpoint.deviceSessionId.value, nextScope.incarnation.value))) {
                is CompanionHttpResult.Failure -> { lastFailure = result; return }
                is CompanionHttpResult.Success -> result.value
            }
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            val proof = RetiredExecutorQuiescence(closed.closed.witnessId, closed.closed.executorInstanceId, closed.closed.dispatchBarrier, closed.closed.drainedThrough)
            value.targetBody = if (value.original.receipt.action.channelManualNextContext(value.original.receipt.expected.context) != null)
                connectedJson.encodeToString(AuthorizeChannelNext(1, WireUuid(identity.id), identity.issuedAt, closed.record.executionId, queue.revision,
                    closed.source.sourceSnapshot, proof, closed.source.checkpoint, captured.snapshot))
            else connectedJson.encodeToString(AuthorizeChannelSourceReplacement(1, WireUuid(identity.id), identity.issuedAt,
                closed.record.executionId, queue.revision, closed.source.sourceSnapshot, proof, closed.source.checkpoint, captured.snapshot))
        }
        val body = requireNotNull(value.targetBody)
        value.request = target.captureChannelReplacement(closed, captured, body)
            ?: run { fail("channel_now_replacement_request_not_forced", CompanionDelivery.NotDispatched); return }
        value.targetAttempted = true
        val targetResult = if (value.original.receipt.action.channelManualNextContext(value.original.receipt.expected.context) != null)
            client.authorizeChannelNext(value.original, requireNotNull(value.sourcePermit), body)
        else client.authorizeChannelSourceReplacement(value.original, requireNotNull(value.sourcePermit), body)
        when (val result = targetResult) {
            is CompanionHttpResult.Failure -> {
                lastFailure = result
                if (result.delivery == CompanionDelivery.Rejected && result.status == 409 && result.code == "queue_changed") {
                    value.queueRejection = result
                    target.executor.captureChannelQueueRejection(requireNotNull(value.request), result)?.let { value.request = it }
                }
            }
            is CompanionHttpResult.Success -> {
                when (val reply = result.value) {
                    is ChannelSourceReplacementResult.Facts -> value.firstResult = ReceiverChannelReplacementFirstResult(
                        connectedJson.encodeToString(reply.reply.receipt), noLoadOutcome = reply.reply.outcome,
                        targetFailedBeforeEffect = reply.reply.targetFailedBeforeEffect)
                    is ChannelSourceReplacementResult.Prepared -> {
                        value.pendingPrepared = reply.authorization; value.targetPermit = reply.authorization.permit
                        value.firstResult = ReceiverChannelReplacementFirstResult(connectedJson.encodeToString(reply.receipt), reply.authorization.permitJson)
                    }
                }
                resumeFirstResult(value)
            }
        }
    }
    private suspend fun resumeFirstResult(value: Live) {
        val target = value.targetSession ?: return
        if (!sessionCurrent(target)) { fail("channel_now_original_target_no_longer_current"); return }
        val first = value.firstResult ?: return
        val original = value.request ?: return
        val retained = target.executor.captureChannelReplacementResult(original, first)
            ?: run { fail("channel_now_first_reply_not_forced"); return }
        value.request = retained
        val receipt = first.receipt()
        if (!value.sourceSettled) {
            if (!requireNotNull(value.sourceSession).confirmChannelSourceSuspended(requireNotNull(value.sourceRecord), receipt)) {
                fail("channel_now_source_checkpoint_not_canonical"); return
            }
            value.sourceSettled = true
        }
        value.request = target.captureChannelSourceSettlement(retained, receipt)
            ?: run { fail("channel_now_source_settlement_not_forced"); return }
        if (!admit(value, receipt)) return
        val fresh = value.pendingPrepared
        if (fresh == null) {
            if (first.permitJson == null && target.confirmChannelNoLoad(requireNotNull(value.request))) { lastFailure = null; value.targetPublished = true }
            return
        }
        val captured = requireNotNull(value.targetCaptured); val deadline = clock.deadline(fresh.permit.expiresAt)
        if (!target.prepareChannelReplacementTarget(fresh, captured, deadline)) { fail("channel_now_target_metadata_unavailable"); return }
        value.pendingPrepared = null
        val record = target.enqueueFreshChannelSource(fresh, captured, deadline).await()
        value.targetRecord = record
        if (record?.observedPacketJson == null) { fail("channel_now_target_native_unknown"); return }
        targetInstalled()
        reportStarted(value)
    }
    private suspend fun reportStarted(value: Live) {
        val record = value.targetRecord ?: return; val raw = record.observedPacketJson ?: return
        val packet = connectedJson.decodeFromString<ObservedCommand>(raw)
        require(connectedJson.encodeToString(packet) == raw)
        when (val result = client.observeReceiver(value.original, requireNotNull(value.targetPermit), packet)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> if (admit(value, result.value) && !value.targetPublished) {
                if (requireNotNull(value.targetSession).confirmStarted(record, result.value)) { value.targetPublished = true; lastFailure = null }
                else fail("channel_now_started_not_published")
            }
        }
    }
    private suspend fun readFacts(value: Live) {
        val target = value.targetSession
        val capture = value.request?.factualCapture()
        if (target != null && capture != null && value.targetAttempted && value.queueRejection == null) {
            when (val result = client.receiverChannelSourceTargetFacts(capture)) {
                is CompanionHttpResult.Failure -> lastFailure = result
                is CompanionHttpResult.Success -> {
                    value.request = target.executor.captureChannelReplacementFacts(value.original.receipt.operationId, result.value)
                        ?: run { fail("channel_now_target_facts_not_forced"); return }
                    admit(value, result.value.receipt)
                }
            }
            return
        }
        when (val result = client.receiverSelectedFacts(endpoint.serverOrigin, endpoint.serverAuthSessionId, value.original.receipt.operationId,
            value.original.receipt.expected, value.original.receipt.action)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> admit(value, result.value.receipt)
        }
    }
    /** UI repair only: the original task re-forces its original SDK capture, with no new source pause/dispatch. */
    suspend fun onSourceCaptureReady(original: com.ferrex.android.core.channels.ChannelSourceAction): Boolean = serial.withLock {
        val value = live.values.singleOrNull { it.original.receipt.operationId.value == original.source.operationId } ?: return@withLock false
        val source = value.sourceSession ?: return@withLock false
        val old = value.sourceRecord ?: return@withLock false
        if (!active() || !sessionCurrent(source) || value.targetAttempted || old.sourceClosureJson != null ||
            old.authorizationKind != ReceiverAuthorizationKind.ChannelSource) { fail("channel_now_source_capture_owner_changed"); return@withLock false }
        val record = source.executor.repairChannelSourceCapture(old.executionId) ?: run { fail("channel_now_source_capture_force_unconfirmed"); return@withLock false }
        val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(requireNotNull(record.sourceClosureJson))
        if (closure.checkpoint != connectedJson.parseToJsonElement(original.identifiedObservationJson)) return@withLock false
        value.sourceRecord = record
        withContext(NonCancellable) { continueClosedSource(value) }
        true
    }
    /** Read-only selector over the retained original, including a first response not yet forced to disk. */
    suspend fun recoveryStage(original: com.ferrex.android.core.channels.ChannelSourceAction): ChannelReplacementRecoveryStage? = serial.withLock {
        val value = live.values.singleOrNull { it.original.receipt.operationId.value == original.source.operationId }
            ?: return@withLock null
        if (!active()) return@withLock null
        val source = value.sourceRecord ?: return@withLock null
        val raw = source.sourceClosureJson ?: return@withLock ChannelReplacementRecoveryStage.SourceCapture
        val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(raw)
        if (closure.checkpoint.toString() != original.identifiedObservationJson || closure.sourceExecutionId != source.executionId) return@withLock null
        when {
            !value.targetPublished && value.targetRecord?.observedPacketJson != null -> ChannelReplacementRecoveryStage.Observation
            value.firstResult != null && value.targetRecord == null && !value.targetPublished -> ChannelReplacementRecoveryStage.FirstResult
            value.queueRejection != null && value.original.receipt.action is Action.PlaySelected -> ChannelReplacementRecoveryStage.RejectedQueue
            !value.targetAttempted -> ChannelReplacementRecoveryStage.ContinueTarget
            else -> ChannelReplacementRecoveryStage.TargetFacts
        }
    }

    /** Rejoins the same positive native closure; a dispatched second request is never repeated here. */
    suspend fun continueOriginalReplacement(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active() || value.sourceRecord?.sourceClosureJson == null || value.targetAttempted) return@withLock null
        withContext(NonCancellable) { continueClosedSource(value) }
        value.latest
    }
    /** Only a reviewed pre-effect queue_changed can change the queue CAS; source bytes/allocation remain exact. */
    suspend fun refreshRejectedQueueCas(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        val target = value.targetSession ?: return@withLock null
        val rejected = value.queueRejection ?: return@withLock null
        if (value.original.receipt.action !is Action.PlaySelected || !sessionCurrent(target) || value.firstResult != null || value.targetRecord != null) return@withLock null
        withContext(NonCancellable) {
            val retained = target.executor.captureChannelQueueRejection(requireNotNull(value.request), rejected)
                ?: run { fail("channel_now_queue_rejection_not_forced"); return@withContext }
            value.request = retained
            val queue = when (val result = client.ownQueue(ReceiverKey(endpoint.deviceSessionId.value, target.scope.incarnation.value))) {
                is CompanionHttpResult.Failure -> { lastFailure = result; return@withContext }
                is CompanionHttpResult.Success -> result.value
            }
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.targetBody = retained.refreshSelectedQueueCas(WireUuid(identity.id), identity.issuedAt, queue.revision)
            value.targetAttempted = false; value.queueRejection = null
            startTarget(value)
        }
        value.latest
    }
    /** Local force/content repair uses only the held original first response and unconsumed capability. */
    suspend fun retryOriginalFirstResult(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active() || value.firstResult == null || value.targetRecord != null || value.targetPublished) return@withLock null
        withContext(NonCancellable) { resumeFirstResult(value) }
        value.latest
    }
    /** Root forwards the existing canonical source outcome asynchronously, after its controller call returns. */
    suspend fun onSourceCommitted(original: com.ferrex.android.core.channels.ChannelSourceAction) = serial.withLock {
        val operationId = runCatching { WireUuid(original.source.operationId) }.getOrNull() ?: return@withLock
        val value = live[operationId] ?: return@withLock
        val closed = value.closed ?: return@withLock
        if (!active() || value.sourceSettled || value.targetPublished || value.firstResult == null || value.targetRecord != null ||
            closed.source.checkpoint.toString() != original.identifiedObservationJson) return@withLock
        withContext(NonCancellable) { resumeFirstResult(value) }
    }
    suspend fun retryOriginalObservation(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active()) return@withLock null
        if (!value.targetPublished && value.targetRecord?.observedPacketJson != null) withContext(NonCancellable) { reportStarted(value) }
        value.latest
    }
}
