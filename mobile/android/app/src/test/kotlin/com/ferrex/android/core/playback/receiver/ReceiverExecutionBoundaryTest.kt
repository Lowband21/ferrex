@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.*
import org.junit.Assert.*
import java.nio.file.Files
import java.nio.file.Path

internal fun rxId(n: Int) = WireUuid("00000000-0000-0000-0000-${n.toString().padStart(12, '0')}")
internal fun rxEndpoint(session: Int = 6) = ReceiverEndpointIdentity("https://example.test", rxId(1), rxId(2), rxId(3), rxId(4), rxId(session), rxId(7))
internal fun rxScope(session: Int = 6) = ReceiverExecutionScope(rxEndpoint(session), rxId(8), 4)
internal fun rxContext() = PlaybackContext.Ordinary(OrdinaryViewingBinding(1, rxId(9), MediaId(MediaId.Kind.Movie, rxId(10)),
    CanonicalMediaKey.Movie(CanonicalProvider.Tmdb, 99), rxId(4), rxId(11), 3, 5, ProgressPolicy.Ordinary))
internal fun rxSnapshot(scope: ReceiverExecutionScope = rxScope(), sequence: Long = 7, paused: Boolean = false) = ReceiverSnapshot(1,
    ReceiverFence(scope.incarnation, scope.controlEpoch, 9), sequence, rxContext(), if (paused) RuntimeState.Paused else RuntimeState.Playing,
    ConfirmedPosition(sequence, 12000, 100000), PlayerVolume(600, false), emptyList(), emptyList(), null, null,
    ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Play, ActionKind.Pause, ActionKind.Seek)))
internal fun rxEnvelope(scope: ReceiverExecutionScope = rxScope()) : ReceiverAuthorizedPermit {
    val snapshot = rxSnapshot(scope)
    val permit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T08:00:15Z", snapshot.expected(), Action.Pause, null)
    val authorization = AuthorizeCommand("server-digest", snapshot)
    return ReceiverAuthorizedPermit(scope, permit, connectedJson.encodeToString(permit), authorization.payloadDigest,
        connectedJson.encodeToString(authorization), 1000)
}
internal class GateNativePort(val scope: ReceiverExecutionScope = rxScope()) : ReceiverNativePort {
    var dispatches = 0
    var barriers = 0
    val effect = CompletableDeferred<ReceiverObservedPacket?>()
    val barrier = CompletableDeferred<Unit>()
    override fun snapshot() = rxSnapshot(scope)
    override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask {
        dispatches++
        return object : ReceiverNativeTask { override suspend fun join() = effect.await() }
    }
    override suspend fun joinDispatchBarrier() { barriers++; barrier.await() }
    fun complete() { effect.complete(ReceiverObservedPacket(rxId(12), effect = ObservedEffect.PlaybackState(false), snapshot = rxSnapshot(scope, 8, true))) }
}

class ReceiverExecutionBoundaryTest {
    private val roots = mutableListOf<Path>()
    private fun store(): ReceiverExecutionFileStore {
        val parent = Files.createDirectories(Path.of("build", "receiver-fixtures"))
        val root = Files.createTempDirectory(parent, "boundary-").also(roots::add)
        return ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
    }
    @After fun cleanup() { roots.forEach { it.toFile().deleteRecursively() } }

    @Test fun cancelledConsumerAndAuthFenceCannotClaimJoinedNativeRetirement() = runTest {
        val store = store(); val native = GateNativePort()
        val owner = CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler))
        val executor = ReceiverNativeExecutor(rxScope(), store, native, owner, { true }, { 100 }, rxId(14), { rxId(15) })
        try {
            assertTrue(executor.initialize())
            val result = executor.enqueue(rxEnvelope()); runCurrent()
            assertEquals(1, native.dispatches)
            assertEquals(ReceiverExecutionStage.DispatchIntent, store.read(rxScope()).records.single().stage)
            result.cancel() // Cancelling the receipt consumer does not cancel/join the native task.
            assertEquals(1, executor.fence())
            assertNull(executor.enqueue(rxEnvelope()).await())
            val drained = backgroundScope.async { executor.drain() }; runCurrent()
            assertFalse(drained.isCompleted)
            native.complete(); runCurrent()
            assertEquals(1, native.barriers)
            assertFalse(drained.isCompleted)
            native.barrier.complete(Unit); runCurrent()
            val witness = drained.await()
            assertEquals(1, witness.dispatchBarrier); assertEquals(1, witness.drainedThrough)
            assertEquals(rxId(14), witness.executorInstanceId)
            assertEquals(ReceiverExecutionStage.Observed, witness.records.single().stage)
            assertEquals(rxEnvelope().permit.expected.fence, witness.witnessFor(rxId(12)).expected)
            assertEquals(witness, executor.drain())
        } finally { native.complete(); native.barrier.complete(Unit); owner.cancel() }
    }

    @Test fun coldJournalCannotBecomeAnExecutorOrRegressDispatchedUncertainty() = runTest {
        val store = store(); val envelope = rxEnvelope()
        val original = ReceiverExecutionRecord(envelope.scope, envelope.permit.operationId, envelope.permit.executionId,
            envelope.originalJson, envelope.payloadDigest, envelope.authorizationJson, rxId(14), 1, 1, ReceiverExecutionStage.Authorized)
        store.write(original)
        val intent = original.copy(stage = ReceiverExecutionStage.DispatchIntent); store.write(intent)
        val unknown = intent.copy(stage = ReceiverExecutionStage.Unknown); store.write(unknown)
        assertThrows(IllegalArgumentException::class.java) { runBlocking { store.write(original.copy(stage = ReceiverExecutionStage.RetiredBeforeDispatch)) } }
        assertThrows(IllegalArgumentException::class.java) { runBlocking { store.write(unknown.copy(payloadDigest = "different")) } }
        val native = GateNativePort()
        val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 }, rxId(14))
        assertFalse(executor.initialize())
        assertNull(executor.enqueue(envelope).await())
        assertEquals(0, native.dispatches)
        assertEquals(ReceiverExecutionStage.Unknown, store.read(rxScope()).records.single().stage)
    }

    @Test fun duplicatePermitDoesNotAllocateAnotherDispatchOrTouchNativeTwice() = runTest {
        val store = store(); val native = GateNativePort()
        val owner = CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler))
        val executor = ReceiverNativeExecutor(rxScope(), store, native, owner, { true }, { 100 }, rxId(14))
        try {
            executor.initialize()
            val first = executor.enqueue(rxEnvelope()); runCurrent()
            assertNull(executor.enqueue(rxEnvelope()).await())
            native.complete(); runCurrent(); first.await()
            native.barrier.complete(Unit)
            assertEquals(1, executor.drain().dispatchBarrier)
            assertEquals(1, native.dispatches)
            assertEquals(1, store.read(rxScope()).lastDispatchSequence)
        } finally { native.complete(); native.barrier.complete(Unit); owner.cancel() }
    }
}
