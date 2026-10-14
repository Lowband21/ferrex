package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.FreshQueueBoundaryDecision
import com.ferrex.android.core.companion.QueueBoundaryDecisionPurpose
import com.ferrex.android.core.companion.FreshQueueBoundaryAuthorization
import com.ferrex.android.core.companion.FreshTransferSourceAuthorization
import com.ferrex.android.core.companion.FreshTransferDestinationAuthorization
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import java.util.UUID

/** One main-loop executor per enrolled endpoint. Journal restoration is factual, never executable. */
internal class ReceiverNativeExecutor(
    private val scope: ReceiverExecutionScope,
    private val store: ReceiverExecutionStore,
    private val native: ReceiverNativePort,
    private val ownerScope: CoroutineScope,
    private val authorityCurrent: () -> Boolean,
    private val nowMillis: () -> Long,
    val executorInstanceId: WireUuid = WireUuid(UUID.randomUUID().toString()),
    private val newWitnessId: () -> WireUuid = { receiverUuidV7() },
) {
    private val serial = Mutex()
    private val jobs = linkedSetOf<Job>()
    private var open = true
    private var epoch = 1L
    private var acceptedDispatch = 0L
    private var initialized = false
    private var barrier: Long? = null
    private var drain: ReceiverExecutorDrain? = null
    private val acceptedOperations = mutableSetOf<WireUuid>()
    private val acceptedExecutions = mutableSetOf<WireUuid>()
    private val capturedReplacements = mutableMapOf<String, ReceiverReplacementAuthorizationRequest>()
    private var endedSource: Pair<ReceiverSnapshot, Long>? = null
    private val capturedBoundaries = mutableMapOf<WireUuid, ReceiverQueueBoundaryRequest>()
    private val capturedTransfers = mutableMapOf<WireUuid, ReceiverTransferRequest>()
    private val capturedSources = mutableMapOf<WireUuid, ReceiverSourceAuthorizationRequest>()

    /** Initialization refuses to adopt an existing executor's permits, even if its scope matches. */
    suspend fun initialize(): Boolean = serial.withLock {
        if (initialized) return@withLock open
        val journal = store.read(scope)
        if (journal.executorInstanceId != null || journal.replacementRequests.isNotEmpty() || journal.queueBoundaries.isNotEmpty() || journal.transfers.isNotEmpty() || journal.sourceAuthorizations.isNotEmpty()) { open = false; return@withLock false }
        initialized = true
        true
    }

    /** Fresh authorization POST input for the existing Companion/C1 transport. GET/recovery has no permit path. */
    fun enqueueFreshAuthorization(
        capturedScope: ReceiverExecutionScope,
        capturedSnapshot: ReceiverAuthorizationSnapshot,
        permitJson: String,
        authorizationJson: String,
        expiresAtMonotonicMillis: Long,
        originalExpected: ExpectedPlayback,
    ): Deferred<ReceiverExecutionRecord?> {
        if (!open || !initialized || capturedScope != scope || !authorityCurrent() ||
            permitJson.toByteArray().size !in 1..131072 || authorizationJson.toByteArray().size !in 1..131072) return rejected()
        val envelope = runCatching {
            val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
            val authorization = connectedJson.decodeFromString<AuthorizeCommand>(authorizationJson)
            authorization.snapshot.validate()
            require(authorization.snapshot == capturedSnapshot.snapshot && capturedSnapshot.localMutationSequence == native.localMutationSequence())
            require(authorization.snapshot.fence == permit.expected.fence &&
                authorization.snapshot.context == permit.expected.context && authorization.snapshot.sequence >= permit.expected.snapshotSequence)
            require(authorization.payloadDigest.isNotBlank() && expiresAtMonotonicMillis > nowMillis())
            require(permit.prepared == null || originalExpected.context == null) // Busy load requires its exact coupled form.
            ReceiverAuthorizedPermit(capturedScope, permit, permitJson, authorization.payloadDigest, authorizationJson, expiresAtMonotonicMillis,
                capturedSnapshot.localMutationSequence, originalExpected)
        }.getOrNull() ?: return rejected()
        return enqueue(envelope)
    }

    /** Force the exact second-phase body before Companion POST; no native dispatch or replay is admitted here. */
    suspend fun captureOrdinaryReplacementAuthorization(closed: ReceiverExecutorDrain, sourceExecutionId: WireUuid,
        captured: ReceiverAuthorizationSnapshot, body: String): ReceiverReplacementAuthorizationRequest? = serial.withLock {
        if (!open || !initialized || !authorityCurrent() || captured.localMutationSequence != native.localMutationSequence() ||
            scope.predecessorClosureWitness != closed.witnessId || scope.endpoint != closed.scope.endpoint ||
            scope.incarnation != closed.scope.incarnation || scope.controlEpoch != closed.scope.controlEpoch) return@withLock null
        try {
            val source = closed.records.single { it.executionId == sourceExecutionId }
            val originalExpected = source.originalExpected ?: return@withLock null
            val closureJson = source.sourceClosureJson ?: return@withLock null
            require(source.stage == ReceiverExecutionStage.Unknown && source.scope == closed.scope && closed.dispatchBarrier == closed.drainedThrough)
            val inventory = store.read(closed.scope)
            val retained = inventory.records.single { it.executionId == sourceExecutionId }
            require(inventory.executorInstanceId == closed.executorInstanceId && inventory.lastDispatchSequence == closed.dispatchBarrier &&
                retained.sameImmutableRequest(source) && retained.stage == source.stage && retained.sourceClosureJson == source.sourceClosureJson &&
                retained.observedPacketJson == source.observedPacketJson)
            val request = ReceiverReplacementAuthorizationRequest(scope, closed.scope, source.operationId, sourceExecutionId,
                source.permitJson, closureJson, requireNotNull(source.payloadDigest), originalExpected, body, captured.localMutationSequence).also { it.validate() }
            require(request.request().runtime == captured.snapshot && request.request().closedExecutor == RetiredExecutorQuiescence(
                closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val actual = native.snapshot() ?: return@withLock null
            require(actual.fence == captured.snapshot.fence && actual.context == null && actual.sequence >= captured.snapshot.sequence)
            withContext(NonCancellable) { store.captureReplacement(request) }
            if (!open || !authorityCurrent() || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
            capturedReplacements[receiverSha256(body.toByteArray())] = request
            request
        } catch (_: Exception) { null }
    }

    /** Force the received original first result before normal source settlement can suspend/refuse. Facts confer no execution authority. */
    suspend fun captureOrdinaryReplacementResult(original: ReceiverReplacementAuthorizationRequest, permitJson: String,
        receipt: CommandReceipt): ReceiverReplacementAuthorizationRequest? = serial.withLock {
        try {
            val key = receiverSha256(original.body.toByteArray())
            val retained = capturedReplacements[key] ?: return@withLock null
            require(retained.copy(firstResult = original.firstResult) == original && retained.scope == scope)
            val result = ReceiverReplacementFirstResult(permitJson, connectedJson.encodeToString(receipt))
            require(retained.firstResult == null || retained.firstResult == result)
            val next = retained.copy(firstResult = result).also { it.validate() }
            withContext(NonCancellable) { store.captureReplacement(next) }
            capturedReplacements[key] = next
            next
        } catch (_: Exception) { null }
    }

    /** Only the fresh replacement POST's permit, using its already forced original coupled body. */
    fun enqueueFreshReplacementAuthorization(capturedScope: ReceiverExecutionScope, captured: ReceiverAuthorizationSnapshot,
        permitJson: String, authorizationJson: String, expiresAtMonotonicMillis: Long, originalExpected: ExpectedPlayback): Deferred<ReceiverExecutionRecord?> {
        if (!open || !initialized || capturedScope != scope || !authorityCurrent() || permitJson.toByteArray().size !in 1..131072 ||
            authorizationJson.toByteArray().size !in 1..131072) return rejected()
        val request = capturedReplacements[receiverSha256(authorizationJson.toByteArray())] ?: return rejected()
        val envelope = runCatching {
            require(request.body == authorizationJson && request.request().runtime == captured.snapshot && request.originalExpected == originalExpected &&
                request.localMutationSequence == captured.localMutationSequence && captured.localMutationSequence == native.localMutationSequence() &&
                expiresAtMonotonicMillis > nowMillis())
            val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
            val source = connectedJson.decodeFromString<ExecutionPermit>(request.sourcePermitJson)
            if (source.action == Action.NextEpisode) require(request.firstResult?.permitJson == permitJson)
            require(permit.prepared is PreparedPlayback.Ordinary && permit.operationId == request.operationId && permit.action == source.action &&
                permit.executionId != request.sourceExecutionId && permit.expected == captured.snapshot.expected())
            ReceiverAuthorizedPermit(scope, permit, permitJson, request.payloadDigest, authorizationJson, expiresAtMonotonicMillis,
                captured.localMutationSequence, originalExpected, ReceiverAuthorizationKind.OrdinaryReplacement)
        }.getOrNull() ?: return rejected()
        return enqueue(envelope)
    }

    /** Main-loop read for the authorize request; no counter or operation is allocated by this read. */
    fun acceptsFreshScope(capturedScope: ReceiverExecutionScope): Boolean = open && initialized && capturedScope == scope && authorityCurrent()
    suspend fun captureEndedSource(expected: ExpectedPlayback): ReceiverSnapshot? {
        if (!acceptsFreshScope(scope)) return null
        val mutation = native.localMutationSequence()
        val actual = native.captureEndedSource(expected) ?: return null
        if (!acceptsFreshScope(scope) || mutation != native.localMutationSequence() || actual.state != RuntimeState.Ended ||
            actual.position == null || actual.fence != expected.fence || actual.context != expected.context || actual.sequence <= expected.snapshotSequence) return null
        return actual.also { endedSource = it to mutation }
    }
    fun closedEndedSource(actual: ReceiverSnapshot, closed: ReceiverExecutorDrain): ReceiverEndedSourceClosure? {
        val captured = endedSource ?: return null
        if (closed !== drain || closed.scope != scope || captured.first != actual || captured.second != native.localMutationSequence() || !authorityCurrent()) return null
        return ReceiverEndedSourceClosure(closed, actual, captured.second)
    }
    private fun originalEndedSource(source: ReceiverEndedSourceClosure): Boolean = source.closed === drain && source.closed.scope == scope &&
        endedSource == (source.snapshot to source.localMutationSequence) && source.localMutationSequence == native.localMutationSequence() &&
        native.endedSourceCurrent(source.snapshot) && authorityCurrent()

    /** Closed source's exact original request before EOF HTTP. Zero prior native commands needs no fabricated execution ID. */
    suspend fun captureQueueBoundary(source: ReceiverEndedSourceClosure, originalJson: String): ReceiverQueueBoundaryRequest? = serial.withLock {
        if (!originalEndedSource(source)) return@withLock null
        try {
            val request = ReceiverQueueBoundaryRequest(scope, scope, originalJson, source.localMutationSequence).also { it.validate() }
            val original = request.original()
            require(original.snapshot == source.snapshot && original.closedExecutor == RetiredExecutorQuiescence(
                source.closed.witnessId, source.closed.executorInstanceId, source.closed.dispatchBarrier, source.closed.drainedThrough))
            withContext(NonCancellable) { store.captureBoundary(request) }
            request.takeIf { originalEndedSource(source) }
        } catch (_: Exception) { null }
    }

    /** Only Companion's first committed decision. Force before consuming/returning any process capability. */
    suspend fun consumeQueueBoundaryDecision(source: ReceiverEndedSourceClosure, fresh: FreshQueueBoundaryDecision,
        deadlineMonotonicMillis: Long): ReceiverQueueBoundaryDecision? = serial.withLock {
        if (!originalEndedSource(source) || nowMillis() >= deadlineMonotonicMillis || !fresh.current()) return@withLock null
        try {
            require(fresh.authority.serverOrigin.trimEnd('/') == scope.endpoint.serverOrigin.trimEnd('/') &&
                fresh.authority.accountId == scope.endpoint.accountId.value && fresh.authority.serverAuthSessionId == scope.endpoint.serverAuthSessionId.value &&
                fresh.authority.controllerDeviceSessionId == scope.endpoint.deviceSessionId.value && fresh.authority.controllerClientDeviceId == scope.endpoint.clientDeviceId.value &&
                fresh.receiver.incarnation == scope.incarnation.value && fresh.receiver.deviceSessionId == scope.endpoint.deviceSessionId.value)
            val old = store.read(scope).queueBoundaries.single { it.operationId == fresh.original.operationId }
            require(old.originalJson == fresh.originalJson && old.original() == fresh.original && old.original().snapshot == source.snapshot)
            val next = old.copy(decisionReceiptJson = connectedJson.encodeToString(fresh.receipt)).also { it.validate() }
            require((fresh.purpose == QueueBoundaryDecisionPurpose.NormalOwner) == (fresh.receipt.choice == QueueBoundaryChoice.AdvanceNormally))
            withContext(NonCancellable) { store.captureBoundary(next) }
            val current = { originalEndedSource(source) && nowMillis() < deadlineMonotonicMillis }
            val taken = when (fresh.purpose) {
                QueueBoundaryDecisionPurpose.NormalOwner -> fresh.takeForNormalOwner(current)
                QueueBoundaryDecisionPurpose.AllocateRuntime -> fresh.takeForRuntime(current)
            } ?: return@withLock null
            ReceiverQueueBoundaryDecision(source, next, taken, deadlineMonotonicMillis, current)
        } catch (_: Exception) { null }
    }

    /** Same journal before first prepare POST. A first decision and actual private allocation are both required. */
    suspend fun captureQueueBoundaryPreparation(decision: ReceiverQueueBoundaryDecision, captured: ReceiverAuthorizationSnapshot,
        body: String): ReceiverQueueBoundaryRequest? = serial.withLock {
        if (!acceptsFreshScope(scope) || nowMillis() >= decision.deadlineMonotonicMillis || !decision.fresh.current() ||
            scope.predecessorClosureWitness != decision.source.closed.witnessId || decision.source.closed.scope.endpoint != scope.endpoint ||
            decision.source.localMutationSequence != native.localMutationSequence() || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
        try {
            val original = store.read(decision.request.scope).queueBoundaries.single { it.operationId == decision.request.operationId }
            require(original == decision.request && decision.allocatedGeneration == captured.snapshot.fence.localGeneration)
            val request = original.copy(scope = scope, preparationJson = body).also { it.validate() }
            val preparation = connectedJson.decodeFromString<PrepareQueueBoundary>(body)
            require(preparation.runtime == captured.snapshot)
            val actual = native.snapshot() ?: return@withLock null
            require(actual.fence == captured.snapshot.fence && actual.context == null && actual.sequence >= captured.snapshot.sequence)
            withContext(NonCancellable) { store.captureBoundary(request) }
            if (!acceptsFreshScope(scope) || nowMillis() >= decision.deadlineMonotonicMillis || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
            capturedBoundaries[request.operationId] = request
            request
        } catch (_: Exception) { null }
    }

    /** Save the received first response before content lookup; no native admission or consumed Fresh capability. */
    suspend fun captureBoundaryFirstPrepared(fresh: FreshQueueBoundaryAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): ReceiverQueueBoundaryRequest? = serial.withLock {
        if (!acceptsFreshScope(scope) || nowMillis() >= deadlineMonotonicMillis || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
        try {
            require(fresh.authority.serverOrigin.trimEnd('/') == scope.endpoint.serverOrigin.trimEnd('/') && fresh.authority.accountId == scope.endpoint.accountId.value &&
                fresh.authority.serverAuthSessionId == scope.endpoint.serverAuthSessionId.value && fresh.authority.controllerDeviceSessionId == scope.endpoint.deviceSessionId.value &&
                fresh.authority.controllerClientDeviceId == scope.endpoint.clientDeviceId.value && fresh.receiver.deviceSessionId == scope.endpoint.deviceSessionId.value &&
                fresh.receiver.incarnation == scope.incarnation.value)
            val original = capturedBoundaries[fresh.permit.operationId] ?: return@withLock null
            require(original.originalJson == fresh.originalJson && original.original() == fresh.original && original.preparationJson == fresh.requestJson &&
                connectedJson.decodeFromString<QueueBoundaryPermit>(fresh.permitJson) == fresh.permit &&
                connectedJson.decodeFromString<PrepareQueueBoundary>(fresh.requestJson).runtime == captured.snapshot && fresh.permit.expected == captured.snapshot.expected())
            val first = ReceiverBoundaryFirstPrepared(fresh.permitJson, connectedJson.encodeToString(fresh.receipt))
            require(original.firstPrepared == null || original.firstPrepared == first)
            val next = original.copy(firstPrepared = first).also { it.validate() }
            withContext(NonCancellable) { store.captureBoundary(next) }
            capturedBoundaries[next.operationId] = next
            next
        } catch (_: Exception) { null }
    }

    /** The distinct first QueueBoundaryPermit, exact forced preparation and same executor inventory. */
    fun enqueueFreshBoundaryAuthorization(fresh: FreshQueueBoundaryAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> {
        if (!acceptsFreshScope(scope) || nowMillis() >= deadlineMonotonicMillis) return rejected()
        val request = capturedBoundaries[fresh.permit.operationId] ?: return rejected()
        val envelope = runCatching {
            require(fresh.authority.serverOrigin.trimEnd('/') == scope.endpoint.serverOrigin.trimEnd('/') &&
                fresh.authority.accountId == scope.endpoint.accountId.value && fresh.authority.serverAuthSessionId == scope.endpoint.serverAuthSessionId.value &&
                fresh.authority.controllerDeviceSessionId == scope.endpoint.deviceSessionId.value && fresh.authority.controllerClientDeviceId == scope.endpoint.clientDeviceId.value &&
                fresh.receiver.deviceSessionId == scope.endpoint.deviceSessionId.value && fresh.receiver.incarnation == scope.incarnation.value)
            require(request.originalJson == fresh.originalJson && request.original() == fresh.original && request.preparationJson == fresh.requestJson &&
                request.localMutationSequence == captured.localMutationSequence && captured.localMutationSequence == native.localMutationSequence())
            val preparation = connectedJson.decodeFromString<PrepareQueueBoundary>(fresh.requestJson)
            require(preparation.runtime == captured.snapshot && fresh.permit.expected == captured.snapshot.expected() &&
                connectedJson.decodeFromString<QueueBoundaryPermit>(fresh.permitJson) == fresh.permit && fresh.originalExpected == request.original().expected)
            request.firstPrepared?.let { require(it.permitJson == fresh.permitJson && it.receiptJson == connectedJson.encodeToString(fresh.receipt)) }
            fresh.receipt.validateFor(fresh.original)
            require(fresh.receipt.state == QueueBoundaryState.LoadAuthorized && fresh.receipt.eofAccepted && fresh.receipt.observed == null &&
                fresh.receipt.targetFailedBeforeEffect == null && fresh.receipt.executionId == fresh.permit.executionId)
            val candidate = ReceiverAuthorizedBoundary(scope, fresh.permit, fresh.permitJson, request, deadlineMonotonicMillis, fresh.receipt)
            boundaryRecord(candidate, acceptedDispatch + 1, epoch).validate()
            candidate
        }.getOrNull() ?: return rejected()
        if (fresh.permit.operationId in acceptedOperations || fresh.permit.executionId in acceptedExecutions || !compatibleBoundary(envelope)) return rejected()
        if (fresh.takeForExecutor { acceptsFreshScope(scope) && nowMillis() < deadlineMonotonicMillis && compatibleBoundary(envelope) } == null) return rejected()
        acceptedOperations += fresh.permit.operationId; acceptedExecutions += fresh.permit.executionId
        require(acceptedDispatch < Long.MAX_VALUE)
        val sequence = ++acceptedDispatch
        val capturedEpoch = epoch
        val result = CompletableDeferred<ReceiverExecutionRecord?>()
        val job = ownerScope.launch(start = CoroutineStart.LAZY) {
            try { result.complete(serial.withLock { executeBoundary(envelope, sequence, capturedEpoch) }) }
            catch (failure: Throwable) { result.completeExceptionally(failure) }
        }
        jobs += job; job.invokeOnCompletion { jobs.remove(job) }; job.start()
        return result
    }
    private fun boundaryRecord(envelope: ReceiverAuthorizedBoundary, sequence: Long, capturedEpoch: Long) = ReceiverExecutionRecord(
        scope, envelope.permit.operationId, envelope.permit.executionId, envelope.permitJson, null, requireNotNull(envelope.request.preparationJson),
        executorInstanceId, capturedEpoch, sequence, ReceiverExecutionStage.Authorized, originalExpected = envelope.request.original().expected,
        authorizationKind = ReceiverAuthorizationKind.QueueBoundary, boundaryRequest = envelope.request,
        boundaryFacts = ReceiverBoundaryExecutionFacts(envelope.receipt))
    private fun boundaryLive(envelope: ReceiverAuthorizedBoundary, capturedEpoch: Long) = open && epoch == capturedEpoch && authorityCurrent() &&
        envelope.request.localMutationSequence == native.localMutationSequence() && nowMillis() < envelope.expiresAtMonotonicMillis
    private fun compatibleBoundary(envelope: ReceiverAuthorizedBoundary): Boolean {
        val actual = native.snapshot() ?: return false
        val expected = envelope.permit.expected
        return envelope.scope == scope && expected.fence.incarnation == scope.incarnation && expected.fence.controlEpoch == scope.controlEpoch &&
            actual.fence == expected.fence && actual.context == null && actual.state == RuntimeState.Idle && actual.sequence >= expected.snapshotSequence &&
            envelope.permit.prepared.issuedContext().contextKind() in actual.capabilities.contexts && ActionKind.PlaySelected in actual.capabilities.actions &&
            envelope.request.localMutationSequence == native.localMutationSequence()
    }
    private suspend fun executeBoundary(envelope: ReceiverAuthorizedBoundary, sequence: Long, capturedEpoch: Long): ReceiverExecutionRecord? {
        var record = boundaryRecord(envelope, sequence, capturedEpoch)
        if (store.read(scope).records.any { it.executionId == record.executionId || it.operationId == record.operationId }) return null
        store.write(record)
        if (!boundaryLive(envelope, capturedEpoch) || !compatibleBoundary(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.RetiredBeforeDispatch).also { store.write(it) }
        }
        record = record.copy(stage = ReceiverExecutionStage.DispatchIntent)
        store.write(record)
        if (!boundaryLive(envelope, capturedEpoch) || !compatibleBoundary(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.Unknown).also { store.write(it) }
        }
        try {
            val task = native.dispatchBoundary(envelope) { boundaryLive(envelope, capturedEpoch) }
            val packet = withContext(NonCancellable) { task.join() }
            if (packet != null) {
                packet.snapshot.validate()
                require(packet.execution_id == envelope.permit.executionId && boundaryStartedMatches(envelope.permit, record.authorizationBaseline(), packet))
            }
            record = record.copy(stage = if (packet == null) ReceiverExecutionStage.Unknown else ReceiverExecutionStage.Observed,
                observedPacketJson = packet?.let { connectedJson.encodeToString(it) })
            withContext(NonCancellable) { store.write(record) }
            return record
        } catch (failure: Throwable) {
            withContext(NonCancellable) { store.write(record.copy(stage = ReceiverExecutionStage.Unknown)) }
            throw failure
        }
    }

    suspend fun mergeFactualBoundaryReceipt(executionId: WireUuid, receipt: QueueBoundaryReceipt): ReceiverExecutionRecord? = serial.withLock {
        try {
            val record = store.read(scope).records.single { it.executionId == executionId }
            val next = record.copy(boundaryFacts = mergeBoundaryFacts(record, record.boundaryFacts, ReceiverBoundaryExecutionFacts(receipt)))
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    fun authorizationSnapshot(capturedScope: ReceiverExecutionScope): ReceiverAuthorizationSnapshot? =
        if (acceptsFreshScope(capturedScope)) native.snapshot()?.let {
            ReceiverAuthorizationSnapshot(it, native.localMutationSequence())
        } else null
    suspend fun captureOrdinaryNextAuthorization(delivery: CommandDelivery, captured: ReceiverAuthorizationSnapshot,
        body: String): ReceiverSourceAuthorizationRequest? = serial.withLock {
        if (!acceptsFreshScope(scope) || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
        try {
            val source = ReceiverSourceAuthorizationRequest(scope, connectedJson.encodeToString(delivery), body, captured.localMutationSequence).also { it.validate() }
            require(source.request().snapshot == captured.snapshot)
            val actual = native.snapshot() ?: return@withLock null
            require(actual.fence == captured.snapshot.fence && actual.context == captured.snapshot.context && actual.sequence >= captured.snapshot.sequence)
            withContext(NonCancellable) { store.captureSourceAuthorization(source) }
            if (!acceptsFreshScope(scope) || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
            capturedSources[source.operationId] = source
            source
        } catch (_: Exception) { null }
    }

    /** Actual source or allocated destination HTTP body, forced before the existing client can POST it. */
    suspend fun captureTransferAuthorization(role: TransferEndpointRole, deliveryJson: String, body: String,
        captured: ReceiverAuthorizationSnapshot): ReceiverTransferRequest? = serial.withLock {
        if (!acceptsFreshScope(scope) || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
        try {
            val request = ReceiverTransferRequest(scope, role, deliveryJson, body, captured.localMutationSequence).also { it.validate() }
            require(request.baseline() == captured.snapshot)
            val current = native.snapshot() ?: return@withLock null
            require(current.fence == captured.snapshot.fence && current.context == captured.snapshot.context && current.sequence >= captured.snapshot.sequence)
            withContext(NonCancellable) { store.captureTransfer(request) }
            if (!acceptsFreshScope(scope) || captured.localMutationSequence != native.localMutationSequence()) return@withLock null
            capturedTransfers[request.endpointOperationId] = request
            request
        } catch (_: Exception) { null }
    }
    fun enqueueFreshTransferSource(fresh: FreshTransferSourceAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> {
        if (!acceptsFreshScope(scope) || nowMillis() >= deadlineMonotonicMillis) return rejected()
        val request = capturedTransfers[fresh.delivery.endpointOperationId] ?: return rejected()
        val envelope = runCatching {
            require(request.role == TransferEndpointRole.Source && request.delivery() == fresh.delivery && request.authorizationJson == fresh.requestJson &&
                request.baseline() == captured.snapshot && request.localMutationSequence == captured.localMutationSequence &&
                captured.localMutationSequence == native.localMutationSequence() && fresh.permit.operationId == fresh.delivery.request.operationId &&
                fresh.permit.executionId == fresh.receipt.sourceExecutionId && fresh.receipt.state == TransferState.SourcePauseAuthorized && !fresh.receipt.ownershipCommitted &&
                fresh.receipt.sourceFailedBeforeEffect == null && connectedJson.decodeFromString<TransferQuiescePermit>(fresh.permitJson) == fresh.permit)
            require(fresh.authority.serverOrigin.trimEnd('/') == scope.endpoint.serverOrigin.trimEnd('/') && fresh.authority.accountId == scope.endpoint.accountId.value &&
                fresh.authority.serverAuthSessionId == scope.endpoint.serverAuthSessionId.value && fresh.authority.controllerDeviceSessionId == scope.endpoint.deviceSessionId.value &&
                fresh.authority.controllerClientDeviceId == scope.endpoint.clientDeviceId.value && fresh.receiver.incarnation == scope.incarnation.value &&
                fresh.receiver.deviceSessionId == scope.endpoint.deviceSessionId.value)
            ReceiverAuthorizedTransferSource(scope, fresh.permit, fresh.permitJson, request, deadlineMonotonicMillis, fresh.receipt).also {
                transferSourceRecord(it, acceptedDispatch + 1, epoch).validate()
            }
        }.getOrNull() ?: return rejected()
        if (fresh.permit.operationId in acceptedOperations || fresh.permit.executionId in acceptedExecutions || !compatibleTransferSource(envelope)) return rejected()
        if (fresh.takeForExecutor { transferSourceLive(envelope, epoch) && compatibleTransferSource(envelope) } == null) return rejected()
        acceptedOperations += fresh.permit.operationId; acceptedExecutions += fresh.permit.executionId
        require(acceptedDispatch < Long.MAX_VALUE)
        val sequence = ++acceptedDispatch; val capturedEpoch = epoch
        val result = CompletableDeferred<ReceiverExecutionRecord?>()
        val job = ownerScope.launch(start = CoroutineStart.LAZY) {
            try { result.complete(serial.withLock { executeTransferSource(envelope, sequence, capturedEpoch) }) }
            catch (failure: Throwable) { result.completeExceptionally(failure) }
        }
        jobs += job; job.invokeOnCompletion { jobs.remove(job) }; job.start()
        return result
    }
    private fun transferSourceRecord(envelope: ReceiverAuthorizedTransferSource, sequence: Long, capturedEpoch: Long) = ReceiverExecutionRecord(
        scope, envelope.permit.operationId, envelope.permit.executionId, envelope.permitJson, envelope.request.delivery().payloadDigest,
        envelope.request.authorizationJson, executorInstanceId, capturedEpoch, sequence, ReceiverExecutionStage.Authorized,
        originalExpected = envelope.request.delivery().request.source.expected, authorizationKind = ReceiverAuthorizationKind.TransferSource,
        transferRequest = envelope.request, transferFacts = envelope.receipt)
    private fun transferSourceLive(envelope: ReceiverAuthorizedTransferSource, capturedEpoch: Long) = acceptsFreshScope(scope) && epoch == capturedEpoch &&
        envelope.request.localMutationSequence == native.localMutationSequence() && nowMillis() < envelope.expiresAtMonotonicMillis
    private fun compatibleTransferSource(envelope: ReceiverAuthorizedTransferSource): Boolean = native.snapshot()?.let { actual ->
        val expected = envelope.permit.expected
        actual.fence == expected.fence && transferContextCompatible(expected.context, actual.context) && actual.sequence >= expected.snapshotSequence &&
            actual.state in setOf(RuntimeState.Playing, RuntimeState.Paused) && ActionKind.Transfer in actual.capabilities.actions
    } == true
    private suspend fun executeTransferSource(envelope: ReceiverAuthorizedTransferSource, sequence: Long, capturedEpoch: Long): ReceiverExecutionRecord? {
        var record = transferSourceRecord(envelope, sequence, capturedEpoch)
        if (store.read(scope).records.any { it.executionId == record.executionId || it.operationId == record.operationId }) return null
        store.write(record)
        if (!transferSourceLive(envelope, capturedEpoch) || !compatibleTransferSource(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.RetiredBeforeDispatch).also { store.write(it) }
        }
        record = record.copy(stage = ReceiverExecutionStage.DispatchIntent); store.write(record)
        if (!transferSourceLive(envelope, capturedEpoch) || !compatibleTransferSource(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.Unknown).also { store.write(it) }
        }
        try {
            val task = native.dispatchTransferSource(envelope) { transferSourceLive(envelope, capturedEpoch) }
            val packet = withContext(NonCancellable) { task.join() }
            val closure = task.transferSourceClosure()
            require((packet == null) == (closure == null))
            record = record.copy(stage = if (packet == null) ReceiverExecutionStage.Unknown else ReceiverExecutionStage.Observed,
                observedPacketJson = packet?.let { connectedJson.encodeToString(it) }, sourceClosureJson = closure?.let { connectedJson.encodeToString(it) })
            withContext(NonCancellable) { store.write(record) }
            return record
        } catch (failure: Throwable) {
            withContext(NonCancellable) { store.write(record.copy(stage = ReceiverExecutionStage.Unknown)) }
            throw failure
        }
    }
    /** Original source closure only. Its witness never certifies a destination task. Force before source-quiesced HTTP. */
    suspend fun captureTransferSourceProof(closed: ReceiverExecutorDrain, executionId: WireUuid, body: String): ReceiverTransferRequest? = serial.withLock {
        if (closed !== drain || closed.scope != scope) return@withLock null
        try {
            val record = closed.records.single { it.executionId == executionId }
            require(record.authorizationKind == ReceiverAuthorizationKind.TransferSource && record.stage == ReceiverExecutionStage.Observed)
            val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(requireNotNull(record.sourceClosureJson))
            val proof = connectedJson.decodeFromString<QuiescedTransferSource>(body)
            require(proof.executionId == executionId && proof.snapshot == closure.snapshot && proof.heartbeat == closure.heartbeat &&
                proof.closedExecutor == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val request = requireNotNull(record.transferRequest).copy(sourceProofJson = body).also { it.validate() }
            withContext(NonCancellable) { store.captureTransfer(request) }
            request
        } catch (_: Exception) { null }
    }
    fun enqueueFreshTransferDestination(fresh: FreshTransferDestinationAuthorization, captured: ReceiverAuthorizationSnapshot,
        deadlineMonotonicMillis: Long): Deferred<ReceiverExecutionRecord?> {
        if (!acceptsFreshScope(scope) || nowMillis() >= deadlineMonotonicMillis) return rejected()
        val request = capturedTransfers[fresh.delivery.endpointOperationId] ?: return rejected()
        val envelope = runCatching {
            require(request.role == TransferEndpointRole.Destination && request.delivery() == fresh.delivery && request.authorizationJson == fresh.requestJson &&
                request.baseline() == captured.snapshot && request.localMutationSequence == captured.localMutationSequence &&
                captured.localMutationSequence == native.localMutationSequence() && fresh.permit.expected == captured.snapshot.expected() &&
                fresh.permit.executionId == fresh.receipt.destinationExecutionId && fresh.receipt.state == TransferState.DestinationStartAuthorized &&
                fresh.receipt.ownershipCommitted && fresh.receipt.targetFailedBeforeEffect == null && fresh.receipt.observed == null &&
                connectedJson.decodeFromString<TransferDestinationPermit>(fresh.permitJson) == fresh.permit)
            require(fresh.authority.serverOrigin.trimEnd('/') == scope.endpoint.serverOrigin.trimEnd('/') && fresh.authority.accountId == scope.endpoint.accountId.value &&
                fresh.authority.serverAuthSessionId == scope.endpoint.serverAuthSessionId.value && fresh.authority.controllerDeviceSessionId == scope.endpoint.deviceSessionId.value &&
                fresh.authority.controllerClientDeviceId == scope.endpoint.clientDeviceId.value && fresh.receiver.incarnation == scope.incarnation.value &&
                fresh.receiver.deviceSessionId == scope.endpoint.deviceSessionId.value)
            ReceiverAuthorizedTransferDestination(scope, fresh.permit, fresh.permitJson, request, deadlineMonotonicMillis, fresh.receipt).also {
                transferDestinationRecord(it, acceptedDispatch + 1, epoch).validate()
            }
        }.getOrNull() ?: return rejected()
        val endpointOperation = fresh.permit.destinationOperationId
        if (endpointOperation in acceptedOperations || fresh.permit.executionId in acceptedExecutions || !compatibleTransferDestination(envelope)) return rejected()
        if (fresh.takeForExecutor { transferDestinationLive(envelope, epoch) && compatibleTransferDestination(envelope) } == null) return rejected()
        acceptedOperations += endpointOperation; acceptedExecutions += fresh.permit.executionId
        require(acceptedDispatch < Long.MAX_VALUE)
        val sequence = ++acceptedDispatch; val capturedEpoch = epoch
        val result = CompletableDeferred<ReceiverExecutionRecord?>()
        val job = ownerScope.launch(start = CoroutineStart.LAZY) {
            try { result.complete(serial.withLock { executeTransferDestination(envelope, sequence, capturedEpoch) }) }
            catch (failure: Throwable) { result.completeExceptionally(failure) }
        }
        jobs += job; job.invokeOnCompletion { jobs.remove(job) }; job.start()
        return result
    }
    private fun transferDestinationRecord(envelope: ReceiverAuthorizedTransferDestination, sequence: Long, capturedEpoch: Long) = ReceiverExecutionRecord(
        scope, envelope.permit.destinationOperationId, envelope.permit.executionId, envelope.permitJson, envelope.request.delivery().payloadDigest,
        envelope.request.authorizationJson, executorInstanceId, capturedEpoch, sequence, ReceiverExecutionStage.Authorized,
        originalExpected = envelope.request.delivery().request.destination.expected, authorizationKind = ReceiverAuthorizationKind.TransferDestination,
        transferRequest = envelope.request, transferFacts = envelope.receipt)
    private fun transferDestinationLive(envelope: ReceiverAuthorizedTransferDestination, capturedEpoch: Long) = acceptsFreshScope(scope) && epoch == capturedEpoch &&
        envelope.request.localMutationSequence == native.localMutationSequence() && nowMillis() < envelope.expiresAtMonotonicMillis
    private fun compatibleTransferDestination(envelope: ReceiverAuthorizedTransferDestination): Boolean = native.snapshot()?.let { actual ->
        actual.fence == envelope.permit.expected.fence && actual.context == null && actual.state == RuntimeState.Idle &&
            actual.sequence >= envelope.permit.expected.snapshotSequence && ActionKind.Transfer in actual.capabilities.actions &&
            envelope.permit.prepared.issuedContext().contextKind() in actual.capabilities.contexts
    } == true
    private suspend fun executeTransferDestination(envelope: ReceiverAuthorizedTransferDestination, sequence: Long, capturedEpoch: Long): ReceiverExecutionRecord? {
        var record = transferDestinationRecord(envelope, sequence, capturedEpoch)
        if (store.read(scope).records.any { it.executionId == record.executionId || it.operationId == record.operationId }) return null
        store.write(record)
        if (!transferDestinationLive(envelope, capturedEpoch) || !compatibleTransferDestination(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.RetiredBeforeDispatch).also { store.write(it) }
        }
        record = record.copy(stage = ReceiverExecutionStage.DispatchIntent); store.write(record)
        if (!transferDestinationLive(envelope, capturedEpoch) || !compatibleTransferDestination(envelope)) {
            return record.copy(stage = ReceiverExecutionStage.Unknown).also { store.write(it) }
        }
        try {
            val task = native.dispatchTransferDestination(envelope) { transferDestinationLive(envelope, capturedEpoch) }
            val packet = withContext(NonCancellable) { task.join() }
            if (packet != null) {
                packet.snapshot.validate()
                require(packet.execution_id == envelope.permit.executionId && transferStartedMatches(envelope.permit, record.authorizationBaseline(), packet))
            }
            record = record.copy(stage = if (packet == null) ReceiverExecutionStage.Unknown else ReceiverExecutionStage.Observed,
                observedPacketJson = packet?.let { connectedJson.encodeToString(it) })
            withContext(NonCancellable) { store.write(record) }
            return record
        } catch (failure: Throwable) {
            withContext(NonCancellable) { store.write(record.copy(stage = ReceiverExecutionStage.Unknown)) }
            throw failure
        }
    }
    suspend fun mergeFactualTransferReceipt(executionId: WireUuid, receipt: TransferReceipt): ReceiverExecutionRecord? = serial.withLock {
        try {
            val record = store.read(scope).records.single { it.executionId == executionId }
            require(record.authorizationKind in setOf(ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination))
            val merged = com.ferrex.android.core.companion.mergeTransferReceipt(requireNotNull(record.transferRequest).delivery().request, record.transferFacts, receipt)
            val next = record.copy(transferFacts = merged)
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    suspend fun confirmTransferSourceOwnership(executionId: WireUuid, receipt: TransferReceipt): ReceiverExecutionRecord? = serial.withLock {
        try {
            val closed = drain ?: return@withLock null
            val sealed = closed.records.single { it.executionId == executionId }
            val journal = store.read(scope)
            val record = journal.records.single { it.executionId == executionId }
            require(record.authorizationKind == ReceiverAuthorizationKind.TransferSource && record.stage == ReceiverExecutionStage.Observed &&
                record.sameImmutableRequest(sealed) && record.observedPacketJson == sealed.observedPacketJson && record.sourceClosureJson == sealed.sourceClosureJson && receipt.ownershipCommitted)
            val request = journal.transfers.single { it.endpointOperationId == record.operationId }
            val proof = connectedJson.decodeFromString<QuiescedTransferSource>(requireNotNull(request.sourceProofJson))
            val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(requireNotNull(record.sourceClosureJson))
            require(proof.executionId == executionId && proof.snapshot == closure.snapshot && proof.heartbeat == closure.heartbeat &&
                proof.closedExecutor == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val facts = com.ferrex.android.core.companion.mergeTransferReceipt(request.delivery().request, record.transferFacts, receipt)
            val next = record.copy(transferFacts = facts)
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    /** Exact per-protocol failure bytes. Only real before-dispatch retirement can report BeforeEffect. */
    suspend fun captureProtocolFailure(executionId: WireUuid, body: String): ReceiverExecutionRecord? = serial.withLock {
        try {
            val record = store.read(scope).records.single { it.executionId == executionId }
            require(record.authorizationKind in setOf(ReceiverAuthorizationKind.QueueBoundary, ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination))
            validateProtocolFailure(record, body)
            require(record.failureBodyJson == null || record.failureBodyJson == body)
            val next = record.copy(failureBodyJson = body)
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    /** The original closed endpoint executor alone attests its own stage; never adopt a sibling/source witness. */
    suspend fun captureProtocolRetirement(closed: ReceiverExecutorDrain, executionId: WireUuid, body: String,
        knownSourceClosure: RetiredExecutorQuiescence? = null): ReceiverProtocolRetirement? = serial.withLock {
        if (closed !== drain || closed.scope != scope) return@withLock null
        try {
            val original = closed.records.single { it.executionId == executionId }
            val record = store.read(scope).records.single { it.executionId == executionId }
            require(record.sameImmutableRequest(original) && record.stage == original.stage && record.observedPacketJson == original.observedPacketJson &&
                record.sourceClosureJson == original.sourceClosureJson)
            val proof = validateProtocolRetirement(record, body)
            require(proof == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            if (record.authorizationKind == ReceiverAuthorizationKind.TransferDestination && knownSourceClosure != null)
                require(proof.witnessId != knownSourceClosure.witnessId && proof.executorInstanceId != knownSourceClosure.executorInstanceId)
            require(record.retirementBodyJson == null || record.retirementBodyJson == body)
            val next = record.copy(retirementBodyJson = body)
            withContext(NonCancellable) { store.write(next) }
            ReceiverProtocolRetirement(next, body)
        } catch (_: Exception) { null }
    }
    suspend fun mergeRetiredBoundaryFacts(executionId: WireUuid, facts: RetiredQueueBoundaryFacts): ReceiverExecutionRecord? = serial.withLock {
        try {
            val record = store.read(scope).records.single { it.executionId == executionId }
            require(record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary && facts.originalAuthSessionId == scope.endpoint.serverAuthSessionId)
            facts.validateFor(requireNotNull(record.boundaryRequest).original())
            facts.retirementRequestId?.let { id ->
                val body = connectedJson.decodeFromString<RetireQueueBoundary>(requireNotNull(record.retirementBodyJson))
                require(body.requestId == id && body.quiescence.witnessId == facts.witnessId)
            }
            val next = record.copy(authorityRetired = true, boundaryFacts = mergeBoundaryFacts(record, record.boundaryFacts,
                ReceiverBoundaryExecutionFacts(facts.lastReceipt)))
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    suspend fun mergeRetiredTransferFacts(executionId: WireUuid, facts: RetiredTransferFacts): ReceiverExecutionRecord? = serial.withLock {
        try {
            val record = store.read(scope).records.single { it.executionId == executionId }
            val original = requireNotNull(record.transferRequest)
            require(record.authorizationKind in setOf(ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination) &&
                facts.originalAuthSessionId == scope.endpoint.serverAuthSessionId && facts.endpoint == original.role)
            facts.validateFor(original.delivery().request)
            record.retirementBodyJson?.let {
                val body = connectedJson.decodeFromString<RetireTransferEndpoint>(it)
                require((if (original.role == TransferEndpointRole.Source) facts.sourceRetirementWitnessId else facts.destinationRetirementWitnessId) == body.quiescence.witnessId)
            }
            val receipt = com.ferrex.android.core.companion.mergeTransferReceipt(original.delivery().request, record.transferFacts, facts.receipt)
            val next = record.copy(authorityRetired = true, transferFacts = receipt)
            withContext(NonCancellable) { store.write(next) }
            next
        } catch (_: Exception) { null }
    }
    private suspend fun sealedNativeInventory(closed: ReceiverExecutorDrain): ReceiverJournalSnapshot {
        require(closed === drain && closed.scope == scope)
        val journal = store.read(scope)
        require(journal.lastDispatchSequence == closed.dispatchBarrier && journal.records.size == closed.records.size && journal.records.all { record ->
            val original = closed.records.single { it.executionId == record.executionId }
            record.sameImmutableRequest(original) && record.stage == original.stage && record.observedPacketJson == original.observedPacketJson && record.sourceClosureJson == original.sourceClosureJson
        })
        return journal
    }
    /** Original received Prepared with no accepted target task; this executor's own actual drain, never its predecessor's proof. */
    suspend fun captureReplacementMetadataRetirement(closed: ReceiverExecutorDrain, operationId: WireUuid,
        body: String): ReceiverRetirementSubmission? = serial.withLock {
        try {
            val journal = sealedNativeInventory(closed)
            require(journal.records.none { it.operationId == operationId })
            val original = journal.replacementRequests.single { it.operationId == operationId }
            val permit = connectedJson.decodeFromString<ExecutionPermit>(requireNotNull(original.firstResult).permitJson)
            require(original.retirement == null || original.retirement.body == body)
            val retirement = original.retirement ?: ReceiverReplacementMetadataRetirement(body)
            val next = original.copy(retirement = retirement).also { it.validate() }
            require(retirement.request().quiescence == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            withContext(NonCancellable) { store.captureReplacement(next) }
            ReceiverRetirementSubmission(scope.endpoint, permit, original.originalExpected, body, nativeBeforeEffect = true)
        } catch (_: Exception) { null }
    }
    suspend fun mergeRetiredReplacementMetadataFacts(operationId: WireUuid, facts: RetiredReceiverFacts): ReceiverReplacementAuthorizationRequest? = serial.withLock {
        try {
            val journal = store.read(scope)
            require(journal.records.none { it.operationId == operationId })
            val original = journal.replacementRequests.single { it.operationId == operationId }
            val retirement = requireNotNull(original.retirement)
            val merged = mergeReplacementMetadataFacts(original, retirement.facts, facts)
            val next = original.copy(retirement = retirement.copy(facts = merged)).also { it.validate() }
            withContext(NonCancellable) { store.captureReplacement(next) }
            next
        } catch (_: Exception) { null }
    }
    /** Unaccepted target metadata, including a known factual execution after a lost reply. No permit is reconstructed. */
    suspend fun captureBoundaryMetadataRetirement(closed: ReceiverExecutorDrain, operationId: WireUuid, receipt: QueueBoundaryReceipt,
        body: String): ReceiverQueueBoundaryRequest? = serial.withLock {
        try {
            val journal = sealedNativeInventory(closed)
            require(journal.records.none { it.operationId == operationId })
            val original = journal.queueBoundaries.single { it.operationId == operationId }
            require(journal.records.none { it.executionId == receipt.executionId })
            val receiptJson = connectedJson.encodeToString(receipt)
            val proof = validateBoundaryMetadataRetirement(original, body, receiptJson)
            require(proof == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val next = original.copy(retirementJson = body, retirementReceiptJson = receiptJson)
            withContext(NonCancellable) { store.captureBoundary(next) }
            next
        } catch (_: Exception) { null }
    }
    suspend fun mergeRetiredBoundaryMetadataFacts(operationId: WireUuid, facts: RetiredQueueBoundaryFacts): ReceiverQueueBoundaryRequest? = serial.withLock {
        try {
            val journal = store.read(scope)
            require(journal.records.none { it.operationId == operationId })
            val original = journal.queueBoundaries.single { it.operationId == operationId }
            val merged = mergeBoundaryMetadataRetiredFacts(original, original.retiredFacts, facts)
            val next = original.copy(retiredFacts = merged).also { it.validate() }
            withContext(NonCancellable) { store.captureBoundary(next) }
            next
        } catch (_: Exception) { null }
    }
    /** Only this original endpoint's unaccepted native inventory; unresolved source reservation is not released by destination closure. */
    suspend fun captureTransferMetadataRetirement(closed: ReceiverExecutorDrain, endpointOperationId: WireUuid, receipt: TransferReceipt,
        body: String, knownSourceClosure: RetiredExecutorQuiescence? = null): ReceiverTransferRequest? = serial.withLock {
        try {
            val journal = sealedNativeInventory(closed)
            require(journal.records.none { it.operationId == endpointOperationId })
            val original = journal.transfers.single { it.endpointOperationId == endpointOperationId }
            val executionId = if (original.role == TransferEndpointRole.Destination) receipt.destinationExecutionId else receipt.sourceExecutionId
            require(journal.records.none { it.executionId == executionId })
            val receiptJson = connectedJson.encodeToString(receipt)
            val proof = validateTransferMetadataRetirement(original, body, receiptJson)
            require(proof == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            if (original.role == TransferEndpointRole.Destination && knownSourceClosure != null)
                require(proof.witnessId != knownSourceClosure.witnessId && proof.executorInstanceId != knownSourceClosure.executorInstanceId)
            val next = original.copy(retirementJson = body, retirementReceiptJson = receiptJson)
            withContext(NonCancellable) { store.captureTransfer(next) }
            next
        } catch (_: Exception) { null }
    }

    suspend fun mergeRetiredTransferMetadataFacts(endpointOperationId: WireUuid, facts: RetiredTransferFacts): ReceiverTransferRequest? = serial.withLock {
        try {
            val journal = store.read(scope)
            require(journal.records.none { it.operationId == endpointOperationId })
            val original = journal.transfers.single { it.endpointOperationId == endpointOperationId }
            val merged = mergeTransferMetadataRetiredFacts(original, original.retiredFacts, facts)
            val next = original.copy(retiredFacts = merged).also { it.validate() }
            withContext(NonCancellable) { store.captureTransfer(next) }
            next
        } catch (_: Exception) { null }
    }

    fun enqueue(envelope: ReceiverAuthorizedPermit): Deferred<ReceiverExecutionRecord?> {
        if (!open || !initialized || envelope.scope != scope || !authorityCurrent() ||
            envelope.authorizationKind !in setOf(ReceiverAuthorizationKind.Standard, ReceiverAuthorizationKind.OrdinaryReplacement)) return rejected()
        val permit = envelope.permit
        if (permit.action == Action.NextEpisode && permit.prepared == null) {
            val source = capturedSources[permit.operationId] ?: return rejected()
            if (source.body != envelope.authorizationJson || source.delivery().receipt.expected != envelope.originalExpected ||
                source.localMutationSequence != envelope.localMutationSequence || !permit.ordinarySourceQuiesce()) return rejected()
        }
        if (permit.prepared != null && envelope.originalExpected == null || envelope.authorizationKind == ReceiverAuthorizationKind.OrdinaryReplacement &&
            capturedReplacements[receiverSha256(envelope.authorizationJson.toByteArray())]?.body != envelope.authorizationJson) return rejected()
        if (permit.operationId in acceptedOperations || permit.executionId in acceptedExecutions ||
            connectedJson.decodeFromString<ExecutionPermit>(envelope.originalJson) != permit || !compatible(permit, envelope.originalExpected, envelope.authorizationKind) ||
            nowMillis() >= envelope.expiresAtMonotonicMillis || envelope.localMutationSequence != native.localMutationSequence()) return rejected()
        acceptedOperations += permit.operationId; acceptedExecutions += permit.executionId
        require(acceptedDispatch < Long.MAX_VALUE)
        val sequence = ++acceptedDispatch // Actual accepted task, before any dispatcher hop; fence captures this exact counter.
        val capturedEpoch = epoch
        val result = CompletableDeferred<ReceiverExecutionRecord?>()
        val job = ownerScope.launch(start = CoroutineStart.LAZY) {
            try {
                val record = serial.withLock { execute(envelope, sequence, capturedEpoch) }
                result.complete(record)
            } catch (failure: Throwable) {
                result.completeExceptionally(failure)
            }
        }
        jobs += job
        job.invokeOnCompletion { jobs.remove(job) }
        job.start()
        return result
    }

    private fun rejected(): Deferred<ReceiverExecutionRecord?> =
        CompletableDeferred<ReceiverExecutionRecord?>().also { it.complete(null) }

    private suspend fun execute(envelope: ReceiverAuthorizedPermit, sequence: Long, capturedEpoch: Long): ReceiverExecutionRecord? {
        val permit = envelope.permit
        require(connectedJson.decodeFromString<ExecutionPermit>(envelope.originalJson) == permit)
        require(permit.expected.fence.incarnation == scope.incarnation)
        var record = ReceiverExecutionRecord(scope, permit.operationId, permit.executionId, envelope.originalJson,
            envelope.payloadDigest, envelope.authorizationJson, executorInstanceId, capturedEpoch, sequence, ReceiverExecutionStage.Authorized,
            originalExpected = envelope.originalExpected, authorizationKind = envelope.authorizationKind)
        val journal = store.read(scope)
        if (journal.records.any { it.executionId == record.executionId || it.operationId == record.operationId }) return null
        store.write(record)
        if (!live(capturedEpoch, envelope)) {
            record = record.copy(stage = ReceiverExecutionStage.RetiredBeforeDispatch)
            store.write(record); return record
        }
        record = record.copy(stage = ReceiverExecutionStage.DispatchIntent)
        store.write(record) // Durable uncertainty barrier precedes touching any native setter.
        if (!live(capturedEpoch, envelope)) {
            // DispatchIntent is already durable; conservatively retain unknown rather than rewrite it as no effect.
            record = record.copy(stage = ReceiverExecutionStage.Unknown)
            store.write(record); return record
        }
        try {
            val task = native.dispatchAuthorized(envelope) {
                open && epoch == capturedEpoch && authorityCurrent() && native.localMutationSequence() == envelope.localMutationSequence &&
                    nowMillis() < envelope.expiresAtMonotonicMillis
            }
            // Retiring authority/cancelling a consumer cannot cancel the native join or create a drain witness.
            val observed = withContext(NonCancellable) { task.join() }
            record = if (observed != null) {
                val baseline = record.authorizationBaseline()
                val selectedContext = permit.prepared?.issuedContext()
                require(observed.execution_id == permit.executionId && observed.snapshot.fence == baseline.fence &&
                    observed.snapshot.context == (selectedContext ?: baseline.context) && observed.snapshot.sequence > baseline.sequence)
                observed.snapshot.validate()
                // Preserve the actual sample watermark through gaps, including non-seek effects.
                baseline.position?.let { previous ->
                    val position = requireNotNull(observed.snapshot.position)
                    require(position.eventSequence >= previous.eventSequence &&
                        (position.eventSequence != previous.eventSequence || position == previous))
                }
                require(effectMatches(permit, baseline, observed, envelope.originalExpected))
                record.copy(stage = ReceiverExecutionStage.Observed, observedPacketJson = connectedJson.encodeToString(observed))
            } else {
                val closure = task.sourceClosure()
                if (closure != null) {
                    require(closure.source_execution_id == permit.executionId && closure.source_snapshot.fence == permit.expected.fence &&
                        closure.source_snapshot.context == permit.expected.context && closure.source_snapshot.sequence > permit.expected.snapshotSequence &&
                        closure.source_snapshot.state in setOf(RuntimeState.Paused, RuntimeState.Ended))
                    closure.source_snapshot.validate()
                    val context = closure.source_snapshot.context as? PlaybackContext.Ordinary ?: error("Ordinary source required")
                    require(closure.stopped.binding == context.binding && closure.stopped.terminal == com.ferrex.android.core.playback.ordinary.OrdinaryTerminal.Stop &&
                        closure.source_snapshot.position?.let { it.positionMs == closure.stopped.positionMs && it.durationMs == closure.stopped.durationMs } == true)
                }
                record.copy(stage = ReceiverExecutionStage.Unknown, sourceClosureJson = closure?.let { connectedJson.encodeToString(it) })
            }
            withContext(NonCancellable) { store.write(record) }
            return record
        } catch (failure: Throwable) {
            withContext(NonCancellable) { store.write(record.copy(stage = ReceiverExecutionStage.Unknown)) }
            throw failure
        }
    }
    private fun live(capturedEpoch: Long, envelope: ReceiverAuthorizedPermit) = open && epoch == capturedEpoch &&
        authorityCurrent() && envelope.localMutationSequence == native.localMutationSequence() &&
        nowMillis() < envelope.expiresAtMonotonicMillis && compatible(envelope.permit, envelope.originalExpected, envelope.authorizationKind)

    private fun compatible(permit: ExecutionPermit, original: ExpectedPlayback?, kind: ReceiverAuthorizationKind): Boolean {
        val current = native.snapshot() ?: return false
        if (permit.prepared?.let { prepared -> runCatching {
                prepared.validateIssued()
                permit.expected.context == null && prepared.matchesCommand(permit.action, kind, original, scope.endpoint)
            }.getOrDefault(false) } == false) return false
        if (permit.action == Action.NextEpisode && permit.prepared == null && !permit.ordinarySourceQuiesce()) return false
        val capability = if (permit.action == Action.NextEpisode && permit.prepared != null) ActionKind.PlaySelected else permit.action.actionKind()
        return permit.expected.fence.incarnation == scope.incarnation && permit.expected.fence.controlEpoch == scope.controlEpoch && current.fence == permit.expected.fence &&
            current.context == permit.expected.context && current.sequence >= permit.expected.snapshotSequence &&
            capability in current.capabilities.actions &&
            ((permit.action as? Action.PlaySelected)?.target?.contextKind()?.let { it in current.capabilities.contexts } ?: true)
    }

    private fun effectMatches(permit: ExecutionPermit, baseline: ReceiverSnapshot, packet: ReceiverObservedPacket, original: ExpectedPlayback?): Boolean = when (val action = permit.action) {
        Action.Play -> packet.effect == ObservedEffect.PlaybackState(true) && packet.snapshot.state == RuntimeState.Playing
        Action.Pause -> packet.effect == ObservedEffect.PlaybackState(false) && packet.snapshot.state == RuntimeState.Paused
        is Action.Seek -> {
            val effect = packet.effect as? ObservedEffect.Seek
            effect != null && baseline.position != null && effect.position == packet.snapshot.position &&
                effect.position.eventSequence > baseline.position.eventSequence && action.positionMs >= 0 &&
                kotlin.math.abs(effect.position.positionMs - action.positionMs) <= 2000 &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused)
        }
        is Action.SetVolume -> (packet.effect as? ObservedEffect.Volume)?.volume?.let { it.level == action.level && it == packet.snapshot.volume } == true
        is Action.SetMuted -> (packet.effect as? ObservedEffect.Volume)?.volume?.let { it.muted == action.muted && it == packet.snapshot.volume } == true
        is Action.SelectAudio -> packet.effect == ObservedEffect.Audio(action.trackId) && packet.snapshot.selectedAudio == action.trackId
        is Action.SelectSubtitle -> packet.effect == ObservedEffect.Subtitle(action.trackId) && packet.snapshot.selectedSubtitle == action.trackId
        is Action.PlaySelected -> {
            val prepared = permit.prepared
            val expected = prepared?.issuedContext()
            val started = packet.effect as? ObservedEffect.Started
            prepared?.matchesSelected(action) == true &&
                baseline.context == null && baseline.state == RuntimeState.Idle && expected != null &&
                started?.context == expected && packet.snapshot.context == expected &&
                started.firstPosition == packet.snapshot.position && packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused)
        }
        Action.NextEpisode -> {
            val prepared = permit.prepared as? PreparedPlayback.Ordinary
            val started = packet.effect as? ObservedEffect.Started
            prepared?.validForNextEpisode(original?.context, scope.endpoint.clientDeviceId.value) == true && baseline.context == null && baseline.state == RuntimeState.Idle &&
                started?.context == prepared.issuedContext() && packet.snapshot.context == prepared.issuedContext() && started.firstPosition == packet.snapshot.position &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused)
        }
        else -> false // Busy/channel replacement, queue-boundary load and transfer bind their exact successor bodies.
    }

    suspend fun factualRecord(executionId: WireUuid): ReceiverExecutionRecord? = store.read(scope).records.find { it.executionId == executionId }

    /** Exact forced request only after THIS original process executor's positive native drain. */
    suspend fun captureReceiverRetirement(closed: ReceiverExecutorDrain, executionId: WireUuid, capturedBody: String): ReceiverRetirementSubmission? = serial.withLock {
        if (closed !== drain || closed.scope != scope) return@withLock null
        try {
            val original = closed.records.single { it.executionId == executionId }
            val record = store.read(scope).records.single { it.executionId == executionId }
            require(record.sameImmutableRequest(original) && record.stage == original.stage && record.sourceClosureJson == original.sourceClosureJson &&
                record.observedPacketJson == original.observedPacketJson)
            val request = validateReceiverRetirementBody(record, capturedBody)
            require(request.quiescence == RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            require(record.retirementBodyJson == null || record.retirementBodyJson == capturedBody)
            withContext(NonCancellable) { store.write(record.copy(retirementBodyJson = capturedBody)) }
            ReceiverRetirementSubmission(scope.endpoint, connectedJson.decodeFromString(record.permitJson), requireNotNull(record.originalExpected),
                capturedBody, record.stage == ReceiverExecutionStage.RetiredBeforeDispatch)
        } catch (_: Exception) { null }
    }

    /** Only already validated Companion HTTP facts; no native packet, stage, permit, counter or dispatch is created. */
    suspend fun mergeFactualReceipt(executionId: WireUuid, receipt: CommandReceipt,
        targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null): ReceiverExecutionRecord? = serial.withLock {
        persistFactualReceipt(executionId, ReceiverServerExecutionFacts(receipt, targetFailedBeforeEffect))
    }
    suspend fun mergeRetiredReceiverFacts(executionId: WireUuid, facts: RetiredReceiverFacts): ReceiverExecutionRecord? = serial.withLock {
        try {
            facts.validate()
            val record = store.read(scope).records.single { it.executionId == executionId }
            val request = validateReceiverRetirementBody(record, requireNotNull(record.retirementBodyJson))
            require(facts.requestId == request.requestId && facts.witnessId == request.quiescence.witnessId && facts.operationId == record.operationId)
            persistFactualReceipt(executionId, ReceiverServerExecutionFacts(facts.receipt, facts.targetFailedBeforeEffect, true))
        } catch (_: Exception) { null }
    }
    suspend fun mergeRetiredRecoveryFacts(executionId: WireUuid, facts: RetiredCommandFacts): ReceiverExecutionRecord? = serial.withLock {
        try {
            facts.validate()
            require(facts.endpoint == RecoveredEndpoint.Receiver && facts.originalAuthSessionId == scope.endpoint.serverAuthSessionId)
            persistFactualReceipt(executionId, ReceiverServerExecutionFacts(facts.lastReceipt, facts.targetFailedBeforeEffect, true))
        } catch (_: Exception) { null }
    }
    private suspend fun persistFactualReceipt(executionId: WireUuid, incoming: ReceiverServerExecutionFacts): ReceiverExecutionRecord? = try {
        val record = store.read(scope).records.single { it.executionId == executionId }
        val merged = record.copy(serverFacts = mergeReceiverFacts(record, record.serverFacts, incoming))
        withContext(NonCancellable) { store.write(merged) }
        merged
    } catch (_: Exception) { null }

    /** Synchronous native dispatch closure. Does not claim native tasks have completed. */
    fun fence(): Long {
        if (barrier == null) { open = false; epoch++; barrier = acceptedDispatch }
        return barrier!!
    }

    suspend fun drain(): ReceiverExecutorDrain {
        drain?.let { return it }
        val captured = fence()
        withContext(NonCancellable) {
            jobs.toList().joinAll()
            native.joinDispatchBarrier()
        }
        val seal = store.seal(scope)
        require(seal.snapshot.lastDispatchSequence == captured && (captured == 0L || seal.snapshot.executorInstanceId == executorInstanceId)) {
            "Journal cannot attest the accepted dispatch inventory"
        }
        require(seal.snapshot.records.none { it.stage == ReceiverExecutionStage.Authorized || it.stage == ReceiverExecutionStage.DispatchIntent })
        return ReceiverExecutorDrain(scope, executorInstanceId, newWitnessId(), captured, captured, seal.snapshot.sequence,
            seal.sha256, seal.snapshot.records).also { drain = it }
    }
}
