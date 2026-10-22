package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import java.util.UUID
import java.nio.file.Files
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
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

    @Test fun validatedLegacyScopesSelectOnlyCurrentEnrollmentAndPreserveForeignUnscopedAndOriginalRequests() {
        val directory = temporary.newFolder().toPath()
        val first = ReceiverProcessLease.acquireExclusive(directory)!!
        val a = ReceiverFence(id(), 1, 3); first.record(endpoint, a); first.releaseForTest()
        val foreignEndpoint = endpoint.copy(deviceSessionId = id(), serverAuthSessionId = id())
        val second = ReceiverProcessLease.acquireExclusive(directory)!!
        val b = ReceiverFence(id(), 1, 1); second.record(foreignEndpoint, b)
        val requestId = witness()
        val original = ClosePreviousExecutor(1, requestId, com.ferrex.android.core.companion.CompanionRequestIdentity.timestamp(requestId.value).toString(),
            a.incarnation, a, second.registrationExecutorId(b.incarnation), second.closureProof(second.previous(endpoint)!!, witness()))
        // Historical buggy selection captured this request through a foreign enrollment. Never replay/reconcile it.
        val originalBytes = second.captureClosure(foreignEndpoint, a.incarnation, b.incarnation, original).requestJson
        second.releaseForTest()
        val third = ReceiverProcessLease.acquireExclusive(directory)!!
        val c = ReceiverFence(id(), 1, 1); third.record(endpoint, c); third.releaseForTest()
        val unscoped = ReceiverProcessLease.acquireExclusive(directory)!!
        val u = ReceiverFence(id(), 1, 1); unscoped.record(endpoint, u); unscoped.releaseForTest()
        fun legacy(value: JsonElement): JsonElement = when (value) {
            is JsonObject -> JsonObject(value.filterKeys { it != "deviceSessionId" }.mapValues { legacy(it.value) })
            is JsonArray -> JsonArray(value.map(::legacy))
            else -> value
        }
        Files.newDirectoryStream(directory, "*.json").use { files -> for (file in files)
            Files.write(file, legacy(connectedJson.parseToJsonElement(String(Files.readAllBytes(file), Charsets.UTF_8))).toString().toByteArray(Charsets.UTF_8)) }
        val journalRoot = temporary.newFolder().toPath()
        fun retained(scope: ReceiverExecutionScope) {
            val value = ReceiverJournalSnapshot(scope = scope, sequence = 0, records = emptyList())
            value.validate()
            Files.write(journalRoot.resolve(receiverSha256(connectedJson.encodeToString(scope).toByteArray()) + ".json"), connectedJson.encodeToString(value).toByteArray(Charsets.UTF_8))
        }
        retained(ReceiverExecutionScope(endpoint, a.incarnation, 1))
        retained(ReceiverExecutionScope(foreignEndpoint, b.incarnation, 1))
        retained(ReceiverExecutionScope(endpoint.copy(serverAuthSessionId = id()), c.incarnation, 1))
        val ambiguous = id()
        retained(ReceiverExecutionScope(endpoint, ambiguous, 1))
        retained(ReceiverExecutionScope(foreignEndpoint, ambiguous, 1))
        val corrupt = journalRoot.resolve("unrelated-corrupt-history.json")
        val corruptBytes = "unreadable retained history".toByteArray(Charsets.UTF_8)
        Files.write(corrupt, corruptBytes)
        val current = ReceiverProcessLease.acquireExclusive(directory)!!
        val d = ReceiverFence(id(), 1, 1)
        try {
            current.record(endpoint, d)
            val evidence = runBlocking { ReceiverExecutionFileStore({ journalRoot }).retainedEnrollments(endpoint) }
            assertEquals(mapOf(a.incarnation to endpoint.deviceSessionId, b.incarnation to foreignEndpoint.deviceSessionId,
                c.incarnation to endpoint.deviceSessionId), evidence)
            assertFalse(ambiguous in evidence); assertArrayEquals(corruptBytes, Files.readAllBytes(corrupt))
            current.backfillEnrollments(endpoint, evidence)
            assertEquals(listOf(a.incarnation, c.incarnation), current.closurePredecessors(endpoint, evidence).map { it.registration.incarnation })
            val quarantined = current.predecessors(endpoint).first()
            assertNull(current.closureForEnrollment(endpoint, quarantined, evidence))
            val scopedId = receiverUuidV7(System.currentTimeMillis())
            val fresh = ClosePreviousExecutor(1, scopedId, com.ferrex.android.core.companion.CompanionRequestIdentity.timestamp(scopedId.value).toString(),
                a.incarnation, a, current.registrationExecutorId(d.incarnation), current.closureProof(quarantined.registration, witness()))
            val scoped = current.captureScopedClosure(endpoint, a.incarnation, d.incarnation, fresh, evidence)
            assertEquals(scoped, current.captureScopedClosure(endpoint, a.incarnation, d.incarnation, fresh, evidence))
            assertTrue(runCatching { current.captureScopedClosure(endpoint, a.incarnation, d.incarnation,
                fresh.copy(requestId = receiverUuidV7(System.currentTimeMillis())), evidence) }.isFailure)
            assertEquals(scoped, current.closureForEnrollment(endpoint, current.predecessors(endpoint).first(), evidence))
            val history = current.predecessors(endpoint)
            assertEquals(listOf(a.incarnation, b.incarnation, c.incarnation, u.incarnation), history.map { it.registration.incarnation })
            assertNull(history.last().registration.deviceSessionId) // Unknown provenance stays unknown, never closed.
            assertEquals(foreignEndpoint.deviceSessionId, history[1].registration.deviceSessionId)
            assertEquals(originalBytes, history[0].closure!!.requestJson)
        } finally { current.releaseForTest() }
        val restarted = ReceiverProcessLease.acquireExclusive(directory)!!
        try {
            assertEquals(listOf(a.incarnation, c.incarnation, d.incarnation), restarted.closurePredecessors(endpoint).map { it.registration.incarnation })
            val active = restarted.predecessors(endpoint).first()
            assertEquals(1, active.scopedClosures.size)
            assertEquals(active.scopedClosures.single(), restarted.closureForEnrollment(endpoint, active))
            assertEquals(originalBytes, restarted.predecessors(endpoint).first().closure!!.requestJson)
            assertNull(restarted.predecessors(endpoint).single { it.registration.incarnation == u.incarnation }.registration.deviceSessionId)
        } finally { restarted.releaseForTest() }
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
