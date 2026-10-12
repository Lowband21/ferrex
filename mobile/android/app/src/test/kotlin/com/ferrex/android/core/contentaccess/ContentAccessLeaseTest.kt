package com.ferrex.android.core.contentaccess

import org.junit.Assert.*
import org.junit.Test
import java.math.BigInteger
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
    val result = validateVerification(snapshot, ContentAccessLeaseWire(2, nonce, snapshot.verifiedAt), true, receipt, clock)
    val proof = (result as VerificationResult.Accepted).verification.bind(1)
    return ContentAccessState(server, snapshot.accountId, snapshot, 1, proof, sessionKey, loginGeneration, true)
}

class ContentAccessLeaseTest {
    private val nonce = "0123456789abcdef0123456789abcdef"
    private val identity = ContentAccessSessionIdentity("https://server.test", "account", "session", "login")
    private fun result(snapshot: ContentAccessSnapshot = leaseTestSnapshot(), clock: LeaseTestClock = LeaseTestClock(),
                       start: Long = clock.elapsed, sample: String = snapshot.verifiedAt,
                       echo: String = nonce, version: Int = 2, present: Boolean = true,
                       required: Boolean = false, current: () -> Boolean = { true }) =
        validateVerification(snapshot, if (present) ContentAccessLeaseWire(version, echo, sample) else null, present,
            VerificationRequestReceipt(nonce, start, identity, required, current), clock)
    private fun rejected(result: VerificationResult, reason: VerificationFailure) =
        assertEquals(reason, (result as VerificationResult.Rejected).reason)

    @Test fun exactDurationAndNineDigitOrderingAreValidatedBeforeConversion() {
        val v = Instant.parse(leaseTestSnapshot().verifiedAt)
        assertNotNull(leaseTestSnapshot(nanos = 1).verificationWindow())
        assertTrue(result(leaseTestSnapshot(nanos = 86_400_000_000_000L)) is VerificationResult.Accepted)
        rejected(result(leaseTestSnapshot(nanos = 86_400_000_000_001L)), VerificationFailure.Interval)
        rejected(result(leaseTestSnapshot(nanos = 0)), VerificationFailure.Interval)
        rejected(result(leaseTestSnapshot(nanos = -1)), VerificationFailure.Interval)
        rejected(result(sample = v.minusNanos(1).toString()), VerificationFailure.ServerTime)
        rejected(result(sample = leaseTestSnapshot().expiresAt), VerificationFailure.ServerTime)
        rejected(result(leaseTestSnapshot().copy(expiresAt = Instant.MAX.toString())), VerificationFailure.Interval)
        rejected(result(leaseTestSnapshot().copy(verifiedAt = "bad")), VerificationFailure.Interval)
        rejected(result(leaseTestSnapshot().copy(policyRevision = 0)), VerificationFailure.Interval)
    }

    @Test fun rationalDeadlineMatchesBigIntegerOracleAtEveryBoundary() {
        for (nanos in listOf(1L, 1000L, 1001L, 1002L, 1_000_000_001L, 86_400_000_000_000L)) {
            val clock = LeaseTestClock()
            val snapshot = leaseTestSnapshot(nanos = nanos)
            val budget = BigInteger.valueOf(nanos).multiply(BigInteger.valueOf(1000))
                .divide(BigInteger.valueOf(1001)).longValueExact()
            if (budget == 0L) { rejected(result(snapshot, clock), VerificationFailure.Expired); continue }
            val state = leaseTestState(clock, snapshot)
            clock.elapsed = 100 + budget - 1
            assertNotNull(state.currentGrant())
            clock.elapsed++
            assertNull(state.currentGrant())
        }
    }

    @Test fun fullRoundTripIsChargedAndTenSecondLimitIsInclusive() {
        val clock = LeaseTestClock(elapsed = MAX_VERIFICATION_RTT_NANOS)
        val state = leaseTestState(clock, start = 0)
        val budget = 20_000_000_000L / 1001 * 1000 + (20_000_000_000L % 1001 * 1000) / 1001
        assertEquals((budget - clock.elapsed) / 1_000_000, state.remainingValidityMillis())
        assertTrue(result(clock = clock, start = 0) is VerificationResult.Accepted)
        clock.elapsed++
        rejected(result(clock = clock, start = 0), VerificationFailure.RoundTrip)
        rejected(result(clock = LeaseTestClock(elapsed = 99), start = 100), VerificationFailure.RoundTrip)
        rejected(result(clock = LeaseTestClock(elapsed = -1), start = -1), VerificationFailure.RoundTrip)
        rejected(result(clock = LeaseTestClock(elapsed = Long.MAX_VALUE), start = 0), VerificationFailure.RoundTrip)
        rejected(result(clock = LeaseTestClock(elapsed = Long.MAX_VALUE - 1)), VerificationFailure.Expired)
        rejected(result(leaseTestSnapshot(nanos = 1001), LeaseTestClock(elapsed = 1000), start = 0), VerificationFailure.Expired)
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

    @Test fun nonceProtocolAndStrictLegacyNeverManufactureV2Validity() {
        rejected(result(echo = "fedcba9876543210fedcba9876543210"), VerificationFailure.Nonce)
        rejected(result(version = 3), VerificationFailure.Protocol)
        rejected(result(current = { false }), VerificationFailure.Stale)
        rejected(result(present = false, required = true), VerificationFailure.MissingV2)
        rejected(result(present = false), VerificationFailure.LegacyClock) // Device wall is hours behind.
        val snapshot = leaseTestSnapshot()
        val clock = LeaseTestClock(wall = Instant.parse(snapshot.verifiedAt).plusNanos(1))
        val accepted = result(snapshot, clock, present = false) as VerificationResult.Accepted
        assertFalse(accepted.verification.isV2)
        rejected(result(snapshot, clock, sample = "bad"), VerificationFailure.ServerTime)
        val receipt = VerificationRequestReceipt(nonce, 100, identity, false, { true })
        rejected(validateVerification(snapshot, null, true, receipt, clock), VerificationFailure.Protocol)
    }
}
