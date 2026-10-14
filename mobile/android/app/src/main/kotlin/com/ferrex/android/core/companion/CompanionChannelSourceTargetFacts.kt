package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*

/** Saved descriptive bytes for factual reconciliation. This cannot construct a Fresh authorization. */
class CompanionChannelSourceTargetCapture private constructor(
    val originalServerOrigin: String,
    val originalAuthSessionId: WireUuid,
    val originalExpected: ExpectedPlayback,
    val sourcePermitJson: String,
    val authorizationJson: String,
    internal val sourcePermit: ExecutionPermit,
    internal val sourceClosure: RetiredExecutorQuiescence,
    val allocatedTarget: ExpectedPlayback,
) {
    val operationId: WireUuid get() = sourcePermit.operationId
    val originalAction: Action get() = sourcePermit.action
    private val ordinarySource: Boolean get() = sourcePermit.expected.context is PlaybackContext.Ordinary

    internal fun matchesTarget(receipt: CommandReceipt, proof: ReplacementTargetBeforeEffect?): Boolean = runCatching {
        require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == operationId &&
            receipt.expected == originalExpected && receipt.action == originalAction &&
            receipt.executionId != null && receipt.executionId != sourcePermit.executionId && receipt.observedWitnessPresent() &&
            receipt.reason in (if (ordinarySource) ordinaryReplacementReasons else channelSourceReplacementReasons) &&
            receipt.execution in setOf(Execution.Authorized, Execution.Unknown, Execution.Observed))
        java.time.Instant.parse(receipt.expiresAt) // Command lifetime is distinct from the source permit's deadline.
        proof?.let { it.validateFor(receipt); require(it.expected == allocatedTarget.fence) }
        (receipt.observed as? ObservedEffect.Started)?.let { observed ->
            observed.context.validate()
            val selected = originalAction as Action.PlaySelected
            require(when (val target = selected.target) {
                is StartTarget.OrdinaryMedia -> (observed.context as? PlaybackContext.Ordinary)?.binding?.mediaId == target.mediaId
                is StartTarget.FiniteChannel -> (observed.context as? PlaybackContext.FiniteChannel)?.ticket?.channelId == target.channelId
                is StartTarget.PersonalChannel -> (observed.context as? PlaybackContext.PersonalChannel)?.ticket?.channelId == target.channelId
            })
        }
    }.isSuccess

    /** This exact retirement transition is accepted only after a separately correlated target receipt. */
    internal fun matchesRetiredTarget(receipt: CommandReceipt, proof: ReplacementTargetBeforeEffect?): Boolean {
        if (receipt.execution != Execution.Superseded || receipt.reason != "retired_authority_effect_unknown")
            return matchesTarget(receipt, proof)
        return runCatching {
            require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == operationId && receipt.expected == originalExpected &&
                receipt.action == originalAction && receipt.observed == null &&
                receipt.executionId != null && receipt.executionId != sourcePermit.executionId)
            java.time.Instant.parse(receipt.expiresAt)
            proof?.let { it.validateFor(receipt); require(it.expected == allocatedTarget.fence) }
        }.isSuccess
    }

    internal fun matches(facts: ChannelStartReply.Facts): Boolean {
        if (!facts.validFor(operationId, originalExpected, originalAction)) return false
        if (facts.outcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention))
            return facts.receipt.reason == (if (ordinarySource) facts.outcome.ordinaryReplacementNoLoadReason() else "channel_source_suspended_target_no_load") &&
                facts.receipt.executionId in setOf(null, sourcePermit.executionId)
        return matchesTarget(facts.receipt, facts.targetFailedBeforeEffect)
    }

    companion object {
        /** Runtime supplies its original saved inventories; parsing these bytes grants no native work. */
        fun fromCaptured(originalServerOrigin: String, originalAuthSessionId: WireUuid,
            originalExpected: ExpectedPlayback, sourcePermitJson: String,
            authorizationJson: String): CompanionChannelSourceTargetCapture? = runCatching {
            require(originalServerOrigin.isNotBlank() && sourcePermitJson.toByteArray(Charsets.UTF_8).size in 1..65_536 &&
                authorizationJson.toByteArray(Charsets.UTF_8).size in 1..65_536)
            val source = connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson)
            java.time.Instant.parse(source.expiresAt)
            val packet = connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(authorizationJson)
            originalExpected.fence.validate(); originalExpected.context?.validate()
            require(source.expected.fence == originalExpected.fence && source.expected.context == originalExpected.context &&
                originalExpected.snapshotSequence in 1..source.expected.snapshotSequence && packet.validFor(source))
            CompanionChannelSourceTargetCapture(originalServerOrigin, originalAuthSessionId, originalExpected,
                sourcePermitJson, authorizationJson, source, packet.closedExecutor, packet.runtime.expected())
        }.getOrNull()

        /** Same factual carrier for the released ordinary Stop -> channel route, preserving its distinct raw body. */
        fun fromOrdinaryCaptured(originalServerOrigin: String, originalAuthSessionId: WireUuid,
            originalExpected: ExpectedPlayback, sourcePermitJson: String,
            authorizationJson: String): CompanionChannelSourceTargetCapture? = runCatching {
            require(originalServerOrigin.isNotBlank() && sourcePermitJson.toByteArray(Charsets.UTF_8).size in 1..65_536 &&
                authorizationJson.toByteArray(Charsets.UTF_8).size in 1..65_536)
            val source = connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson)
            java.time.Instant.parse(source.expiresAt)
            val packet = connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(authorizationJson)
            originalExpected.fence.validate(); originalExpected.context?.validate()
            require(originalExpected.context is PlaybackContext.Ordinary && source.action.channelStartContext() != null &&
                source.expected.fence == originalExpected.fence && source.expected.context == originalExpected.context &&
                originalExpected.snapshotSequence in 1..source.expected.snapshotSequence && packet.validFor(source))
            CompanionChannelSourceTargetCapture(originalServerOrigin, originalAuthSessionId, originalExpected,
                sourcePermitJson, authorizationJson, source, packet.closedExecutor, packet.runtime.expected())
        }.getOrNull()
    }
}
