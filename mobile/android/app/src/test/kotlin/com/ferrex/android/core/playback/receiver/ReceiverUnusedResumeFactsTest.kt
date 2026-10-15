@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path
import java.time.Instant
import java.util.UUID

class ReceiverUnusedResumeFactsTest {
    @Test fun actualPreDispatchRetirementRetainsUnusedResumeProofWithoutWholeCommandFailureOrColdLoad() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "unused-resume-")
        try {
            val disk = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            lateinit var executor: ReceiverNativeExecutor
            val store = object : ReceiverExecutionStore by disk {
                override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal {
                    val forced = disk.write(record)
                    if (record.stage == ReceiverExecutionStage.Authorized) executor.fence() // Actual admission closes before its native setter.
                    return forced
                }
            }
            val runtime = rxSnapshot().copy(sequence = 8, fence = rxSnapshot().fence.copy(localGeneration = 10), context = null,
                position = null, state = RuntimeState.Idle, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val original = runtime.expected().copy(fence = runtime.fence.copy(localGeneration = 9), snapshotSequence = 7)
            val issued = (rxContext() as PlaybackContext.Ordinary).binding
            val selected = Action.PlaySelected(StartTarget.OrdinaryMedia(issued.mediaId, StartIntent.Resume), Placement.Now)
            val permit = ExecutionPermit(rxId(70), rxId(71), "2026-10-14T12:00:15Z", runtime.expected(), selected,
                PreparedPlayback.Ordinary(issued, 17, 60000))
            var dispatches = 0; var joins = 0
            val native = object : ReceiverNativePort {
                override fun snapshot() = runtime
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { dispatches++; error("Closed admission cannot load") }
                override suspend fun joinDispatchBarrier() { joins++ }
            }
            executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val task = executor.enqueueFreshAuthorization(rxScope(), requireNotNull(executor.authorizationSnapshot(rxScope())),
                connectedJson.encodeToString(permit), connectedJson.encodeToString(AuthorizeCommand("resume-digest", runtime)), 1000, original)
            runCurrent()
            val record = requireNotNull(task.await())
            assertEquals(ReceiverExecutionStage.RetiredBeforeDispatch, record.stage)
            val closed = executor.drain(); assertEquals(1, joins); assertEquals(0, dispatches)
            val requestId = receiverUuidV7()
            val issuedAt = Instant.ofEpochMilli(UUID.fromString(requestId.value).mostSignificantBits ushr 16).toString()
            val packet = RetireReceiverCommand(1, requestId, issuedAt, rxEndpoint().serverAuthSessionId, permit.executionId, runtime.fence,
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val body = connectedJson.encodeToString(packet)
            assertNull(executor.captureReceiverRetirement(closed.copy(), permit.executionId, body))
            assertTrue(requireNotNull(executor.captureReceiverRetirement(closed, permit.executionId, body)).nativeBeforeEffect)
            val receipt = CommandReceipt(1, permit.operationId, 3, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z", original,
                selected, Execution.Unknown, permit.executionId, null, "channel_started_load_failed_before_effect")
            val proof = ReplacementTargetBeforeEffect(permit.executionId, runtime.fence)
            val facts = RetiredReceiverFacts(1, permit.operationId, requestId, closed.witnessId, true, true, true, receipt, proof)
            val retained = requireNotNull(executor.mergeRetiredReceiverFacts(permit.executionId, facts))
            assertEquals(proof, retained.serverFacts!!.targetFailedBeforeEffect)
            assertEquals(ReceiverExecutionStage.RetiredBeforeDispatch, retained.stage); assertNull(retained.observedPacketJson)
            assertNull(executor.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 4, execution = Execution.FailedBeforeEffect), proof))
            assertNull(executor.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 4), proof.copy(expected = runtime.fence.copy(localGeneration = 11))))
            val later = requireNotNull(executor.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 5, execution = Execution.Superseded)))
            assertEquals(proof, later.serverFacts!!.targetFailedBeforeEffect)
            assertEquals(5L, later.serverFacts.receipt.sequence); assertEquals(0, dispatches)
            assertEquals(1L, disk.read(rxScope()).lastDispatchSequence)
            val cold = ReceiverNativeExecutor(rxScope(), disk, native, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize()); assertNull(cold.captureReceiverRetirement(closed, permit.executionId, body))
            assertEquals(0, dispatches)
        } finally { root.toFile().deleteRecursively() }
    }
}
