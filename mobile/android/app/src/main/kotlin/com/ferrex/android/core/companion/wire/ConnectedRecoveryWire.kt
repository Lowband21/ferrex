package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Frozen factual recovery checkpoint e25860f9; no permit, prepared playback or renewed grant. */
@Serializable data class RecoverCommand(@SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid)
@Serializable enum class RecoveredEndpoint { @SerialName("controller") Controller, @SerialName("receiver") Receiver }
@Serializable data class RetiredCommandFacts(
    val version: Int,
    @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    val endpoint: RecoveredEndpoint,
    @SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean,
    @SerialName("last_receipt") val lastReceipt: CommandReceipt,
    @SerialName("effect_unknown") val effectUnknown: Boolean,
    @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null,
) {
    /** A previously captured canonical no-load reply is required; retirement alone cannot invent it. */
    fun validateKnownNoLoad(known: ChannelStartReply.Facts) {
        require(version == 1 && authorityRetired && requiresFreshSelection && !effectUnknown && targetFailedBeforeEffect == null &&
            known.outcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention) &&
            known.receipt.executionId == null && known.receipt.observed == null && known.targetFailedBeforeEffect == null &&
            known.validFor(known.receipt.operationId, known.receipt.expected, known.receipt.action) && lastReceipt == known.receipt)
    }
    fun validate() {
        require(version == 1 && authorityRetired && requiresFreshSelection)
        require(effectUnknown == (lastReceipt.execution != Execution.Observed && lastReceipt.execution != Execution.FailedBeforeEffect))
        require(lastReceipt.observedWitnessPresent())
        targetFailedBeforeEffect?.let { require(effectUnknown); it.validateFor(lastReceipt) }
    }
}
@Serializable data class ReceiverEnrollment(
    val version: Int,
    val receiver: ReceiverPresence,
    @SerialName("control_epoch") val controlEpoch: Long,
    @SerialName("local_sequence") val localSequence: Long,
    @SerialName("snapshot_sequence") val snapshotSequence: Long?,
    @SerialName("server_time") val serverTime: String,
)
