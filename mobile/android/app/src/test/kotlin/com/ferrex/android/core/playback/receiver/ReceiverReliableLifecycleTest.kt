@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import java.nio.file.Files
import java.nio.channels.FileChannel
import java.nio.file.StandardOpenOption
import java.time.Instant
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonNull
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Executor safety boundaries with real forced inventory; native output remains a controlled fixture. */
class ReceiverReliableLifecycleTest {
    @get:Rule val temporary = TemporaryFolder()
    private val at = "2026-10-14T12:00:00Z"
    private val until = "2026-10-14T12:00:30Z"
    private fun id(offset: Long) = WireUuid(java.util.UUID(((Instant.parse(at).toEpochMilli() + offset) shl 16) or 0x7000, Long.MIN_VALUE or offset).toString())
    private fun delivery(scope: ReceiverExecutionScope, desired: RuntimeState = RuntimeState.Paused, busy: Boolean = false): TransferDelivery {
        val other = rxSnapshot().copy(fence = ReceiverFence(rxId(21), 6, 3))
        val source = if (busy) other else rxSnapshot(scope)
        val destination = if (busy) rxSnapshot(scope) else other.copy(context = null, state = RuntimeState.Idle, position = null)
        val original = SubmitTransfer(2, id(0), at, until, TransferEndpoint(rxId(22), 1, source.expected(), 1),
            TransferEndpoint(rxId(23), 1, destination.expected(), 1), com.ferrex.android.core.companion.wire.Placement.Now)
        val facts = ReliableTransferFacts(PlaybackSession(rxId(24), 2, scope.endpoint.clientDeviceId, source.fence.incarnation,
            source.context!!, 1), true, desired, SemanticTrackPreferences("ja", null, true), TransferRecovery.SourceResumeAvailable,
            if (busy) null else TransferCompensationReceipt(id(2), rxId(26), CompensationState.Authorized, 2, until))
        return TransferDelivery(if (busy) rxId(25) else original.operationId, "a".repeat(64), original, TransferReceipt(1, original.operationId, rxId(25), 3,
            at, until, source.fence.incarnation, destination.fence.incarnation, 1, 1, TransferState.Cancelled, false, true,
            rxId(27), null, null, null, null, null, facts))
    }

    @Test fun returnedSourceUsesItsDistinctFreshPermitAndActualDesiredStateExactlyOnce() = runTest {
        for (desired in listOf(RuntimeState.Paused, RuntimeState.Playing)) {
            val scope = rxScope(); val delivery = delivery(scope, desired)
            val idle = rxSnapshot(scope).copy(fence = ReceiverFence(scope.incarnation, scope.controlEpoch, 10), context = null,
                state = RuntimeState.Idle, position = null, capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer)))
            val root = temporary.newFolder().toPath()
            val fixed = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined)
            var nativeCalls = 0
            val native = object : ReceiverNativePort {
                override fun snapshot() = idle
                override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("No generic command capability")
                override suspend fun joinDispatchBarrier() {}
                override fun dispatchTransferReturn(envelope: ReceiverAuthorizedTransferReturn, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask {
                    assertEquals(ReceiverExecutionStage.DispatchIntent, runBlocking { fixed.read(scope).records.single().stage })
                    assertTrue(beforeEffectCurrent()); nativeCalls++
                    return object : ReceiverNativeTask {
                        override suspend fun join(): ReceiverObservedPacket {
                            val context = envelope.permit.prepared.issuedContext()
                            val position = ConfirmedPosition(1, 48000, 100000)
                            return ReceiverObservedPacket(envelope.permit.executionId, effect = ObservedEffect.Started(context, position),
                                snapshot = idle.copy(sequence = idle.sequence + 1, context = context, state = desired, position = position))
                        }
                    }
                }
            }
            val executor = ReceiverNativeExecutor(scope, fixed, native, backgroundScope, { true }, { 100 }, rxId(30))
            assertTrue(executor.initialize())
            val captured = ReceiverAuthorizationSnapshot(idle, 0)
            val body = "  " + connectedJson.encodeToString(RestoreTransferSource(id(1), "2026-10-14T12:00:00.001Z", 3, idle)) + "  "
            assertNotNull(executor.captureTransferReturn(delivery, body, captured))
            val prepared = PreparedPlayback.Ordinary((rxContext() as PlaybackContext.Ordinary).binding.copy(deliveryId = rxId(31)), 1, 48000)
            val permit = TransferSourceReturnPermit(delivery.request.operationId, id(2), rxId(26), until, idle.expected(), prepared, delivery.receipt.reliable!!)
            val authority = CompanionAuthority(scope.endpoint.serverOrigin, scope.endpoint.accountId.value, "login", "pub",
                scope.endpoint.serverAuthSessionId.value, scope.endpoint.deviceSessionId.value, scope.endpoint.clientDeviceId.value)
            val fresh = FreshTransferReturnAuthorization.captured(authority, ReceiverKey(scope.endpoint.deviceSessionId.value, scope.incarnation.value),
                delivery, body, permit, delivery.receipt, { true })
            val result = executor.enqueueFreshTransferReturn(fresh, captured, 1000); runCurrent()
            val record = result.await()!!
            assertEquals(ReceiverAuthorizationKind.TransferReturn, record.authorizationKind)
            assertEquals(ReceiverExecutionStage.Observed, record.stage)
            assertEquals(id(2), record.operationId); assertNotEquals(delivery.request.operationId, record.operationId)
            assertEquals(body, record.authorizationJson)
            assertEquals(desired, connectedJson.decodeFromString<ReceiverObservedPacket>(record.observedPacketJson!!).snapshot.state)
            assertNull(executor.enqueueFreshTransferReturn(fresh, captured, 1000).await())
            assertEquals(1, nativeCalls)
            val cold = ReceiverNativeExecutor(scope, fixed, native, backgroundScope, { true }, { 100 }, rxId(32))
            assertFalse(cold.initialize())
            assertNull(cold.enqueueFreshTransferReturn(fresh, captured, 1000).await())
            assertEquals(1, nativeCalls)
            assertEquals(1, executor.drain().drainedThrough)
        }
    }

    @Test fun busyDestinationCannotPauseBeforeItsIntentIsForcedAndColdStartupCannotReplayIt() = runTest {
        val scope = rxScope(); val root = temporary.newFolder().toPath(); var failForce = true; var pauses = 0
        val store = ReceiverExecutionFileStore({ root }, Dispatchers.Unconfined) { path ->
            if (failForce) error("Controlled force failure")
            FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) }
        }
        val snapshot = rxSnapshot(scope).copy(capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.Transfer)))
        val native = object : ReceiverNativePort {
            override fun snapshot() = snapshot
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("No generic command")
            override suspend fun joinDispatchBarrier() {}
            override suspend fun quiesceTransferDestination(delivery: TransferDelivery, preparationId: WireUuid,
                beforeEffectCurrent: () -> Boolean): ReceiverTransferSourceClosure {
                assertEquals(TransferPreparationStage.DispatchIntent, store.read(scope).transferPreparations.single().stage)
                assertTrue(beforeEffectCurrent()); pauses++
                return ReceiverTransferSourceClosure(preparationId, snapshot.copy(sequence = snapshot.sequence + 1, state = RuntimeState.Paused), JsonNull)
            }
        }
        val executor = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 }, rxId(30))
        assertTrue(executor.initialize())
        val original = delivery(scope, busy = true)
        val captured = ReceiverAuthorizationSnapshot(snapshot, 0)
        assertTrue(runCatching { executor.quiesceTransferDestination(original, id(3), captured, 1000) }.isFailure)
        assertEquals(0, pauses)
        failForce = false
        assertNotNull(executor.quiesceTransferDestination(original, id(3), captured, 1000))
        assertEquals(1, pauses)
        assertNull(executor.quiesceTransferDestination(original, id(3), captured, 1000))
        val cold = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 }, rxId(32))
        assertFalse(cold.initialize())
        assertNull(cold.quiesceTransferDestination(original, id(3), captured, 1000))
        assertEquals(1, pauses)
    }
}
