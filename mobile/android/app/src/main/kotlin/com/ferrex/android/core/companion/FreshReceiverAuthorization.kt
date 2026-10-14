package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Only a fresh successful authorization POST creates this handoff. Facts GETs cannot recreate one. */
class FreshReceiverAuthorization private constructor(val authority: CompanionAuthority, val permit: ExecutionPermit,
    val payloadDigest: String, val authorizationJson: String, val permitJson: String, private val publicationCurrent: () -> Boolean) {
    private val consumed = AtomicBoolean()
    /** Runtime alone takes this once, then durably enqueues it through its admitted sole executor/journal. */
    fun takeForExecutor(): FreshReceiverAuthorization? =
        if (runCatching(publicationCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshReceiverAuthorization(operationId=${permit.operationId.value})"
    companion object {
        internal fun captured(authority: CompanionAuthority, permit: ExecutionPermit, digest: String, body: String, permitJson: String,
                              publicationCurrent: () -> Boolean) =
            FreshReceiverAuthorization(authority, permit, digest, body, permitJson, publicationCurrent)
    }
}
