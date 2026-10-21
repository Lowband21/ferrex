package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import java.util.concurrent.atomic.AtomicBoolean

class PreparedConnectedTransfer private constructor(val authority: CompanionAuthority, val original: SubmitTransfer, internal val body: String, val reliable: SubmitReliableTransfer? = null) {
    internal val consumed = AtomicBoolean()
    fun originalBytes() = body.toByteArray(Charsets.UTF_8)
    companion object { internal fun captured(authority: CompanionAuthority, original: SubmitTransfer, body: String, reliable: SubmitReliableTransfer? = null) = PreparedConnectedTransfer(authority, original, body, reliable) }
}
/** First authorize-source response only. Its sole purpose is positive native quiescence, never a load. */
class FreshTransferSourceAuthorization private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val delivery: TransferDelivery, val requestJson: String, val permit: TransferQuiescePermit, val permitJson: String,
    val receipt: TransferReceipt, private val current: () -> Boolean) {
    private val consumed = AtomicBoolean()
    fun takeForExecutor(nativeCurrent: () -> Boolean): FreshTransferSourceAuthorization? =
        if (runCatching(current).getOrDefault(false) && runCatching(nativeCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshTransferSourceAuthorization(operationId=${permit.operationId.value})"
    companion object { internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, delivery: TransferDelivery,
        body: String, permit: TransferQuiescePermit, receipt: TransferReceipt, current: () -> Boolean) =
        FreshTransferSourceAuthorization(authority, receiver, delivery, body, permit, connectedJson.encodeToString(TransferQuiescePermit.serializer(), permit), receipt, current) }
}
/** First committed destination Prepare only; separate paired permit with mandatory canonical Prepared. */
class FreshTransferDestinationAuthorization private constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val delivery: TransferDelivery, val requestJson: String, val permit: TransferDestinationPermit, val permitJson: String,
    val receipt: TransferReceipt, private val current: () -> Boolean) {
    val originalExpected get() = delivery.request.destination.expected
    private val consumed = AtomicBoolean()
    fun takeForExecutor(nativeCurrent: () -> Boolean): FreshTransferDestinationAuthorization? =
        if (runCatching(current).getOrDefault(false) && runCatching(nativeCurrent).getOrDefault(false) && consumed.compareAndSet(false, true)) this else null
    override fun toString() = "FreshTransferDestinationAuthorization(operationId=${permit.operationId.value})"
    companion object { internal fun captured(authority: CompanionAuthority, receiver: ReceiverKey, delivery: TransferDelivery,
        body: String, permit: TransferDestinationPermit, receipt: TransferReceipt, current: () -> Boolean) =
        FreshTransferDestinationAuthorization(authority, receiver, delivery, body, permit, connectedJson.encodeToString(TransferDestinationPermit.serializer(), permit), receipt, current) }
}
sealed interface TransferSourceAuthorizationResult {
    data class Quiesce(val receipt: TransferReceipt, val authorization: FreshTransferSourceAuthorization) : TransferSourceAuthorizationResult
    data class Facts(val receipt: TransferReceipt) : TransferSourceAuthorizationResult
}
sealed interface TransferDestinationAuthorizationResult {
    data class Prepared(val receipt: TransferReceipt, val authorization: FreshTransferDestinationAuthorization) : TransferDestinationAuthorizationResult
    data class Facts(val receipt: TransferReceipt) : TransferDestinationAuthorizationResult
}
