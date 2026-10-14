package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.OrdinaryTerminal
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.time.Duration
import java.time.Instant
import java.util.UUID

/** Original coupled HTTP body in the same journal; never a native permit or a cold replay capability. */
@Serializable
internal data class ReceiverReplacementAuthorizationRequest(
    val scope: ReceiverExecutionScope,
    val sourceScope: ReceiverExecutionScope,
    val operationId: WireUuid,
    val sourceExecutionId: WireUuid,
    val sourcePermitJson: String,
    val sourceClosureJson: String,
    val payloadDigest: String,
    val originalExpected: ExpectedPlayback,
    val body: String,
    val localMutationSequence: Long,
) {
    fun request() = connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(body)
    fun validate() {
        require(body.toByteArray().size in 1..131072 && sourcePermitJson.toByteArray().size in 1..131072 &&
            sourceClosureJson.toByteArray().size in 1..131072 && payloadDigest.isNotBlank() && payloadDigest.length <= 256 && localMutationSequence >= 0)
        require(sourceScope.endpoint == scope.endpoint && sourceScope.incarnation == scope.incarnation && sourceScope.controlEpoch == scope.controlEpoch)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson)
        val closure = connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(sourceClosureJson)
        val request = request()
        val action = permit.action as? Action.PlaySelected
        require(permit.operationId == operationId && permit.executionId == sourceExecutionId && permit.prepared == null &&
            action?.placement == Placement.Now && action.target is StartTarget.OrdinaryMedia && permit.expected.context is PlaybackContext.Ordinary)
        require(originalExpected.fence == permit.expected.fence && originalExpected.context == permit.expected.context &&
            originalExpected.snapshotSequence in 1..permit.expected.snapshotSequence)
        require(request.version == 1 && request.sourceExecutionId == sourceExecutionId && closure.source_execution_id == sourceExecutionId &&
            request.sourceSnapshot == closure.source_snapshot && request.sourceSnapshot.fence == permit.expected.fence &&
            request.sourceSnapshot.context == permit.expected.context && request.sourceSnapshot.sequence > permit.expected.snapshotSequence &&
            request.sourceSnapshot.state in setOf(RuntimeState.Paused, RuntimeState.Ended))
        request.sourceSnapshot.validate(); request.runtime.validate()
        val sample = requireNotNull(request.sourceSnapshot.position)
        require(closure.stopped.binding == (permit.expected.context as PlaybackContext.Ordinary).binding &&
            closure.stopped.terminal == OrdinaryTerminal.Stop && closure.stopped.localEngineGeneration > 0 && closure.stopped.eventSequence > 0 &&
            closure.stopped.positionMs == sample.positionMs && closure.stopped.durationMs == sample.durationMs)
        // The original watch reporter counters and native sample watermark have distinct owners.
        require(request.stopped == buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(closure.stopped)) })
        require(request.closedExecutor.witnessId == scope.predecessorClosureWitness && request.closedExecutor.dispatchBarrier > 0 &&
            request.closedExecutor.dispatchBarrier == request.closedExecutor.drainedThrough && UUID.fromString(request.closedExecutor.witnessId.value).version() == 7)
        val stamp = UUID.fromString(request.requestId.value)
        require(stamp.version() == 7 && stamp.variant() == 2 && Duration.between(Instant.ofEpochMilli(stamp.mostSignificantBits ushr 16),
            Instant.parse(request.issuedAt)).toMillis() in -1000..1000)
        require(request.runtime.context == null && request.runtime.position == null && request.runtime.state == RuntimeState.Idle &&
            request.runtime.fence.incarnation == scope.incarnation && request.runtime.fence.controlEpoch == scope.controlEpoch &&
            request.runtime.fence.localGeneration > request.sourceSnapshot.fence.localGeneration && request.runtime.sequence > request.sourceSnapshot.sequence &&
            ContextKind.Ordinary in request.runtime.capabilities.contexts && ActionKind.PlaySelected in request.runtime.capabilities.actions)
        require(request.validFor(permit)) // The admitted Companion predicate consumes these same retained native/watch facts.
    }
}
