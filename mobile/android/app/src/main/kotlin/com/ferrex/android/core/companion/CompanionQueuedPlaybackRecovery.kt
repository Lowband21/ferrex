package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Known original queued issue; server separately joins its positive proof and completed cleanup. */
class CompanionQueuedPlaybackRecoveryOrigin private constructor(val scope: CompanionRecoveryScope, val operationId: WireUuid,
    val sequence: Long, val receiver: ReceiverKey, val target: CompanionStartTarget, val targetFailure: ReplacementTargetBeforeEffect,
    internal val oldQueueKnownEmpty: Boolean, internal val retiredBoundary: RetiredQueueBoundaryFacts? = null,
    internal val originalReceiverAuthSessionId: WireUuid? = null) {
    companion object {
        fun fromBoundary(original: RecoveredCompanionBoundary): CompanionQueuedPlaybackRecoveryOrigin? = runCatching {
            val receipt = original.lastReceipt ?: error("Original receipt absent")
            receipt.validateFor(original.original)
            val entry = (receipt.choice as? QueueBoundaryChoice.StartEntry)?.entry ?: error("Queued target absent")
            val failure = receipt.targetFailedBeforeEffect ?: error("Positive target fact absent")
            val target = entry.target as? StartTarget.OrdinaryMedia ?: error("Ordinary target required")
            require(receipt.eofAccepted && receipt.observed == null && receipt.executionId == failure.executionId &&
                original.preparation?.runtime?.fence == failure.expected && target.mediaId.playable)
            val queue = original.retiredFacts?.queue
            original.retiredFacts?.validateFor(original.original)
            CompanionQueuedPlaybackRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence, original.receiver,
                target.neutralQueuedTarget(), failure, queue != null && queue.entries.isEmpty() && queue.continuation == null && !queue.boundaryPending,
                original.retiredFacts, original.originalAuthSessionId)
        }.getOrNull()
        /** Actual saved queued recovery or ordinary queue-head intent, with its original factual native permit. */
        fun fromCommand(original: RecoveredCompanionCommand, originalPermit: ExecutionPermit): CompanionQueuedPlaybackRecoveryOrigin? = runCatching {
            val recovered = original.queuedRecoveryIntent?.command
            val head = original.queueReturnIntent?.command
            require((recovered == null) != (head == null)) // One typed issuance provenance, never a permanent Play/Now fallback.
            val saved = recovered ?: requireNotNull(head)
            val receipt = original.lastReceipt ?: error("Original fact absent")
            val target = (saved.action as? Action.PlaySelected)?.takeIf { it.placement == com.ferrex.android.core.companion.wire.Placement.Now }?.target as? StartTarget.OrdinaryMedia
                ?: error("Original target absent")
            require(saved == original.original && saved.operationId == original.operationId && receipt.version == 1 && receipt.sequence > 0 &&
                receipt.operationId == original.operationId && receipt.action == saved.action && receipt.expected == saved.expected &&
                (head == null || requireNotNull(original.queueReturnIntent).expectedQueueRevision > 0) &&
                originalPermit.operationId == original.operationId && originalPermit.action == saved.action &&
                originalPermit.executionId == receipt.executionId && originalPermit.prepared is PreparedPlayback.Ordinary &&
                receipt.observed == null && (receipt.execution == Execution.FailedBeforeEffect || original.retiredFacts?.targetFailedBeforeEffect != null))
            val prepared = originalPermit.prepared as PreparedPlayback.Ordinary
            PlaybackContext.Ordinary(prepared.binding).validate()
            original.retiredFacts?.let { it.validate(); require(it.lastReceipt == receipt && it.originalAuthSessionId == original.originalAuthSessionId) }
            require(prepared.binding.mediaId == target.mediaId && prepared.initialViewingRevision > 0 && prepared.resumePositionMs >= 0 &&
                saved.expected.context == null && originalPermit.expected.context == null &&
                originalPermit.expected.fence.incarnation == saved.expected.fence.incarnation &&
                originalPermit.expected.fence.controlEpoch == saved.expected.fence.controlEpoch &&
                originalPermit.expected.fence.localGeneration > saved.expected.fence.localGeneration &&
                originalPermit.expected.snapshotSequence > saved.expected.snapshotSequence)
            val failure = original.retiredFacts?.targetFailedBeforeEffect ?: ReplacementTargetBeforeEffect(originalPermit.executionId, originalPermit.expected.fence)
            require(failure.expected == originalPermit.expected.fence && failure.executionId == originalPermit.executionId)
            CompanionQueuedPlaybackRecoveryOrigin(original.authority.recoveryScope, original.operationId, receipt.sequence,
                ReceiverKey(original.originalReceiverDeviceSessionId?.value ?: error("Original receiver absent"), originalPermit.expected.fence.incarnation.value),
                target.neutralQueuedTarget(), failure, false)
        }.getOrNull()
    }
}
private fun StartTarget.OrdinaryMedia.neutralQueuedTarget(): CompanionStartTarget {
    val intent = if (this.intent == StartIntent.Resume) CompanionStartIntent.Resume else CompanionStartIntent.ReplayFromBeginning
    return when (mediaId.kind) {
        MediaId.Kind.Movie -> CompanionStartTarget.Movie(mediaId.id.value, intent)
        MediaId.Kind.Episode -> CompanionStartTarget.Episode(mediaId.id.value, intent)
        else -> error("Individual target required")
    }
}
internal fun SubmitQueuedPlaybackRecovery.validFor(origin: CompanionQueuedPlaybackRecoveryOrigin, receiver: ReceiverKey,
                                                  explicitCarry: Boolean = false): Boolean = runCatching {
    val action = command.action as? Action.PlaySelected ?: error("Selected action absent")
    val target = action.target as? StartTarget.OrdinaryMedia ?: error("Ordinary target absent")
    require(command.operationId != origin.operationId && originOperationId == origin.operationId && expectedOriginSequence == origin.sequence &&
        expectedOriginSequence > 0 && expectedQueueRevision > 0 && command.expected.context == null && action.placement == com.ferrex.android.core.companion.wire.Placement.Now &&
        target.neutralQueuedTarget() == origin.target && receiver.deviceSessionId == origin.receiver.deviceSessionId &&
        receiver.incarnation == command.expected.fence.incarnation.value)
    if (receiver.incarnation != origin.receiver.incarnation) require(origin.oldQueueKnownEmpty || explicitCarry && retiredQueueRevision != null)
    val fence = command.expected.fence
    if (fence.incarnation == origin.targetFailure.expected.incarnation) require(fence.controlEpoch > origin.targetFailure.expected.controlEpoch ||
        fence.controlEpoch == origin.targetFailure.expected.controlEpoch && fence.localGeneration > origin.targetFailure.expected.localGeneration)
}.isSuccess
class PreparedQueuedPlaybackRecovery private constructor(val authority: CompanionAuthority, val original: SubmitQueuedPlaybackRecovery, internal val body: String) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitQueuedPlaybackRecovery, body: String) = PreparedQueuedPlaybackRecovery(authority, original, body) }
}
/** Original no-dispatch plus the actual correlated current queue/native read, captured before choice. */
class CompanionQueuedPlaybackRecoveryFrame internal constructor(val origin: CompanionQueuedPlaybackRecoveryOrigin,
    val authority: CompanionAuthority, val receiver: ReceiverKey, val expected: ExpectedPlayback, val queue: QueueSnapshot,
    val retiredQueueRevision: Long? = null)
