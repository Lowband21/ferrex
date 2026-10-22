package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** Enrollment facts come from the exact-session own-receiver GET, with captured HTTP authority. */
internal data class ReceiverEnrollmentFacts(
    val endpoint: ReceiverEndpointIdentity,
    val receiver: ReceiverPresence,
    val controlEpoch: Long,
    val localSequence: Long,
    val snapshotSequence: Long?,
    val serverTime: String,
    /** Actual process-local input boundary settled by its original C1 event or a positively confirmed Stop. */
    val settledLocalIntentSequence: Long? = null,
) {
    companion object {
        fun captured(endpoint: ReceiverEndpointIdentity, value: ReceiverEnrollment, settledLocalIntentSequence: Long? = null): ReceiverEnrollmentFacts {
            require(value.version == 1)
            return ReceiverEnrollmentFacts(endpoint, value.receiver, value.controlEpoch, value.localSequence, value.snapshotSequence, value.serverTime, settledLocalIntentSequence)
        }
    }
}
internal sealed interface ReceiverAuthorityState {
    data object Detached : ReceiverAuthorityState
    data class Draining(val next: ReceiverEndpointIdentity?, val original: ReceiverExecutionScope) : ReceiverAuthorityState
    data class EnrollmentRequired(val endpoint: ReceiverEndpointIdentity, val retirement: ReceiverExecutorDrain?) : ReceiverAuthorityState
    data class Enrolled(val facts: ReceiverEnrollmentFacts) : ReceiverAuthorityState
    data class Recovering(val endpoint: ReceiverEndpointIdentity?, val original: ReceiverExecutionScope) : ReceiverAuthorityState
}

/** Foundation feeds actual AuthManager.serverAuthSessionId publications before reenrollment. */
internal class ReceiverAuthoritySupervisor(
    private val processScope: CoroutineScope,
    private val preserveOrReleaseLocal: (sameNativeOwner: Boolean) -> Unit,
    private val localPlaybackOwnedBy: (ReceiverEndpointIdentity) -> Boolean,
    private val fenceRemoteControls: () -> Unit,
    private val executorFactory: (ReceiverExecutionScope, ReceiverEnrollmentFacts) -> ReceiverNativeExecutor,
) {
    private val mutable = MutableStateFlow<ReceiverAuthorityState>(ReceiverAuthorityState.Detached)
    val state = mutable.asStateFlow()
    private var endpoint: ReceiverEndpointIdentity? = null
    private var executor: ReceiverNativeExecutor? = null
    private var executionScope: ReceiverExecutionScope? = null
    private var retiring: Job? = null
    private var generation = 0L
    private var localFencedScope: ReceiverExecutionScope? = null
    private var latestLocalIntentSequence = 0L
    private var pendingEnrollment: Pair<Long, ReceiverExecutionScope>? = null
    private var predecessorClosure: ReceiverExecutorDrain? = null
    private var endedPredecessor: ReceiverEndedSourceClosure? = null
    private var transferPredecessor: ReceiverTransferClosedSource? = null
    private var channelPredecessor: ReceiverClosedChannelSource? = null
    private var destinationPredecessor: ReceiverClosedTransferDestination? = null

    /** Main-looper call; fencing occurs synchronously, before any drain/IO/registration hop. */
    fun publish(next: ReceiverEndpointIdentity?) {
        if (next == endpoint) return
        val old = endpoint
        endpoint = next; generation++; pendingEnrollment = null
        fenceRemoteControls()
        val active = executor
        val scope = executionScope
        active?.fence() // Close old dispatch before any callback can release/change the native player.
        preserveOrReleaseLocal(next != null && localPlaybackOwnedBy(next) && (old == null || old.sameNativePlaybackOwner(next)))
        if (active == null || scope == null) {
            // No old executor is adopted from disk. This is not a positive old-executor witness.
            if (retiring?.isActive != true) mutable.value = next?.let { ReceiverAuthorityState.EnrollmentRequired(it, null) } ?: ReceiverAuthorityState.Detached
            return
        }
        active.fence()
        executor = null; executionScope = null
        mutable.value = ReceiverAuthorityState.Draining(next, scope)
        retiring = processScope.launch {
            try {
                val witness = active.drain()
                val current = endpoint
                mutable.value = current?.let { ReceiverAuthorityState.EnrollmentRequired(it, witness) } ?: ReceiverAuthorityState.Detached
            } catch (_: Exception) {
                mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope)
            }
        }
    }

    /** After the source task completed, close its original executor before authorizing any replacement load. */
    suspend fun closeOrdinarySource(executionId: WireUuid): ReceiverExecutorDrain? {
        val active = executor ?: return null
        val scope = executionScope ?: return null
        val record = active.factualRecord(executionId) ?: return null
        if (record.sourceClosureJson == null || record.stage != ReceiverExecutionStage.Unknown || executor !== active || executionScope != scope) return null
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        val completion = CompletableDeferred<Unit>()
        retiring = completion
        mutable.value = ReceiverAuthorityState.Draining(endpoint, scope)
        val closingGeneration = generation
        return try {
            val witness = active.drain()
            val unchanged = endpoint == scope.endpoint && generation == closingGeneration
            if (unchanged) predecessorClosure = witness
            mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, witness) } ?: ReceiverAuthorityState.Detached
            witness.takeIf { unchanged }
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope); null }
        finally { completion.complete(Unit); if (retiring === completion) retiring = null }
    }

    /** Actual EOF sample first, then the same synchronous fence/drain as every original native executor. */
    suspend fun closeEndedSource(expected: ExpectedPlayback): ReceiverEndedSourceClosure? {
        val active = executor ?: return null
        val scope = executionScope ?: return null
        val observedGeneration = generation
        val actual = active.captureEndedSource(expected) ?: return null
        if (executor !== active || executionScope != scope || generation != observedGeneration) return null
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        val completion = CompletableDeferred<Unit>()
        retiring = completion
        mutable.value = ReceiverAuthorityState.Draining(endpoint, scope)
        val closingGeneration = generation
        return try {
            val witness = active.drain()
            val unchanged = endpoint == scope.endpoint && generation == closingGeneration
            val ended = if (unchanged) active.closedEndedSource(actual, witness) else null
            if (ended != null) { predecessorClosure = witness; endedPredecessor = ended }
            mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, witness) } ?: ReceiverAuthorityState.Detached
            ended
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope); null }
        finally { completion.complete(Unit); if (retiring === completion) retiring = null }
    }
    suspend fun closeTransferSource(executionId: WireUuid): ReceiverTransferClosedSource? {
        val active = executor ?: return null
        val scope = executionScope ?: return null
        val record = active.factualRecord(executionId) ?: return null
        if (record.authorizationKind != ReceiverAuthorizationKind.TransferSource || record.stage != ReceiverExecutionStage.Observed ||
            record.sourceClosureJson == null || executor !== active || executionScope != scope) return null
        val source = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(record.sourceClosureJson)
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        val completion = CompletableDeferred<Unit>(); retiring = completion
        mutable.value = ReceiverAuthorityState.Draining(endpoint, scope)
        val closingGeneration = generation
        return try {
            val closed = active.drain()
            val unchanged = endpoint == scope.endpoint && generation == closingGeneration
            val sealed = closed.records.single { it.executionId == executionId }
            require(sealed.sameImmutableRequest(record) && sealed.stage == record.stage && sealed.observedPacketJson == record.observedPacketJson && sealed.sourceClosureJson == record.sourceClosureJson)
            val result = if (unchanged) ReceiverTransferClosedSource(closed, sealed, source) else null
            if (result != null) { predecessorClosure = closed; transferPredecessor = result }
            mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, closed) } ?: ReceiverAuthorityState.Detached
            result
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope); null }
        finally { completion.complete(Unit); if (retiring === completion) retiring = null }
    }
    suspend fun closeChannelSource(executionId: WireUuid): ReceiverClosedChannelSource? {
        val active = executor ?: return null
        val scope = executionScope ?: return null
        val record = active.factualRecord(executionId) ?: return null
        if (record.authorizationKind != ReceiverAuthorizationKind.ChannelSource || record.stage != ReceiverExecutionStage.Unknown || record.sourceClosureJson == null ||
            executor !== active || executionScope != scope) return null
        val source = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(record.sourceClosureJson)
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        val completion = CompletableDeferred<Unit>(); retiring = completion
        mutable.value = ReceiverAuthorityState.Draining(endpoint, scope)
        val closingGeneration = generation
        return try {
            val closed = active.drain()
            val sealed = closed.records.single { it.executionId == executionId }
            require(sealed.sameImmutableRequest(record) && sealed.stage == record.stage && sealed.sourceClosureJson == record.sourceClosureJson)
            val result = if (endpoint == scope.endpoint && generation == closingGeneration) ReceiverClosedChannelSource(closed, sealed, source) else null
            if (result != null) { predecessorClosure = closed; channelPredecessor = result }
            mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, closed) } ?: ReceiverAuthorityState.Detached
            result
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope); null }
        finally { completion.complete(Unit); if (retiring === completion) retiring = null }
    }

    /** Called synchronously by host.onLocalMutation before the human's setter. No invented server epoch. */
    fun localMutation(sequence: Long) {
        require(sequence > latestLocalIntentSequence)
        latestLocalIntentSequence = sequence
        generation++
        val active = executor
        val scope = executionScope ?: pendingEnrollment?.second ?: (state.value as? ReceiverAuthorityState.Draining)?.original ?: return
        pendingEnrollment = null
        localFencedScope = scope
        if (active == null) {
            mutable.value = if (retiring?.isActive == true) ReceiverAuthorityState.Draining(endpoint, scope)
                else endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, null) } ?: ReceiverAuthorityState.Detached
            return
        }
        active.fence()
        executor = null; executionScope = null
        mutable.value = ReceiverAuthorityState.Draining(endpoint, scope)
        retiring = processScope.launch {
            try {
                val witness = active.drain()
                mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, witness) } ?: ReceiverAuthorityState.Detached
            } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, scope) }
        }
    }

    suspend fun closeTransferDestination(operationId: WireUuid): ReceiverClosedTransferDestination? {
        val active = executor ?: return null
        val original = executionScope ?: return null
        val preparation = active.transferPreparation(operationId)?.takeIf { it.stage == TransferPreparationStage.Quiesced } ?: return null
        if (executor !== active || executionScope != original) return null
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        mutable.value = ReceiverAuthorityState.Draining(endpoint, original)
        return try {
            val closed = active.drain()
            ReceiverClosedTransferDestination(closed, preparation).also { result ->
                destinationPredecessor = result
                mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, closed) } ?: ReceiverAuthorityState.Detached
            }
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, original); null }
    }
    fun destinationPreparationPredecessor(scope: ReceiverExecutionScope): ReceiverClosedTransferDestination? = destinationPredecessor?.takeIf {
        it.closed.scope.endpoint == scope.endpoint && it.closed.scope.incarnation == scope.incarnation &&
            it.closed.scope.controlEpoch == scope.controlEpoch && it.closed.witnessId == scope.predecessorClosureWitness
    }

    /** Fence synchronously, stop local output, then positively drain the same executor. No timeout creates a witness. */
    suspend fun stopCurrent(stopOutput: () -> Unit): ReceiverExecutorDrain? {
        val active = executor
        val original = executionScope
        if (active == null || original == null) {
            val already = (state.value as? ReceiverAuthorityState.EnrollmentRequired)?.retirement
            stopOutput()
            return already
        }
        active.fence(); executor = null; executionScope = null; generation++; pendingEnrollment = null
        predecessorClosure = null; endedPredecessor = null; transferPredecessor = null; channelPredecessor = null; destinationPredecessor = null
        mutable.value = ReceiverAuthorityState.Draining(endpoint, original)
        stopOutput()
        return try {
            val witness = active.drain()
            mutable.value = endpoint?.let { ReceiverAuthorityState.EnrollmentRequired(it, witness) } ?: ReceiverAuthorityState.Detached
            witness
        } catch (_: Exception) { mutable.value = ReceiverAuthorityState.Recovering(endpoint, original); null }
    }

    /** A confirmed factual Stop can settle its actual input boundary without acknowledging an older C1 event. */
    fun confirmStoppedLocalIntent(witnessId: WireUuid, sequence: Long): Boolean {
        val ready = state.value as? ReceiverAuthorityState.EnrollmentRequired ?: return false
        if (executor != null || pendingEnrollment != null || ready.retirement?.witnessId != witnessId || sequence < latestLocalIntentSequence) return false
        latestLocalIntentSequence = sequence
        return true
    }

    /** Registration response alone is insufficient; install only the explicit own-enrollment facts. */
    suspend fun enroll(facts: ReceiverEnrollmentFacts): Boolean {
        if (pendingEnrollment != null) return false
        val ready = state.value as? ReceiverAuthorityState.EnrollmentRequired ?: return false
        // StateFlow can resume the enrollment actor immediately, before the
        // retiring coroutine returns from publishing its completed drain.
        // Join that final handoff; callers during an actual drain still fail above.
        retiring?.join()
        if (state.value !== ready || pendingEnrollment != null) return false
        if (endpoint != facts.endpoint || ready.endpoint != facts.endpoint || facts.receiver.state != PresenceState.Fresh ||
            facts.receiver.deviceSessionId != facts.endpoint.deviceSessionId || facts.receiver.clientDeviceId != facts.endpoint.clientDeviceId ||
            facts.controlEpoch < 0 || facts.localSequence < 0 || facts.snapshotSequence?.let { it <= 0 } == true) return false
        localFencedScope?.let { previous ->
            if (facts.receiver.incarnation == previous.incarnation && (facts.controlEpoch <= previous.controlEpoch ||
                facts.settledLocalIntentSequence != latestLocalIntentSequence)) return false
        }
        val captured = generation
        val predecessor = predecessorClosure?.takeIf { ready.retirement === it && it.scope.endpoint == facts.endpoint &&
            it.scope.incarnation == facts.receiver.incarnation && it.scope.controlEpoch == facts.controlEpoch }
        val scope = ReceiverExecutionScope(facts.endpoint, facts.receiver.incarnation, facts.controlEpoch, predecessor?.witnessId)
        val attempt = captured to scope
        pendingEnrollment = attempt
        val created = executorFactory(scope, facts)
        val initialized = try { created.initialize() } finally { if (pendingEnrollment == attempt) pendingEnrollment = null }
        if (captured != generation || endpoint != facts.endpoint) { created.fence(); return false }
        if (!initialized) {
            created.fence()
            mutable.value = ReceiverAuthorityState.Recovering(facts.endpoint, scope)
            return false
        }
        executor = created; executionScope = scope; localFencedScope = null; predecessorClosure = null; endedPredecessor = null; transferPredecessor = null; channelPredecessor = null; destinationPredecessor = null
        mutable.value = ReceiverAuthorityState.Enrolled(facts)
        return true
    }

    fun currentExecutor(): ReceiverNativeExecutor? = executor
    fun channelSourcePredecessor(scope: ReceiverExecutionScope): ReceiverClosedChannelSource? = channelPredecessor?.takeIf {
        scope.predecessorClosureWitness == it.closed.witnessId && scope.endpoint == it.closed.scope.endpoint &&
            scope.incarnation == it.closed.scope.incarnation && scope.controlEpoch == it.closed.scope.controlEpoch
    }
    /** Factory input is published before EnrollmentRequired, so the existing enrollment actor cannot race its capture. */
    fun endedSourcePredecessor(scope: ReceiverExecutionScope): ReceiverEndedSourceClosure? = endedPredecessor?.takeIf {
        scope.predecessorClosureWitness == it.closed.witnessId && scope.endpoint == it.closed.scope.endpoint &&
            scope.incarnation == it.closed.scope.incarnation && scope.controlEpoch == it.closed.scope.controlEpoch
    }
    fun transferSourcePredecessor(scope: ReceiverExecutionScope): ReceiverTransferClosedSource? = transferPredecessor?.takeIf {
        scope.predecessorClosureWitness == it.closed.witnessId && scope.endpoint == it.closed.scope.endpoint &&
            scope.incarnation == it.closed.scope.incarnation && scope.controlEpoch == it.closed.scope.controlEpoch
    }
    fun ordinarySourcePredecessor(scope: ReceiverExecutionScope): Pair<ReceiverExecutorDrain, WireUuid>? = predecessorClosure?.takeIf {
        scope.predecessorClosureWitness == it.witnessId && scope.endpoint == it.scope.endpoint &&
            scope.incarnation == it.scope.incarnation && scope.controlEpoch == it.scope.controlEpoch
    }?.let { closed ->
        closed.records.singleOrNull { it.authorizationKind == ReceiverAuthorizationKind.Standard && it.stage == ReceiverExecutionStage.Unknown && it.sourceClosureJson != null }
            ?.let { closed to it.executionId }
    }
}
