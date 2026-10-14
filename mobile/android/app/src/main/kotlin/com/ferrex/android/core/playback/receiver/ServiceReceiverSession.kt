package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.FreshReceiverAuthorization
import com.ferrex.android.core.companion.ReceiverAuthorizationPurpose
import com.ferrex.android.core.companion.FreshQueueBoundaryAuthorization
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.ChannelRuntimeControllerBinding
import com.ferrex.android.core.playback.ordinary.OrdinaryPlaybackOwner
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred

/** One supervisor-factory value around the existing service engine/executor; no gateway or new actor. */
internal class ServiceReceiverSession(
    host: PlaybackSessionHost,
    val scope: ReceiverExecutionScope,
    facts: ReceiverEnrollmentFacts,
    store: ReceiverExecutionStore,
    processScope: CoroutineScope,
    private val authorityCurrent: () -> Boolean,
    private val nowMillis: () -> Long,
    ordinary: OrdinaryPlaybackOwner?,
    resolvePreparedRoute: (MediaId) -> PlaybackRouteContract?,
    idleOrdinaryStartAvailable: () -> Boolean = { false },
    predecessor: Pair<ReceiverExecutorDrain, WireUuid>? = null,
    channels: ChannelRuntimeControllerBinding? = null,
    idleChannelStartAvailable: (ContextKind) -> Boolean = { false },
    endedPredecessor: ReceiverEndedSourceClosure? = null,
    eofBoundaryAvailable: () -> Boolean = { false },
) {
    private val predecessorClosure = if (scope.predecessorClosureWitness == null) {
        require(predecessor == null && endedPredecessor == null); null
    } else if (endedPredecessor != null) {
        require(predecessor == null && endedPredecessor.closed.witnessId == scope.predecessorClosureWitness &&
            endedPredecessor.closed.scope.endpoint == scope.endpoint && endedPredecessor.closed.scope.incarnation == scope.incarnation &&
            endedPredecessor.closed.scope.controlEpoch == scope.controlEpoch && endedPredecessor.closed.dispatchBarrier == endedPredecessor.closed.drainedThrough)
        null
    } else {
        val (closed, executionId) = requireNotNull(predecessor) { "Actual predecessor closure is required for a same-epoch successor" }
        require(closed.witnessId == scope.predecessorClosureWitness && closed.scope.endpoint == scope.endpoint &&
            closed.scope.incarnation == scope.incarnation && closed.scope.controlEpoch == scope.controlEpoch && closed.dispatchBarrier == closed.drainedThrough)
        val record = closed.records.single { it.executionId == executionId }
        require(record.scope == closed.scope && record.stage == ReceiverExecutionStage.Unknown)
        connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(requireNotNull(record.sourceClosureJson))
    }
    private val snapshots = ReceiverNativeSnapshotOwner(host, scope, facts, processScope,
        idleOrdinaryStartAvailable = { authorityCurrent() && ordinary != null && idleOrdinaryStartAvailable() }, actualPredecessor = predecessorClosure,
        idleChannelStartAvailable = { kind -> authorityCurrent() && channels != null && idleChannelStartAvailable(kind) },
        actualEndedPredecessor = endedPredecessor?.snapshot, eofBoundaryAvailable = { authorityCurrent() && eofBoundaryAvailable() })
    private val native = Media3ReceiverNativePort(host, snapshots, ordinary, channels, resolvePreparedRoute)
    val executor = ReceiverNativeExecutor(scope, store, native, processScope, authorityCurrent, nowMillis)

    fun authorizationSnapshot(): ReceiverAuthorizationSnapshot? = executor.authorizationSnapshot(scope)
    private fun accepting() = executor.acceptsFreshScope(scope)
    fun publicationSnapshot(): ReceiverSnapshot? = if (accepting()) native.publicationSnapshot() else null
    fun closePublication() = snapshots.close()
    suspend fun refreshPosition(): ReceiverSnapshot? = if (accepting()) native.refreshPosition()?.takeIf { accepting() } else null
    suspend fun captureEndedSource(expected: ExpectedPlayback): ReceiverSnapshot? =
        if (accepting()) native.captureEndedSource(expected)?.takeIf { accepting() } else null
    suspend fun allocateIdle(delivery: CommandDelivery): ReceiverSnapshot? = if (accepting()) native.allocateIdleAuthorization(delivery, ::accepting) else null
    suspend fun allocateReplacement(closed: ReceiverExecutorDrain, sourceExecutionId: WireUuid): ReceiverSnapshot? =
        if (accepting()) native.allocateOrdinaryReplacement(closed, sourceExecutionId, ::accepting) else null
    suspend fun allocateQueueBoundary(decision: ReceiverQueueBoundaryDecision): ReceiverSnapshot? = if (accepting())
        native.allocateQueueBoundary(decision) { accepting() && nowMillis() < decision.deadlineMonotonicMillis } else null

    /** Pass the UNCONSUMED fresh Companion handoff. Readback/facts have no input to this method. */
    fun enqueueFresh(fresh: FreshReceiverAuthorization, captured: ReceiverAuthorizationSnapshot, deadlineMonotonicMillis: Long,
        replacement: ReceiverReplacementAuthorizationRequest? = null): Deferred<ReceiverExecutionRecord?> {
        val authority = fresh.authority
        if (!accepting() || authority.serverOrigin.trimEnd('/') != scope.endpoint.serverOrigin.trimEnd('/') ||
            authority.accountId != scope.endpoint.accountId.value || authority.serverAuthSessionId != scope.endpoint.serverAuthSessionId.value ||
            authority.controllerDeviceSessionId != scope.endpoint.deviceSessionId.value || authority.controllerClientDeviceId != scope.endpoint.clientDeviceId.value)
            return refused()
        val permit = fresh.permit
        val selected = permit.action as? Action.PlaySelected
        val roleMatches = when (fresh.purpose) {
            ReceiverAuthorizationPurpose.Control -> permit.prepared == null && selected == null
            ReceiverAuthorizationPurpose.IdleOrdinaryLoad -> permit.prepared is PreparedPlayback.Ordinary &&
                permit.expected.context == null && fresh.originalExpected.context == null && selected?.placement == Placement.Now && selected.target is StartTarget.OrdinaryMedia
            ReceiverAuthorizationPurpose.IdleChannelLoad -> permit.expected.context == null && fresh.originalExpected.context == null &&
                selected != null && when (val prepared = permit.prepared) {
                    is PreparedPlayback.FiniteChannel, is PreparedPlayback.PersonalChannel -> prepared.matchesSelected(selected)
                    else -> false
                }
            ReceiverAuthorizationPurpose.OrdinarySourceQuiesce -> permit.prepared == null && permit.expected.context is PlaybackContext.Ordinary &&
                selected?.placement == Placement.Now && selected.target is StartTarget.OrdinaryMedia
            ReceiverAuthorizationPurpose.OrdinaryReplacementLoad -> permit.prepared is PreparedPlayback.Ordinary && permit.expected.context == null &&
                fresh.originalExpected.context is PlaybackContext.Ordinary && replacement?.scope == scope && replacement.body == fresh.authorizationJson &&
                replacement.payloadDigest == fresh.payloadDigest && replacement.originalExpected == fresh.originalExpected
        }
        if (!roleMatches) return refused()
        if (fresh.purpose != ReceiverAuthorizationPurpose.OrdinaryReplacementLoad && runCatching {
                connectedJson.decodeFromString<AuthorizeCommand>(fresh.authorizationJson).payloadDigest == fresh.payloadDigest
            }.getOrDefault(false).not()) return refused()
        if (fresh.takeForExecutor() == null) return refused()
        return if (fresh.purpose == ReceiverAuthorizationPurpose.OrdinaryReplacementLoad)
            executor.enqueueFreshReplacementAuthorization(scope, captured, fresh.permitJson, fresh.authorizationJson, deadlineMonotonicMillis, fresh.originalExpected)
        else executor.enqueueFreshAuthorization(scope, captured, fresh.permitJson, fresh.authorizationJson, deadlineMonotonicMillis, fresh.originalExpected)
    }

    fun enqueueFreshBoundary(fresh: FreshQueueBoundaryAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> {
        val authority = fresh.authority
        if (!accepting() || authority.serverOrigin.trimEnd('/') != scope.endpoint.serverOrigin.trimEnd('/') ||
            authority.accountId != scope.endpoint.accountId.value || authority.serverAuthSessionId != scope.endpoint.serverAuthSessionId.value ||
            authority.controllerDeviceSessionId != scope.endpoint.deviceSessionId.value || authority.controllerClientDeviceId != scope.endpoint.clientDeviceId.value ||
            fresh.receiver.deviceSessionId != scope.endpoint.deviceSessionId.value || fresh.receiver.incarnation != scope.incarnation.value) return refused()
        return executor.enqueueFreshBoundaryAuthorization(fresh, captured, deadlineMonotonicMillis)
    }

    /** Force the correlated server fact before opening publication for the already retained native Started. */
    suspend fun confirmStarted(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (!accepting() || record.scope != scope) return false
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.permitJson != record.permitJson || retained.observedPacketJson == null || retained.observedPacketJson != record.observedPacketJson) return false
        val settled = executor.mergeFactualReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmStarted(settled, receipt)
    }
    suspend fun confirmBoundaryStarted(record: ReceiverExecutionRecord, receipt: QueueBoundaryReceipt): Boolean {
        if (!accepting() || record.scope != scope) return false
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.permitJson != record.permitJson || retained.observedPacketJson == null || retained.observedPacketJson != record.observedPacketJson) return false
        val settled = executor.mergeFactualBoundaryReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmBoundaryStarted(settled, receipt)
    }
    private fun refused(): Deferred<ReceiverExecutionRecord?> = CompletableDeferred<ReceiverExecutionRecord?>().also { it.complete(null) }
}
