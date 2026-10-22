package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.security.MessageDigest

/** Captured verified endpoint identities; none is inferred from a display name or local login tag. */
@Serializable
internal data class ReceiverEndpointIdentity(
    val serverOrigin: String,
    val serverId: WireUuid,
    val accountId: WireUuid,
    val deviceSessionId: WireUuid,
    val clientDeviceId: WireUuid,
    val serverAuthSessionId: WireUuid,
    val nativeOwnerId: WireUuid,
) {
    fun sameNativePlaybackOwner(other: ReceiverEndpointIdentity) = serverOrigin == other.serverOrigin &&
        serverId == other.serverId && accountId == other.accountId && deviceSessionId == other.deviceSessionId &&
        clientDeviceId == other.clientDeviceId && nativeOwnerId == other.nativeOwnerId
}
@Serializable
internal data class ReceiverExecutionScope(val endpoint: ReceiverEndpointIdentity, val incarnation: WireUuid, val controlEpoch: Long,
    /** Actual predecessor native-drain witness; partitions a successor without resetting/deleting old inventory. */
    val predecessorClosureWitness: WireUuid? = null)

@Serializable
internal enum class ReceiverExecutionStage { Authorized, DispatchIntent, Observed, Unknown, RetiredBeforeDispatch, SettledFacts }
@Serializable
internal enum class ReceiverAuthorizationKind { Standard, OrdinaryReplacement, QueueBoundary, TransferSource, TransferDestination, TransferReturn, ChannelSource, ChannelReplacement }

/** The exact authorization bytes/digest are retained; this record can never become a replay permit. */
@Serializable
internal data class ReceiverExecutionRecord(
    val scope: ReceiverExecutionScope,
    val operationId: WireUuid,
    val executionId: WireUuid,
    val permitJson: String,
    val payloadDigest: String?,
    val authorizationJson: String,
    val executorInstanceId: WireUuid,
    val executorEpoch: Long,
    val dispatchSequence: Long,
    val stage: ReceiverExecutionStage,
    val observedPacketJson: String? = null,
    val sourceClosureJson: String? = null,
    /** Original delivered receipt identity; allocated permit authority is independently immutable. */
    val originalExpected: ExpectedPlayback? = null,
    val authorizationKind: ReceiverAuthorizationKind = ReceiverAuthorizationKind.Standard,
    val retirementBodyJson: String? = null,
    val serverFacts: ReceiverServerExecutionFacts? = null,
    val boundaryRequest: ReceiverQueueBoundaryRequest? = null,
    val boundaryFacts: ReceiverBoundaryExecutionFacts? = null,
    val transferRequest: ReceiverTransferRequest? = null,
    val transferFacts: TransferReceipt? = null,
    val returnRequest: ReceiverTransferReturnRequest? = null,
    val failureBodyJson: String? = null,
    val authorityRetired: Boolean = false,
    val channelSourceFact: CommandReceipt? = null,
    val channelRetiredSource: ReceiverRetiredChannelSourceAcceptance? = null,
) {
    fun authorizationBaseline(): ReceiverSnapshot = when (authorizationKind) {
        ReceiverAuthorizationKind.Standard, ReceiverAuthorizationKind.ChannelSource -> connectedJson.decodeFromString<AuthorizeCommand>(authorizationJson).also {
            require(it.payloadDigest == payloadDigest)
        }.snapshot
        ReceiverAuthorizationKind.OrdinaryReplacement -> connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(authorizationJson).runtime
        ReceiverAuthorizationKind.QueueBoundary -> connectedJson.decodeFromString<PrepareQueueBoundary>(authorizationJson).runtime
        ReceiverAuthorizationKind.TransferSource -> connectedJson.decodeFromString<AuthorizeTransferSource>(authorizationJson).snapshot
        ReceiverAuthorizationKind.TransferDestination -> connectedJson.decodeFromString<PrepareTransferDestination>(authorizationJson).runtime
        ReceiverAuthorizationKind.TransferReturn -> connectedJson.decodeFromString<RestoreTransferSource>(authorizationJson).runtime
        ReceiverAuthorizationKind.ChannelReplacement -> readChannelReplacementPacket(connectedJson.decodeFromString<ExecutionPermit>(permitJson).action, authorizationJson).runtime
    }
    fun validate() {
        require(executorEpoch > 0 && dispatchSequence > 0)
        require(authorizationKind == ReceiverAuthorizationKind.ChannelSource || channelRetiredSource == null)
        require(authorizationKind == ReceiverAuthorizationKind.TransferReturn || returnRequest == null)
        if (authorizationKind == ReceiverAuthorizationKind.QueueBoundary) { validateBoundaryExecution(this); return }
        if (authorizationKind == ReceiverAuthorizationKind.TransferSource) { validateTransferSourceExecution(this); return }
        if (authorizationKind == ReceiverAuthorizationKind.TransferDestination) { validateTransferDestinationExecution(this); return }
        if (authorizationKind == ReceiverAuthorizationKind.TransferReturn) { validateTransferReturnExecution(this); return }
        require(returnRequest == null)
        require(failureBodyJson == null && !authorityRetired)
        require(boundaryRequest == null && boundaryFacts == null && transferRequest == null && transferFacts == null && payloadDigest != null && payloadDigest.isNotBlank() && payloadDigest.length <= 256)
        require(permitJson.toByteArray(Charsets.UTF_8).size in 1..131072)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
        require(permit.executionId == executionId && permit.operationId == operationId && permit.expected.fence.incarnation == scope.incarnation && permit.expected.fence.controlEpoch == scope.controlEpoch)
        permit.expected.fence.validate(); permit.expected.context?.validate()
        permit.prepared?.let {
            it.validateIssued()
            require(permit.expected.context == null && it.matchesCommand(permit.action, authorizationKind, originalExpected, scope.endpoint))
        }
        val baseline = authorizationBaseline()
        baseline.validate()
        require(baseline.fence == permit.expected.fence && baseline.context == permit.expected.context && baseline.reachesExpectedCursor(permit.expected.snapshotSequence))
        originalExpected?.let { original ->
            original.fence.validate(); original.context?.validate()
            require(baseline.reachesExpectedCursor(original.snapshotSequence, permit.expected.snapshotSequence) &&
                original.fence.incarnation == permit.expected.fence.incarnation && original.fence.controlEpoch == permit.expected.fence.controlEpoch)
            if (permit.prepared != null) require(original.fence.localGeneration < permit.expected.fence.localGeneration &&
                (original.context == null || authorizationKind == ReceiverAuthorizationKind.OrdinaryReplacement && original.context is PlaybackContext.Ordinary ||
                    authorizationKind == ReceiverAuthorizationKind.ChannelReplacement && original.context.isChannelSource()))
            else require(original.fence == permit.expected.fence && original.context == permit.expected.context)
        }
        require(authorizationKind != ReceiverAuthorizationKind.OrdinaryReplacement || permit.prepared != null &&
            permit.prepared.matchesCommand(permit.action, authorizationKind, originalExpected, scope.endpoint))
        if (authorizationKind == ReceiverAuthorizationKind.ChannelSource) {
            require(permit.channelSourceQuiesce() && originalExpected != null && observedPacketJson == null)
            sourceClosureJson?.let {
                val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(it)
                require(closure.sourceExecutionId == executionId && closure.sourceSnapshot.fence == permit.expected.fence &&
                    closure.sourceSnapshot.context == permit.expected.context && closure.sourceSnapshot.state == RuntimeState.Paused &&
                    closure.sourceSnapshot.sequence > baseline.sequence && closure.sourceSnapshot.position != null)
                channelSourceFact?.let { fact -> validateChannelSourceSuspension(permit, originalExpected, closure, fact) }
            }
            require(channelSourceFact == null || sourceClosureJson != null)
            channelRetiredSource?.validate(this)
        } else require(channelSourceFact == null && channelRetiredSource == null)
        if (authorizationKind == ReceiverAuthorizationKind.ChannelReplacement) require(permit.prepared != null && sourceClosureJson == null)
        require(observedPacketJson == null || observedPacketJson.toByteArray(Charsets.UTF_8).size <= 131072)
        require(stage != ReceiverExecutionStage.Observed || observedPacketJson != null)
        require(sourceClosureJson == null || sourceClosureJson.toByteArray().size <= 131072)
        retirementBodyJson?.let { validateReceiverRetirementBody(this, it) }
        serverFacts?.let { validateReceiverFacts(this, it) }
    }
    fun sameImmutableRequest(other: ReceiverExecutionRecord) = copy(stage = other.stage, observedPacketJson = other.observedPacketJson,
        sourceClosureJson = other.sourceClosureJson, retirementBodyJson = other.retirementBodyJson, serverFacts = other.serverFacts,
        boundaryFacts = other.boundaryFacts, transferFacts = other.transferFacts, failureBodyJson = other.failureBodyJson,
        authorityRetired = other.authorityRetired, channelSourceFact = other.channelSourceFact, channelRetiredSource = other.channelRetiredSource) == other
    fun allocatedExpected(): ExpectedPlayback = when (authorizationKind) {
        ReceiverAuthorizationKind.QueueBoundary -> connectedJson.decodeFromString<QueueBoundaryPermit>(permitJson).expected
        ReceiverAuthorizationKind.TransferSource -> connectedJson.decodeFromString<TransferQuiescePermit>(permitJson).expected
        ReceiverAuthorizationKind.TransferDestination -> connectedJson.decodeFromString<TransferDestinationPermit>(permitJson).expected
        ReceiverAuthorizationKind.TransferReturn -> connectedJson.decodeFromString<TransferSourceReturnPermit>(permitJson).expected
        else -> connectedJson.decodeFromString<ExecutionPermit>(permitJson).expected
    }
    override fun toString() = "ReceiverExecutionRecord(operation=${operationId.value}, execution=${executionId.value}, stage=$stage)"
}

@Serializable
internal data class ReceiverJournalSnapshot(
    val version: Int = 1,
    val scope: ReceiverExecutionScope,
    val sequence: Long,
    val executorInstanceId: WireUuid? = null,
    val lastDispatchSequence: Long = 0,
    val records: List<ReceiverExecutionRecord>,
    /** Captured HTTP phase bodies occupy this same file; they allocate no native dispatch counter. */
    val replacementRequests: List<ReceiverReplacementAuthorizationRequest> = emptyList(),
    val queueBoundaries: List<ReceiverQueueBoundaryRequest> = emptyList(),
    val transfers: List<ReceiverTransferRequest> = emptyList(),
    val sourceAuthorizations: List<ReceiverSourceAuthorizationRequest> = emptyList(),
    val channelReplacements: List<ReceiverChannelReplacementRequest> = emptyList(),
    val transferPreparations: List<ReceiverTransferPreparation> = emptyList(),
    val transferReturns: List<ReceiverTransferReturnRequest> = emptyList(),
) {
    fun validate() {
        require(version == 1 && sequence >= 0 && lastDispatchSequence >= 0 && records.size <= 256)
        require((executorInstanceId == null) == (lastDispatchSequence == 0L))
        require(records.map { it.executionId }.distinct().size == records.size && records.map { it.operationId }.distinct().size == records.size)
        records.forEach { require(it.scope == scope && it.executorInstanceId == executorInstanceId && it.dispatchSequence <= lastDispatchSequence); it.validate() }
        require(transferReturns.size <= 256 && transferReturns.map { it.operationId }.distinct().size == transferReturns.size)
        transferReturns.forEach { require(it.scope == scope); it.validate() }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.TransferReturn }.forEach { record ->
            require(record.returnRequest == transferReturns.single { it.operationId == record.returnRequest?.operationId })
        }
        require(transferPreparations.size <= 256 && transferPreparations.map { it.operationId }.distinct().size == transferPreparations.size)
        transferPreparations.forEach { require(it.scope == scope); it.validate() }
        require(replacementRequests.size <= 256 && replacementRequests.map { it.operationId }.distinct().size == replacementRequests.size)
        replacementRequests.forEach { require(it.scope == scope); it.validate() }
        require(queueBoundaries.size <= 256 && queueBoundaries.map { it.operationId }.distinct().size == queueBoundaries.size)
        queueBoundaries.forEach { require(it.scope == scope); it.validate() }
        require(transfers.size <= 256 && transfers.map { it.endpointOperationId }.distinct().size == transfers.size)
        transfers.forEach { require(it.scope == scope); it.validate() }
        require(sourceAuthorizations.size <= 256 && sourceAuthorizations.map { it.operationId }.distinct().size == sourceAuthorizations.size)
        sourceAuthorizations.forEach { require(it.scope == scope); it.validate() }
        require(channelReplacements.size <= 256 && channelReplacements.map { it.operationId }.distinct().size == channelReplacements.size)
        channelReplacements.forEach { require(it.scope == scope); it.validate() }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.Standard && connectedJson.decodeFromString<ExecutionPermit>(it.permitJson).let { permit ->
            permit.action == Action.NextEpisode || permit.ordinarySourceQuiesce() && permit.action.channelStartContext() != null
        } }.forEach { record ->
            val source = sourceAuthorizations.single { it.operationId == record.operationId }
            require(source.body == record.authorizationJson && source.delivery().receipt.expected == record.originalExpected && source.delivery().payloadDigest == record.payloadDigest)
        }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.OrdinaryReplacement }.forEach { record ->
            val request = replacementRequests.single { it.operationId == record.operationId }
            require(request.body == record.authorizationJson && request.payloadDigest == record.payloadDigest && request.originalExpected == record.originalExpected)
            if (request.firstResult != null) require(request.firstResult.permitJson == record.permitJson)
        }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.ChannelSource }.forEach { record ->
            val source = sourceAuthorizations.single { it.operationId == record.operationId }
            require(source.body == record.authorizationJson && source.delivery().receipt.expected == record.originalExpected && source.delivery().payloadDigest == record.payloadDigest)
        }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.ChannelReplacement }.forEach { record ->
            val request = channelReplacements.single { it.operationId == record.operationId }
            require(request.body == record.authorizationJson && request.payloadDigest == record.payloadDigest && request.originalExpected == record.originalExpected &&
                request.firstResult?.permitJson == record.permitJson && request.sourceSettledReceipt != null)
        }
        records.filter { it.authorizationKind == ReceiverAuthorizationKind.QueueBoundary }.forEach { record ->
            require(record.boundaryRequest == queueBoundaries.single { it.operationId == record.operationId })
        }
        records.filter { it.authorizationKind in setOf(ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination) }.forEach { record ->
            val request = transfers.single { it.endpointOperationId == record.operationId }
            require(record.transferRequest == request.copy(sourceProofJson = record.transferRequest?.sourceProofJson))
        }
    }
}
internal data class ReceiverJournalSeal(val snapshot: ReceiverJournalSnapshot, val sha256: String)
internal interface ReceiverExecutionStore {
    /** Validated historical enrollment evidence only; unknown/ambiguous provenance remains absent. */
    suspend fun retainedEnrollments(endpoint: ReceiverEndpointIdentity): Map<WireUuid, WireUuid> = emptyMap()
    suspend fun read(scope: ReceiverExecutionScope): ReceiverJournalSnapshot
    suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal
    suspend fun completeChannelSourceCapture(completion: ReceiverChannelSourceCaptureCompletion): ReceiverJournalSeal =
        error("Warm source completion is not supported by this store")
    suspend fun captureReplacement(request: ReceiverReplacementAuthorizationRequest): ReceiverJournalSeal = error("Replacement capture is not supported by this store")
    suspend fun captureBoundary(request: ReceiverQueueBoundaryRequest): ReceiverJournalSeal = error("EOF capture is not supported by this store")
    suspend fun captureTransfer(request: ReceiverTransferRequest): ReceiverJournalSeal = error("Transfer capture is not supported by this store")
    suspend fun captureTransferReturn(request: ReceiverTransferReturnRequest): ReceiverJournalSeal = error("Transfer return capture is not supported by this store")
    suspend fun captureTransferPreparation(request: ReceiverTransferPreparation): ReceiverJournalSeal = error("Transfer preparation capture is not supported by this store")
    suspend fun captureSourceAuthorization(request: ReceiverSourceAuthorizationRequest): ReceiverJournalSeal = error("Source capture is not supported by this store")
    suspend fun captureChannelReplacement(request: ReceiverChannelReplacementRequest): ReceiverJournalSeal = error("Channel replacement capture is not supported by this store")
    /** Read/force final inventory after all old executor actors have drained. */
    suspend fun seal(scope: ReceiverExecutionScope): ReceiverJournalSeal
}
internal fun receiverSha256(bytes: ByteArray) = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

internal fun mergeReceiverRecord(old: ReceiverExecutionRecord?, next: ReceiverExecutionRecord): ReceiverExecutionRecord {
    next.validate()
    if (old == null) {
        require(next.stage == ReceiverExecutionStage.Authorized) { "A fresh execution must be journalled before dispatch" }
        return next
    }
    require(old.sameImmutableRequest(next)) { "Execution identity/request changed" }
    if (old == next) return old
    require(old.sourceClosureJson == null || old.sourceClosureJson == next.sourceClosureJson) { "Source closure changed" }
    require(old.observedPacketJson == null || old.observedPacketJson == next.observedPacketJson) { "Observed packet changed" }
    require(old.retirementBodyJson == null || old.retirementBodyJson == next.retirementBodyJson) { "Original retirement body changed" }
    require(old.failureBodyJson == null || old.failureBodyJson == next.failureBodyJson) { "Original failure body changed" }
    require(!old.authorityRetired || next.authorityRetired)
    old.channelSourceFact?.let { prior ->
        val incoming = requireNotNull(next.channelSourceFact)
        require(incoming.sequence >= prior.sequence && (incoming.sequence != prior.sequence || incoming == prior) &&
            incoming.operationId == prior.operationId && incoming.expected == prior.expected && incoming.action == prior.action)
    }
    require(old.channelRetiredSource == null || old.channelRetiredSource == next.channelRetiredSource)
    if (old.serverFacts != next.serverFacts) require(next.serverFacts != null && mergeReceiverFacts(next, old.serverFacts, next.serverFacts) == next.serverFacts)
    if (old.boundaryFacts != next.boundaryFacts) require(next.boundaryFacts != null && mergeBoundaryFacts(next, old.boundaryFacts, next.boundaryFacts) == next.boundaryFacts)
    if (old.transferFacts != next.transferFacts) {
        val original = next.transferRequest?.delivery()?.request ?: requireNotNull(next.returnRequest).delivery().request
        require(next.transferFacts != null && com.ferrex.android.core.companion.mergeTransferReceipt(original, old.transferFacts, next.transferFacts) == next.transferFacts)
    }
    if (old.stage == next.stage) {
        require(old.observedPacketJson == next.observedPacketJson && old.sourceClosureJson == next.sourceClosureJson) { "Factual metadata cannot create a native witness" }
        return next
    }
    val allowed = when (old.stage) {
        ReceiverExecutionStage.Authorized -> setOf(ReceiverExecutionStage.DispatchIntent, ReceiverExecutionStage.RetiredBeforeDispatch, ReceiverExecutionStage.Unknown)
        ReceiverExecutionStage.DispatchIntent -> setOf(ReceiverExecutionStage.Observed, ReceiverExecutionStage.Unknown)
        ReceiverExecutionStage.Unknown -> setOf(ReceiverExecutionStage.Observed, ReceiverExecutionStage.SettledFacts)
        ReceiverExecutionStage.Observed, ReceiverExecutionStage.RetiredBeforeDispatch -> setOf(ReceiverExecutionStage.SettledFacts)
        ReceiverExecutionStage.SettledFacts -> emptySet()
    }
    require(next.stage in allowed) { "Execution facts cannot regress or become a new effect" }
    return next
}
