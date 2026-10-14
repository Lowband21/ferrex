package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Command-origin repair only: a saved Resume or canonical channel Next, plus actual unused target proof. */
class CompanionPlaybackRecoveryOrigin private constructor(val scope: CompanionRecoveryScope, val operationId: WireUuid,
    val sequence: Long, val receiver: ReceiverKey, val target: CompanionStartTarget, val targetFailure: ReplacementTargetBeforeEffect,
    internal val retiredQueue: QueueSnapshot?) {
    companion object {
        fun fromCommand(original: RecoveredCompanionCommand, savedPermit: ExecutionPermit,
            actualRetiredQueue: QueueSnapshot? = null): CompanionPlaybackRecoveryOrigin? = runCatching {
            val receipt = requireNotNull(original.lastReceipt)
            val proof = original.channelFacts?.targetFailedBeforeEffect ?: original.retiredFacts?.targetFailedBeforeEffect ?: error("Positive unused target absent")
            require(receipt.operationId == original.operationId && receipt.expected == original.original.expected && receipt.action == original.original.action &&
                receipt.observed == null && receipt.execution != Execution.Observed && receipt.executionId == proof.executionId &&
                savedPermit.operationId == original.operationId && savedPermit.action == receipt.action && savedPermit.executionId == proof.executionId &&
                savedPermit.expected.context == null && savedPermit.expected.fence == proof.expected &&
                savedPermit.expected.fence.incarnation == receipt.expected.fence.incarnation && savedPermit.expected.fence.controlEpoch == receipt.expected.fence.controlEpoch &&
                savedPermit.expected.fence.localGeneration > receipt.expected.fence.localGeneration)
            val next = receipt.action.channelNextContext(receipt.expected.context) != null
            val resume = original.transferRecoveryIntent?.command ?: original.playbackRecoveryIntent?.command
            require(next || resume == original.original)
            val prepared = requireNotNull(savedPermit.prepared); prepared.boundaryContext().validate()
            if (next) require(prepared.validForChannelNext(receipt.expected.context))
            val target = when (prepared) {
                is PreparedPlayback.Ordinary -> {
                    val selected = (resume?.action as? Action.PlaySelected)?.target as? StartTarget.OrdinaryMedia ?: error("Original ordinary Resume absent")
                    require(selected.mediaId == prepared.binding.mediaId && selected.intent == StartIntent.Resume && prepared.initialViewingRevision > 0)
                    if (selected.mediaId.kind == MediaId.Kind.Movie) CompanionStartTarget.Movie(selected.mediaId.id.value, CompanionStartIntent.Resume)
                    else CompanionStartTarget.Episode(selected.mediaId.id.value, CompanionStartIntent.Resume)
                }
                is PreparedPlayback.FiniteChannel -> CompanionStartTarget.FiniteChannel(prepared.ticket.channelId.value)
                is PreparedPlayback.PersonalChannel -> CompanionStartTarget.PersonalChannel(prepared.ticket.channelId.value)
            }
            if (actualRetiredQueue != null) { require(original.retiredFacts != null); actualRetiredQueue.validate(64) }
            CompanionPlaybackRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence,
                ReceiverKey(requireNotNull(original.originalReceiverDeviceSessionId).value, proof.expected.incarnation.value), target, proof, actualRetiredQueue)
        }.getOrNull()
    }
}
class CompanionPlaybackRecoveryFrame internal constructor(val origin: CompanionPlaybackRecoveryOrigin, val authority: CompanionAuthority,
    val receiver: ReceiverKey, val expected: ExpectedPlayback, val queue: QueueSnapshot, val retiredQueueRevision: Long? = null)
class PreparedPlaybackRecovery private constructor(val authority: CompanionAuthority, val original: SubmitPlaybackRecovery, internal val body: String) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitPlaybackRecovery, body: String) = PreparedPlaybackRecovery(authority, original, body) }
}
