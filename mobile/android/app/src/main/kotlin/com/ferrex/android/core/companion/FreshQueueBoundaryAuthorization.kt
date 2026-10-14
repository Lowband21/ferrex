package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** New live capture only. A recovered record has no constructor for this once-only POST. */
class PreparedQueueBoundary private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val original: SubmitQueueBoundary, internal val body: String) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, original: SubmitQueueBoundary, body: String) =
        PreparedQueueBoundary(authority, receiver, original, body) }
}
enum class QueueBoundaryDecisionPurpose { NormalOwner, AllocateRuntime }

/** First committed EOF response only; neither decision authorizes a media load. */
class FreshQueueBoundaryDecision private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val original: SubmitQueueBoundary, val originalJson: String, val receipt: QueueBoundaryReceipt,
    val purpose: QueueBoundaryDecisionPurpose, private val publicationCurrent: () -> Boolean) {
    private val taken = AtomicBoolean()
    private val preparationSent = AtomicBoolean()
    fun takeForNormalOwner(nativeCurrent: () -> Boolean): FreshQueueBoundaryDecision? = take(QueueBoundaryDecisionPurpose.NormalOwner, nativeCurrent)
    fun takeForRuntime(nativeCurrent: () -> Boolean): FreshQueueBoundaryDecision? = take(QueueBoundaryDecisionPurpose.AllocateRuntime, nativeCurrent)
    private fun take(expected: QueueBoundaryDecisionPurpose, nativeCurrent: () -> Boolean): FreshQueueBoundaryDecision? =
        if (purpose == expected && current() && runCatching(nativeCurrent).getOrDefault(false) && taken.compareAndSet(false, true)) this else null
    internal fun current() = runCatching(publicationCurrent).getOrDefault(false)
    internal fun claimPreparation() = purpose == QueueBoundaryDecisionPurpose.AllocateRuntime && taken.get() && current() && preparationSent.compareAndSet(false, true)
    override fun toString() = "FreshQueueBoundaryDecision(operationId=${original.operationId.value}, purpose=$purpose)"
    companion object { internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, original: SubmitQueueBoundary,
        body: String, receipt: QueueBoundaryReceipt, purpose: QueueBoundaryDecisionPurpose, current: () -> Boolean) =
        FreshQueueBoundaryDecision(authority, receiver, original, body, receipt, purpose, current) }
}

/** Exact QueueBoundaryPermit, never a synthetic generic ExecutionPermit or another executor. */
class FreshQueueBoundaryAuthorization private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val original: SubmitQueueBoundary, val originalJson: String, val requestJson: String, val permit: QueueBoundaryPermit,
    val permitJson: String, val receipt: QueueBoundaryReceipt, private val publicationCurrent: () -> Boolean) {
    val originalExpected get() = original.expected
    private val consumed = AtomicBoolean()
    /** Runtime checks its actual allocation, current scope and conservative deadline in this predicate. */
    fun takeForExecutor(nativeCurrent: () -> Boolean): FreshQueueBoundaryAuthorization? =
        if (runCatching(publicationCurrent).getOrDefault(false) && runCatching(nativeCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshQueueBoundaryAuthorization(operationId=${permit.operationId.value})"
    companion object { internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, original: SubmitQueueBoundary,
        originalJson: String, requestJson: String, permit: QueueBoundaryPermit, permitJson: String, receipt: QueueBoundaryReceipt, current: () -> Boolean) =
        FreshQueueBoundaryAuthorization(authority, receiver, original, originalJson, requestJson, permit, permitJson, receipt, current) }
}
sealed interface QueueBoundaryDecisionResult {
    data class AdvanceNormally(val receipt: QueueBoundaryReceipt, val decision: FreshQueueBoundaryDecision) : QueueBoundaryDecisionResult
    data class AwaitRuntime(val receipt: QueueBoundaryReceipt, val decision: FreshQueueBoundaryDecision) : QueueBoundaryDecisionResult
    data class Facts(val receipt: QueueBoundaryReceipt) : QueueBoundaryDecisionResult
}
sealed interface QueueBoundaryPreparationResult {
    data class Prepared(val receipt: QueueBoundaryReceipt, val authorization: FreshQueueBoundaryAuthorization) : QueueBoundaryPreparationResult
    data class Facts(val receipt: QueueBoundaryReceipt) : QueueBoundaryPreparationResult
}
