@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

class ReceiverLocalSettlementTest {
    @Test fun intermediateEpochCannotReopenExecutionBeforeTheLatestLocalIntentSettles() = runTest {
        val native = object : ReceiverNativePort {
            override fun snapshot() = rxSnapshot()
            override fun dispatch(permit: ExecutionPermit): ReceiverNativeTask = error("No effect")
            override suspend fun joinDispatchBarrier() {}
        }
        val store = object : ReceiverExecutionStore {
            override suspend fun read(scope: ReceiverExecutionScope) = ReceiverJournalSnapshot(scope = scope, sequence = 0, records = emptyList())
            override suspend fun write(record: ReceiverExecutionRecord): ReceiverJournalSeal = error("No effect")
            override suspend fun seal(scope: ReceiverExecutionScope) = ReceiverJournalSeal(read(scope), "fixture")
        }
        fun facts(epoch: Long, settled: Long? = null) = ReceiverEnrollmentFacts(rxEndpoint(),
            ReceiverPresence(rxId(8), rxId(3), rxId(4), "Fixture", ReceiverPlatform.AndroidPhone, 1, "2026-10-14T10:00:00Z", PresenceState.Fresh),
            epoch, epoch, null, "2026-10-14T09:59:00Z", settled)
        val supervisor = ReceiverAuthoritySupervisor(backgroundScope, {}, { true }, {}, { scope, _ ->
            ReceiverNativeExecutor(scope, store, native, backgroundScope, { true }, { 100 })
        })
        supervisor.publish(rxEndpoint()); assertTrue(supervisor.enroll(facts(4)))
        supervisor.localMutation(1)
        supervisor.localMutation(2) // The second human action happened before the first C1 response returned.
        runCurrent()
        assertFalse(supervisor.enroll(facts(5, 1)))
        assertNull(supervisor.currentExecutor())
        assertFalse(supervisor.enroll(facts(6))) // Epoch alone is not the local-event correlation.
        assertTrue(supervisor.enroll(facts(6, 2)))
        assertNotNull(supervisor.currentExecutor())
    }
}
