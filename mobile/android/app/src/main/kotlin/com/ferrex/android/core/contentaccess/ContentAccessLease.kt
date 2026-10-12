package com.ferrex.android.core.contentaccess

import android.os.SystemClock
import com.ferrex.android.core.library.ServerCacheScope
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

internal enum class VerificationFailure {
    MissingV2, Protocol, Nonce, Interval, ServerTime, RoundTrip, Expired, Stale, LegacyClock,
}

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
internal const val MAX_VERIFICATION_RTT_NANOS = 10_000_000_000L

/** Compare exact Instants/Duration before bounded conversion; no epoch-millisecond overflow/truncation. */
internal fun ContentAccessSnapshot.verificationWindow(): Pair<Instant, Instant>? = runCatching {
    if (accountId.isBlank() || serverId.isBlank() || policyRevision <= 0 || corpusRevision <= 0 ||
        permittedLibraryIds.any { it.isBlank() }) return@runCatching null
    val verified = Instant.parse(verifiedAt)
    val expires = Instant.parse(expiresAt)
    val interval = Duration.between(verified, expires)
    if (interval.isZero || interval.isNegative || interval > MAX_VERIFICATION_DURATION) null else verified to expires
}.getOrNull()

/** Explicit offline model: stable server clock, advancing at most 1001/1000 client elapsed time.
 * This is an assumption, not a measured device guarantee. An offline server wall jump
 * cannot be observed. A nonce also cannot authenticate a malicious plaintext transport.
 */
internal fun validateVerification(
    snapshot: ContentAccessSnapshot,
    lease: ContentAccessLeaseWire?,
    leasePresent: Boolean,
    receipt: VerificationRequestReceipt,
    clock: ContentAccessClock,
): VerificationResult {
    fun reject(reason: VerificationFailure) = VerificationResult.Rejected(reason)
    if (!receipt.isCurrent() || receipt.session.sessionKey.isBlank() || receipt.session.loginGeneration.isNullOrBlank() ||
        receipt.session.serverUrl.isBlank() || receipt.session.serverUrl != ServerCacheScope.canonicalizeServerUrl(receipt.session.serverUrl) ||
        snapshot.accountId != receipt.session.accountId) return reject(VerificationFailure.Stale)
    val window = snapshot.verificationWindow() ?: return reject(VerificationFailure.Interval)
    if (!leasePresent) {
        if (receipt.requiresV2) return reject(VerificationFailure.MissingV2)
        val legacyCurrent = runCatching {
            val now = clock.wallInstant()
            now >= window.first && snapshot.currentAt(now.toEpochMilli())
        }.getOrDefault(false)
        if (!legacyCurrent) return reject(VerificationFailure.LegacyClock)
        return VerificationResult.Accepted(ContentAccessVerification.legacy(snapshot, clock, receipt.session, receipt.isSessionCurrent))
    }
    if (lease == null || lease.version != 2) return reject(VerificationFailure.Protocol)
    if (!receipt.nonce.matches(Regex("[0-9a-f]{32}")) || lease.requestNonce != receipt.nonce) return reject(VerificationFailure.Nonce)
    val serverNow = runCatching { Instant.parse(lease.serverNow) }.getOrNull() ?: return reject(VerificationFailure.ServerTime)
    if (serverNow < window.first || serverNow >= window.second) return reject(VerificationFailure.ServerTime)
    val start = receipt.startedAtNanos
    val deadline = runCatching {
        val x = Duration.between(serverNow, window.second).toNanos() // Already positive and bounded by 24h.
        val budget = (x / 1001) * 1000 + ((x % 1001) * 1000) / 1001
        Math.addExact(start, budget)
    }.getOrNull() ?: return reject(VerificationFailure.Expired)
    // Bracket the entire body decode and validation, including deadline arithmetic.
    val received = clock.elapsedRealtimeNanos()
    val rtt = runCatching { Math.subtractExact(received, start) }.getOrNull()
        ?: return reject(VerificationFailure.RoundTrip)
    if (start < 0 || received < 0 || rtt !in 0..MAX_VERIFICATION_RTT_NANOS) return reject(VerificationFailure.RoundTrip)
    if (deadline <= received) return reject(VerificationFailure.Expired)
    if (!receipt.isCurrent()) return reject(VerificationFailure.Stale)
    return VerificationResult.Accepted(ContentAccessVerification.v2(snapshot, clock, receipt, received, deadline))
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
