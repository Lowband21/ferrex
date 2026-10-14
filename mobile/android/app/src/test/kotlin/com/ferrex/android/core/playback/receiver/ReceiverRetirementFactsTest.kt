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

class ReceiverRetirementFactsTest {
    private fun issued(id: WireUuid) = Instant.ofEpochMilli(UUID.fromString(id.value).mostSignificantBits ushr 16).toString()

    @Test fun exactBodyRetryReconfirmsDirectoryDurabilityAfterTheOriginalRenameAlreadySucceeded() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "phase-durability-")
        try {
            var failForce = false; var directoryForces = 0
            val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined) { path ->
                directoryForces++
                if (failForce) { failForce = false; throw java.io.IOException("Injected directory-force failure after rename") }
                java.nio.channels.FileChannel.open(path, java.nio.file.StandardOpenOption.READ).use { it.force(true) }
            }
            val native = object : ReceiverNativePort {
                override fun snapshot() = rxSnapshot()
                override fun dispatch(permit: ExecutionPermit) = object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }
                override suspend fun joinDispatchBarrier() {}
            }
            val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val envelope = rxEnvelope()
            val result = executor.enqueueFreshAuthorization(rxScope(), executor.authorizationSnapshot(rxScope())!!,
                envelope.originalJson, envelope.authorizationJson, 1000, envelope.permit.expected)
            runCurrent(); result.await()
            val closed = executor.drain(); val id = receiverUuidV7()
            val body = connectedJson.encodeToString(RetireReceiverCommand(1, id, issued(id), rxEndpoint().serverAuthSessionId,
                envelope.permit.executionId, envelope.permit.expected.fence,
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough)))
            failForce = true
            assertNull(executor.captureReceiverRetirement(closed, envelope.permit.executionId, body))
            assertEquals(body, store.read(rxScope()).records.single().retirementBodyJson) // Visible bytes alone are insufficient.
            val before = directoryForces
            val sequence = store.read(rxScope()).sequence
            assertNotNull(executor.captureReceiverRetirement(closed, envelope.permit.executionId, body))
            assertEquals(before + 1, directoryForces)
            assertEquals(sequence, store.read(rxScope()).sequence)
            assertEquals(1L, store.read(rxScope()).lastDispatchSequence)
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun factualReceiptCannotContradictTheOriginalKnownNativeWitness() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "known-witness-")
        try {
            val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            val native = object : ReceiverNativePort {
                override fun snapshot() = rxSnapshot()
                override fun dispatch(permit: ExecutionPermit) = object : ReceiverNativeTask {
                    override suspend fun join() = ReceiverObservedPacket(permit.executionId, effect = ObservedEffect.PlaybackState(false),
                        snapshot = rxSnapshot(sequence = 8, paused = true))
                }
                override suspend fun joinDispatchBarrier() {}
            }
            val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val envelope = rxEnvelope(); val originalExpected = envelope.permit.expected.copy(snapshotSequence = 6)
            val result = executor.enqueueFreshAuthorization(rxScope(), executor.authorizationSnapshot(rxScope())!!,
                envelope.originalJson, envelope.authorizationJson, 1000, originalExpected)
            runCurrent(); val original = result.await()!!
            val receipt = CommandReceipt(1, original.operationId, 2, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                originalExpected, envelope.permit.action, Execution.Observed, original.executionId, ObservedEffect.PlaybackState(false), null)
            assertNull(executor.mergeFactualReceipt(original.executionId, receipt.copy(execution = Execution.FailedBeforeEffect, observed = null)))
            assertNull(executor.mergeFactualReceipt(original.executionId, receipt.copy(observed = ObservedEffect.PlaybackState(true))))
            assertNull(executor.factualRecord(original.executionId)!!.serverFacts)
            val known = executor.mergeFactualReceipt(original.executionId, receipt)!!
            assertEquals(original.observedPacketJson, known.observedPacketJson)
            assertEquals(ReceiverExecutionStage.Observed, known.stage)
            assertEquals(receipt, known.serverFacts!!.receipt)
            assertEquals(1L, executor.drain().dispatchBarrier)
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun originalProcessDrainAndForcedExactBodyAreRequiredForRetirementWhileUnknownStaysUnknown() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "retire-facts-")
        try {
            val disk = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            var failedWrites = 1; var dispatches = 0
            val store = object : ReceiverExecutionStore by disk {
                override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal {
                    if (record.retirementBodyJson != null && failedWrites-- > 0) throw java.io.IOException("Injected unconfirmed retirement persistence")
                    return disk.write(record)
                }
            }
            val native = object : ReceiverNativePort {
                override fun snapshot() = rxSnapshot()
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { dispatches++; return object : ReceiverNativeTask {
                    override suspend fun join(): ReceiverObservedPacket? = null
                } }
                override suspend fun joinDispatchBarrier() {}
            }
            val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val envelope = rxEnvelope()
            val originalExpected = envelope.permit.expected.copy(snapshotSequence = 6)
            val task = executor.enqueueFreshAuthorization(rxScope(), executor.authorizationSnapshot(rxScope())!!, envelope.originalJson,
                envelope.authorizationJson, 1000, originalExpected)
            runCurrent(); assertEquals(ReceiverExecutionStage.Unknown, task.await()!!.stage)
            val closed = executor.drain()
            val id = receiverUuidV7()
            val request = RetireReceiverCommand(1, id, issued(id), rxEndpoint().serverAuthSessionId, envelope.permit.executionId,
                envelope.permit.expected.fence, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, closed.dispatchBarrier, closed.drainedThrough))
            val body = connectedJson.encodeToString(request)
            assertNull(executor.captureReceiverRetirement(closed.copy(), envelope.permit.executionId, body))
            assertNull(executor.captureReceiverRetirement(closed, envelope.permit.executionId, body))
            assertNull(disk.read(rxScope()).records.single().retirementBodyJson)
            val submission = executor.captureReceiverRetirement(closed, envelope.permit.executionId, body)!!
            assertEquals(originalExpected, submission.originalExpected)
            assertEquals(envelope.permit.expected, submission.permit.expected)
            assertFalse(submission.nativeBeforeEffect)
            assertEquals(body, disk.read(rxScope()).records.single().retirementBodyJson)
            val changed = receiverUuidV7()
            assertNull(executor.captureReceiverRetirement(closed, envelope.permit.executionId,
                connectedJson.encodeToString(request.copy(requestId = changed, issuedAt = issued(changed)))))
            val receipt = CommandReceipt(1, envelope.permit.operationId, 3, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                originalExpected, envelope.permit.action, Execution.Unknown, envelope.permit.executionId, null, "Unconfirmed")
            val facts = RetiredReceiverFacts(1, envelope.permit.operationId, id, closed.witnessId, true, true, true, receipt)
            assertNull(executor.mergeRetiredReceiverFacts(envelope.permit.executionId, facts.copy(witnessId = receiverUuidV7())))
            val merged = executor.mergeRetiredReceiverFacts(envelope.permit.executionId, facts)!!
            assertEquals(ReceiverExecutionStage.Unknown, merged.stage)
            assertNull(merged.observedPacketJson)
            assertTrue(merged.serverFacts!!.authorityRetired)
            assertEquals(body, merged.retirementBodyJson)
            val newer = executor.mergeFactualReceipt(envelope.permit.executionId, receipt.copy(sequence = 4, reason = "Changed aggregate reason"))!!
            assertTrue(newer.serverFacts!!.authorityRetired)
            assertEquals(1, dispatches)
            assertEquals(1L, disk.read(rxScope()).lastDispatchSequence)
            val cold = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize())
            assertNull(cold.captureReceiverRetirement(closed, envelope.permit.executionId, body))
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun targetBeforeEffectSurvivesNewerAggregateFactsAndCannotBeReplacedByStartedOrAnotherFence() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "target-facts-")
        try {
            val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            val source = rxEnvelope().permit.copy(action = Action.PlaySelected(
                StartTarget.OrdinaryMedia((rxContext() as PlaybackContext.Ordinary).binding.mediaId, StartIntent.Resume), Placement.Now))
            val snapshot = rxSnapshot().copy(sequence = 8, state = RuntimeState.Paused)
            val stop = OrdinaryViewingObservationRequest(rxId(25), (rxContext() as PlaybackContext.Ordinary).binding, 1, 1, 12000, 100000, OrdinaryTerminal.Stop, 5)
            val closure = ReceiverOrdinarySourceClosure(source.executionId, snapshot, stop)
            val witness = receiverUuidV7(); val scope = rxScope().copy(predecessorClosureWitness = witness)
            val runtime = snapshot.copy(sequence = 9, fence = snapshot.fence.copy(localGeneration = 10), context = null, position = null, state = RuntimeState.Idle,
                capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val id = receiverUuidV7()
            val body = connectedJson.encodeToString(AuthorizeOrdinaryReplacement(1, id, issued(id), source.executionId, snapshot,
                RetiredExecutorQuiescence(witness, rxId(33), 1, 1),
                buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(stop)) }, runtime))
            store.captureReplacement(ReceiverReplacementAuthorizationRequest(scope, rxScope(), source.operationId, source.executionId,
                connectedJson.encodeToString(source), connectedJson.encodeToString(closure), "digest", source.expected, body, 0))
            val prepared = PreparedPlayback.Ordinary(binding = (rxContext() as PlaybackContext.Ordinary).binding.copy(viewingId = rxId(40)),
                initialViewingRevision = 13, resumePositionMs = 60000)
            val permit = source.copy(executionId = rxId(42), expected = runtime.expected(), prepared = prepared)
            val authorized = ReceiverExecutionRecord(scope, source.operationId, permit.executionId, connectedJson.encodeToString(permit), "digest", body,
                rxId(34), 1, 1, ReceiverExecutionStage.Authorized, originalExpected = source.expected, authorizationKind = ReceiverAuthorizationKind.OrdinaryReplacement)
            store.write(authorized); store.write(authorized.copy(stage = ReceiverExecutionStage.DispatchIntent)); store.write(authorized.copy(stage = ReceiverExecutionStage.Unknown))
            var dispatches = 0
            val native = object : ReceiverNativePort {
                override fun snapshot() = runtime
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { dispatches++; error("Facts cannot dispatch") }
                override suspend fun joinDispatchBarrier() {}
            }
            val factual = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
            assertFalse(factual.initialize())
            val receipt = CommandReceipt(1, source.operationId, 5, "2026-10-14T12:00:00Z", "2026-10-14T12:00:30Z",
                source.expected, source.action, Execution.Unknown, permit.executionId, null, "Source closed")
            val target = ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence)
            assertNotNull(factual.mergeFactualReceipt(permit.executionId, receipt, target))
            val newer = factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 6, execution = Execution.Superseded, reason = "Changed aggregate reason"))!!
            assertEquals(target, newer.serverFacts!!.targetFailedBeforeEffect)
            assertEquals(ReceiverExecutionStage.Unknown, newer.stage)
            assertNull(newer.observedPacketJson)
            assertNull(factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 7, execution = Execution.Observed,
                observed = ObservedEffect.Started(PlaybackContext.Ordinary(prepared.binding), null))))
            assertNull(factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 7), target.copy(expected = target.expected.copy(localGeneration = 11))))
            assertNull(factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 7, expected = permit.expected)))
            assertNull(factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 7, execution = Execution.FailedBeforeEffect)))
            val retained = factual.mergeFactualReceipt(permit.executionId, receipt.copy(sequence = 4), target)!!
            assertEquals(6L, retained.serverFacts!!.receipt.sequence)
            assertEquals(target, retained.serverFacts!!.targetFailedBeforeEffect)
            assertEquals(0, dispatches)
            assertEquals(1L, store.read(scope).lastDispatchSequence)
        } finally { root.toFile().deleteRecursively() }
    }
}
