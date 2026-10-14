package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Immutable known no-dispatch origin. Native authorization/retention remain Services-owned. */
class CompanionChannelRecoveryOrigin private constructor(val scope: CompanionRecoveryScope, val operationId: WireUuid,
    val sequence: Long, val receiverDeviceSessionId: WireUuid, val target: CompanionStartTarget,
    val targetFailure: ReplacementTargetBeforeEffect) {
    companion object {
        fun fromCommand(original: RecoveredCompanionCommand): CompanionChannelRecoveryOrigin? = runCatching {
            val receipt = original.lastReceipt ?: error("Original fact absent")
            val failure = original.channelFacts?.targetFailedBeforeEffect ?: original.retiredFacts?.targetFailedBeforeEffect ?: error("Positive target fact absent")
            val target = (original.original.action as? Action.PlaySelected)?.takeIf { it.placement == com.ferrex.android.core.companion.wire.Placement.Now }?.target
                ?: error("Original channel action absent")
            require(receipt.operationId == original.operationId && receipt.executionId == failure.executionId && receipt.execution != Execution.Observed)
            CompanionChannelRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence,
                original.originalReceiverDeviceSessionId ?: error("Original receiver device absent"), target.neutralChannel(), failure)
        }.getOrNull()
        /** Original queued/retained channel Prepared supplied from Runtime's same saved phase record. */
        fun fromBoundary(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit): CompanionChannelRecoveryOrigin? = runCatching {
            val receipt = original.lastReceipt ?: error("Original receipt absent")
            val failure = receipt.targetFailedBeforeEffect ?: error("Positive target fact absent")
            require(receipt.executionId == permit.executionId && permit.operationId == original.operationId && failure.executionId == permit.executionId &&
                failure.expected == permit.expected.fence && original.preparation?.runtime?.expected() == permit.expected && receipt.eofAccepted)
            val target = when (val prepared = permit.prepared) {
                is PreparedPlayback.FiniteChannel -> CompanionStartTarget.FiniteChannel(prepared.ticket.channelId.value)
                is PreparedPlayback.PersonalChannel -> CompanionStartTarget.PersonalChannel(prepared.ticket.channelId.value)
                else -> error("Ordinary target is not channel recovery")
            }
            CompanionChannelRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence,
                WireUuid(original.receiver.deviceSessionId), target, failure)
        }.getOrNull()
    }
}
private fun StartTarget.neutralChannel(): CompanionStartTarget = when (this) {
    is StartTarget.FiniteChannel -> CompanionStartTarget.FiniteChannel(channelId.value)
    is StartTarget.PersonalChannel -> CompanionStartTarget.PersonalChannel(channelId.value)
    else -> error("Original target is not channel")
}
class PreparedChannelRecovery private constructor(val authority: CompanionAuthority, val original: SubmitChannelRecovery, internal val body: String) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitChannelRecovery, body: String) = PreparedChannelRecovery(authority, original, body) }
}
internal fun SubmitChannelRecovery.validFor(origin: CompanionChannelRecoveryOrigin): Boolean = runCatching {
    require(command.version == 1 && command.operationId != origin.operationId && originOperationId == origin.operationId &&
        expectedOriginSequence == origin.sequence && expectedOriginSequence > 0 && expectedQueueRevision > 0 && command.expected.context == null)
    val target = (command.action as? Action.PlaySelected)?.takeIf { it.placement == com.ferrex.android.core.companion.wire.Placement.Now }?.target
        ?: error("Recovery action absent")
    require(target.neutralChannel() == origin.target)
    val fence = command.expected.fence
    if (fence.incarnation == origin.targetFailure.expected.incarnation) require(fence.controlEpoch > origin.targetFailure.expected.controlEpoch ||
        fence.controlEpoch == origin.targetFailure.expected.controlEpoch && fence.localGeneration > origin.targetFailure.expected.localGeneration)
}.isSuccess
