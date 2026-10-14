package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.core.playback.receiver.ReceiverQueueBoundaryDecision
import kotlinx.serialization.json.*

/** The existing C1 gateway owns the actual QueueBoundary POST/recovery, not another watch writer. */
internal interface OrdinaryServiceEofPort {
    val operationId: WireUuid
    val endpoint: ReceiverEndpointIdentity
    fun current(): Boolean
    suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject>
    suspend fun decide(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<OrdinaryServiceEofDecision> = when (val result = submit(original)) {
        is OrdinaryHttpResult.Success -> OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.CanonicalFact(result.value))
        is OrdinaryHttpResult.Failure -> result
    }
    suspend fun canonicalEofCommitted(fact: JsonObject) {}
}
internal sealed interface OrdinaryServiceEofDecision {
    data class CanonicalFact(val fact: JsonObject) : OrdinaryServiceEofDecision
    data class FirstNormalOwner(val decision: ReceiverQueueBoundaryDecision) : OrdinaryServiceEofDecision
}
internal fun JsonObject.acceptedServiceEof(operationId: WireUuid): Boolean = runCatching {
    getValue("version").jsonPrimitive.int == 1 && getValue("operation_id").jsonPrimitive.content == operationId.value &&
        getValue("eof_accepted").jsonPrimitive.boolean
}.getOrDefault(false)
