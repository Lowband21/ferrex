@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path
import java.time.Instant
import java.util.UUID

class ReceiverReplacementAuthorizationTest {
    @Test fun unconfirmedBodyWriteCannotAdmitLoadAndColdCaptureCannotBecomeAFreshPermit() = exerciseCapture(false)
    @Test fun retainedExactCoupledBodyMustReforceDirectoryAfterRenameBeforeItCanAdmitTheFreshLoad() = exerciseCapture(true)

    private fun exerciseCapture(afterRename: Boolean) = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "replacement-auth-")
        try {
            var failDirectory = false; var directoryForces = 0
            val disk = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined) { path ->
                directoryForces++
                if (failDirectory) { failDirectory = false; throw java.io.IOException("Injected coupled-body directory-force failure after rename") }
                java.nio.channels.FileChannel.open(path, java.nio.file.StandardOpenOption.READ).use { it.force(true) }
            }
            var failedCaptures = if (afterRename) 0 else 1
            val store = object : ReceiverExecutionStore by disk {
                override suspend fun captureReplacement(request: ReceiverReplacementAuthorizationRequest): ReceiverJournalSeal {
                    if (failedCaptures-- > 0) throw java.io.IOException("Injected unconfirmed coupled-body persistence")
                    return disk.captureReplacement(request)
                }
            }
            val baseline = rxSnapshot().copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val action = Action.PlaySelected(StartTarget.OrdinaryMedia((rxContext() as PlaybackContext.Ordinary).binding.mediaId, StartIntent.Resume), Placement.Now)
            val sourcePermit = rxEnvelope().permit.copy(action = action)
            val paused = baseline.copy(sequence = 8, state = RuntimeState.Paused, position = ConfirmedPosition(8, 12000, 100000))
            val stop = OrdinaryViewingObservationRequest(rxId(25), (rxContext() as PlaybackContext.Ordinary).binding,
                1, 1, 12000, 100000, OrdinaryTerminal.Stop, 5)
            val closure = ReceiverOrdinarySourceClosure(sourcePermit.executionId, paused, stop)
            val sourceNative = object : ReceiverNativePort {
                override fun snapshot() = baseline
                override fun dispatch(permit: ExecutionPermit) = object : ReceiverNativeTask {
                    override suspend fun join(): ReceiverObservedPacket? = null
                    override fun sourceClosure() = closure
                }
                override suspend fun joinDispatchBarrier() {}
            }
            val source = ReceiverNativeExecutor(rxScope(), store, sourceNative, backgroundScope, { true }, { 100 })
            assertTrue(source.initialize())
            val sourceResult = source.enqueueFreshAuthorization(rxScope(), source.authorizationSnapshot(rxScope())!!,
                connectedJson.encodeToString(sourcePermit), connectedJson.encodeToString(AuthorizeCommand("digest", baseline)), 1000, baseline.expected())
            runCurrent(); val original = sourceResult.await()!!
            val closed = source.drain()
            val scope = rxScope().copy(predecessorClosureWitness = closed.witnessId)
            val allocated = baseline.copy(fence = baseline.fence.copy(localGeneration = 10), sequence = 9, context = null,
                state = RuntimeState.Idle, position = null)
            val prepared = PreparedPlayback.Ordinary(binding = (rxContext() as PlaybackContext.Ordinary).binding.copy(viewingId = rxId(40)),
                initialViewingRevision = 13, resumePositionMs = 60000)
            val targetPermit = sourcePermit.copy(executionId = rxId(42), expected = allocated.expected(), prepared = prepared)
            var loads = 0
            val native = object : ReceiverNativePort {
                override fun snapshot() = allocated
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask {
                    loads++
                    return object : ReceiverNativeTask {
                        override suspend fun join(): ReceiverObservedPacket {
                            val sample = ConfirmedPosition(1, 48000, 100000)
                            val context = PlaybackContext.Ordinary(prepared.binding)
                            return ReceiverObservedPacket(permit.executionId, effect = ObservedEffect.Started(context, sample),
                                snapshot = allocated.copy(sequence = 10, context = context, state = RuntimeState.Playing, position = sample))
                        }
                    }
                }
                override suspend fun joinDispatchBarrier() {}
            }
            val successor = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
            assertTrue(successor.initialize())
            val captured = successor.authorizationSnapshot(scope)!!
            val id = receiverUuidV7()
            val request = AuthorizeOrdinaryReplacement(1, id, Instant.ofEpochMilli(UUID.fromString(id.value).mostSignificantBits ushr 16).toString(),
                sourcePermit.executionId, paused, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough),
                buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(stop)) }, allocated)
            val body = connectedJson.encodeToString(request)
            failDirectory = afterRename
            assertNull(successor.captureOrdinaryReplacementAuthorization(closed, sourcePermit.executionId, captured, body))
            if (afterRename) assertEquals(body, disk.read(scope).replacementRequests.single().body)
            else assertTrue(disk.read(scope).replacementRequests.isEmpty())
            assertNull(successor.enqueueFreshReplacementAuthorization(scope, captured, connectedJson.encodeToString(targetPermit), body, 1000, baseline.expected()).await())
            assertEquals(0, loads)
            val beforeRetry = directoryForces; val sequence = disk.read(scope).sequence
            assertNotNull(successor.captureOrdinaryReplacementAuthorization(closed, sourcePermit.executionId, captured, body))
            if (afterRename) {
                assertEquals(beforeRetry + 1, directoryForces)
                assertEquals(sequence, disk.read(scope).sequence)
            }
            assertEquals(body, disk.read(scope).replacementRequests.single().body)
            assertEquals(0L, disk.read(scope).lastDispatchSequence)
            val changedId = receiverUuidV7()
            val changed = connectedJson.encodeToString(request.copy(requestId = changedId,
                issuedAt = Instant.ofEpochMilli(UUID.fromString(changedId.value).mostSignificantBits ushr 16).toString()))
            assertNull(successor.captureOrdinaryReplacementAuthorization(closed, sourcePermit.executionId, captured, changed))
            assertEquals(body, disk.read(scope).replacementRequests.single().body)
            val cold = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize())
            assertNull(cold.enqueueFreshReplacementAuthorization(scope, captured, connectedJson.encodeToString(targetPermit), body, 1000, baseline.expected()).await())
            assertEquals(0, loads)
            val admitted = successor.enqueueFreshReplacementAuthorization(scope, captured, connectedJson.encodeToString(targetPermit), body, 1000, baseline.expected())
            runCurrent()
            val result = admitted.await()!!
            assertEquals(1, loads)
            assertEquals(body, result.authorizationJson)
            assertEquals(baseline.expected(), result.originalExpected)
            assertEquals(ReceiverAuthorizationKind.OrdinaryReplacement, result.authorizationKind)
            assertEquals(original, disk.read(closed.scope).records.single())
            assertEquals(1L, successor.drain().dispatchBarrier)
        } finally { root.toFile().deleteRecursively() }
    }
}
