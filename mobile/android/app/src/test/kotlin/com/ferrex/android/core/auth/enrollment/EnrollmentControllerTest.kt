package com.ferrex.android.core.auth.enrollment

import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.tv.TvProofSigner
import kotlinx.coroutines.*
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import java.util.Base64

internal class EnrollmentControllerTest {
    private class Fixture {
        var current = true
        val owner = EnrollmentOwner("http://localhost", id(1), id(2), id(3), id(4), id(5), "login", "key")
        val binding = EnrollmentBinding(owner, object : TvProofSigner {
            override val publicKeyBase64 = "key"
            override fun sign(transcript: ByteArray) = ByteArray(64)
        }) { current }
        val store = MemoryStore()
        var status = EnrollmentStatus(owner.serverId, owner.userId, owner.sessionId, owner.deviceId, true, false, 5,
            pin_policy = PinPolicy(), device_trust_policy = DeviceTrustPolicy())
        var requests = 0; var purposes = mutableListOf<String>(); var reads = mutableListOf<String?>()
        var statusReply: (suspend (String?) -> EnrollmentResult<EnrollmentStatus>)? = null
        var enrollReply: (suspend () -> EnrollmentResult<EnrollmentStatus>)? = null
        var challengeReply: EnrollmentResult<EnrollmentChallenge>? = null
        var clock = 1_000L
        fun operation(state: String, purpose: String = "verify_existing") = EnrollmentOperation(id(6), purpose, state, "2099-01-01T00:00:00Z")
        val transport = object : EnrollmentTransport {
            override suspend fun status(binding: EnrollmentBinding, challengeId: String?): EnrollmentResult<EnrollmentStatus> {
                reads += challengeId; return statusReply?.invoke(challengeId) ?: EnrollmentResult.Ok(status)
            }
            override suspend fun challenge(binding: EnrollmentBinding, purpose: String): EnrollmentResult<EnrollmentChallenge> {
                purposes += purpose
                return challengeReply ?: EnrollmentResult.Ok(EnrollmentChallenge(id(6), Base64.getEncoder().encodeToString(ByteArray(139)),
                    Base64.getEncoder().encodeToString(ByteArray(16)), "2099-01-01T00:00:00Z", status.copy(operation = operation("pending", purpose))))
            }
            override suspend fun enroll(binding: EnrollmentBinding, request: EnrollmentRequest): EnrollmentResult<EnrollmentStatus> {
                check(store.saved?.challengeId == request.challenge_id) // Journal precedes the only POST.
                requests++; return enrollReply?.invoke() ?: EnrollmentResult.Ok(status.copy(trusted = true, operation = operation("succeeded", purposes.last())))
            }
        }
        fun controller(derive: (CharArray, ByteArray) -> String = { _, _ -> "proof" }) = EnrollmentController(transport, store, { clock }, derive).apply { bind(binding) }
    }
    @Test fun existingPinNeverCreatesAndSecretsClearAfterSubmission() = runTest {
        val f = Fixture(); val c = f.controller(); c.open("ABCD1234")
        val pin = "2580".toCharArray(); val confirmation = "unused".toCharArray()
        c.submit(pin, confirmation)
        assertEquals(listOf("verify_existing"), f.purposes); assertEquals(1, f.requests)
        assertTrue(pin.all { it == '\u0000' }); assertTrue(confirmation.all { it == '\u0000' })
        assertEquals(EnrollmentStage.Trusted, c.state.value.stage); assertNull(f.store.saved)
        assertEquals("ABCD1234", c.state.value.code)
    }
    @Test fun absentPinRequiresMatchingPolicyCompliantConfirmationAndUsesAbsentOnlyPurpose() = runTest {
        val f = Fixture(); f.status = f.status.copy(account_has_pin = false, pin_policy = PinPolicy(rejectRepeatedDigits = true, maxConsecutiveIdentical = 2, rejectSequentialDigits = true))
        val c = f.controller(); c.open(null)
        for ((pin, confirm) in listOf("2580" to "2581", "1118" to "1118", "1234" to "1234")) c.submit(pin.toCharArray(), confirm.toCharArray())
        assertTrue(f.purposes.isEmpty())
        c.submit("2580".toCharArray(), "2580".toCharArray())
        assertEquals(listOf("create_if_absent"), f.purposes)
    }
    @Test fun absentPinRaceDoesNotFallBackToReplacementOrSubmitProof() = runTest {
        val f = Fixture(); f.status = f.status.copy(account_has_pin = false)
        f.challengeReply = EnrollmentResult.Failed(409)
        val c = f.controller(); c.open(null); c.submit("2580".toCharArray(), "2580".toCharArray())
        assertEquals(0, f.requests); assertEquals(EnrollmentStage.Unavailable, c.state.value.stage)
        f.status = f.status.copy(account_has_pin = true); c.refresh()
        assertTrue(c.state.value.status!!.account_has_pin)
    }
    @Test fun uncertainPostSurvivesNewControllerAndStatusNeverResendsPin() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Failed() }
        val c = f.controller(); c.open("ABCD1234"); c.submit("2580".toCharArray(), charArrayOf())
        assertEquals(EnrollmentStage.Unknown, c.state.value.stage)
        f.statusReply = { EnrollmentResult.Ok(f.status.copy(operation = f.operation("pending"))) }
        val recreated = f.controller(); recreated.open(null)
        assertEquals("ABCD1234", recreated.state.value.code)
        recreated.bind(f.binding); recreated.open("EFGH5678"); recreated.refresh(); recreated.refresh(plain = true)
        recreated.submit("2580".toCharArray(), charArrayOf())
        assertEquals(1, f.requests); assertEquals("EFGH5678", recreated.state.value.code)
        assertEquals(listOf(null, id(6), id(6), id(6)), f.reads)
        f.statusReply = { EnrollmentResult.Ok(f.status.copy(trusted = true, operation = f.operation("succeeded"))) }
        recreated.refresh(); assertEquals(EnrollmentStage.Trusted, recreated.state.value.stage); assertNull(f.store.saved)
    }
    @Test fun successReceiptCannotOverrideCurrentRevocation() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Ok(f.status.copy(operation = f.operation("succeeded"))) }
        val c = f.controller(); c.open(null); c.submit("2580".toCharArray(), charArrayOf())
        assertEquals(EnrollmentStage.Ready, c.state.value.stage); assertFalse(c.state.value.status!!.trusted)
    }
    @Test fun wrongPinAndLockoutUseCurrentRemainingAttempts() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Ok(f.status.copy(remaining_attempts = 0, locked_until = "2099-01-01T00:00:00Z", operation = f.operation("locked"))) }
        val c = f.controller(); c.open(null); c.submit("9999".toCharArray(), charArrayOf()); c.submit("2580".toCharArray(), charArrayOf())
        assertEquals(1, f.requests); assertEquals(0, c.state.value.status!!.remaining_attempts)
    }
    @Test fun storageAndProofFailuresPreventNetworkSubmission() = runTest {
        val f = Fixture(); val c = f.controller(); c.open(null); f.store.failWrite = true
        c.submit("2580".toCharArray(), charArrayOf()); assertEquals(0, f.requests)
        f.store.failWrite = false
        val broken = f.controller { _, _ -> error("crypto unavailable") }; broken.open(null); broken.submit("2580".toCharArray(), charArrayOf())
        assertEquals(0, f.requests); assertNull(f.store.saved)
    }
    @Test fun staleCompletionCannotTrustReplacementAndRecoveryIsBoundToEveryAuthorityField() = runTest {
        val f = Fixture(); val entered = CompletableDeferred<Unit>(); val release = CompletableDeferred<Unit>()
        f.enrollReply = { entered.complete(Unit); release.await(); EnrollmentResult.Ok(f.status.copy(trusted = true, operation = f.operation("succeeded"))) }
        val c = f.controller(); c.open(null)
        val job = launch { c.submit("2580".toCharArray(), charArrayOf()) }; entered.await()
        c.bind(null); f.current = false; release.complete(Unit); job.join()
        assertEquals(EnrollmentStage.Idle, c.state.value.stage)
        val saved = f.store.saved!!
        val owners = listOf(f.owner.copy(origin = "http://another"), f.owner.copy(serverId = id(10)), f.owner.copy(userId = id(10)),
            f.owner.copy(sessionId = id(10)), f.owner.copy(deviceId = id(10)), f.owner.copy(localDeviceId = id(10)), f.owner.copy(loginGeneration = "other"), f.owner.copy(keyDigest = "other"))
        for (owner in owners) {
            f.store.saved = saved
            val fresh = f.controller(); fresh.bind(EnrollmentBinding(owner, f.binding.signer) { true }); fresh.open(null)
            assertNull(f.store.saved); assertNull(f.reads.last()); assertNotEquals(EnrollmentStage.Trusted, fresh.state.value.stage)
        }
    }
    @Test fun retiredKeyFailureCannotOverwriteReplacementState() = runTest {
        val f = Fixture(); val c = f.controller()
        val signer = object : TvProofSigner {
            override val publicKeyBase64 = "key"
            override fun sign(transcript: ByteArray): ByteArray { c.bind(null); error("retired key") }
        }
        c.bind(EnrollmentBinding(f.owner, signer) { true }); c.open(null)
        c.submit("2580".toCharArray(), charArrayOf())
        assertEquals(EnrollmentStage.Idle, c.state.value.stage); assertEquals(0, f.requests)
    }
    @Test fun missingReceiptRequiresExplicitPlainRefreshAndNeverRetriesSubmission() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Failed() }
        val c = f.controller(); c.open(null); c.submit("2580".toCharArray(), charArrayOf())
        f.statusReply = { id -> if (id != null) EnrollmentResult.Failed(404) else EnrollmentResult.Ok(f.status) }
        c.refresh(); assertTrue(c.state.value.receiptMissing); c.refresh(plain = true)
        assertEquals(EnrollmentStage.Ready, c.state.value.stage); assertNull(f.store.saved); assertEquals(1, f.requests)
    }
    @Test fun rotatedSessionRetainsOnlyCodeAndRequiresFreshStatusAfterPassword() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Failed(403) }
        val c = f.controller(); c.open("ABCD1234"); c.submit("2580".toCharArray(), charArrayOf())
        assertEquals(EnrollmentStage.Password, c.state.value.stage); assertNotNull(f.store.saved)
        val owner = f.owner.copy(sessionId = id(20), loginGeneration = "new-login")
        f.status = f.status.copy(session_id = owner.sessionId)
        val next = f.controller(); next.bind(EnrollmentBinding(owner, f.binding.signer) { true }); next.open(null)
        assertNull(f.reads.last()); assertNull(f.store.saved)
        assertEquals("ABCD1234", next.state.value.code); assertEquals(EnrollmentStage.Ready, next.state.value.stage)
        assertEquals(1, f.requests)
    }
    @Test fun wrongReceiptPurposeFailsClosedAndExpiredProofNeverPosts() = runTest {
        val f = Fixture(); f.enrollReply = { EnrollmentResult.Failed() }
        val c = f.controller(); c.open(null); c.submit("2580".toCharArray(), charArrayOf())
        f.statusReply = { EnrollmentResult.Ok(f.status.copy(trusted = true, operation = f.operation("succeeded", "create_if_absent"))) }
        c.refresh(); assertNotEquals(EnrollmentStage.Trusted, c.state.value.stage); assertNotNull(f.store.saved)
        val g = Fixture(); val expired = g.controller { _, _ -> g.clock = Long.MAX_VALUE; "proof" }
        expired.open(null); expired.submit("2580".toCharArray(), charArrayOf()); assertEquals(0, g.requests)
    }
    private class MemoryStore : EnrollmentStore {
        var saved: EnrollmentRecovery? = null; var failWrite = false
        override fun read() = saved
        override fun write(value: EnrollmentRecovery) { check(!failWrite); saved = value }
        override fun clear() { saved = null }
    }
    companion object { fun id(n: Int) = "00000000-0000-0000-0000-${n.toString().padStart(12, '0')}" }
}
