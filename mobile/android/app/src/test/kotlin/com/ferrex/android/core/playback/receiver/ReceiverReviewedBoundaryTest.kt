@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test

private class ReviewStore : ReceiverExecutionStore {
    var snapshot = ReceiverJournalSnapshot(scope = rxScope(), sequence = 0, records = emptyList())
    var readGate: CompletableDeferred<Unit>? = null
    override suspend fun read(scope: ReceiverExecutionScope): ReceiverJournalSnapshot {
        readGate?.await()
        return snapshot.copy(scope = scope)
    }
    override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal {
        val previous = snapshot.records.find { it.executionId == record.executionId }
        val admitted = mergeReceiverRecord(previous, record)
        snapshot = snapshot.copy(scope = record.scope, sequence = snapshot.sequence + 1,
            executorInstanceId = record.executorInstanceId, lastDispatchSequence = record.dispatchSequence,
            records = snapshot.records.filterNot { it.executionId == record.executionId } + admitted)
        return ReceiverJournalSeal(snapshot, "review-fixture-seal")
    }
    override suspend fun seal(scope: ReceiverExecutionScope) = ReceiverJournalSeal(read(scope), "review-fixture-seal")
}
private fun facts(endpoint: ReceiverEndpointIdentity = rxEndpoint()) = ReceiverEnrollmentFacts(endpoint,
    ReceiverPresence(rxId(8), endpoint.deviceSessionId, endpoint.clientDeviceId, "Fixture", ReceiverPlatform.AndroidPhone,
        2, "2026-10-14T08:01:00Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T08:00:00Z")

class ReceiverReviewedBoundaryTest {
    @Test fun immediateEnrollmentCollectorJoinsTheCompletedDrainHandoff() = runTest {
        val store = ReviewStore(); val native = GateNativePort()
        val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}, { scope, _ ->
            ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
        })
        supervisor.publish(rxEndpoint()); assertTrue(supervisor.enroll(facts()))
        supervisor.localMutation(1); runCurrent()
        assertTrue(supervisor.state.value is ReceiverAuthorityState.Draining)
        val reenrolled = backgroundScope.async(UnconfinedTestDispatcher(testScheduler)) {
            supervisor.state.first { it is ReceiverAuthorityState.EnrollmentRequired }
            supervisor.enroll(facts().copy(controlEpoch = 5, localSequence = 4, settledLocalIntentSequence = 1))
        }
        assertFalse(reenrolled.isCompleted)
        native.barrier.complete(Unit); runCurrent()
        assertTrue(reenrolled.await())
        assertEquals(5L, (supervisor.state.value as ReceiverAuthorityState.Enrolled).facts.controlEpoch)
    }

    @Test fun delayedFailedEnrollmentCannotOverwriteReplacementEndpointState() = runTest {
        val store = ReviewStore()
        val original = rxEnvelope()
        store.snapshot = store.snapshot.copy(executorInstanceId = rxId(14), lastDispatchSequence = 1,
            records = listOf(ReceiverExecutionRecord(original.scope, original.permit.operationId, original.permit.executionId,
                original.originalJson, original.payloadDigest, original.authorizationJson, rxId(14), 1, 1, ReceiverExecutionStage.Unknown)))
        val gate = CompletableDeferred<Unit>(); store.readGate = gate
        val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}, { scope, _ ->
            ReceiverNativeExecutor(scope, store, GateNativePort(scope), backgroundScope, { true }, { 100 })
        })
        supervisor.publish(rxEndpoint())
        val oldEnrollment = async { supervisor.enroll(facts()) }; runCurrent()
        val replacement = rxEndpoint(16)
        supervisor.publish(replacement)
        assertEquals(replacement, (supervisor.state.value as ReceiverAuthorityState.EnrollmentRequired).endpoint)
        gate.complete(Unit); runCurrent()
        assertFalse(oldEnrollment.await())
        assertEquals(replacement, (supervisor.state.value as ReceiverAuthorityState.EnrollmentRequired).endpoint)
        assertNull(supervisor.currentExecutor())
    }

    @Test fun baselineSnapshotCannotBecomeObservedEvenWithAPausedEffect() = runTest {
        val store = ReviewStore(); val native = GateNativePort()
        val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
        assertTrue(executor.initialize())
        val result = executor.enqueue(rxEnvelope()); runCurrent()
        native.effect.complete(ReceiverObservedPacket(rxId(12), effect = ObservedEffect.PlaybackState(false), snapshot = rxSnapshot(paused = true)))
        runCurrent()
        assertTrue(runCatching { result.await() }.isFailure)
        assertEquals(ReceiverExecutionStage.Unknown, store.snapshot.records.single().stage)
        assertNull(store.snapshot.records.single().observedPacketJson)
    }

    @Test fun seekRequiresActualNewEventAtTheRequestedOffsetAndStableRuntimeState() = runTest {
        val cases = listOf(
            Triple(7L, 25000L, RuntimeState.Playing), // Stale actual event.
            Triple(8L, 50000L, RuntimeState.Playing), // A different fresh event is not this Seek.
            Triple(8L, 25000L, RuntimeState.Seeking), // A submitted/unfinished seek is not completion.
            Triple(8L, 25000L, RuntimeState.Paused), // Actual joined paused completion.
        )
        for ((index, item) in cases.withIndex()) {
            val (event, offset, state) = item
            val store = ReviewStore(); val native = GateNativePort()
            val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val original = rxEnvelope()
            val permit = original.permit.copy(action = Action.Seek(25000))
            val result = executor.enqueue(original.copy(permit = permit, originalJson = connectedJson.encodeToString(permit))); runCurrent()
            val position = ConfirmedPosition(event, offset, 100000)
            native.effect.complete(ReceiverObservedPacket(rxId(12), effect = ObservedEffect.Seek(position),
                snapshot = rxSnapshot(sequence = 8).copy(position = position, state = state)))
            runCurrent()
            val completed = runCatching { result.await() }
            assertEquals("case $index", index == 3, completed.isSuccess)
            assertEquals(if (index == 3) ReceiverExecutionStage.Observed else ReceiverExecutionStage.Unknown,
                store.snapshot.records.single().stage)
        }
    }

    @Test fun replacementCannotEnrollUntilBothActualNativeJoinsComplete() = runTest {
        val store = ReviewStore(); val native = GateNativePort()
        val preservation = mutableListOf<Boolean>()
        val supervisor = ReceiverAuthoritySupervisor(backgroundScope, preservation::add, { true }, {}, { scope, _ ->
            ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
        })
        supervisor.publish(rxEndpoint()); assertTrue(supervisor.enroll(facts()))
        supervisor.currentExecutor()!!.enqueue(rxEnvelope()); runCurrent()
        val replacement = rxEndpoint(16)
        supervisor.publish(replacement); runCurrent()
        assertTrue(supervisor.state.value is ReceiverAuthorityState.Draining)
        assertNull(supervisor.currentExecutor())
        assertFalse(supervisor.enroll(facts(replacement)))
        native.complete(); runCurrent()
        assertTrue(supervisor.state.value is ReceiverAuthorityState.Draining)
        native.barrier.complete(Unit); runCurrent()
        assertEquals(replacement, (supervisor.state.value as ReceiverAuthorityState.EnrollmentRequired).endpoint)
        assertTrue(preservation.all { it }) // Same account/device/native owner may keep its local engine.
    }
}
