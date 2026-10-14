package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Explicit fresh queue-return intent only; cold records cannot construct another POST. */
class PreparedQueueReturnResume private constructor(val authority: CompanionAuthority, val original: SubmitQueueReturnResume, internal val body: String,
    internal val acceptedHead: Boolean) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitQueueReturnResume, body: String, acceptedHead: Boolean = false) = PreparedQueueReturnResume(authority, original, body, acceptedHead) }
}
/** Immutable actual correlated read, never reconstructed from neutral queue labels. */
class CompanionQueueReturnFrame internal constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val expected: ExpectedPlayback, val queue: QueueSnapshot, val acceptedHead: Boolean = false,
    val retiredWaiting: CompanionRetiredWaitingOrigin? = null, val returnTarget: QueueReturnTargetFacts? = null,
    internal val displayed: CompanionActionFence? = null) {
    val factualTarget: CompanionStartTarget? get() = when (val target = returnTarget?.target) {
        is StartTarget.FiniteChannel -> CompanionStartTarget.FiniteChannel(target.channelId.value)
        is StartTarget.PersonalChannel -> CompanionStartTarget.PersonalChannel(target.channelId.value)
        else -> null
    }
    internal fun sourceQueue() = retiredWaiting?.queue ?: queue
    internal fun matchesTarget(target: CompanionStartTarget): Boolean = runCatching {
        val source = sourceQueue(); val selected = target.wireTarget()
        if (source.entries.isNotEmpty()) require(acceptedHead && selected == source.entries.first().target && source.entries.first().entryId !in source.unavailableEntryIds)
        else {
            val facts = requireNotNull(returnTarget)
            require(!acceptedHead && Action.PlaySelected(selected, com.ferrex.android.core.companion.wire.Placement.Now).channelStartContext() == source.continuation &&
                source.continuation != null && facts.target == selected && facts.queueRevision == queue.revision && facts.retiredQueue == retiredWaiting?.locator())
        }
    }.isSuccess
}

/** Untrusted locator plus actual canonical Waiting/queue facts. The server proves exact ref/target identity. */
class CompanionRetiredWaitingOrigin private constructor(val scope: CompanionRecoveryScope, val operationId: WireUuid,
    val receiver: ReceiverKey, val queue: QueueSnapshot) {
    internal fun locator() = RetiredWaitingQueue(operationId, queue.revision)
    companion object {
        fun fromBoundary(original: RecoveredCompanionBoundary): CompanionRetiredWaitingOrigin? = runCatching {
            val retired = requireNotNull(original.retiredFacts); retired.validateFor(original.original)
            val known = retired.lastReceipt; val choice = known.choice as? QueueBoundaryChoice.ResumeContinuation ?: error("Return selection absent")
            require(known == original.lastReceipt && known.state == QueueBoundaryState.Waiting && known.eofAccepted &&
                known.executionId == null && known.observed == null && known.targetFailedBeforeEffect == null && !retired.loadEffectUnknown &&
                retired.queue.revision > 0 && !retired.queue.boundaryPending && retired.queue.continuation == choice.context)
            CompanionRetiredWaitingOrigin(original.authority.recoveryScope, original.operationId, original.receiver, retired.queue)
        }.getOrNull()
        /** Actual original receiver's typed no-load record and historical queue read, never a reason string. */
        fun fromQueueReturn(authority: CompanionAuthority, receiver: ReceiverKey, original: SubmitQueueReturnResume,
            known: ChannelStartReply.Facts, retired: RetiredCommandFacts, queue: QueueSnapshot): CompanionRetiredWaitingOrigin? = runCatching {
            retired.validateKnownNoLoad(known); queue.validate(64)
            require(retired.endpoint == RecoveredEndpoint.Receiver && known.outcome == ChannelStartOutcome.Waiting &&
                known.validFor(original.command.operationId, original.command.expected, original.command.action) &&
                original.command.expected.context == null && original.command.expected.fence.incarnation.value == receiver.incarnation &&
                queue.revision > 0 && !queue.boundaryPending && queue.continuation == original.command.action.channelStartContext())
            CompanionRetiredWaitingOrigin(authority.recoveryScope, original.command.operationId, receiver, queue)
        }.getOrNull()
    }
}
