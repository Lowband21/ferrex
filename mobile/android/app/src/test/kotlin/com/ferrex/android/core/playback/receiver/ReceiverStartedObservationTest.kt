@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test

class ReceiverStartedObservationTest {
    @Test fun startedBindsOnlyThePreparedContextWithinItsActualAllocatedGeneration() = runTest {
        for (rotatedAgain in listOf(false, true)) {
            val scope = rxScope()
            val prepared = PreparedPlayback.Ordinary(binding = (rxContext() as PlaybackContext.Ordinary).binding,
                initialViewingRevision = 13, resumePositionMs = 60000)
            val baseline = rxSnapshot(scope).copy(fence = ReceiverFence(scope.incarnation, 4, 2), context = null,
                state = RuntimeState.Idle, position = null,
                capabilities = ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val authorization = AuthorizeCommand("actual-delivery-digest", baseline)
            val permit = ExecutionPermit(rxId(12), rxId(13), "2026-10-14T12:00:15Z", baseline.expected(),
                Action.PlaySelected(StartTarget.OrdinaryMedia(prepared.binding.mediaId, StartIntent.Resume), Placement.Now), prepared)
            var record: ReceiverExecutionRecord? = null
            val store = object : ReceiverExecutionStore {
                override suspend fun read(scope: ReceiverExecutionScope) = ReceiverJournalSnapshot(scope = scope,
                    sequence = if (record == null) 0 else 1, executorInstanceId = record?.executorInstanceId,
                    lastDispatchSequence = if (record == null) 0 else 1, records = listOfNotNull(record))
                override suspend fun write(next: ReceiverExecutionRecord): ReceiverJournalSeal {
                    record = mergeReceiverRecord(record, next)
                    return ReceiverJournalSeal(read(scope), "fixture")
                }
                override suspend fun seal(scope: ReceiverExecutionScope) = ReceiverJournalSeal(read(scope), "fixture")
            }
            val actual = baseline.copy(sequence = baseline.sequence + 1, context = PlaybackContext.Ordinary(prepared.binding), state = RuntimeState.Playing,
                fence = baseline.fence.copy(localGeneration = if (rotatedAgain) 3 else 2), position = null)
            val native = object : ReceiverNativePort {
                override fun snapshot() = baseline
                override fun dispatch(permit: ExecutionPermit) = object : ReceiverNativeTask {
                    override suspend fun join() = ReceiverObservedPacket(permit.executionId,
                        effect = ObservedEffect.Started(PlaybackContext.Ordinary(prepared.binding), null), snapshot = actual)
                }
                override suspend fun joinDispatchBarrier() {}
            }
            val executor = ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
            assertTrue(executor.initialize())
            val result = executor.enqueueFreshAuthorization(scope, executor.authorizationSnapshot(scope)!!,
                connectedJson.encodeToString(permit), connectedJson.encodeToString(authorization), 1000,
                baseline.expected().copy(fence = baseline.fence.copy(localGeneration = 1), snapshotSequence = 6))
            runCurrent()
            val completed = runCatching { result.await() }
            assertEquals(!rotatedAgain, completed.isSuccess)
            assertEquals(if (rotatedAgain) ReceiverExecutionStage.Unknown else ReceiverExecutionStage.Observed, record!!.stage)
        }
    }
}
