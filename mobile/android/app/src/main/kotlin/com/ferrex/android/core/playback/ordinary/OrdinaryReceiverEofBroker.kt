package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.serialization.json.*

/** Ordinary producer adapter over the one original receiver EOF transaction; no reporter, actor or writer is added. */
internal class OrdinaryReceiverEofBroker(
    override val endpoint: ReceiverEndpointIdentity,
    client: ConnectedCompanionClient,
    supervisor: ReceiverAuthoritySupervisor,
    currentSession: () -> ServiceReceiverSession?,
    clock: CompanionServiceClock,
    nowMillis: () -> Long,
) : OrdinaryServiceEofPort {
    private val binding = ServiceReceiverEofBinding(endpoint, client, supervisor, currentSession, clock, nowMillis)
    private var refusal: OrdinaryHttpResult.Failure? = null
    override val operationId get() = binding.operationId
    val lastReceipt get() = binding.lastReceipt
    val lastNativeRecord get() = binding.lastNativeRecord
    val lastFailure get() = refusal ?: binding.lastFailure?.ordinaryFailure()
    override fun current() = binding.current()
    override suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject> =
        refused("receiver_eof_typed_decision_required")
    override suspend fun decide(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<OrdinaryServiceEofDecision> {
        if (original.terminal != OrdinaryTerminal.Eof) return refused("receiver_eof_original_context_changed")
        refusal = null
        val eof = buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), original)) }
        return when (val result = binding.decide(eof, PlaybackContext.Ordinary(original.binding), original.positionMs, original.durationMs)) {
            is CompanionHttpResult.Failure -> result.ordinaryFailure()
            is CompanionHttpResult.Success -> OrdinaryHttpResult.Success(when (val value = result.value) {
                is ReceiverServiceEofDecision.CanonicalFact -> OrdinaryServiceEofDecision.CanonicalFact(value.receipt.receiptObject())
                is ReceiverServiceEofDecision.FirstNormalOwner -> OrdinaryServiceEofDecision.FirstNormalOwner(value.decision)
            })
        }
    }
    override suspend fun canonicalEofCommitted(fact: JsonObject) {
        val receipt = runCatching { connectedJson.decodeFromJsonElement<QueueBoundaryReceipt>(fact) }.getOrNull() ?: return
        binding.canonicalEofCommitted(receipt)
    }
    suspend fun retryOriginalPreparedTarget() = binding.retryOriginalPreparedTarget()
    private fun refused(code: String) = OrdinaryHttpResult.Failure(CompanionDelivery.NotDispatched, code = code).also { refusal = it }
    private fun CompanionHttpResult.Failure.ordinaryFailure() = OrdinaryHttpResult.Failure(delivery, status, code ?: reason.name)
}
