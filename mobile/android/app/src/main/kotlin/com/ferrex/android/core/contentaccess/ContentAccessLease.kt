package com.ferrex.android.core.contentaccess

import android.os.SystemClock
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.presentation.core.AccessGrant
import com.ferrex.presentation.core.AccessSnapshot
import com.ferrex.presentation.core.AccessVerdict
import com.ferrex.presentation.core.LeaseReply
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.RequestReceipt
import com.ferrex.presentation.core.SessionCheck
import com.ferrex.presentation.core.VerificationFailure
import com.ferrex.presentation.ffi.validateAccessVerification
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.time.Duration
import java.time.Instant
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

internal interface ContentAccessClock {
    fun wallInstant(): Instant
    fun elapsedRealtimeNanos(): Long
}

internal object AndroidContentAccessClock : ContentAccessClock {
    override fun wallInstant(): Instant = Instant.now()
    override fun elapsedRealtimeNanos(): Long = SystemClock.elapsedRealtimeNanos()
}

@Serializable
internal data class ContentAccessLeaseWire(
    val version: Int,
    @SerialName("request_nonce") val requestNonce: String,
    @SerialName("server_now") val serverNow: String,
)

internal data class ContentAccessSessionIdentity(
    val serverUrl: String,
    val accountId: String,
    val sessionKey: String,
    val loginGeneration: String?,
)

internal data class VerificationRequestReceipt(
    val nonce: String,
    val startedAtNanos: Long,
    val session: ContentAccessSessionIdentity,
    val requiresV2: Boolean,
    // Only lock-free flow/atomic/volatile reads. Never acquire the auth monitor
    // while ContentAccessAuthority holds its lock (auth -> authority is existing order).
    val isCurrent: () -> Boolean,
    val isSessionCurrent: () -> Boolean = isCurrent,
)

internal sealed interface VerificationResult {
    data class Accepted(val verification: ContentAccessVerification) : VerificationResult
    data class Rejected(val reason: VerificationFailure) : VerificationResult
}

/** Process memory only; the private constructor prevents decoding or restoring a lease. */
class ContentAccessVerification private constructor(
    internal val snapshot: ContentAccessSnapshot,
    internal val session: ContentAccessSessionIdentity?,
    private val clock: ContentAccessClock,
    private val receivedAtNanos: Long?,
    private val deadlineNanos: Long?,
    private val fence: () -> Boolean,
    private val authorityEpoch: Long? = null,
) {
    private val closed = AtomicBoolean(false)
    private val latestElapsed = AtomicLong(receivedAtNanos ?: 0L)
    val isV2: Boolean get() = deadlineNanos != null

    internal fun current(state: ContentAccessState): Boolean {
        if (authorityEpoch != state.epoch || state.snapshot != snapshot || !fence()) return false
        if (session != null && (state.serverUrl != session.serverUrl || state.userId != session.accountId ||
                state.sessionKey != session.sessionKey || state.loginGeneration != session.loginGeneration)) return false
        return remainingNanos() > 0
    }

    internal fun bind(epoch: Long) = ContentAccessVerification(snapshot, session, clock, receivedAtNanos, deadlineNanos, fence, epoch)

    private fun remainingNanos(): Long = runCatching {
        if (!fence()) return@runCatching 0L
        if (deadlineNanos != null) {
            if (closed.get()) return@runCatching 0L
            while (true) {
                if (closed.get()) return@runCatching 0L
                val previous = latestElapsed.get()
                val now = clock.elapsedRealtimeNanos()
                if (now < previous || now >= deadlineNanos) {
                    closed.set(true)
                    return@runCatching 0L
                }
                if (latestElapsed.compareAndSet(previous, now)) return@runCatching Math.subtractExact(deadlineNanos, now)
            }
            @Suppress("UNREACHABLE_CODE")
            0L
        } else {
            val window = snapshot.verificationWindow() ?: return@runCatching 0L
            val now = clock.wallInstant()
            if (now < window.first || !snapshot.currentAt(now.toEpochMilli())) 0L
            else Duration.between(now, Instant.ofEpochMilli(window.second.toEpochMilli())).toNanos()
        }
    }.getOrDefault(0L)

    internal fun remainingMillis(state: ContentAccessState): Long {
        if (!current(state)) return 0L
        val remaining = remainingNanos()
        return if (remaining <= 0L) 0L else (remaining / 1_000_000L).coerceAtLeast(1L)
    }

    internal companion object {
        fun legacy(snapshot: ContentAccessSnapshot, clock: ContentAccessClock,
                   session: ContentAccessSessionIdentity? = null, fence: () -> Boolean = { true }) =
            ContentAccessVerification(snapshot, session, clock, null, null, fence)

        fun v2(snapshot: ContentAccessSnapshot, clock: ContentAccessClock,
               receipt: VerificationRequestReceipt, received: Long, deadline: Long) =
            ContentAccessVerification(snapshot, receipt.session, clock, received, deadline, receipt.isSessionCurrent)
    }
}

internal val MAX_VERIFICATION_DURATION: Duration = Duration.ofHours(24)

/** Compare exact Instants/Duration before bounded conversion; no epoch-millisecond overflow/truncation. */
internal fun ContentAccessSnapshot.verificationWindow(): Pair<Instant, Instant>? = runCatching {
    if (accountId.isBlank() || serverId.isBlank() || policyRevision <= 0 || corpusRevision <= 0 ||
        permittedLibraryIds.any { it.isBlank() }) return@runCatching null
    val verified = Instant.parse(verifiedAt)
    val expires = Instant.parse(expiresAt)
    val interval = Duration.between(verified, expires)
    if (interval.isZero || interval.isNegative || interval > MAX_VERIFICATION_DURATION) null else verified to expires
}.getOrNull()

/** The shared Rust validator (D6) judges the response; the host reads its clocks after decoding and
 * builds the verification. Rust time is microseconds: a deadline is rounded up to a whole one. */
internal fun admitVerification(
    snapshot: ContentAccessSnapshot,
    lease: ContentAccessLeaseWire?,
    leasePresent: Boolean,
    receipt: VerificationRequestReceipt,
    clock: ContentAccessClock,
): VerificationResult {
    val received = clock.elapsedRealtimeNanos()
    // Unsigned host time cannot carry a negative reading; Android judged one a bad round trip.
    if (receipt.startedAtNanos < 0 || received < 0) return VerificationResult.Rejected(VerificationFailure.ROUND_TRIP)
    val session = receipt.session
    val current = receipt.isCurrent() && session.sessionKey.isNotBlank() && !session.loginGeneration.isNullOrBlank() &&
        session.serverUrl.isNotBlank() && session.serverUrl == ServerCacheScope.canonicalizeServerUrl(session.serverUrl)
    val verdict = validateAccessVerification(
        AccessSnapshot(snapshot.accountId, snapshot.serverId, snapshot.policyRevision, snapshot.corpusRevision,
            snapshot.permittedLibraryIds, snapshot.verifiedAt, snapshot.expiresAt),
        when {
            !leasePresent -> LeaseReply.Absent
            lease == null -> LeaseReply.Null
            else -> LeaseReply.Lease(lease.version.toLong(), lease.requestNonce, lease.serverNow)
        },
        RequestReceipt(receipt.nonce, (receipt.startedAtNanos / 1_000L).toULong(), receipt.requiresV2),
        SessionCheck(session.accountId, current),
        Now((received / 1_000L).toULong(), clock.wallInstant().toEpochMilli()),
    )
    return when (verdict) {
        is AccessVerdict.Rejected -> VerificationResult.Rejected(verdict.reason)
        is AccessVerdict.Accepted -> VerificationResult.Accepted(when (val grant = verdict.grant) {
            is AccessGrant.Lease -> ContentAccessVerification.v2(snapshot, clock, receipt, received,
                Math.multiplyExact(grant.deadlineMonoUs.toLong(), 1_000L))
            is AccessGrant.Legacy -> ContentAccessVerification.legacy(snapshot, clock, receipt.session, receipt.isSessionCurrent)
        })
    }
}

/** One decision for gate, route restore, disk/cache checks and expiry scheduling. */
fun ContentAccessState.currentGrant(legacyWallNowMillis: Long = System.currentTimeMillis()): ContentAccessSnapshot? {
    val grant = snapshot ?: return null
    if (serverUrl != ServerCacheScope.canonicalizeServerUrl(serverUrl ?: return null) || userId != grant.accountId) return null
    val proof = verification
    return grant.takeIf {
        if (proof != null) proof.current(this)
        else !v2Established && it.currentAt(legacyWallNowMillis)
    }
}

fun ContentAccessState.remainingValidityMillis(legacyWallNowMillis: Long = System.currentTimeMillis()): Long {
    val grant = currentGrant(legacyWallNowMillis) ?: return 0L
    verification?.let { return it.remainingMillis(this) }
    return runCatching {
        Duration.between(Instant.ofEpochMilli(legacyWallNowMillis), Instant.parse(grant.expiresAt)).toMillis().coerceAtLeast(1L)
    }.getOrDefault(0L)
}
