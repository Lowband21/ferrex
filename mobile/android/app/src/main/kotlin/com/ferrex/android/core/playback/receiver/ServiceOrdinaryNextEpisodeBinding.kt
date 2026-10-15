package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

/** Existing ordinary-source owner for server-selected Next Episode and selected-channel Now. */
internal class ServiceOrdinaryNextEpisodeBinding(
    private val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
    private val ordinaryInstalled: () -> Unit,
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
        var closed: ReceiverExecutorDrain? = null
        var sourceSettled = false
        var targetAttempted = false
        var targetSession: ServiceReceiverSession? = null
        var targetCaptured: ReceiverAuthorizationSnapshot? = null
        var targetBody: String? = null
        var replacementRequest: ReceiverReplacementAuthorizationRequest? = null
        var pendingPrepared: FreshReceiverAuthorization? = null
        var preparedReceipt: CommandReceipt? = null
        var noLoadOutcome: ChannelStartOutcome? = null
        var targetPermit: ExecutionPermit? = null
        var targetRecord: ReceiverExecutionRecord? = null
        var targetPublished = false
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

    suspend fun onDelivery(delivery: CommandDelivery): CommandReceipt? = serial.withLock {
        if (!active() || !((delivery.receipt.action == Action.NextEpisode && ordinaryNextSource(delivery.receipt.expected.context)) ||
                delivery.receipt.expected.context is PlaybackContext.Ordinary && delivery.receipt.action.channelStartContext() != null)) {
            fail("ordinary_next_source_unavailable", CompanionDelivery.NotDispatched); return@withLock null
        }
        val value = live[delivery.receipt.operationId] ?: run {
            if (live.size >= 256) { fail("ordinary_next_live_capacity", CompanionDelivery.NotDispatched); return@withLock null }
            Live(delivery).also { live[delivery.receipt.operationId] = it }
        }
        if (value.original.payloadDigest != delivery.payloadDigest || !admit(value, delivery.receipt)) return@withLock null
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
    private suspend fun admit(value: Live, receipt: CommandReceipt): Boolean { return try {
        val original = value.original.receipt
        val prior = value.latest
        require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == original.operationId && receipt.expected == original.expected &&
            receipt.action == original.action && receipt.acceptedAt == original.acceptedAt && receipt.expiresAt == original.expiresAt && (receipt.observedWitnessPresent() || value.noLoadOutcome in channelNoLoadOutcomes &&
                ChannelStartReply.Facts(receipt, value.noLoadOutcome).validFor(original.operationId, original.expected, original.action) &&
                receipt.reason == value.noLoadOutcome.ordinaryReplacementNoLoadReason()))
        if (receipt.sequence == prior.sequence) require(receipt == prior)
        if (receipt.sequence > prior.sequence) {
            if (prior.executionId != null && receipt.executionId != prior.executionId) require(receipt.advancesOrdinaryReplacement(prior))
            require(prior.execution != Execution.Observed || receipt.execution == Execution.Observed && receipt.observed == prior.observed)
            value.latest = receipt
        }
        if ((value.latest.reason in ordinaryReplacementReasons || value.noLoadOutcome in channelNoLoadOutcomes) && value.sourceRecord != null && !value.sourceSettled) {
            val settled = runCatching { requireNotNull(value.sourceSession).confirmReplacementSourceClosed(requireNotNull(value.sourceRecord), value.latest, value.noLoadOutcome) }.getOrDefault(false)
            if (!settled) { fail("ordinary_next_source_watch_closure_unconfirmed"); return false }
            value.sourceSettled = true
        }
        value.targetRecord?.takeIf { it.executionId == value.latest.executionId }?.let { record ->
            val session = requireNotNull(value.targetSession)
            require(session.executor.mergeFactualReceipt(record.executionId, value.latest) != null)
        }
        lastReceipt = value.latest
        true
    } catch (_: Exception) { fail("ordinary_next_fact_identity_changed"); false } }

    private suspend fun startSource(value: Live) {
        val session = currentSession()?.takeIf { it.scope.endpoint == endpoint && it.executor === supervisor.currentExecutor() }
            ?: run { fail("ordinary_next_source_session_changed", CompanionDelivery.NotDispatched); return }
        if (value.sourceBody == null) {
            if (session.refreshPosition() == null) { fail("ordinary_next_source_sample_unavailable", CompanionDelivery.NotDispatched); return }
            val captured = session.authorizationSnapshot() ?: return
            value.sourceCaptured = captured
            value.sourceBody = connectedJson.encodeToString(AuthorizeCommand(value.original.payloadDigest, captured.snapshot))
            value.sourceSession = session
        }
        if (value.sourceSession !== session) { fail("ordinary_next_original_source_replaced", CompanionDelivery.NotDispatched); return }
        val captured = requireNotNull(value.sourceCaptured)
        val body = requireNotNull(value.sourceBody)
        if (session.captureOrdinaryNextAuthorization(value.original, captured, body) == null) {
            fail("ordinary_next_source_request_not_forced", CompanionDelivery.NotDispatched); return
        }
        value.sourceAttempted = true // A lost reply cannot become another first native authorization.
        val result = if (value.original.receipt.action == Action.NextEpisode) client.authorizeOrdinaryNextEpisode(value.original, captured.snapshot)
            else client.authorizeOrdinaryPlayNow(value.original, captured.snapshot)
        if (result is CompanionHttpResult.Failure) { lastFailure = result; return }
        val fresh = (result as CompanionHttpResult.Success).value
        if (fresh.authorizationJson != body) { fail("ordinary_next_source_request_changed"); return }
        value.sourcePermit = fresh.permit
        val record = session.enqueueFresh(fresh, captured, clock.deadline(fresh.permit.expiresAt)).await()
        value.sourceRecord = record
        if (record?.sourceClosureJson == null) { fail("ordinary_next_source_native_unknown"); return }
        val closed = supervisor.closeOrdinarySource(record.executionId)
            ?: run { fail("ordinary_next_source_drain_unconfirmed"); return }
        value.closed = closed
        startTarget(value)
    }
    private suspend fun startTarget(value: Live) {
        val closed = value.closed ?: return
        val sourcePermit = value.sourcePermit ?: return
        if (!active() || value.targetAttempted || nowMillis() >= clock.deadline(value.original.receipt.expiresAt)) return
        val nextScope = closed.scope.copy(predecessorClosureWitness = closed.witnessId)
        var session = currentSession()?.takeIf { it.scope == nextScope && it.executor === supervisor.currentExecutor() && it.executor.acceptsFreshScope(nextScope) }
        if (session == null) {
            when (val result = client.enrollment(nextScope.incarnation)) {
                is CompanionHttpResult.Failure -> { lastFailure = result; return }
                is CompanionHttpResult.Success -> if (!supervisor.enroll(ReceiverEnrollmentFacts.captured(endpoint, result.value))) {
                    fail("ordinary_next_successor_not_enrolled"); return
                }
            }
            session = currentSession()?.takeIf { it.scope == nextScope && it.executor === supervisor.currentExecutor() && it.executor.acceptsFreshScope(nextScope) }
        }
        val target = session ?: run { fail("ordinary_next_successor_session_unavailable"); return }
        if (value.targetBody == null) {
            if (target.allocateReplacement(closed, sourcePermit.executionId) == null) { fail("ordinary_next_private_allocation_unavailable"); return }
            val captured = target.authorizationSnapshot() ?: return
            val source = connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(requireNotNull(value.sourceRecord?.sourceClosureJson))
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.targetBody = connectedJson.encodeToString(AuthorizeOrdinaryReplacement(1, WireUuid(identity.id), identity.issuedAt, sourcePermit.executionId,
                source.source_snapshot, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough),
                buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(source.stopped)) }, captured.snapshot))
            value.targetCaptured = captured
            value.targetSession = target
        }
        if (value.targetSession !== target) { fail("ordinary_next_original_target_replaced", CompanionDelivery.NotDispatched); return }
        val captured = requireNotNull(value.targetCaptured)
        val body = requireNotNull(value.targetBody)
        val request = target.executor.captureOrdinaryReplacementAuthorization(closed, sourcePermit.executionId, captured, body)
            ?: run { fail("ordinary_next_replacement_request_not_forced", CompanionDelivery.NotDispatched); return }
        value.replacementRequest = request
        value.targetAttempted = true
        if (value.original.receipt.action.channelStartContext() != null) {
            when (val result = client.authorizeOrdinaryChannelReplacement(value.original, sourcePermit, body)) {
                is CompanionHttpResult.Failure -> lastFailure = result
                is CompanionHttpResult.Success -> {
                    when (val reply = result.value) {
                        is ChannelStartResult.Facts -> {
                            value.noLoadOutcome = reply.reply.outcome.takeIf { it in channelNoLoadOutcomes }
                            if (value.noLoadOutcome == null) {
                                value.replacementRequest = target.executor.captureOrdinaryReplacementFacts(value.original.receipt.operationId, reply.reply)
                                    ?: run { fail("ordinary_channel_target_facts_not_forced"); return }
                                if (admit(value, reply.reply.receipt) && value.sourceSettled)
                                    value.replacementRequest = target.executor.captureOrdinarySourceSettlement(requireNotNull(value.replacementRequest), reply.reply.receipt)
                                return
                            }
                            value.preparedReceipt = reply.reply.receipt
                        }
                        is ChannelStartResult.Prepared -> {
                            value.targetPermit = reply.authorization.permit; value.pendingPrepared = reply.authorization
                            value.preparedReceipt = reply.receipt
                        }
                    }
                    resumeOriginalPrepared(value)
                }
            }
        } else when (val result = client.authorizeOrdinaryReplacement(value.original, sourcePermit, body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> when (val reply = result.value) {
                is OrdinaryReplacementResult.Facts -> admit(value, reply.receipt)
                is OrdinaryReplacementResult.Prepared -> {
                    value.targetPermit = reply.authorization.permit; value.pendingPrepared = reply.authorization
                    value.preparedReceipt = reply.receipt
                    resumeOriginalPrepared(value)
                }
            }
        }
    }
    private suspend fun resumeOriginalPrepared(value: Live) {
        if (value.targetPublished || value.targetRecord != null) return
        val fresh = value.pendingPrepared
        val target = value.targetSession ?: return
        val request = value.replacementRequest ?: return
        val receipt = value.preparedReceipt ?: return
        val captured = value.targetCaptured ?: return
        val channel = value.original.receipt.action.channelStartContext() != null
        if (fresh == null && !(channel && value.noLoadOutcome in channelNoLoadOutcomes)) return
        val retained = target.executor.captureOrdinaryReplacementResult(request, fresh?.permitJson, receipt, value.noLoadOutcome)
            ?: run { fail("ordinary_next_first_prepared_not_forced"); return }
        value.replacementRequest = retained
        if (!admit(value, receipt)) return
        if (channel) {
            value.replacementRequest = target.executor.captureOrdinarySourceSettlement(retained, receipt)
                ?: run { fail("ordinary_channel_source_settlement_not_forced"); return }
            if (fresh == null) {
                if (target.confirmOrdinaryChannelNoLoad(requireNotNull(value.replacementRequest))) { value.targetPublished = true; lastFailure = null }
                return
            }
        }
        if (fresh == null) return
        if (!active() || target !== currentSession() || target.executor !== supervisor.currentExecutor() || !target.executor.acceptsFreshScope(target.scope) ||
            nowMillis() >= clock.deadline(fresh.permit.expiresAt)) { fail("ordinary_next_original_prepared_no_longer_current"); return }
        if (channel && !target.prepareOrdinaryChannelReplacementTarget(fresh, captured, clock.deadline(fresh.permit.expiresAt))) {
            fail("ordinary_channel_target_metadata_unavailable"); return
        }
        value.pendingPrepared = null
        val record = target.enqueueFresh(fresh, captured, clock.deadline(fresh.permit.expiresAt), requireNotNull(value.replacementRequest)).await()
        value.targetRecord = record
        if (record?.observedPacketJson == null) { fail("ordinary_next_target_native_unknown"); return }
        ordinaryInstalled()
        reportStarted(value)
    }

    private suspend fun reportStarted(value: Live) {
        val record = value.targetRecord ?: return
        val permit = value.targetPermit ?: return
        val raw = record.observedPacketJson ?: return
        val packet = connectedJson.decodeFromString<ObservedCommand>(raw)
        require(connectedJson.encodeToString(packet) == raw)
        when (val result = client.observeReceiver(value.original, permit, packet)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> if (admit(value, result.value) && !value.targetPublished) {
                if (requireNotNull(value.targetSession).confirmStarted(record, result.value)) { value.targetPublished = true; lastFailure = null }
                else fail("ordinary_next_started_not_published")
            }
        }
    }
    private suspend fun readFacts(value: Live) {
        val capture = value.replacementRequest?.factualCapture()
        if (capture != null && value.targetAttempted) {
            when (val result = client.receiverChannelSourceTargetFacts(capture)) {
                is CompanionHttpResult.Failure -> lastFailure = result
                is CompanionHttpResult.Success -> {
                    val target = value.targetSession ?: return
                    value.replacementRequest = target.executor.captureOrdinaryReplacementFacts(value.original.receipt.operationId, result.value)
                        ?: run { fail("ordinary_channel_target_facts_not_forced"); return }
                    value.noLoadOutcome = result.value.outcome.takeIf { it in channelNoLoadOutcomes }
                    admit(value, result.value.receipt)
                }
            }
            return
        }

        val permit = value.targetPermit ?: value.sourcePermit ?: return
        when (val result = client.receiverReceipt(endpoint.serverOrigin, endpoint.serverAuthSessionId, value.original.receipt.expected, permit)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> admit(value, result.value)
        }
    }
    /** Continue an original positive source closure only while its first target authorization was never attempted. */
    suspend fun continueOriginalReplacement(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active() || value.closed == null || value.targetAttempted) return@withLock null
        withContext(NonCancellable) { startTarget(value) }
        value.latest
    }
    /** Explicit force recovery retains the original first Prepared object; journal/readback facts cannot reconstruct it. */
    suspend fun retryOriginalPreparedExecution(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active() || value.targetPublished || value.preparedReceipt == null || value.targetRecord != null) return@withLock null
        withContext(NonCancellable) { resumeOriginalPrepared(value) }
        value.latest
    }
    /** Explicit repair uses the original forced Started packet; facts never recreate native authority. */
    suspend fun retryOriginalObservation(operationId: WireUuid): CommandReceipt? = serial.withLock {
        val value = live[operationId] ?: return@withLock null
        if (!active()) return@withLock null
        if (!value.targetPublished && value.targetRecord?.observedPacketJson != null) withContext(NonCancellable) { reportStarted(value) }
        value.latest
    }
}
