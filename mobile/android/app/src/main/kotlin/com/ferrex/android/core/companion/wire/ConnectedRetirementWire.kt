package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Released Services3ab2064d. Only Runtime's approved physical drain may construct submission evidence. */
@Serializable data class RetiredExecutorQuiescence(
    @SerialName("witness_id") val witnessId: WireUuid,
    @SerialName("executor_instance_id") val executorInstanceId: WireUuid,
    @SerialName("dispatch_barrier") val dispatchBarrier: Long,
    @SerialName("drained_through") val drainedThrough: Long,
)
@Serializable data class RetireReceiverCommand(
    val version: Int,
    @SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String,
    @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid,
    val expected: ReceiverFence,
    val quiescence: RetiredExecutorQuiescence,
)
@Serializable data class RetiredReceiverFacts(
    val version: Int,
    @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("request_id") val requestId: WireUuid,
    @SerialName("witness_id") val witnessId: WireUuid,
    @SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean,
    @SerialName("effect_unknown") val effectUnknown: Boolean,
    val receipt: CommandReceipt,
    @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null,
) {
    fun validate() {
        require(version == 1 && authorityRetired && requiresFreshSelection && receipt.operationId == operationId)
        require(effectUnknown == (receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect)))
        require(receipt.observedWitnessPresent())
        targetFailedBeforeEffect?.let { require(effectUnknown); it.validateFor(receipt) }
    }
}
