package com.ferrex.android.core.auth.tv

import com.ferrex.android.core.api.AuthTokens
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.security.SecureRandom
import java.util.Base64

enum class TvSignInStage { Idle, Creating, CreateUnknown, Waiting, Approved, Redeeming, DeliveryUnknown, AdmissionRequired, Admitting, SignedIn, Cancelling, CancelUnknown, Abandoning, AbandonUnknown, Terminal, Expired, Unavailable }
data class TvSignInState(
    val stage: TvSignInStage = TvSignInStage.Idle, val code: String? = null,
    val status: TvStatus? = null, val failure: TvFailure? = null, val nextPollAtMillis: Long = 0,
) { override fun toString() = "TvSignInState(stage=$stage)" }
/** Root must compare binding atomically with persistence and validate /users/me before admission. */
fun interface TvSessionAdmission {
    suspend fun admit(binding: TvServerBinding, credentials: TvCredentialDelivery): TvAdmissionResult
}
enum class TvAdmissionResult { Accepted, Retryable, Rejected }
class TvCredentialDelivery internal constructor(val tokens: AuthTokens, val deviceId: String) {
    override fun toString() = "TvCredentialDelivery(redacted)"
}

/** In-memory feature owner. Activity detach does not cancel commands. Process death requires a fresh request. */
class TvSignInController(
    private val transport: TvAuthorizationTransport, private val admission: TvSessionAdmission,
    private val clock: TvClock = SystemTvClock,
) {
    private val lock = Any()
    private val mutable = MutableStateFlow(TvSignInState())
    val state: StateFlow<TvSignInState> = mutable.asStateFlow()
    private var binding: TvServerBinding? = null
    // Settlement generation: scope replacement, newer reads and mutations invalidate older replies.
    private var epoch = 0L
    private var signer: TvProofSigner? = null
    private var create: TvCreate? = null
    private var redeem: TvAction? = null
    private var terminal: TvAction? = null
    private var delivery: TvCredentialDelivery? = null
    private var expires = 0L
    private var actionBackoffUntil = 0L

    fun bind(next: TvServerBinding?) = synchronized(lock) {
        if (binding != next) {
            epoch++; binding = next; actionBackoffUntil = 0; signer = null; create = null; redeem = null; terminal = null; delivery = null
            mutable.value = TvSignInState()
        }
    }
    suspend fun start(device: TvDevice, proofSigner: TvProofSigner) {
        val start = synchronized(lock) {
            val server = binding ?: return
            if (clock.elapsedMillis() < actionBackoffUntil) return
            if (mutable.value.stage !in setOf(TvSignInStage.Idle, TvSignInStage.Terminal, TvSignInStage.Expired, TvSignInStage.Unavailable)) return
            epoch++; mutable.value = TvSignInState(TvSignInStage.Creating)
            epoch to server
        }
        val capabilities = transport.capabilities(start.second)
        synchronized(lock) {
            if (!current(start)) return
            if (capabilities is TvResult.Failed) backoff(capabilities)
            if (capabilities !is TvResult.Ok || !capabilities.value.supported(start.second)) {
                mutable.value = TvSignInState(TvSignInStage.Unavailable, failure = (capabilities as? TvResult.Failed)?.failure ?: TvFailure.Unavailable); return
            }
            val request = runCatching {
                require(device.public_key == proofSigner.publicKeyBase64)
                val pollSecret = Base64.getEncoder().encodeToString(ByteArray(32).also { SecureRandom().nextBytes(it) })
                val r = TvCreate(start.second.serverId, uuidV7(clock.epochMillis()), clock.epochMillis().toString(), device, pollSecret, "")
                TvCreate(r.server_id, r.create_id, r.issued_at_ms, device, pollSecret, proofSigner.signature(TvProof.create(r)))
            }.getOrNull()
            if (request == null) { mutable.value = TvSignInState(TvSignInStage.Unavailable, failure = TvFailure.InvalidRequest); return }
            signer = proofSigner; create = request; redeem = null; terminal = null; delivery = null
        }
        submitCreate(start)
    }
    suspend fun retryCreate() {
        val start = synchronized(lock) {
            if (mutable.value.stage != TvSignInStage.CreateUnknown || clock.elapsedMillis() < mutable.value.nextPollAtMillis) return
            epoch++; mutable.value = mutable.value.copy(stage = TvSignInStage.Creating)
            epoch to (binding ?: return)
        }
        submitCreate(start)
    }
    private suspend fun submitCreate(start: Pair<Long, TvServerBinding>) {
        val request = synchronized(lock) { if (!current(start)) return; create ?: return }
        val reply = transport.create(start.second, request)
        synchronized(lock) {
            if (!current(start)) return
            if (reply is TvResult.Failed) {
                backoff(reply)
                mutable.value = TvSignInState(TvSignInStage.CreateUnknown, failure = reply.failure, nextPollAtMillis = clock.elapsedMillis() + (reply.retryAfterSeconds ?: 5) * 1000L); return
            }
            val r = (reply as TvResult.Ok).value
            val valid = runCatching {
                r.status.validate(); require(r.request_digest == TvProof.digest(TvProof.create(request)))
                if (r.status.state == TvState.Pending) require(normalizeTvCode(r.code.orEmpty()) == r.code)
                expires = deadline(r.status, clock)
            }.isSuccess
            if (!valid) { mutable.value = TvSignInState(TvSignInStage.CreateUnknown, failure = TvFailure.InvalidResponse); return }
            mutable.value = TvSignInState(stageFor(r.status), if (r.status.state == TvState.Pending) r.code else null, r.status,
                nextPollAtMillis = clock.elapsedMillis() + r.status.poll_interval_seconds * 1000L)
        }
    }
    suspend fun poll() {
        val start = synchronized(lock) {
            if (mutable.value.stage !in setOf(TvSignInStage.Waiting, TvSignInStage.DeliveryUnknown, TvSignInStage.CancelUnknown, TvSignInStage.AbandonUnknown)) return
            if (clock.elapsedMillis() < mutable.value.nextPollAtMillis) return
            val status = mutable.value.status ?: return
            epoch++ // A later poll or command supersedes this read, even within the same challenge revision.
            mutable.value = mutable.value.copy(nextPollAtMillis = clock.elapsedMillis() + status.poll_interval_seconds * 1000L)
            Triple(epoch to (binding ?: return), status, create ?: return)
        }
        val reply = transport.poll(start.first.second, start.second.challenge_id, TvPoll(start.third.poll_secret))
        synchronized(lock) {
            if (!current(start.first)) return
            if (reply is TvResult.Failed) {
                backoff(reply)
                mutable.value = mutable.value.copy(failure = reply.failure,
                    nextPollAtMillis = maxOf(mutable.value.nextPollAtMillis, clock.elapsedMillis() + (reply.retryAfterSeconds ?: 5) * 1000L)); return
            }
            acceptStatus((reply as TvResult.Ok).value)
        }
    }
    suspend fun redeem() {
        val start = synchronized(lock) {
            if (mutable.value.stage != TvSignInStage.Approved || redeem != null || clock.elapsedMillis() < actionBackoffUntil) return
            val status = mutable.value.status ?: return
            if (clock.elapsedMillis() >= expires) { mutable.value = mutable.value.copy(stage = TvSignInStage.Expired, code = null); return }
            val action = runCatching { signedAction("redeem", status) }.getOrNull() ?: run {
                mutable.value = mutable.value.copy(failure = TvFailure.Unavailable); return
            }
            epoch++; redeem = action; mutable.value = mutable.value.copy(stage = TvSignInStage.Redeeming, code = null)
            Triple(epoch to (binding ?: return), status, action)
        }
        val reply = transport.redeem(start.first.second, start.second.challenge_id, start.third)
        synchronized(lock) {
            if (!current(start.first)) return
            if (reply is TvResult.Failed) { backoff(reply); mutable.value = mutable.value.copy(stage = TvSignInStage.DeliveryUnknown, failure = reply.failure); return }
            val r = (reply as TvResult.Ok).value
            if (!validStatus(r.status) || r.status.state != TvState.Issued) {
                mutable.value = mutable.value.copy(stage = TvSignInStage.DeliveryUnknown, failure = TvFailure.InvalidResponse); return
            }
            mutable.value = mutable.value.copy(status = r.status, stage = TvSignInStage.DeliveryUnknown)
            r.credentials?.let { tokens ->
                if (tokens.accessToken.isNotBlank() && tokens.refreshToken.isNotBlank() && tokens.userId != null) {
                    delivery = TvCredentialDelivery(tokens, create!!.device.device_id)
                    mutable.value = mutable.value.copy(stage = TvSignInStage.AdmissionRequired, failure = null)
                }
            }
        }
        admit()
    }
    suspend fun admit() {
        val start = synchronized(lock) {
            if (mutable.value.stage != TvSignInStage.AdmissionRequired) return
            val server = binding ?: return; val credentials = delivery ?: return
            epoch++; mutable.value = mutable.value.copy(stage = TvSignInStage.Admitting)
            Triple(epoch, server, credentials)
        }
        val result = try { admission.admit(start.second, start.third) }
        catch (cancelled: kotlinx.coroutines.CancellationException) {
            synchronized(lock) { if (epoch == start.first && delivery === start.third) mutable.value = mutable.value.copy(stage = TvSignInStage.AdmissionRequired) }
            throw cancelled
        } catch (_: Exception) { TvAdmissionResult.Retryable }
        synchronized(lock) {
            if (epoch != start.first || binding != start.second || delivery !== start.third) return
            when (result) {
                TvAdmissionResult.Accepted -> { delivery = null; create = null; signer = null; redeem = null; terminal = null; mutable.value = mutable.value.copy(stage = TvSignInStage.SignedIn) }
                TvAdmissionResult.Retryable -> mutable.value = mutable.value.copy(stage = TvSignInStage.AdmissionRequired, failure = TvFailure.Unavailable)
                TvAdmissionResult.Rejected -> { delivery = null; mutable.value = mutable.value.copy(stage = TvSignInStage.DeliveryUnknown, failure = TvFailure.Denied) }
            }
        }
    }
    /** Explicit user action. Never replace an unresolved issued request with a new challenge. */
    suspend fun cancel() = terminalAction(false)
    suspend fun abandon() = terminalAction(true)
    private suspend fun terminalAction(abandon: Boolean) {
        val start = synchronized(lock) {
            val stage = mutable.value.stage
            if (clock.elapsedMillis() < actionBackoffUntil) return
            val allowed = if (abandon) setOf(TvSignInStage.DeliveryUnknown, TvSignInStage.AdmissionRequired, TvSignInStage.AbandonUnknown)
                else setOf(TvSignInStage.Waiting, TvSignInStage.Approved, TvSignInStage.CancelUnknown)
            if (stage !in allowed) return
            val status = mutable.value.status ?: return
            if (abandon && (status.state != TvState.Issued || redeem == null)) return
            val request = if (stage in setOf(TvSignInStage.CancelUnknown, TvSignInStage.AbandonUnknown)) terminal ?: return
                else runCatching { signedAction(if (abandon) "abandon" else "cancel", status) }.getOrNull() ?: run {
                    mutable.value = mutable.value.copy(failure = TvFailure.Unavailable); return
                }
            epoch++; terminal = request
            mutable.value = mutable.value.copy(stage = if (abandon) TvSignInStage.Abandoning else TvSignInStage.Cancelling, code = null)
            Triple(epoch to (binding ?: return), status, request)
        }
        val reply = if (abandon) transport.abandon(start.first.second, start.second.challenge_id, start.third)
            else transport.cancel(start.first.second, start.second.challenge_id, start.third)
        synchronized(lock) {
            if (!current(start.first)) return
            if (reply is TvResult.Failed) backoff(reply)
            if (reply is TvResult.Ok && validStatus(reply.value) && reply.value.state == if (abandon) TvState.Abandoned else TvState.Cancelled) {
                delivery = null; acceptStatus(reply.value)
            } else mutable.value = mutable.value.copy(stage = if (abandon) TvSignInStage.AbandonUnknown else TvSignInStage.CancelUnknown,
                failure = (reply as? TvResult.Failed)?.failure ?: TvFailure.InvalidResponse)
        }
    }
    fun tick() = synchronized(lock) {
        if (mutable.value.stage in setOf(TvSignInStage.Waiting, TvSignInStage.Approved) && clock.elapsedMillis() >= expires) {
            epoch++; mutable.value = mutable.value.copy(stage = TvSignInStage.Expired, code = null)
        }
    }
    private fun backoff(reply: TvResult.Failed) {
        actionBackoffUntil = maxOf(actionBackoffUntil, clock.elapsedMillis() + (reply.retryAfterSeconds ?: 0) * 1000L)
    }
    private fun current(start: Pair<Long, TvServerBinding>) = epoch == start.first && binding == start.second
    private fun signedAction(kind: String, status: TvStatus): TvAction {
        val c = checkNotNull(create)
        val unsigned = TvAction(c.server_id, c.create_id, uuidV7(clock.epochMillis()), status.revision,
            TvProof.digest(TvProof.create(c)), c.poll_secret, "", if (kind == "abandon") redeem?.action_id else null)
        return TvAction(unsigned.server_id, unsigned.create_id, unsigned.action_id, unsigned.expected_revision,
            unsigned.request_digest, unsigned.poll_secret, checkNotNull(signer).signature(TvProof.action(kind, status.challenge_id, unsigned)), unsigned.original_redeem_id)
    }
    private fun validStatus(status: TvStatus) = runCatching {
        status.validate(); require(mutable.value.status?.let { status.follows(it) } == true)
    }.isSuccess
    private fun acceptStatus(status: TvStatus) {
        if (!validStatus(status)) { mutable.value = mutable.value.copy(failure = TvFailure.InvalidResponse); return }
        // An uncertain redeem/cancel/abandon never becomes a new mutation merely from a pending/approved read.
        expires = minOf(expires, deadline(status, clock))
        val unresolved = mutable.value.stage in setOf(TvSignInStage.DeliveryUnknown, TvSignInStage.CancelUnknown, TvSignInStage.AbandonUnknown)
        val stage = if (unresolved && status.state in setOf(TvState.Pending, TvState.Approved)) mutable.value.stage else stageFor(status)
        mutable.value = mutable.value.copy(stage = stage, status = status, code = if (status.state == TvState.Pending && !unresolved) mutable.value.code else null,
            failure = null, nextPollAtMillis = clock.elapsedMillis() + status.poll_interval_seconds * 1000L)
    }
    private fun stageFor(status: TvStatus) = when (status.state) {
        TvState.Pending -> TvSignInStage.Waiting
        TvState.Approved -> TvSignInStage.Approved
        TvState.Issued -> TvSignInStage.DeliveryUnknown
        else -> TvSignInStage.Terminal
    }
}
