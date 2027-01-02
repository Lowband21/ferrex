@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.channels

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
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

    /** What the app sees of a server that restarts: nothing at all, or the proxy in front of it. */
    private fun absent(id: String, proxied: Boolean = false, delivery: ChannelDelivery = ChannelDelivery.Uncertain) =
        ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", if (proxied) 502 else null, delivery, id))
    /** What plays on this device, so that a command can come from it. */
    private fun playing(binding: ChannelBinding) = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
    private fun TestScope.opened(transport: FakeChannelTransport, effects: RecordingChannelEffects = RecordingChannelEffects(),
        store: MemoryChannelStore = MemoryChannelStore(), port: ChannelTransport = transport) = ChannelController(port, store, backgroundScope, { true }, effects,
        playbackCurrent = { it == playing(transport.binding) }).also {
            it.bind(transport.binding); runCurrent(); it.open(CH_CHANNEL); runCurrent()
        }

    @Test fun anEndedItemStartsTheNextOneOnceTheServerIsBack() = runTest {
        for (proxied in listOf(false, true)) {
            val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
            val binding = transport.binding
            val controller = opened(transport, effects, store)
            var down = true
            transport.answer = { if (down) absent(it.operationId, proxied) else transport.acknowledge(it, directive = true) }
            val sample = PersonalObservation(personalTicket(), 7, 9, 1000, 1000)
            assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.CompleteItem(sample.ticket, sample), playing(binding)))
            runCurrent(); advanceTimeBy(60_000); runCurrent()
            assertTrue(controller.awaitsServer.value)
            assertNull("nothing to report while it waits", controller.admittedState().failure)
            assertTrue(effects.playback.isEmpty())
            down = false; advanceTimeBy(5_001); runCurrent()
            assertFalse(controller.awaitsServer.value)
            assertEquals(1, effects.playback.size)
            assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure); assertTrue(store.records.isEmpty())
            assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
            assertEquals(1, transport.mutations.map { it.body }.distinct().size)
        }
    }

    /** As over a connection that does not notice at once that nobody is there. */
    @Test fun anAttemptThatTakesLongIsAWaitAsWell() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val binding = transport.binding
        val controller = opened(transport, effects)
        var down = true
        transport.answer = { if (down) { delay(10_000); absent(it.operationId) } else transport.acknowledge(it, directive = true) }
        val sample = PersonalObservation(personalTicket(), 7, 9, 1000, 1000)
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.CompleteItem(sample.ticket, sample), playing(binding)))
        runCurrent(); advanceTimeBy(2_999); runCurrent()
        assertFalse("a server that is there takes this long as well", controller.awaitsServer.value)
        advanceTimeBy(2); runCurrent()
        assertTrue(controller.awaitsServer.value)
        advanceTimeBy(37_000); runCurrent()
        assertTrue(controller.awaitsServer.value)
        down = false
        advanceTimeBy(15_000); runCurrent()
        assertFalse(controller.awaitsServer.value)
        assertEquals(1, effects.playback.size)
        assertNull(controller.admittedState().pending)
    }

    @Test fun aServerThatStaysAwayIsAskedForTwoMinutesAndThenByHand() = runTest {
        val transport = FakeChannelTransport(); val binding = transport.binding
        val controller = opened(transport)
        transport.answer = { absent(it.operationId) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket()), playing(binding)))
        runCurrent(); advanceTimeBy(115_000); runCurrent()
        assertTrue(controller.awaitsServer.value)
        advanceTimeBy(10_000); runCurrent()
        assertFalse(controller.awaitsServer.value)
        assertNotNull(controller.admittedState().pending); assertEquals(ChannelDelivery.Uncertain, controller.admittedState().failure!!.delivery)
        val asked = transport.mutations.size
        advanceTimeBy(600_000); runCurrent()
        assertEquals(asked, transport.mutations.size)
        transport.answer = { transport.acknowledge(it) }
        assertTrue(controller.retryPending()); runCurrent()
        assertNull(controller.admittedState().pending)
        assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
    }

    /** By then Next can be forgotten, and only whoever pressed it can want it still. An end is not theirs to repeat. */
    @Test fun afterTwoMinutesOnlyAnEndIsSentAgainByItself() = runTest {
        val sample = PersonalObservation(personalTicket(), 7, 9, 1000, 1000)
        for ((command, again) in listOf(PersonalCommand.SkipTurn(sample.ticket, sample) to false, PersonalCommand.CompleteItem(sample.ticket, sample) to true)) {
            val transport = FakeChannelTransport(); val binding = transport.binding
            val controller = opened(transport)
            transport.answer = { absent(it.operationId) }
            assertTrue(controller.personal(binding, CH_CHANNEL, command, playing(binding)))
            runCurrent(); advanceTimeBy(125_000); runCurrent()
            assertTrue(controller.admittedState().failure!!.isAbsence)
            val asked = transport.mutations.size
            transport.answer = { transport.acknowledge(it) }
            controller.restored(); runCurrent()
            assertEquals(asked + if (again) 1 else 0, transport.mutations.size)
            assertEquals(!again, controller.admittedState().pending != null)
            assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
        }
    }

    @Test fun anEndIsToldFromANextThatSomebodyPressed() {
        val negotiation = channelCapabilities().negotiation(); val ticket = finiteTicket(); val personal = personalTicket()
        fun finite(command: FiniteCommand) = ChannelMutation.finite(CH_CHANNEL, FiniteCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, command), negotiation)
        fun personal(command: PersonalCommand) = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, command), negotiation)
        val last = FiniteObservation(ticket, 7, 9, 1000, 1000)
        assertTrue(finite(FiniteCommand.Advance(ticket, FiniteAdvanceReason.Eof, last)).ends)
        assertTrue(personal(PersonalCommand.CompleteItem(personal, PersonalObservation(personal, 7, 9, 1000, 1000))).ends)
        for (pressed in listOf(finite(FiniteCommand.Advance(ticket, FiniteAdvanceReason.UserSkip, last)), finite(FiniteCommand.NextItem(ticket, last)),
            personal(PersonalCommand.SkipTurn(personal)), personal(PersonalCommand.Exit()))) assertFalse(pressed.commandKind, pressed.ends)
    }

    @Test fun theServersReturnEndsTheWaitAndSendsAnUnansweredPauseAgain() = runTest {
        for (delivery in listOf(ChannelDelivery.Uncertain, ChannelDelivery.NotDispatched)) {
            val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val binding = transport.binding
            val controller = opened(transport, store = store)
            var down = true
            transport.answer = { if (down) absent(it.operationId, delivery = delivery) else transport.acknowledge(it) }
            val sample = PersonalObservation(personalTicket(), 7, 9, 500, 1000)
            assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(sample.ticket, sample), playing(binding)))
            runCurrent(); advanceTimeBy(20_000); runCurrent()
            val asked = transport.mutations.size
            down = false; controller.restored(); runCurrent()
            assertEquals("at once, not after the pause", asked + 1, transport.mutations.size)
            assertFalse(controller.awaitsServer.value); assertNull(controller.admittedState().pending)

            down = true
            assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Pause(sample), playing(binding))); runCurrent()
            val pause = controller.admittedState().pending!!.mutation
            assertEquals(pause, store.records.values.single().mutation)
            assertFalse("a pause waits without holding the player", controller.awaitsServer.value)
            down = false; controller.restored(); runCurrent()
            assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure)
            assertTrue(store.records.isEmpty())
            assertEquals(listOf(pause.operationId, pause.operationId), transport.mutations.takeLast(2).map { it.operationId })
            assertEquals(pause.body, transport.mutations.last().body)
        }
    }

    /** Whoever pressed Next on a board may look at something else by the time the server is back. */
    @Test fun whatNothingPlaysForTellsSoonAndDoesNotStartByItself() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val binding = transport.binding
        val controller = opened(transport, effects)
        transport.answer = { absent(it.operationId) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket())))
        runCurrent(); advanceTimeBy(6_999); runCurrent()
        assertNull(controller.admittedState().failure)
        advanceTimeBy(2); runCurrent()
        assertFalse(controller.awaitsServer.value)
        assertEquals(4, transport.mutations.size)
        assertTrue(controller.admittedState().failure!!.isAbsence)
        transport.answer = { transport.acknowledge(it, directive = true) }
        controller.restored(); runCurrent()
        assertEquals(4, transport.mutations.size)
        assertNotNull(controller.admittedState().pending); assertTrue(effects.playback.isEmpty())
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(5, transport.mutations.size)
        assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure)
    }

    @Test fun theMessageOfAStartThatWasNeverSentGoesOnceTheServerIsBack() = runTest {
        val transport = FakeChannelTransport(); val binding = transport.binding; val effects = RecordingChannelEffects()
        val controller = opened(transport, effects)
        transport.answer = { absent(it.operationId, delivery = ChannelDelivery.NotDispatched) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertNull("nothing to settle", controller.admittedState().pending)
        assertTrue(controller.admittedState().failure!!.isAbsence)
        controller.restored(); runCurrent()
        assertNull(controller.admittedState().failure)
        assertEquals(ChannelFeatureStatus.Ready, controller.admittedState().status)
        assertEquals("only whoever asked can ask again", 1, transport.mutations.size)
        assertTrue(effects.playback.isEmpty())
    }

    @Test fun leavingAChannelIsToldToTheServerOnceItIsBackAndHoldsNothing() = runTest {
        val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val binding = transport.binding
        val controller = opened(transport, store = store)
        var down = true
        transport.answer = { if (down) absent(it.operationId, proxied = true) else transport.acknowledge(it) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Exit()))
        runCurrent(); advanceTimeBy(60_000); runCurrent()
        assertFalse(controller.awaitsServer.value)
        assertNull(controller.admittedState().failure)
        down = false; advanceTimeBy(5_001); runCurrent()
        assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure); assertTrue(store.records.isEmpty())
        assertNull(controller.admittedState().mode!!.active_channel_id)
        assertEquals(1, transport.mutations.map { it.operationId }.distinct().size)
    }

    /** Before an exit the server is asked where it stands, and that as well has to wait for it. */
    private class Away(val server: FakeChannelTransport) : ChannelTransport by server {
        var down = false
        override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) =
            if (down) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.ReadOnly))
            else server.mode(binding, negotiation)
    }

    @Test fun anExitWaitsForTheServerAndForThePauseThatIsSentAgainFirst() = runTest {
        val transport = FakeChannelTransport(); val port = Away(transport); val binding = transport.binding
        val controller = opened(transport, port = port)
        transport.answer = { if (port.down) absent(it.operationId) else { delay(100); transport.acknowledge(it) } }
        port.down = true
        val sample = PersonalObservation(personalTicket(), 7, 9, 500, 1000)
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Pause(sample), playing(binding))); runCurrent()
        val exit = backgroundScope.async { controller.prepareExit(CH_CHANNEL, patient = true) }
        runCurrent(); advanceTimeBy(60_000); runCurrent()
        assertFalse(exit.isCompleted); assertNotNull(controller.admittedState().pending)
        port.down = false; controller.restored(); runCurrent()
        assertFalse("the pause is on its way", exit.isCompleted)
        advanceTimeBy(101); runCurrent()
        assertEquals(ChannelResult.Success(Unit), exit.await())
        assertNull(controller.admittedState().pending); assertNull(controller.admittedState().failure)
        assertEquals(listOf("pause", "pause"), transport.mutations.map { it.commandKind })
    }

    @Test fun anExitThatWaitsGivesWayToWhateverIsWantedNext() = runTest {
        val transport = FakeChannelTransport(); val port = Away(transport); val binding = transport.binding
        val controller = opened(transport, port = port)
        transport.answer = { absent(it.operationId) }
        port.down = true
        val exit = backgroundScope.async { controller.prepareExit(CH_CHANNEL, patient = true) }
        runCurrent(); advanceTimeBy(20_000); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        val start = controller.admittedState().pending
        assertNotNull(start)
        port.down = false; advanceTimeBy(5_001); runCurrent()
        assertEquals("channel_exit_superseded", (exit.await() as ChannelResult.Failure).error.code)
        assertEquals("the start can still be sent again", start, controller.admittedState().pending)
    }

    @Test fun anExitWaitsForTwoMinutesAndForARemoteNotAtAll() = runTest {
        val transport = FakeChannelTransport(); val port = Away(transport)
        val controller = opened(transport, port = port)
        port.down = true
        assertTrue((controller.prepareExit(CH_CHANNEL) as ChannelResult.Failure).error.isAbsence)
        val exit = backgroundScope.async { controller.prepareExit(CH_CHANNEL, patient = true) }
        runCurrent(); advanceTimeBy(121_000); runCurrent()
        assertFalse(exit.isCompleted)
        advanceTimeBy(1_001); runCurrent()
        assertTrue((exit.await() as ChannelResult.Failure).error.isAbsence)
    }

    @Test fun anErrorOfTheServerItselfIsNoOutage() = runTest {
        val transport = FakeChannelTransport(); val binding = transport.binding
        val controller = opened(transport)
        transport.answer = { ChannelResult.Failure(ChannelFailure("watch_retry", 503, ChannelDelivery.Uncertain, it.operationId)) }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket()), playing(binding)))
        for (second in 1..7) { advanceTimeBy(1_000); runCurrent(); assertFalse("$second s", controller.awaitsServer.value) }
        assertEquals(4, transport.mutations.size)
        assertEquals("watch_retry", controller.admittedState().failure!!.code)
        controller.restored(); runCurrent()
        assertEquals(4, transport.mutations.size)
    }

    @Test fun theServersReturnReadsAPageAgainThatCouldNotBeRead() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); var down = false; var modes = 0
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                modes++
                return if (down) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.ReadOnly)) else delegate.mode(binding, negotiation)
            }
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        assertNull(controller.admittedState().failure)
        controller.restored(); runCurrent()
        val read = modes
        controller.restored(); runCurrent()
        assertEquals("nothing is missing, so nothing is read", read, modes)
        down = true; controller.reload(); runCurrent()
        assertTrue(controller.admittedState().failure!!.isAbsence)
        down = false; controller.restored(); runCurrent()
        assertNull(controller.admittedState().failure)
        assertEquals(ChannelFeatureStatus.Ready, controller.admittedState().status)
    }
}
