package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.FreshReceiverAuthorization
import com.ferrex.android.core.companion.ReceiverAuthorizationPurpose
import com.ferrex.android.core.companion.FreshQueueBoundaryAuthorization
import com.ferrex.android.core.companion.FreshTransferSourceAuthorization
import com.ferrex.android.core.companion.FreshTransferDestinationAuthorization
import com.ferrex.android.core.companion.FreshChannelSourceAuthorization
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.controllerAuthorityRetired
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
    transferAvailable: (PlaybackContext?) -> Boolean = { false },
    private val quiescedPredecessor: ReceiverTransferClosedSource? = null,
    nextEpisodeAvailable: () -> Boolean = { false },
    prepareOrdinaryTarget: suspend (MediaId) -> Boolean = { true },
    private val channelPredecessor: ReceiverClosedChannelSource? = null,
    private val destinationPredecessor: ReceiverClosedTransferDestination? = null,
    channelSourceNowAvailable: (ContextKind) -> Boolean = { false },
    channelNextAvailable: (ContextKind) -> Boolean = { false },
    ordinaryChannelNowAvailable: (ContextKind) -> Boolean = { false },
    freshNextTargetAvailable: (Action) -> Boolean = { false },
    nativeObservationEnabled: () -> Boolean = { false },
) {
    private val predecessorClosure = if (scope.predecessorClosureWitness == null) {
        require(predecessor == null && endedPredecessor == null && quiescedPredecessor == null && channelPredecessor == null); null
    } else if (destinationPredecessor != null) {
        val closed = destinationPredecessor.closed
        require(predecessor == null && endedPredecessor == null && quiescedPredecessor == null && channelPredecessor == null &&
            closed.witnessId == scope.predecessorClosureWitness && closed.scope.endpoint == scope.endpoint &&
            closed.scope.incarnation == scope.incarnation && closed.scope.controlEpoch == scope.controlEpoch &&
            closed.dispatchBarrier == closed.drainedThrough && destinationPredecessor.preparation.stage == TransferPreparationStage.Quiesced)
        null
    } else if (channelPredecessor != null) {
        val closed = channelPredecessor.closed
        require(predecessor == null && endedPredecessor == null && quiescedPredecessor == null && closed.witnessId == scope.predecessorClosureWitness &&
            closed.scope.endpoint == scope.endpoint && closed.scope.incarnation == scope.incarnation && closed.scope.controlEpoch == scope.controlEpoch &&
            closed.dispatchBarrier == closed.drainedThrough && closed.records.single { it.executionId == channelPredecessor.record.executionId } == channelPredecessor.record)
        null
    } else if (quiescedPredecessor != null) {
        val closed = quiescedPredecessor.closed
        require(predecessor == null && endedPredecessor == null && closed.witnessId == scope.predecessorClosureWitness &&
            closed.scope.endpoint == scope.endpoint && closed.scope.incarnation == scope.incarnation && closed.scope.controlEpoch == scope.controlEpoch &&
            closed.dispatchBarrier == closed.drainedThrough && closed.records.single { it.executionId == quiescedPredecessor.record.executionId } == quiescedPredecessor.record)
        null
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
    private val freshNextTargetAction: Action? = if (channelPredecessor != null) {
        connectedJson.decodeFromString<ExecutionPermit>(channelPredecessor.record.permitJson).let { permit ->
            permit.action.takeIf { permit.executionId == channelPredecessor.source.sourceExecutionId && permit.prepared == null &&
                permit.expected.context == channelPredecessor.source.sourceSnapshot.context &&
                it.channelManualNextContext(permit.expected.context) != null }
        }
    } else predecessorClosure?.let { closure ->
        val (closed, executionId) = requireNotNull(predecessor)
        val record = closed.records.single { it.executionId == executionId }
        connectedJson.decodeFromString<ExecutionPermit>(record.permitJson).let { permit ->
            permit.action.takeIf { it == Action.NextEpisode && permit.ordinarySourceQuiesce() &&
                permit.executionId == closure.source_execution_id && permit.expected.context == closure.source_snapshot.context }
        }
    }
    private val snapshots = ReceiverNativeSnapshotOwner(host, scope, facts, processScope, nativeObservationEnabled = nativeObservationEnabled,
        idleOrdinaryStartAvailable = { authorityCurrent() && ordinary != null && idleOrdinaryStartAvailable() }, actualPredecessor = predecessorClosure,
        idleChannelStartAvailable = { kind -> authorityCurrent() && channels != null && idleChannelStartAvailable(kind) },
        actualEndedPredecessor = endedPredecessor?.snapshot, eofBoundaryAvailable = { authorityCurrent() &&
            (eofBoundaryAvailable() || channels?.receiverEofAvailable(host.context?.toReceiverWireContext()) == true) },
        transferAvailable = { context -> authorityCurrent() && transferAvailable(context) && when (context) {
            null -> ordinary != null || channels != null
            is PlaybackContext.Ordinary -> ordinary != null
            is PlaybackContext.FiniteChannel, is PlaybackContext.PersonalChannel -> channels?.receiverCheckpointAvailable(context) == true
        } }, actualQuiescedPredecessor = quiescedPredecessor?.source?.snapshot,
        nextEpisodeAvailable = { authorityCurrent() && ordinary != null && nextEpisodeAvailable() }, actualChannelPredecessor = channelPredecessor?.source?.sourceSnapshot,
        actualDestinationPredecessor = destinationPredecessor?.preparation?.closure?.snapshot,
        channelSourceNowAvailable = { kind -> authorityCurrent() && channelSourceNowAvailable(kind) &&
            channels?.receiverCheckpointAvailable(host.context?.toReceiverWireContext()) == true && when (kind) {
                ContextKind.Ordinary -> ordinary != null && idleOrdinaryStartAvailable()
                ContextKind.FiniteChannel, ContextKind.PersonalChannel -> idleChannelStartAvailable(kind)
            } },
        channelNextSourceAvailable = { kind -> authorityCurrent() && channels != null && channelNextAvailable(kind) &&
            channels.receiverCheckpointAvailable(host.context?.toReceiverWireContext()) && idleChannelStartAvailable(kind) },
        freshNextTargetAction = freshNextTargetAction,
        freshNextTargetAvailable = { freshNextTargetAction?.let { action ->
            authorityCurrent() && freshNextTargetAvailable(action) && when (action) {
                Action.NextEpisode -> ordinary != null && idleOrdinaryStartAvailable()
                Action.NextItem -> channels != null && idleChannelStartAvailable(ContextKind.FiniteChannel)
                Action.NextTurn -> channels != null && idleChannelStartAvailable(ContextKind.PersonalChannel)
                else -> false
            }
        } == true }, ordinaryChannelNowAvailable = { kind -> authorityCurrent() && ordinary != null && channels != null &&
            host.context?.toReceiverWireContext() is PlaybackContext.Ordinary && ordinaryChannelNowAvailable(kind) && idleChannelStartAvailable(kind) })
    private val native = Media3ReceiverNativePort(host, snapshots, ordinary, channels, prepareOrdinaryTarget, resolvePreparedRoute)
    val executor = ReceiverNativeExecutor(scope, store, native, processScope, authorityCurrent, nowMillis)

    fun authorizationSnapshot(): ReceiverAuthorizationSnapshot? = executor.authorizationSnapshot(scope)
    init { host.receiverAudioRecoveryAllowed = { executor.audioDecoderRecoveryAllowed() } }
    private fun accepting() = executor.acceptsFreshScope(scope)
    fun nativePublicationWithheld() = snapshots.publicationWithheld()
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
    suspend fun allocateTransferReturn(closed: ReceiverTransferClosedSource): ReceiverSnapshot? =
        if (quiescedPredecessor === closed && accepting()) native.allocateTransferReturn(closed, ::accepting) else null
    suspend fun confirmReturnOwnership(closed: ReceiverTransferClosedSource, receipt: TransferReceipt) = native.confirmReturnOwnership(closed, receipt)
    fun enqueueFreshTransferReturn(fresh: com.ferrex.android.core.companion.FreshTransferReturnAuthorization,
        captured: ReceiverAuthorizationSnapshot, deadline: Long): Deferred<ReceiverExecutionRecord?> =
        if (accepting()) executor.enqueueFreshTransferReturn(fresh, captured, deadline) else refused()
    suspend fun confirmSourceReturned(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        val settled = executor.mergeFactualTransferReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmSourceReturned(settled, receipt)
    }
    fun releasePreparedDestination(closed: ReceiverClosedTransferDestination) = native.releasePreparedDestination(closed)
    suspend fun allocateClosedDestination(closed: ReceiverClosedTransferDestination): ReceiverSnapshot? =
        if (destinationPredecessor === closed && accepting()) native.allocateClosedDestination(closed, ::accepting) else null
    suspend fun confirmParkedDestination(closed: ReceiverClosedTransferDestination, receipt: TransferReceipt) = native.confirmParkedDestination(closed, receipt)
    suspend fun quiesceTransferDestination(delivery: TransferDelivery, preparation: WireUuid, deadline: Long): ReceiverTransferPreparation? {
        val captured = authorizationSnapshot() ?: return null
        return executor.quiesceTransferDestination(delivery, preparation, captured, deadline)
    }
    suspend fun allocateTransferDestination(delivery: TransferDelivery): ReceiverSnapshot? =
        if (accepting()) native.allocateTransferDestination(delivery, ::accepting) else null
    suspend fun allocateChannelReplacement(source: ReceiverClosedChannelSource): ReceiverSnapshot? =
        if (accepting() && channelPredecessor === source) native.allocateChannelReplacement(source, ::accepting) else null
    suspend fun captureChannelSourceAuthorization(delivery: CommandDelivery, captured: ReceiverAuthorizationSnapshot, body: String): ReceiverSourceAuthorizationRequest? =
        if (accepting()) executor.captureChannelSourceAuthorization(delivery, captured, body) else null
    suspend fun captureChannelReplacement(source: ReceiverClosedChannelSource, captured: ReceiverAuthorizationSnapshot, body: String): ReceiverChannelReplacementRequest? =
        if (accepting() && channelPredecessor === source) executor.captureChannelReplacement(source, captured, body) else null
    fun enqueueFreshChannelSource(fresh: FreshChannelSourceAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> = if (accepting() &&
        (fresh.purpose == com.ferrex.android.core.companion.ChannelSourceAuthorizationPurpose.Quiesce ||
            native.channelReplacementMetadataReady(fresh.permit.executionId, fresh.permitJson)))
        executor.enqueueFreshChannelSource(fresh, captured, deadlineMonotonicMillis) else refused()
    suspend fun prepareChannelReplacementTarget(fresh: FreshChannelSourceAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Boolean = executor.channelReplacementReady(fresh, captured, deadlineMonotonicMillis) &&
        native.prepareChannelReplacementMetadata(fresh.permit, fresh.permitJson, captured) { executor.channelReplacementReady(fresh, captured, deadlineMonotonicMillis) }
    suspend fun prepareOrdinaryChannelReplacementTarget(fresh: FreshReceiverAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Boolean = accepting() && executor.ordinaryChannelReplacementReady(fresh, captured, deadlineMonotonicMillis) &&
        native.prepareChannelReplacementMetadata(fresh.permit, fresh.permitJson, captured) {
            accepting() && executor.ordinaryChannelReplacementReady(fresh, captured, deadlineMonotonicMillis)
        }
    fun confirmOrdinaryChannelNoLoad(original: ReceiverReplacementAuthorizationRequest): Boolean = accepting() &&
        executor.ordinaryChannelNoLoadReady(original) && snapshots.confirmCanonicalIdle(original.request().runtime.fence)
    suspend fun confirmChannelSourceSuspended(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (record.scope != scope || record.authorizationKind != ReceiverAuthorizationKind.ChannelSource) return false
        val retained = executor.confirmChannelSourceSuspended(record.executionId, receipt) ?: return false
        return native.confirmChannelSourceSuspended(retained, receipt)
    }
    suspend fun captureChannelSourceSettlement(original: ReceiverChannelReplacementRequest, receipt: CommandReceipt): ReceiverChannelReplacementRequest? =
        if (accepting()) executor.captureChannelSourceSettlement(original, receipt) else null
    fun confirmChannelNoLoad(original: ReceiverChannelReplacementRequest): Boolean = accepting() && executor.channelNoLoadReady(original) &&
        snapshots.confirmCanonicalIdle(original.request().runtime.fence)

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
                permit.ordinarySourceQuiesce()
            ReceiverAuthorizationPurpose.OrdinaryReplacementLoad -> permit.prepared != null && permit.prepared.matchesCommand(permit.action,
                ReceiverAuthorizationKind.OrdinaryReplacement, fresh.originalExpected, scope.endpoint) && permit.expected.context == null &&
                fresh.originalExpected.context is PlaybackContext.Ordinary && replacement?.scope == scope && replacement.body == fresh.authorizationJson &&
                replacement.payloadDigest == fresh.payloadDigest && replacement.originalExpected == fresh.originalExpected
        }
        if (!roleMatches || fresh.purpose == ReceiverAuthorizationPurpose.OrdinaryReplacementLoad && permit.action.channelStartContext() != null &&
            !native.channelReplacementMetadataReady(permit.executionId, fresh.permitJson)) return refused()
        if (fresh.purpose != ReceiverAuthorizationPurpose.OrdinaryReplacementLoad && runCatching {
                connectedJson.decodeFromString<AuthorizeCommand>(fresh.authorizationJson).payloadDigest == fresh.payloadDigest
            }.getOrDefault(false).not()) return refused()
        if (fresh.takeForExecutor() == null) return refused()
        return if (fresh.purpose == ReceiverAuthorizationPurpose.OrdinaryReplacementLoad)
            executor.enqueueFreshReplacementAuthorization(scope, captured, fresh.permitJson, fresh.authorizationJson, deadlineMonotonicMillis, fresh.originalExpected)
        else executor.enqueueFreshAuthorization(scope, captured, fresh.permitJson, fresh.authorizationJson, deadlineMonotonicMillis, fresh.originalExpected)
    }

    suspend fun prepareBoundaryTarget(fresh: FreshQueueBoundaryAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Boolean {
        if (!accepting() || executor.captureBoundaryFirstPrepared(fresh, captured, deadlineMonotonicMillis) == null) return false
        return native.prepareBoundaryMetadata(fresh.permit, fresh.permitJson, captured) { accepting() && nowMillis() < deadlineMonotonicMillis }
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
    fun enqueueFreshTransferSource(fresh: FreshTransferSourceAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> = if (accepting())
        executor.enqueueFreshTransferSource(fresh, captured, deadlineMonotonicMillis) else refused()
    fun enqueueFreshTransferDestination(fresh: FreshTransferDestinationAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> = if (accepting())
        executor.enqueueFreshTransferDestination(fresh, captured, deadlineMonotonicMillis) else refused()

    /** Force the correlated server fact before opening publication for the already retained native Started. */
    suspend fun confirmStarted(record: ReceiverExecutionRecord, receipt: CommandReceipt): Boolean {
        if (!accepting() || record.scope != scope) return false
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.permitJson != record.permitJson || retained.observedPacketJson == null || retained.observedPacketJson != record.observedPacketJson) return false
        val settled = executor.mergeFactualReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmStarted(settled, receipt)
    }
    suspend fun captureOrdinaryNextAuthorization(delivery: CommandDelivery, captured: ReceiverAuthorizationSnapshot,
        body: String): ReceiverSourceAuthorizationRequest? = if (accepting()) executor.captureOrdinaryNextAuthorization(delivery, captured, body) else null
    suspend fun confirmReplacementSourceClosed(record: ReceiverExecutionRecord, receipt: CommandReceipt, noLoadOutcome: ChannelStartOutcome? = null): Boolean {
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.scope != scope || !retained.sameImmutableRequest(record) || retained.sourceClosureJson != record.sourceClosureJson) return false
        return native.confirmReplacementSourceClosed(retained, receipt, noLoadOutcome)
    }
    suspend fun confirmBoundaryStarted(record: ReceiverExecutionRecord, receipt: QueueBoundaryReceipt): Boolean {
        if (!accepting() || record.scope != scope) return false
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.permitJson != record.permitJson || retained.observedPacketJson == null || retained.observedPacketJson != record.observedPacketJson) return false
        val settled = executor.mergeFactualBoundaryReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmBoundaryStarted(settled, receipt)
    }
    suspend fun confirmTransferStarted(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        if (!accepting() || record.scope != scope) return false
        val retained = executor.factualRecord(record.executionId) ?: return false
        if (retained.permitJson != record.permitJson || retained.observedPacketJson == null || retained.observedPacketJson != record.observedPacketJson) return false
        val settled = executor.mergeFactualTransferReceipt(record.executionId, receipt) ?: return false
        return accepting() && native.confirmTransferStarted(settled, receipt)
    }
    suspend fun confirmSourceOwnershipMoved(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        if (record.scope != scope || record.authorizationKind != ReceiverAuthorizationKind.TransferSource || !receipt.ownershipCommitted) return false
        val settled = executor.confirmTransferSourceOwnership(record.executionId, receipt) ?: return false
        return native.confirmSourceOwnershipMoved(settled)
    }
    suspend fun confirmSourceTransferRetained(record: ReceiverExecutionRecord, receipt: TransferReceipt): Boolean {
        if (record.scope != scope || record.authorizationKind != ReceiverAuthorizationKind.TransferSource ||
            receipt.ownershipCommitted || receipt.state != TransferState.Cancelled && !receipt.controllerAuthorityRetired()) return false
        val settled = executor.mergeFactualTransferReceipt(record.executionId, receipt) ?: return false
        return native.confirmSourceTransferRetained(settled)
    }
    fun confirmRetainedSource(record: ReceiverExecutionRecord): Boolean {
        val original = quiescedPredecessor ?: return false
        if (!accepting() || record.scope != original.closed.scope || record.executionId != original.record.executionId ||
            !record.sameImmutableRequest(original.record) || record.sourceClosureJson != original.record.sourceClosureJson ||
            record.transferFacts?.let { it.controllerAuthorityRetired() ||
                it.state == TransferState.Cancelled && !it.ownershipCommitted && it.sourceOwnershipVerifiedAtClose } != true) return false
        return snapshots.confirmRetainedSource(original.source.snapshot)
    }
    fun confirmTransferredSourceIdle(record: ReceiverExecutionRecord): Boolean {
        val original = quiescedPredecessor ?: return false
        if (!accepting() || record.scope != original.closed.scope || record.executionId != original.record.executionId ||
            !record.sameImmutableRequest(original.record) || record.observedPacketJson != original.record.observedPacketJson ||
            record.sourceClosureJson != original.record.sourceClosureJson || record.transferFacts?.ownershipCommitted != true) return false
        return snapshots.confirmTransferredSourceIdle(original.source.snapshot)
    }
    private fun refused(): Deferred<ReceiverExecutionRecord?> = CompletableDeferred<ReceiverExecutionRecord?>().also { it.complete(null) }
}
