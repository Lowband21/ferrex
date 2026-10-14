@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test

class ReceiverLocalMutationRaceTest {
    @Test fun freshAuthorizationReplyAfterALaterLocalIntentCannotDispatchWithTheOlderServerEpoch() = runTest {
        var localMutation = 0L
        var dispatches = 0
        val native = object : ReceiverNativePort {
            override fun snapshot() = rxSnapshot()
            override fun localMutationSequence() = localMutation
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask {
                dispatches++
                error("Old authorized effect must never touch native state")
            }
            override suspend fun joinDispatchBarrier() {}
        }
        var writes = 0
        val store = object : ReceiverExecutionStore {
            override suspend fun read(scope: ReceiverExecutionScope) = ReceiverJournalSnapshot(scope = scope, sequence = 0, records = emptyList())
            override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal { writes++; error("No effect admission") }
            override suspend fun seal(scope: ReceiverExecutionScope) = ReceiverJournalSeal(read(scope), "fixture")
        }
        val executor = ReceiverNativeExecutor(rxScope(), store, native, backgroundScope, { true }, { 100 })
        assertTrue(executor.initialize())
        val captured = executor.authorizationSnapshot(rxScope())!!
        val authorization = AuthorizeCommand("server-digest", captured.snapshot)
        val permit = rxEnvelope().permit
        localMutation++ // Explicit human action happened while the exact-session authorize POST was in flight.
        assertEquals(4L, native.snapshot().fence.controlEpoch) // No fabricated server epoch change.
        assertNull(executor.enqueueFreshAuthorization(rxScope(), captured, connectedJson.encodeToString(permit),
            connectedJson.encodeToString(authorization), 1000, captured.snapshot.expected()).await())
        assertEquals(0, dispatches)
        assertEquals(0, writes)
    }
}
