@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.channels

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.*
import org.junit.Test
import org.junit.Assert.*

class ChannelRecoveryRegressionTest {
    @Test fun uncertainCheckpointIsDroppedBeforeSkipAndEof() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore()
        val controller = ChannelController(transport, store, backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        transport.answer = { if (it.checkpoint) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) else transport.acknowledge(it) }
        val sample = PersonalObservation(personalTicket(), 7, 8, 900, 1000)
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Checkpoint(sample))); runCurrent()
        assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure); assertTrue(store.records.isEmpty())
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(sample.ticket, sample))); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.CompleteItem(sample.ticket, sample))); runCurrent()
        assertEquals(listOf("checkpoint", "skip_turn", "complete_item"), transport.mutations.map { it.commandKind })
        assertNull(controller.admittedState().pending)
    }

    @Test fun criticalRetriesPreserveIdAndPayloadAcrossLostResponses() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        var calls = 0
        transport.answer = { if (++calls < 4) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) else transport.acknowledge(it) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket())))
        runCurrent(); advanceTimeBy(7_001); runCurrent()
        assertEquals(4, transport.mutations.size)
        assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
        assertEquals(1, transport.mutations.map { it.body }.distinct().size)
        assertNull(controller.admittedState().pending)
    }

    @Test fun newCorpusRequiresAnExactReceiptWithoutRestoringPlaybackIntent() = runTest {
        val old = channelBinding(); val binding = old.copy(corpusRevision = old.corpusRevision + 1)
        val transport = FakeChannelTransport(); val store = MemoryChannelStore()
        val mutation = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, PersonalCommand.SkipTurn(personalTicket())), channelCapabilities().negotiation())
        store.write(ChannelPendingRecord(ChannelJournalScope.from(old), old.policyRevision, old.corpusRevision, mutation, true))
        val receipt = CompletableDeferred<Unit>()
        transport.binding = binding
        transport.answer = {
            receipt.await()
            transport.acknowledge(it, directive = true)
        }
        val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent()
        // Only the original receipt can settle this Skip command.
        assertEquals(mutation.operationId, transport.mutations.single().operationId)
        assertEquals(mutation.body, transport.mutations.single().body)
        assertEquals(mutation.operationId, store.records.values.single().mutation.operationId)
        assertNotNull(controller.admittedState().pending)
        assertTrue(effects.playback.isEmpty())
        receipt.complete(Unit); runCurrent()
        assertNull(controller.admittedState().pending); assertTrue(store.records.isEmpty())
        assertEquals(1, transport.mutations.size); assertTrue(effects.playback.isEmpty())
        assertEquals(4, controller.admittedState().mode!!.revision)
    }

    @Test fun restartRequiresTheOriginalLoginsCompletionReceiptDespiteANewerMode() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore()
        val mutation = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 2, 1, 1, CH_DEVICE, PersonalCommand.CompleteItem(personalTicket(), PersonalObservation(personalTicket(), 7, 9, 1000, 1000))), channelCapabilities().negotiation())
        store.write(ChannelPendingRecord(ChannelJournalScope.from(binding), binding.policyRevision, binding.corpusRevision, mutation, true))
        val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(channelBinding(login = "another-login")); runCurrent()
        assertNull(controller.admittedState().pending)
        assertEquals(mutation.operationId, store.records.values.single().mutation.operationId)
        assertTrue(transport.mutations.isEmpty())
        val receipt = CompletableDeferred<Unit>()
        transport.answer = { receipt.await(); transport.acknowledge(it) }
        controller.bind(binding); runCurrent()
        assertEquals(3, controller.admittedState().mode!!.revision)
        assertEquals(mutation.operationId, transport.mutations.single().operationId)
        assertEquals(mutation.body, transport.mutations.single().body)
        assertEquals(mutation.body, store.records.values.single().mutation.body)
        receipt.complete(Unit); runCurrent()
        assertNull(controller.admittedState().pending); assertTrue(store.records.isEmpty())
        assertEquals(1, transport.mutations.size)
        assertTrue(effects.playback.isEmpty())
        assertNotNull(controller.retainedSession(CH_CHANNEL))
    }

    @Test fun cancelledRemoteAcknowledgementSettlesWithoutInstallingPlayback() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val gate = CompletableDeferred<Unit>()
        val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        transport.answer = { gate.await(); transport.acknowledge(it, directive = true) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL), commandId = CH_OPERATION, remoteOrigin = true))
        runCurrent(); controller.cancelRemoteCommand(CH_OPERATION); gate.complete(Unit); runCurrent()
        assertNull(controller.admittedState().pending); assertTrue(effects.playback.isEmpty())
        assertEquals(CH_OPERATION, controller.settlement.value!!.operationId)
        assertEquals(4, controller.admittedState().mode!!.revision)
    }
    @Test fun automaticCriticalRetriesKeepEarlierUncertaintyUntilExactSuccess() = runTest {
        for (kind in listOf("complete", "skip", "exit")) {
            val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore()
            val controller = ChannelController(transport, store, backgroundScope, { true }, RecordingChannelEffects())
            controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
            var calls = 0
            transport.answer = { ChannelResult.Failure(ChannelFailure(if (++calls == 1) "channel_transport_unavailable" else "channel_authentication_required",
                if (calls == 1) null else 401, if (calls == 1) ChannelDelivery.Uncertain else ChannelDelivery.Rejected, it.operationId)) }
            val sample = PersonalObservation(personalTicket(), 7, 9, 1000, 1000)
            val command = when (kind) { "complete" -> PersonalCommand.CompleteItem(sample.ticket, sample); "skip" -> PersonalCommand.SkipTurn(sample.ticket, sample); else -> PersonalCommand.Exit(sample) }
            assertTrue(controller.personal(binding, CH_CHANNEL, command)); runCurrent(); advanceTimeBy(1_001); runCurrent()
            val pending = controller.admittedState().pending!!
            assertTrue(kind, pending.hadUncertainDelivery); assertEquals(ChannelDelivery.Uncertain, controller.admittedState().failure!!.delivery)
            assertEquals(2, transport.mutations.size); assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
            assertEquals(pending.mutation.body, transport.mutations.last().body); assertEquals(pending, store.records.values.single())
            transport.answer = { transport.acknowledge(it) }
            assertTrue(controller.retryPending()); runCurrent()
            assertNull(controller.admittedState().pending); assertTrue(store.records.isEmpty())
            assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
            assertEquals(1, transport.mutations.map { it.body }.distinct().size)
        }
    }

    @Test fun freshRejectedCriticalAttemptsClearButUncertainThenAcceptedSettles() = runTest {
        for (uncertainFirst in listOf(false, true)) {
            val transport = FakeChannelTransport(); val store = MemoryChannelStore()
            val controller = ChannelController(transport, store, backgroundScope, { true }, RecordingChannelEffects())
            val binding = channelBinding(); controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
            var calls = 0
            transport.answer = { mutation -> calls++
                if (uncertainFirst && calls == 2) transport.acknowledge(mutation)
                else ChannelResult.Failure(ChannelFailure("channel_retry", 503, if (uncertainFirst) ChannelDelivery.Uncertain else ChannelDelivery.Rejected, mutation.operationId))
            }
            assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket()))); runCurrent(); advanceTimeBy(7_001); runCurrent()
            assertNull(controller.admittedState().pending); assertTrue(store.records.isEmpty())
            assertEquals(if (uncertainFirst) 2 else 4, transport.mutations.size)
            assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
            if (!uncertainFirst) assertEquals(ChannelDelivery.Rejected, controller.admittedState().failure!!.delivery)
        }
    }

}
