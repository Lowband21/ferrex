package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

/** Only the first restore-source response can construct this. Facts/cold journals never become a load. */
class FreshTransferReturnAuthorization private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val delivery: TransferDelivery, val requestJson: String, val permit: TransferSourceReturnPermit, val permitJson: String,
    val receipt: TransferReceipt, private val current: () -> Boolean) {
    private val consumed = AtomicBoolean()
    fun takeForExecutor(nativeCurrent: () -> Boolean): FreshTransferReturnAuthorization? =
        if (runCatching(current).getOrDefault(false) && runCatching(nativeCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    companion object {
        internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, delivery: TransferDelivery, body: String,
            permit: TransferSourceReturnPermit, receipt: TransferReceipt, current: () -> Boolean) =
            FreshTransferReturnAuthorization(authority, receiver, delivery, body, permit,
                connectedJson.encodeToString(TransferSourceReturnPermit.serializer(), permit), receipt, current)
    }
}
sealed interface TransferReturnAuthorizationResult {
    data class Prepared(val receipt: TransferReceipt, val authorization: FreshTransferReturnAuthorization) : TransferReturnAuthorizationResult
    data class Facts(val receipt: TransferReceipt) : TransferReturnAuthorizationResult
}
