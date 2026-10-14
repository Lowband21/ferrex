@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.channels.FileChannel
import java.nio.file.*
import java.time.Instant

class ReceiverMetadataRetirementTest {
    private val issued = "2026-10-14T12:00:00Z"
    private fun id(seconds: Long = 0) = receiverUuidV7(Instant.parse(issued).plusSeconds(seconds).toEpochMilli())
    @Test fun originalNeverAuthorizedBoundaryForcesItsActualZeroDispatchClosureWithoutInventingAnExecution() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "metadata-boundary-")
        var failForce = false; var joins = 0; var effects = 0
        val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined) { path ->
            if (failForce) error("Controlled directory force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val before = rxSnapshot().copy(state = RuntimeState.Ended, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary),
            listOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove)))
        val actual = before.copy(sequence = before.sequence + 1)
        val native = object : ReceiverNativePort {
            override fun snapshot() = before
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { effects++; error("No native permit exists") }
            override suspend fun captureEndedSource(expected: ExpectedPlayback) = actual
            override suspend fun joinDispatchBarrier() { joins++ }
        }
        try {
            val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            assertEquals(actual, executor.captureEndedSource(before.expected()))
            val closed = executor.drain()
            val source = executor.closedEndedSource(actual, closed)!!
            val eof = OrdinaryViewingObservationRequest(rxId(20), (rxContext() as PlaybackContext.Ordinary).binding, 81, 403,
                actual.position!!.positionMs, actual.position!!.durationMs, OrdinaryTerminal.Eof, 5)
            val packet = SubmitQueueBoundary(1, id(), issued, "2026-10-14T12:00:30Z", 7, before.expected(), actual,
                buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(eof)) },
                RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
            assertNotNull(executor.captureQueueBoundary(source, connectedJson.encodeToString(packet)))
            val receipt = QueueBoundaryReceipt(1, packet.operationId, 1, issued, packet.expiresAt, before.expected(), 7,
                QueueBoundaryChoice.ResumeContinuation(ContextKind.Ordinary), QueueBoundaryState.Selected, true, null, null, null)
            val retirement = RetireQueueBoundary(1, id(1), "2026-10-14T12:00:01Z", rxEndpoint().serverAuthSessionId, null,
                actual.fence, RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0))
            val body = "  " + connectedJson.encodeToString(retirement) + "  "
            failForce = true
            assertNull(executor.captureBoundaryMetadataRetirement(closed, packet.operationId, receipt, body))
            assertEquals(body, store.read(rxScope()).queueBoundaries.single().retirementJson)
            assertNull(executor.captureBoundaryMetadataRetirement(closed, packet.operationId, receipt, body))
            failForce = false
            val captured = executor.captureBoundaryMetadataRetirement(closed, packet.operationId, receipt, body)!!
            assertEquals(body, captured.retirementJson)
            assertNull(executor.captureBoundaryMetadataRetirement(closed, packet.operationId,
                receipt.copy(executionId = rxId(31), state = QueueBoundaryState.LoadAuthorized), body))
            val journal = store.read(rxScope())
            assertTrue(journal.records.isEmpty()); assertNull(journal.executorInstanceId); assertEquals(0L, journal.lastDispatchSequence)
            assertEquals(1, joins); assertEquals(0, effects)
            val cold = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
            assertFalse(cold.initialize())
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun idleDestinationClosureCannotReleaseAnUnresolvedSourceOrInventItsLostPermit() = runTest {
        val root = Files.createTempDirectory(Files.createDirectories(Path.of("build", "receiver-fixtures")), "metadata-transfer-")
        val endpoint = rxEndpoint().copy(deviceSessionId = rxId(17), clientDeviceId = rxId(18), serverAuthSessionId = rxId(20))
        val scope = ReceiverExecutionScope(endpoint, rxId(21), 6)
        val initial = ReceiverSnapshot(1, ReceiverFence(scope.incarnation, 6, 11), 9, null, RuntimeState.Idle, null, null,
            emptyList(), emptyList(), null, null, ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer)))
        val allocated = initial.copy(fence = initial.fence.copy(localGeneration = 12), sequence = 10)
        var effects = 0; var joins = 0
        val native = object : ReceiverNativePort {
            override fun snapshot() = allocated
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask { effects++; error("No permit was returned") }
            override suspend fun joinDispatchBarrier() { joins++ }
        }
        val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
        try {
            val executor = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val original = SubmitTransfer(1, id(), issued, "2026-10-14T12:00:30Z", TransferEndpoint(rxId(22), 2, rxSnapshot().expected(), 7),
                TransferEndpoint(rxId(23), 3, initial.expected(), 11), Placement.Now)
            val unresolved = TransferReceipt(1, original.operationId, rxId(24), 2, issued, original.expiresAt, rxScope().incarnation, scope.incarnation,
                7, 11, TransferState.SourcePauseUnknown, false, false, rxId(25), null, null, null, null, null)
            val delivery = TransferDelivery(unresolved.destinationOperationId, "a".repeat(64), original, unresolved)
            val prepare = PrepareTransferDestination(id(1), "2026-10-14T12:00:01Z", allocated)
            assertNotNull(executor.captureTransferAuthorization(TransferEndpointRole.Destination, connectedJson.encodeToString(delivery),
                connectedJson.encodeToString(prepare), executor.authorizationSnapshot(scope)!!))
            val closed = executor.drain()
            val proof = RetiredExecutorQuiescence(closed.witnessId, closed.executorInstanceId, 0, 0)
            val retirement = RetireTransferEndpoint(1, id(2), "2026-10-14T12:00:02Z", endpoint.serverAuthSessionId, null, initial.fence, proof)
            val body = "  " + connectedJson.encodeToString(retirement)
            assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, unresolved, body))
            val paused = unresolved.copy(sequence = 3, state = TransferState.SourcePausedObserved)
            assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, paused, body, knownSourceClosure = proof))
            val captured = executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, paused, body)!!
            assertEquals(body, captured.retirementJson)
            val authorizedReplyLost = paused.copy(sequence = 4, ownershipCommitted = true, state = TransferState.DestinationStartUnknown, destinationExecutionId = rxId(32))
            assertNull(executor.captureTransferMetadataRetirement(closed, delivery.endpointOperationId, authorizedReplyLost, body))
            val journal = store.read(scope)
            assertTrue(journal.records.isEmpty()); assertNull(journal.executorInstanceId); assertEquals(0L, journal.lastDispatchSequence)
            assertEquals(0, effects); assertEquals(1, joins)
            assertFalse(ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 }).initialize())
        } finally { root.toFile().deleteRecursively() }
    }
}
