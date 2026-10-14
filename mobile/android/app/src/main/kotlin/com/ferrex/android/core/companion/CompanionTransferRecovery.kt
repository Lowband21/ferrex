package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Original committed transfer plus positive unused destination; missing legacy destination identity refuses. */
class CompanionTransferRecoveryOrigin private constructor(val scope: CompanionRecoveryScope, val operationId: WireUuid,
    val sequence: Long, val receiver: ReceiverKey, val target: CompanionStartTarget, val targetFailure: ReplacementTargetBeforeEffect,
    internal val retiredQueue: QueueSnapshot?) {
    companion object {
        fun fromTransfer(original: RecoveredCompanionTransfer): CompanionTransferRecoveryOrigin? = runCatching {
            val receipt = requireNotNull(original.lastReceipt); receipt.validateFor(original.original)
            val failure = requireNotNull(receipt.targetFailedBeforeEffect)
            val receiver = requireNotNull(original.destinationReceiver)
            require(receipt.ownershipCommitted && receipt.observed == null && receipt.sourceFailedBeforeEffect == null &&
                failure.executionId == receipt.destinationExecutionId && failure.expected.incarnation.value == receiver.incarnation &&
                receiver.incarnation == original.original.destination.expected.fence.incarnation.value &&
                failure.expected.controlEpoch == original.original.destination.expected.fence.controlEpoch &&
                failure.expected.localGeneration > original.original.destination.expected.fence.localGeneration)
            val target = when (val context = original.original.source.expected.context) {
                is PlaybackContext.Ordinary -> when (context.binding.mediaId.kind) {
                    MediaId.Kind.Movie -> CompanionStartTarget.Movie(context.binding.mediaId.id.value, CompanionStartIntent.Resume)
                    MediaId.Kind.Episode -> CompanionStartTarget.Episode(context.binding.mediaId.id.value, CompanionStartIntent.Resume)
                    else -> error("Transferred playable target absent")
                }
                is PlaybackContext.FiniteChannel -> CompanionStartTarget.FiniteChannel(context.ticket.channelId.value)
                is PlaybackContext.PersonalChannel -> CompanionStartTarget.PersonalChannel(context.ticket.channelId.value)
                null -> error("Transferred context absent")
            }
            original.retiredFacts?.validateFor(original.original)
            CompanionTransferRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence, receiver, target, failure,
                original.retiredFacts?.destinationQueue)
        }.getOrNull()
    }
}
class CompanionTransferRecoveryFrame internal constructor(val origin: CompanionTransferRecoveryOrigin, val authority: CompanionAuthority,
    val receiver: ReceiverKey, val expected: ExpectedPlayback, val queue: QueueSnapshot, val retiredQueueRevision: Long? = null)
class PreparedTransferRecovery private constructor(val authority: CompanionAuthority, val original: SubmitTransferRecovery, internal val body: String) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitTransferRecovery, body: String) = PreparedTransferRecovery(authority, original, body) }
}
