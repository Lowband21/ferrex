package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.ExecutionPermit
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.companion.wire.connectedJson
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

/** The exact authorization bytes/digest are retained; this record can never become a replay permit. */
@Serializable
internal data class ReceiverExecutionRecord(
    val scope: ReceiverExecutionScope,
    val operationId: WireUuid,
    val executionId: WireUuid,
    val permitJson: String,
    val payloadDigest: String,
    val authorizationJson: String,
    val executorInstanceId: WireUuid,
    val executorEpoch: Long,
    val dispatchSequence: Long,
    val stage: ReceiverExecutionStage,
    val observedPacketJson: String? = null,
    val sourceClosureJson: String? = null,
) {
    fun validate() {
        require(executorEpoch > 0 && dispatchSequence > 0 && payloadDigest.isNotBlank() && payloadDigest.length <= 256)
        require(permitJson.toByteArray(Charsets.UTF_8).size in 1..131072)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
        require(permit.executionId == executionId && permit.operationId == operationId && permit.expected.fence.incarnation == scope.incarnation && permit.expected.fence.controlEpoch == scope.controlEpoch)
        permit.expected.fence.validate(); permit.expected.context?.validate()
        val authorization = connectedJson.decodeFromString<com.ferrex.android.core.companion.wire.AuthorizeCommand>(authorizationJson)
        authorization.snapshot.validate()
        require(authorization.payloadDigest == payloadDigest && authorization.snapshot.fence == permit.expected.fence &&
            authorization.snapshot.context == permit.expected.context && authorization.snapshot.sequence >= permit.expected.snapshotSequence)
        require(observedPacketJson == null || observedPacketJson.toByteArray(Charsets.UTF_8).size <= 131072)
        require(stage != ReceiverExecutionStage.Observed || observedPacketJson != null)
        require(sourceClosureJson == null || sourceClosureJson.toByteArray().size <= 131072)
    }
    fun sameImmutableRequest(other: ReceiverExecutionRecord) = copy(stage = other.stage, observedPacketJson = other.observedPacketJson, sourceClosureJson = other.sourceClosureJson) == other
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
) {
    fun validate() {
        require(version == 1 && sequence >= 0 && lastDispatchSequence >= 0 && records.size <= 256)
        require((executorInstanceId == null) == (lastDispatchSequence == 0L))
        require(records.map { it.executionId }.distinct().size == records.size && records.map { it.operationId }.distinct().size == records.size)
        records.forEach { require(it.scope == scope && it.executorInstanceId == executorInstanceId && it.dispatchSequence <= lastDispatchSequence); it.validate() }
    }
}
internal data class ReceiverJournalSeal(val snapshot: ReceiverJournalSnapshot, val sha256: String)
internal interface ReceiverExecutionStore {
    suspend fun read(scope: ReceiverExecutionScope): ReceiverJournalSnapshot
    suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal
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
