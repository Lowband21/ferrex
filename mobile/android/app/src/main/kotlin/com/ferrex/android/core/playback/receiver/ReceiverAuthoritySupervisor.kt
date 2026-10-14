package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.CoroutineScope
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
) {
    companion object {
        fun captured(endpoint: ReceiverEndpointIdentity, value: ReceiverEnrollment): ReceiverEnrollmentFacts {
            require(value.version == 1)
            return ReceiverEnrollmentFacts(endpoint, value.receiver, value.controlEpoch, value.localSequence, value.snapshotSequence, value.serverTime)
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

    /** Main-looper call; fencing occurs synchronously, before any drain/IO/registration hop. */
    fun publish(next: ReceiverEndpointIdentity?) {
        if (next == endpoint) return
        val old = endpoint
        endpoint = next; generation++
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

    /** Registration response alone is insufficient; install only the explicit own-enrollment facts. */
    suspend fun enroll(facts: ReceiverEnrollmentFacts): Boolean {
        val ready = state.value as? ReceiverAuthorityState.EnrollmentRequired ?: return false
        if (endpoint != facts.endpoint || ready.endpoint != facts.endpoint || facts.receiver.state != PresenceState.Fresh ||
            facts.receiver.deviceSessionId != facts.endpoint.deviceSessionId || facts.receiver.clientDeviceId != facts.endpoint.clientDeviceId ||
            facts.controlEpoch < 0 || facts.localSequence < 0 || facts.snapshotSequence?.let { it <= 0 } == true) return false
        val captured = generation
        val scope = ReceiverExecutionScope(facts.endpoint, facts.receiver.incarnation, facts.controlEpoch)
        val created = executorFactory(scope, facts)
        val initialized = created.initialize()
        if (captured != generation || endpoint != facts.endpoint) { created.fence(); return false }
        if (!initialized) {
            created.fence()
            mutable.value = ReceiverAuthorityState.Recovering(facts.endpoint, scope)
            return false
        }
        executor = created; executionScope = scope
        mutable.value = ReceiverAuthorityState.Enrolled(facts)
        return true
    }

    fun currentExecutor(): ReceiverNativeExecutor? = executor
}
