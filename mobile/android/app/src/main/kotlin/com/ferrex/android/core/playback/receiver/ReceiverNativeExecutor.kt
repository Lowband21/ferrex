package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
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

    /** Initialization refuses to adopt an existing executor's permits, even if its scope matches. */
    suspend fun initialize(): Boolean = serial.withLock {
        if (initialized) return@withLock open
        val journal = store.read(scope)
        if (journal.executorInstanceId != null || journal.replacementRequests.isNotEmpty()) { open = false; return@withLock false }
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
                source.permitJson, closureJson, source.payloadDigest, originalExpected, body, captured.localMutationSequence).also { it.validate() }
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
            require(permit.prepared is PreparedPlayback.Ordinary && permit.operationId == request.operationId && permit.action == source.action &&
                permit.executionId != request.sourceExecutionId && permit.expected == captured.snapshot.expected())
            ReceiverAuthorizedPermit(scope, permit, permitJson, request.payloadDigest, authorizationJson, expiresAtMonotonicMillis,
                captured.localMutationSequence, originalExpected, ReceiverAuthorizationKind.OrdinaryReplacement)
        }.getOrNull() ?: return rejected()
        return enqueue(envelope)
    }

    /** Main-loop read for the authorize request; no counter or operation is allocated by this read. */
    fun acceptsFreshScope(capturedScope: ReceiverExecutionScope): Boolean = open && initialized && capturedScope == scope && authorityCurrent()
    fun authorizationSnapshot(capturedScope: ReceiverExecutionScope): ReceiverAuthorizationSnapshot? =
        if (acceptsFreshScope(capturedScope)) native.snapshot()?.let {
            ReceiverAuthorizationSnapshot(it, native.localMutationSequence())
        } else null

    fun enqueue(envelope: ReceiverAuthorizedPermit): Deferred<ReceiverExecutionRecord?> {
        if (!open || !initialized || envelope.scope != scope || !authorityCurrent()) return rejected()
        val permit = envelope.permit
        if (permit.prepared != null && envelope.originalExpected == null || envelope.authorizationKind == ReceiverAuthorizationKind.OrdinaryReplacement &&
            capturedReplacements[receiverSha256(envelope.authorizationJson.toByteArray())]?.body != envelope.authorizationJson) return rejected()
        if (permit.operationId in acceptedOperations || permit.executionId in acceptedExecutions ||
            connectedJson.decodeFromString<ExecutionPermit>(envelope.originalJson) != permit || !compatible(permit) ||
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
                require(effectMatches(permit, baseline, observed))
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
        nowMillis() < envelope.expiresAtMonotonicMillis && compatible(envelope.permit)

    private fun compatible(permit: ExecutionPermit): Boolean {
        val current = native.snapshot() ?: return false
        if (permit.prepared?.let { prepared -> runCatching {
                prepared.validateIssued()
                permit.expected.context == null && prepared.matchesSelected(permit.action as? Action.PlaySelected ?: return@runCatching false)
            }.getOrDefault(false) } == false) return false
        return permit.expected.fence.incarnation == scope.incarnation && permit.expected.fence.controlEpoch == scope.controlEpoch && current.fence == permit.expected.fence &&
            current.context == permit.expected.context && current.sequence >= permit.expected.snapshotSequence &&
            permit.action.actionKind() in current.capabilities.actions &&
            ((permit.action as? Action.PlaySelected)?.target?.contextKind()?.let { it in current.capabilities.contexts } ?: true)
    }

    private fun effectMatches(permit: ExecutionPermit, baseline: ReceiverSnapshot, packet: ReceiverObservedPacket): Boolean = when (val action = permit.action) {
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
