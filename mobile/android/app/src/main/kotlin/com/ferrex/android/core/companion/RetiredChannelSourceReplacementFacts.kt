package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Explicit versioned factual projection. It contains no Prepared/permit or native handoff. */
class RetiredChannelSourceReplacementFacts internal constructor(
    val facts: RetiredCommandFacts,
    val outcome: ChannelStartOutcome?,
)

/** Kept separate so the original unversioned RetiredCommandFacts decoder stays strict. */
@Serializable internal data class RetiredCommandOutcomeWire(
    val version: Int,
    @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    val endpoint: RecoveredEndpoint,
    @SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean,
    @SerialName("last_receipt") val lastReceipt: CommandReceipt,
    @SerialName("effect_unknown") val effectUnknown: Boolean,
    @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null,
    @SerialName("channel_start_outcome") val channelStartOutcome: ChannelStartOutcome? = null,
) {
    fun facts() = RetiredCommandFacts(version, originalAuthSessionId, endpoint, authorityRetired,
        requiresFreshSelection, lastReceipt, effectUnknown, targetFailedBeforeEffect)
}
