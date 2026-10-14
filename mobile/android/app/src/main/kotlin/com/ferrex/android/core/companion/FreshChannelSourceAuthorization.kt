package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

enum class ChannelSourceAuthorizationPurpose { Quiesce, Load }

/** Separate from ordinary Stop and idle Start. Only the successful POST creates an executor handoff. */
class FreshChannelSourceAuthorization private constructor(val authority: CompanionAuthority, val permit: ExecutionPermit,
    val payloadDigest: String, val authorizationJson: String, val permitJson: String, val originalExpected: ExpectedPlayback,
    val purpose: ChannelSourceAuthorizationPurpose, private val publicationCurrent: () -> Boolean) {
    private val consumed = AtomicBoolean()
    fun takeForExecutor(): FreshChannelSourceAuthorization? =
        if (runCatching(publicationCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshChannelSourceAuthorization(operationId=${permit.operationId.value}, purpose=$purpose)"
    companion object {
        internal fun captured(authority: CompanionAuthority, permit: ExecutionPermit, digest: String, body: String,
            originalExpected: ExpectedPlayback, purpose: ChannelSourceAuthorizationPurpose, current: () -> Boolean) =
            FreshChannelSourceAuthorization(authority, permit, digest, body, connectedJson.encodeToString(ExecutionPermit.serializer(), permit), originalExpected, purpose, current)
    }
}
sealed interface ChannelSourceReplacementResult {
    data class Prepared(val receipt: CommandReceipt, val authorization: FreshChannelSourceAuthorization) : ChannelSourceReplacementResult
    data class Facts(val reply: ChannelStartReply.Facts) : ChannelSourceReplacementResult
}
