package com.ferrex.android.core.channels

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.decodeFromString
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelPreparedAdmissionTest {
    @Test fun issuedFiniteDataIsFencedByRealModeFactsAndFeedsTheSameControllerCasWithoutAnotherStart() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); val effects = RecordingChannelEffects(); val store = MemoryChannelStore()
        val ticket = finiteTicket()
        val entry = FiniteEntry(ticket.occurrence_id, ticket.media_id, "Derek", 1000, 700, ticket.media_id)
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 7, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, true, 700, 1000, FiniteSessionStatus.Playing, ticket)
        var facts = ChannelModeResponse(ChannelMode(3, null, null, 3), emptyList())
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(facts)
        }
        val context = ChannelPlaybackContext.Finite(binding, 9, 7, ticket)
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects, playbackCurrent = { it == context })
        controller.bind(binding); runCurrent()
        facts = ChannelModeResponse(ChannelMode(9, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(session)))
        val issued = ChannelPreparedPlayback(context, 17, 711)
        val admitted = controller.admitPrepared(issued) as ChannelResult.Success
        assertSame(issued, admitted.value); assertEquals(17L, admitted.value.initialViewingRevision); assertEquals(711L, admitted.value.resumePositionMs)
        assertTrue(controller.preparedCurrent(issued)); assertTrue(effects.playback.isEmpty()); assertTrue(effects.acknowledgements.isEmpty())
        assertTrue(delegate.mutations.isEmpty()); assertTrue(store.records.isEmpty())
        delegate.answer = { ChannelResult.Failure(ChannelFailure("rejected", 409, ChannelDelivery.Rejected, it.operationId)) }
        assertTrue(controller.finite(binding, CH_CHANNEL, FiniteCommand.Checkpoint(FiniteObservation(ticket, 4, 1, 730, 1000)), context)); runCurrent()
        val request = channelRequestJson.decodeFromString<FiniteCommandRequest>(delegate.mutations.single().body)
        assertEquals(9L, request.expected_mode_revision); assertEquals(7L, request.expected_session_revision)
        assertTrue(request.command is FiniteCommand.Checkpoint); assertTrue(effects.playback.isEmpty())
    }
    @Test fun independentInitialSeedAndExactPersonalWrapperAreRequiredAndLateAuthorityCannotAdmit() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); val effects = RecordingChannelEffects()
        var current = true; var gate: CompletableDeferred<ChannelResult<ChannelModeResponse>>? = null; var reads = 0
        var facts = ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(binding))))
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> { reads++; return gate?.await() ?: ChannelResult.Success(facts) }
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { current }, effects)
        controller.bind(binding); runCurrent()
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
        val issued = ChannelPreparedPlayback(context, 31, 700)
        val before = reads
        assertTrue(controller.admitPrepared(issued.copy(initialViewingRevision = 0)) is ChannelResult.Failure); assertEquals(before, reads)
        val wrongTicket = personalTicket().copy(viewing_binding = personalTicket().viewing_binding.copy(cursor_cycle = 1))
        facts = facts.copy(sessions = listOf(ChannelSessionDocument.Personal(personalSession(binding, wrongTicket))))
        assertTrue(controller.admitPrepared(issued) is ChannelResult.Failure)
        facts = facts.copy(sessions = listOf(ChannelSessionDocument.Personal(personalSession(binding))))
        assertSame(issued, (controller.admitPrepared(issued) as ChannelResult.Success).value)
        gate = CompletableDeferred()
        val pending = async { controller.admitPrepared(issued) }; runCurrent(); current = false
        gate!!.complete(ChannelResult.Success(facts))
        assertTrue(pending.await() is ChannelResult.Failure); assertFalse(controller.preparedCurrent(issued))
        assertTrue(effects.playback.isEmpty()); assertTrue(delegate.mutations.isEmpty())
    }
    @Test fun preparedFactsCannotClearAnOriginalUncertainMutationOrClaimItsReceipt() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        delegate.answer = { ChannelResult.Failure(ChannelFailure("uncertain", null, ChannelDelivery.Uncertain, it.operationId)) }
        val controller = ChannelController(delegate, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Checkpoint(PersonalObservation(personalTicket(), 1, 1, 710, 1000)))); runCurrent()
        val original = controller.admittedState().pending!!
        val issued = ChannelPreparedPlayback(ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket()), 31, 700)
        assertTrue(controller.admitPrepared(issued) is ChannelResult.Failure); assertFalse(controller.preparedCurrent(issued))
        assertEquals(original, controller.admittedState().pending); assertEquals(original, store.records.values.single())
        assertEquals(1, delegate.mutations.size); assertTrue(effects.playback.isEmpty()); assertTrue(effects.acknowledgements.isEmpty())
    }
}
