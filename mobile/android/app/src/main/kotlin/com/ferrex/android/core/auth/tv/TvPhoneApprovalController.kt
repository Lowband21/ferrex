package com.ferrex.android.core.auth.tv

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class TvPhoneStage { EnterCode, Loading, Review, Submitting, DecisionUnknown, Approved, Rejected, Expired, Unavailable }
/** Public presentation has no review handle, bearer or mutation payload. */
data class TvPhoneApprovalState(
    val stage: TvPhoneStage = TvPhoneStage.EnterCode,
    val deviceName: String? = null, val rememberDevice: Boolean? = null,
    val status: TvStatus? = null, val failure: TvFailure? = null, val nextActionAtMillis: Long = 0,
    /** The server answered the decision itself with a refusal, so nothing was recorded. */
    val decisionRefused: Boolean = false,
    val platform: String? = null,
) { override fun toString() = "TvPhoneApprovalState(stage=$stage)" }

class TvPhoneApprovalController(
    private val transport: TvAuthorizationTransport, private val clock: TvClock = SystemTvClock,
) {
    private val lock = Any()
    private val mutable = MutableStateFlow(TvPhoneApprovalState())
    val state: StateFlow<TvPhoneApprovalState> = mutable.asStateFlow()
    private var binding: TvPhoneBinding? = null
    private var epoch = 0L
    private var review: TvReview? = null
    private var decision: TvDecision? = null
    private var expires = 0L

    fun bind(next: TvPhoneBinding?) = synchronized(lock) {
        if (binding != next) { epoch++; binding = next; review = null; decision = null; mutable.value = TvPhoneApprovalState() }
    }
    /** Explicit entry only. QR parsing must never select a server or approve a request. */
    suspend fun reviewCode(input: String) {
        val code = normalizeTvCode(input) ?: return
        val start = synchronized(lock) {
            expireReviewIfNeeded()
            val phone = binding ?: return
            if (clock.elapsedMillis() < mutable.value.nextActionAtMillis) return
            if (mutable.value.stage in setOf(TvPhoneStage.Loading, TvPhoneStage.Submitting, TvPhoneStage.DecisionUnknown)) return
            epoch++; review = null; decision = null; mutable.value = TvPhoneApprovalState(TvPhoneStage.Loading)
            epoch to phone
        }
        val reply = transport.review(start.second, TvReviewRequest(code))
        synchronized(lock) {
            if (epoch != start.first || binding != start.second) return
            when (reply) {
                is TvResult.Failed -> mutable.value = TvPhoneApprovalState(TvPhoneStage.Unavailable, failure = reply.failure, nextActionAtMillis = clock.elapsedMillis() + (reply.retryAfterSeconds ?: 0) * 1000L)
                is TvResult.Ok -> {
                    val r = reply.value
                    val valid = runCatching {
                        r.status.validate(); require(r.status.state == TvState.Pending && r.account_id == start.second.accountId)
                        require(r.request_digest.matches(Regex("[0-9a-f]{64}"))); TvProof.decode(r.review_handle, 32)
                        TvProof.device(r.device); expires = deadline(r.status, clock)
                    }.isSuccess
                    if (!valid) { mutable.value = TvPhoneApprovalState(TvPhoneStage.Unavailable, failure = TvFailure.InvalidResponse); return }
                    review = r
                    mutable.value = TvPhoneApprovalState(if (clock.elapsedMillis() < expires) TvPhoneStage.Review else TvPhoneStage.Expired,
                        r.device.device_name, r.device.remember_device, r.status, platform = r.device.platform)
                }
            }
        }
    }
    suspend fun decide(approve: Boolean) {
        val start = synchronized(lock) {
            expireReviewIfNeeded()
            val phone = binding ?: return
            val r = review ?: return
            if (mutable.value.stage != TvPhoneStage.Review) return
            val d = TvDecision(uuidV7(clock.epochMillis()), r.status.revision, r.request_digest, r.review_handle, approve)
            decision = d; mutable.value = mutable.value.copy(stage = TvPhoneStage.Submitting, failure = null)
            Triple(epoch, phone, r.status.challenge_id to d)
        }
        val reply = transport.decide(start.second, start.third.first, start.third.second)
        synchronized(lock) {
            if (epoch != start.first || binding != start.second) return
            when (reply) {
                is TvResult.Ok -> settle(reply.value)
                // A refusal answered by the server cannot commit later; only an unanswered or
                // failed exchange leaves the decision unknown.
                is TvResult.Failed -> if (reply.failure in REFUSALS) {
                    review = null; decision = null
                    mutable.value = TvPhoneApprovalState(TvPhoneStage.Unavailable, mutable.value.deviceName, mutable.value.rememberDevice,
                        failure = reply.failure, decisionRefused = true)
                } else {
                    mutable.value = mutable.value.copy(stage = TvPhoneStage.DecisionUnknown, failure = reply.failure, nextActionAtMillis = clock.elapsedMillis() + (reply.retryAfterSeconds ?: 5) * 1000L)
                    expireReviewIfNeeded()
                }
            }
        }
    }
    /** Readback only; a lost decision acknowledgement is never automatically posted again. */
    suspend fun checkDecision() {
        val start = synchronized(lock) {
            expireReviewIfNeeded()
            if (mutable.value.stage != TvPhoneStage.DecisionUnknown || clock.elapsedMillis() < mutable.value.nextActionAtMillis) return
            Triple(epoch, binding ?: return, review?.status?.challenge_id ?: return)
        }
        val reply = transport.decisionStatus(start.second, start.third)
        synchronized(lock) {
            if (epoch != start.first || binding != start.second || mutable.value.stage != TvPhoneStage.DecisionUnknown) return
            expireReviewIfNeeded()
            if (mutable.value.stage != TvPhoneStage.DecisionUnknown) return
            if (reply is TvResult.Ok) settle(reply.value)
            else if (reply is TvResult.Failed) mutable.value = mutable.value.copy(failure = reply.failure, nextActionAtMillis = clock.elapsedMillis() + (reply.retryAfterSeconds ?: 5) * 1000L)
        }
    }
    private fun settle(status: TvStatus) {
        val old = review?.status ?: return
        if (runCatching { status.validate(); require(status.follows(old)) }.isFailure) {
            mutable.value = mutable.value.copy(stage = TvPhoneStage.DecisionUnknown, failure = TvFailure.InvalidResponse); return
        }
        val stage = when (status.state) {
            TvState.Approved, TvState.Issued -> if (decision?.approve == true) TvPhoneStage.Approved else TvPhoneStage.DecisionUnknown
            TvState.Denied -> if (decision?.approve == false) TvPhoneStage.Rejected else TvPhoneStage.DecisionUnknown
            TvState.Expired -> TvPhoneStage.Expired
            TvState.Pending -> TvPhoneStage.DecisionUnknown
            else -> TvPhoneStage.Unavailable
        }
        mutable.value = mutable.value.copy(stage = stage, status = status, failure = null)
    }
    fun tick() = synchronized(lock) { expireReviewIfNeeded() }
    private companion object {
        val REFUSALS = setOf(TvFailure.Denied, TvFailure.NotFound, TvFailure.Conflict, TvFailure.InvalidRequest,
            TvFailure.AuthenticationRequired, TvFailure.RateLimited)
    }
    private fun expireReviewIfNeeded() {
        if (mutable.value.stage in setOf(TvPhoneStage.Review, TvPhoneStage.DecisionUnknown) && clock.elapsedMillis() >= expires) {
            // Closing local recovery does not claim that a prior decision never committed.
            // Fence pending readbacks and drop the old handle/decision without reposting either.
            epoch++; review = null; decision = null
            mutable.value = mutable.value.copy(stage = TvPhoneStage.Expired)
        }
    }
}
