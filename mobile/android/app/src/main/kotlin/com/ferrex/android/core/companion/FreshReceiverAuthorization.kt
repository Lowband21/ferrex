package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

enum class ReceiverAuthorizationPurpose { Control, IdleOrdinaryLoad, OrdinarySourceQuiesce, OrdinaryReplacementLoad, IdleChannelLoad }

/** Only a fresh successful authorization POST creates this handoff. Facts GETs cannot recreate one. */
class FreshReceiverAuthorization private constructor(val authority: CompanionAuthority, val permit: ExecutionPermit,
    val payloadDigest: String, val authorizationJson: String, val permitJson: String, val originalExpected: ExpectedPlayback,
    private val publicationCurrent: () -> Boolean,
    val purpose: ReceiverAuthorizationPurpose) {
    private val consumed = AtomicBoolean()
    /** Runtime alone takes this once, then durably enqueues it through its admitted sole executor/journal. */
    fun takeForExecutor(): FreshReceiverAuthorization? =
        if (runCatching(publicationCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshReceiverAuthorization(operationId=${permit.operationId.value})"
    companion object {
        internal fun captured(authority: CompanionAuthority, permit: ExecutionPermit, digest: String, body: String, permitJson: String,
                              originalExpected: ExpectedPlayback, publicationCurrent: () -> Boolean, purpose: ReceiverAuthorizationPurpose = ReceiverAuthorizationPurpose.Control) =
            FreshReceiverAuthorization(authority, permit, digest, body, permitJson, originalExpected, publicationCurrent, purpose)
    }
}

sealed interface OrdinaryReplacementResult {
    data class Prepared(val receipt: CommandReceipt, val authorization: FreshReceiverAuthorization) : OrdinaryReplacementResult
    data class Facts(val receipt: CommandReceipt, val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null) : OrdinaryReplacementResult
}
sealed interface ChannelStartResult {
    data class Prepared(val receipt: CommandReceipt, val authorization: FreshReceiverAuthorization) : ChannelStartResult
    data class Facts(val reply: ChannelStartReply.Facts) : ChannelStartResult
}
