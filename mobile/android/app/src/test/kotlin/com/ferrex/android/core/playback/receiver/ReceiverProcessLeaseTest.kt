package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import java.util.UUID
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ReceiverProcessLeaseTest {
    @get:Rule val temporary = TemporaryFolder()
    private fun id() = WireUuid(UUID.randomUUID().toString())
    private fun witness() = WireUuid(UUID((System.currentTimeMillis() shl 16) or 0x7000, Long.MIN_VALUE or 7).toString())
    private val endpoint = ReceiverEndpointIdentity("https://fixture.test", id(), id(), id(), id(), id(), id())

    @Test fun anotherExecutorCannotClaimClosureUntilTheOriginalOsLeaseIsReleased() {
        val directory = temporary.newFolder().toPath()
        val old = ReceiverProcessLease.acquireExclusive(directory)!!
        val expected = ReceiverFence(id(), 7, 8)
        old.record(endpoint, expected)
        assertNull(old.previous(endpoint))
        assertNull(ReceiverProcessLease.acquireExclusive(directory))
        old.releaseForTest()
        val replacement = ReceiverProcessLease.acquireExclusive(directory)!!
        try {
            val previous = replacement.previous(endpoint)!!
            assertEquals(old.registrationExecutorId(expected.incarnation), previous.executorInstanceId)
            assertEquals(expected, previous.expected)
            val proof = replacement.closureProof(previous, witness())
            assertEquals(old.registrationExecutorId(expected.incarnation), proof.terminatedExecutorInstanceId)
            assertEquals(replacement.exclusiveLockId, proof.exclusiveLockId)
            replacement.record(endpoint, expected.copy(incarnation = id(), localGeneration = 1))
            assertEquals(previous, replacement.previous(endpoint))
            assertNull(ReceiverProcessLease.acquireExclusive(directory))
        } finally { replacement.releaseForTest() }
    }
    @Test fun interruptedSecondStartupAndLostClosureAcknowledgementRetainEveryUnretiredPredecessorAndOriginalBytes() {
        val directory = temporary.newFolder().toPath()
        val first = ReceiverProcessLease.acquireExclusive(directory)!!
        val a = ReceiverFence(id(), 1, 3); first.record(endpoint, a); first.releaseForTest()
        val second = ReceiverProcessLease.acquireExclusive(directory)!!
        val original = second.predecessors(endpoint).single().registration
        val b = ReceiverFence(id(), 1, 1); second.record(endpoint, b)
        val requestId = witness(); val issuedAt = com.ferrex.android.core.companion.CompanionRequestIdentity.timestamp(requestId.value).toString()
        val request = ClosePreviousExecutor(1, requestId, issuedAt, a.incarnation, a, second.registrationExecutorId(b.incarnation),
            second.closureProof(original, witness()))
        val attempted = second.captureClosure(endpoint, a.incarnation, b.incarnation, request)
        second.releaseForTest() // The server may have committed this exact attempt; no acknowledgement was forced.
        val third = ReceiverProcessLease.acquireExclusive(directory)!!
        try {
            val retained = third.predecessors(endpoint)
            assertEquals(setOf(a.incarnation, b.incarnation), retained.map { it.registration.incarnation }.toSet())
            assertEquals(attempted, retained.single { it.registration.incarnation == a.incarnation }.closure)
            third.record(endpoint, ReceiverFence(id(), 1, 1))
            assertEquals(attempted.requestJson, third.predecessors(endpoint).first().closure!!.requestJson)
            assertTrue(runCatching { third.captureClosure(endpoint, a.incarnation, id(), request.copy(requestId = witness())) }.isFailure)
            third.retire(endpoint, a.incarnation, ExecutorClosureFacts(true, true, true, 1))
            assertEquals(listOf(b.incarnation), third.predecessors(endpoint).map { it.registration.incarnation })
        } finally { third.releaseForTest() }
    }

    @Test fun linkedClosureRequiresExplicitFenceAndSurvivesTheNextCrashWithOriginalDeathEvidence() {
        val directory = temporary.newFolder().toPath()
        val first = ReceiverProcessLease.acquireExclusive(directory)!!
        val a = ReceiverFence(id(), 1, 3); first.record(endpoint, a); first.releaseForTest()
        val second = ReceiverProcessLease.acquireExclusive(directory)!!
        val old = second.predecessors(endpoint).single().registration
        val b = ReceiverFence(id(), 1, 1); second.record(endpoint, b)
        fun time(value: WireUuid) = com.ferrex.android.core.companion.CompanionRequestIdentity.timestamp(value.value).toString()
        val requestId = witness()
        val original = ClosePreviousExecutor(1, requestId, time(requestId), a.incarnation, a,
            second.registrationExecutorId(b.incarnation), second.closureProof(old, witness()))
        second.captureClosure(endpoint, a.incarnation, b.incarnation, original); second.releaseForTest()
        val third = ReceiverProcessLease.acquireExclusive(directory)!!
        val c = ReceiverFence(id(), 1, 1); third.record(endpoint, c)
        val reconcileId = witness()
        val reconciliation = ReconcileExecutorClosure(reconcileId, time(reconcileId), b.incarnation, original, null)
        third.captureReconciliation(endpoint, a.incarnation, c.incarnation, reconciliation)
        val linkedId = witness()
        val proof = original.proof as ExecutorClosureProof.ExclusiveProcessLock
        val linked = original.copy(requestId = linkedId, issuedAt = time(linkedId),
            executorInstanceId = third.registrationExecutorId(c.incarnation),
            proof = proof.copy(exclusiveLockId = third.exclusiveLockId))
        assertTrue(runCatching { third.captureLinkedClosure(endpoint, a.incarnation, c.incarnation, linked) }.isFailure)
        third.confirmReconciliationFence(endpoint, a.incarnation, reconcileId)
        third.captureLinkedClosure(endpoint, a.incarnation, c.incarnation, linked)
        third.releaseForTest()
        val fourth = ReceiverProcessLease.acquireExclusive(directory)!!
        try {
            val retained = fourth.predecessors(endpoint).single { it.registration.incarnation == a.incarnation }
            assertEquals(original, retained.closure!!.request())
            assertEquals(linked, retained.latestClosure()!!.request())
            assertTrue(retained.reconciliations.single().fenced)
            assertEquals(proof.witnessId, (retained.latestClosure()!!.request().proof as ExecutorClosureProof.ExclusiveProcessLock).witnessId)
            assertEquals(setOf(a.incarnation, b.incarnation, c.incarnation), fourth.predecessors(endpoint).map { it.registration.incarnation }.toSet())
        } finally { fourth.releaseForTest() }
    }

    @Test fun sameProcessNewIncarnationGetsADistinctStableRegistrationWithoutAFalseTerminationProof() {
        val directory = temporary.newFolder().toPath()
        val lease = ReceiverProcessLease.acquireExclusive(directory)!!
        try {
            val first = ReceiverFence(id(), 1, 1); lease.record(endpoint, first)
            val firstId = lease.registrationExecutorId(first.incarnation)
            val next = ReceiverFence(id(), 1, 1); lease.record(endpoint, next)
            assertNotEquals(firstId, lease.registrationExecutorId(next.incarnation))
            assertEquals(firstId, lease.registrationExecutorId(first.incarnation))
            val previous = lease.predecessors(endpoint).single().registration
            assertEquals(lease.processInstanceId, previous.processInstanceId)
            assertTrue(runCatching { lease.closureProof(previous, witness()) }.isFailure)
        } finally { lease.releaseForTest() }
    }

    @Test fun graphsInOneProcessReuseTheSameExecutorIdentityAcrossNativeGenerations() {
        val directory = temporary.newFolder().toPath()
        val first = ReceiverProcessLease.acquire(directory)!!
        try {
            assertSame(first, ReceiverProcessLease.acquire(directory))
            val incarnation = id()
            first.record(endpoint, ReceiverFence(incarnation, 1, 1))
            first.record(endpoint, ReceiverFence(incarnation, 2, 9))
            assertSame(first, ReceiverProcessLease.acquire(directory))
            assertNull(first.previous(endpoint))
        } finally { first.releaseForTest() }
    }
}
