package com.ferrex.android.core.contentaccess

import com.ferrex.presentation.core.VerificationFailure
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant

internal class LeaseTestClock(
    @Volatile var wall: Instant = Instant.parse("2026-10-12T00:00:00Z"),
    @Volatile var elapsed: Long = 100L,
) : ContentAccessClock {
    override fun wallInstant() = wall
    override fun elapsedRealtimeNanos() = elapsed
}

internal fun leaseTestSnapshot(account: String = "account", nanos: Long = 20_000_000_000L) =
    ContentAccessSnapshot(account, "server", 1, 1, listOf("library"),
        "2026-10-12T12:00:00.123456789Z", Instant.parse("2026-10-12T12:00:00.123456789Z").plusNanos(nanos).toString())

internal fun leaseTestState(clock: LeaseTestClock, snapshot: ContentAccessSnapshot = leaseTestSnapshot(),
                            server: String = "https://server.test", sessionKey: String = "session",
                            loginGeneration: String? = "login", start: Long = clock.elapsed,
                            fence: () -> Boolean = { true }): ContentAccessState {
    val identity = ContentAccessSessionIdentity(server, snapshot.accountId, sessionKey, loginGeneration)
    val nonce = "0123456789abcdef0123456789abcdef"
    val receipt = VerificationRequestReceipt(nonce, start, identity, false, fence)
    val result = admitVerification(snapshot, ContentAccessLeaseWire(2, nonce, snapshot.verifiedAt), true, receipt, clock)
    val proof = (result as VerificationResult.Accepted).verification.bind(1)
    return ContentAccessState(server, snapshot.accountId, snapshot, 1, proof, sessionKey, loginGeneration, true)
}

/** The host side of the shared validator (D6); its semantics are the Rust fixtures, replayed in the parity test. */
class ContentAccessLeaseTest {
    private val nonce = "0123456789abcdef0123456789abcdef"
    private fun result(identity: ContentAccessSessionIdentity, clock: LeaseTestClock = LeaseTestClock(), start: Long = clock.elapsed) =
        admitVerification(leaseTestSnapshot(), ContentAccessLeaseWire(2, nonce, leaseTestSnapshot().verifiedAt), true,
            VerificationRequestReceipt(nonce, start, identity, false, { true }), clock)
    private fun rejected(result: VerificationResult, reason: VerificationFailure) =
        assertEquals(reason, (result as VerificationResult.Rejected).reason)

    @Test fun malformedSessionIdentityIsStaleAndNegativeReadingsAreBadRoundTrips() {
        assertTrue(result(ContentAccessSessionIdentity("https://server.test", "account", "session", "login")) is VerificationResult.Accepted)
        rejected(result(ContentAccessSessionIdentity("https://server.test", "account", " ", "login")), VerificationFailure.STALE)
        rejected(result(ContentAccessSessionIdentity("https://server.test", "account", "session", null)), VerificationFailure.STALE)
        rejected(result(ContentAccessSessionIdentity("", "account", "session", "login")), VerificationFailure.STALE)
        rejected(result(ContentAccessSessionIdentity("https://SERVER.test/", "account", "session", "login")), VerificationFailure.STALE)
        val identity = ContentAccessSessionIdentity("https://server.test", "account", "session", "login")
        rejected(result(identity, LeaseTestClock(elapsed = -1), start = -1), VerificationFailure.ROUND_TRIP)
        rejected(result(identity, start = -1), VerificationFailure.ROUND_TRIP)
    }

    @Test fun wallJumpsCannotExtendLeaseAndSleepExpiryCannotResurrect() {
        val clock = LeaseTestClock()
        val state = leaseTestState(clock)
        clock.wall = Instant.MIN
        assertNotNull(state.currentGrant())
        clock.wall = Instant.MAX
        assertNotNull(state.currentGrant())
        clock.elapsed += 20_000_000_000L // Deep sleep advances elapsed time without an uptime timer.
        assertNull(state.currentGrant())
        clock.elapsed = 100
        assertNull(state.currentGrant())
        assertNull(state.copy(verification = null).currentGrant()) // No persisted/reconstructed proof.
    }

    @Test fun rollbackAndEveryCapturedIdentityFenceCloseTheLease() {
        val clock = LeaseTestClock()
        var active = true
        val state = leaseTestState(clock, fence = { active })
        assertNull(state.copy(epoch = 2).currentGrant())
        assertNull(state.copy(sessionKey = "replacement").currentGrant())
        assertNull(state.copy(loginGeneration = "replacement").currentGrant())
        assertNull(state.copy(snapshot = state.snapshot!!.copy(corpusRevision = 2)).currentGrant())
        active = false
        assertNull(state.currentGrant())
        active = true
        clock.elapsed--
        assertNull(state.currentGrant())
        clock.elapsed = 100
        assertNull(state.currentGrant())
    }
}
