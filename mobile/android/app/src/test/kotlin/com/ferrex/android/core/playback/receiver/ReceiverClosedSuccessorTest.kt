@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path

class ReceiverClosedSuccessorTest {
    @Test fun sameServerEpochGetsANewExecutorOnlyAfterActualSourceDrainWithoutDeletingOriginalInventory() = exerciseClosure(0)
    @Test fun changedAuthCannotEnrollWhileTheOriginalSourceDrainIsStillPending() = exerciseClosure(1)
    @Test fun humanMutationCannotEnrollEvenWithSettledNewEpochUntilTheOriginalSourceDrainCompletes() = exerciseClosure(2)

    private fun exerciseClosure(transition: Int) = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "successor-")
        try {
            val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            val gate = CompletableDeferred<Unit>()
            val old = rxScope()
            val original = rxEnvelope()
            val action = Action.PlaySelected(StartTarget.OrdinaryMedia((rxContext() as PlaybackContext.Ordinary).binding.mediaId, StartIntent.Resume), Placement.Now)
            val baseline = rxSnapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val permit = original.permit.copy(action = action)
            val envelope = original.copy(permit = permit, originalJson = connectedJson.encodeToString(permit),
                authorizationJson = connectedJson.encodeToString(AuthorizeCommand(original.payloadDigest, baseline)))
            val paused = baseline.copy(sequence = 8, state = RuntimeState.Paused)
            val stopped = OrdinaryViewingObservationRequest(rxId(20), (rxContext() as PlaybackContext.Ordinary).binding, 1, 1,
                paused.position!!.positionMs, paused.position.durationMs, OrdinaryTerminal.Stop, 5)
            val closure = ReceiverOrdinarySourceClosure(permit.executionId, paused, stopped)
            val scopes = mutableListOf<ReceiverExecutionScope>()
            val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}, { scope, _ ->
                scopes += scope
                val native = object : ReceiverNativePort {
                    override fun snapshot() = baseline
                    override fun dispatch(permit: ExecutionPermit) = object : ReceiverNativeTask {
                        override suspend fun join(): ReceiverObservedPacket? = null
                        override fun sourceClosure() = closure
                    }
                    override suspend fun joinDispatchBarrier() { gate.await() }
                }
                ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 }, rxId(30 + scopes.size))
            })
            val facts = ReceiverEnrollmentFacts(rxEndpoint(), ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone,
                1, "2026-10-14T12:00:00Z", PresenceState.Fresh), 4, 3, null, "2026-10-14T11:59:00Z")
            supervisor.publish(rxEndpoint()); assertTrue(supervisor.enroll(facts))
            val source = supervisor.currentExecutor()!!.enqueue(envelope); runCurrent()
            assertNotNull(source.await()!!.sourceClosureJson)
            val closing = backgroundScope.async { supervisor.closeOrdinarySource(permit.executionId) }; runCurrent()
            assertFalse(closing.isCompleted)
            assertFalse(supervisor.enroll(facts))
            val successorFacts = when (transition) {
                1 -> facts.copy(endpoint = rxEndpoint().copy(serverAuthSessionId = rxId(99)))
                    .also { supervisor.publish(it.endpoint) }
                2 -> facts.copy(controlEpoch = 5, settledLocalIntentSequence = 1)
                    .also { supervisor.localMutation(1) }
                else -> facts
            }
            assertFalse(supervisor.enroll(successorFacts))
            gate.complete(Unit); runCurrent()
            val result = closing.await()
            val witness = (supervisor.state.value as ReceiverAuthorityState.EnrollmentRequired).retirement!!
            if (transition == 0) assertEquals(witness, result) else assertNull(result)
            assertTrue(supervisor.enroll(successorFacts))
            val successor = scopes.last()
            assertEquals(successorFacts.endpoint, successor.endpoint)
            assertEquals(old.incarnation, successor.incarnation)
            assertEquals(successorFacts.controlEpoch, successor.controlEpoch)
            if (transition == 0) assertEquals(witness.witnessId, successor.predecessorClosureWitness)
            else assertNull(successor.predecessorClosureWitness)
            assertNotEquals(old, successor)
            assertEquals(closure, connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(store.read(old).records.single().sourceClosureJson!!))
            assertTrue(store.read(successor).records.isEmpty())
        } finally { root.toFile().deleteRecursively() }
    }
}
