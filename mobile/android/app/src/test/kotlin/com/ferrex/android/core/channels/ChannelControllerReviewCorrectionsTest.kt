package com.ferrex.android.core.channels

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

/** Faults occur at real controller persistence boundaries, after transport outcomes are learned. */
private class ReviewChannelStore : ChannelPendingStore {
    val records = mutableMapOf<ChannelJournalScope, ChannelPendingRecord>()
    var readGate: CompletableDeferred<Unit>? = null
    var reads = 0
    var writes = 0
    var clears = 0
    val failWrites = mutableSetOf<Int>()
    val failClears = mutableSetOf<Int>()
    override suspend fun read(scope: ChannelJournalScope): ChannelPendingRecord? {
        reads++; readGate?.await(); return records[scope]
    }
    override suspend fun write(record: ChannelPendingRecord) {
        writes++; if (writes in failWrites) error("write failed")
        records[record.scope] = record
    }
    override suspend fun clear(scope: ChannelJournalScope, operationId: String) {
        clears++; if (clears in failClears) error("clear failed")
        records[scope]?.let { check(it.mutation.operationId == operationId) }
        records.remove(scope)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelControllerReviewCorrectionsTest {
    @Test fun throwingNativeAndAcknowledgementCallbacksCannotLoseAnAcceptedSettlement() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); var nativeCalls = 0; var acknowledged = 0
        transport.answer = { transport.acknowledge(it, directive = true) }
        val effects = object : ChannelEffects {
            override fun onPlayback(context: ChannelPlaybackContext) { nativeCalls++; error("native publication failed") }
            override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) {
                acknowledged++; error("external acknowledgement callback failed")
            }
        }
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        val binding = channelBinding(); controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertEquals(1, nativeCalls); assertEquals(1, acknowledged)
        assertTrue(controller.settlement.value!!.result is ChannelResult.Success)
        assertEquals(transport.mutations.single().operationId, controller.settlement.value!!.operationId)
        assertNull(controller.admittedState().pending); assertTrue(store.records.isEmpty())
        assertEquals(4L, controller.admittedState().mode!!.revision)
    }

    @Test fun unrelatedNewerModeCannotClearAnUncertainOriginalCommand() = runTest {
        val delegate = FakeChannelTransport(); val store = ReviewChannelStore()
        var readback = ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession())))
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(readback)
        }
        delegate.answer = { mutation -> ChannelResult.Failure(ChannelFailure("channel_authentication_required", 401,
            ChannelDelivery.Uncertain, mutation.operationId)) }
        val controller = ChannelController(transport, store, backgroundScope, { true }, RecordingChannelEffects())
        val binding = channelBinding(); controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(personalTicket()))); runCurrent()
        val original = controller.admittedState().pending!!
        readback = readback.copy(mode = ChannelMode(100, CH_SOURCE, CH_DEVICE, 100))
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(original.mutation, controller.admittedState().pending!!.mutation)
        assertTrue(controller.admittedState().pending!!.hadUncertainDelivery)
        assertEquals(original.mutation, store.records.values.single().mutation)
        assertEquals(0, store.clears)
        assertEquals(2, delegate.mutations.size)
        assertEquals(listOf(original.mutation.operationId), delegate.mutations.map { it.operationId }.distinct())
        assertEquals(listOf(original.mutation.body), delegate.mutations.map { it.body }.distinct())
        assertEquals(ChannelDelivery.Uncertain, controller.admittedState().failure!!.delivery)
        assertEquals(3L, controller.admittedState().mode!!.revision)
    }

    @Test fun supersededReplaySettlesOriginalAndRetainsCurrentModeWithoutExecutingIt() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); val effects = RecordingChannelEffects(); var attempt = 0
        transport.answer = { mutation ->
            if (attempt++ == 0) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, mutation.operationId))
            else ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(
                ChannelMode(5, CH_SOURCE, CH_DEVICE, 4), null, null, ChannelCommandReceipt(mutation.operationId, 4, 3, true, false))))
        }
        val binding = channelBinding(); val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        val original = controller.state.value.pending!!.mutation
        assertTrue(controller.retryPending()); runCurrent()
        assertNull(controller.state.value.pending); assertTrue(store.records.isEmpty())
        assertEquals(5L, controller.state.value.mode!!.revision); assertEquals(CH_SOURCE, controller.state.value.mode!!.active_channel_id)
        assertEquals(original.operationId, transport.mutations[1].operationId); assertEquals(original.body, transport.mutations[1].body)
        assertTrue(effects.playback.isEmpty()); assertEquals(1, effects.acknowledgements.size)
        // The relaxed readback rule cannot authorize a mismatched current directive.
        transport.answer = { mutation ->
            val response = (transport.acknowledge(mutation, true) as ChannelResult.Success).value as ChannelMutationValue.Command
            ChannelResult.Success(response.copy(value = response.value.copy(mode = response.value.mode.copy(revision = 7),
                receipt = response.value.receipt!!.copy(mode_revision = 6, replayed = true, directive_current = true))))
        }
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertNotNull(controller.state.value.pending); assertTrue(effects.playback.isEmpty()); assertEquals(1, effects.acknowledgements.size)
    }
    @Test fun delayedRestoreGatesNewMutationsThenAutomaticallyReconcilesWithoutNativeEffect() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); val effects = RecordingChannelEffects(); val binding = channelBinding()
        val pending = ChannelPendingRecord(ChannelJournalScope.from(binding), 1, 2, personalSkip(), true)
        store.records[pending.scope] = pending; store.readGate = CompletableDeferred()
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); controller.open(CH_CHANNEL); runCurrent()
        assertEquals(1, store.reads); assertFalse(controller.state.value.recoveryRestored)
        assertEquals(ChannelFeatureStatus.Loading, controller.state.value.status)
        assertFalse(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)))
        assertFalse(controller.beginAuthoring(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        assertTrue(transport.mutations.isEmpty())
        store.readGate!!.complete(Unit); runCurrent()
        assertTrue(controller.state.value.recoveryRestored); assertNull(controller.state.value.pending)
        assertEquals(ChannelFeatureStatus.Ready, controller.state.value.status)
        controller.showDirectory(); controller.open(CH_CHANNEL); controller.reload(readJournal = true); runCurrent()
        assertEquals(1, store.reads); assertNull(controller.state.value.pending)
        assertEquals(pending.mutation.body, transport.mutations.single().body)
        assertEquals(pending.mutation.operationId, transport.mutations.single().operationId)
        assertTrue(store.records.isEmpty()); assertTrue(effects.playback.isEmpty())
    }
    @Test fun uncertaintyIsRememberedBeforeItsJournalRewriteFailsAndLaterRejectionCannotEraseIt() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); val effects = RecordingChannelEffects(); var attempt = 0
        store.failWrites += 2 // pre-dispatch write succeeds; persisting the learned uncertainty fails.
        transport.answer = { mutation -> ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409,
            if (attempt++ == 0) ChannelDelivery.Uncertain else ChannelDelivery.Rejected, mutation.operationId)) }
        val binding = channelBinding(); val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        val original = controller.state.value.pending!!.mutation
        assertTrue(controller.state.value.pending!!.hadUncertainDelivery); assertEquals("channel_recovery_store_unavailable", controller.state.value.failure!!.code)
        assertEquals(ChannelDelivery.Uncertain, controller.state.value.failure!!.delivery)
        assertTrue(controller.retryPending()); runCurrent()
        assertTrue(controller.state.value.pending!!.hadUncertainDelivery); assertEquals(original.body, transport.mutations.last().body)
        assertEquals(original.operationId, transport.mutations.last().operationId); assertEquals(0, store.clears)
        assertEquals(ChannelFeatureStatus.RecoveryRequired, controller.state.value.status); assertTrue(effects.playback.isEmpty())
    }
    @Test fun acknowledgedOutcomeSurvivesFailedClearAndCleanupRetryDoesNotResendTheCommand() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); val effects = RecordingChannelEffects()
        store.failClears += 1; transport.answer = { transport.acknowledge(it, true) }
        val binding = channelBinding(); val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        assertNotNull(controller.state.value.pending); assertFalse(controller.state.value.sending)
        assertEquals("channel_recovery_store_unavailable", controller.state.value.failure!!.code); assertTrue(effects.playback.isEmpty())
        assertEquals(ChannelDelivery.Uncertain, controller.state.value.failure!!.delivery)
        transport.answer = { ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409, ChannelDelivery.Rejected, it.operationId)) }
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(1, transport.mutations.size); assertEquals(2, store.clears)
        assertNull(controller.state.value.pending); assertTrue(store.records.isEmpty())
        assertEquals(1, effects.playback.size); assertEquals(1, effects.acknowledgements.size); assertFalse(controller.retryPending())
    }
    @Test fun freshDefinitiveRejectionRemainsDefinitiveWhenItsLocalClearNeedsRetry() = runTest {
        val transport = FakeChannelTransport(); val store = ReviewChannelStore(); store.failClears += 1
        transport.answer = { ChannelResult.Failure(ChannelFailure("watch_state_initialization_required", 409, ChannelDelivery.Rejected, it.operationId)) }
        val binding = channelBinding(); val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        assertNotNull(controller.state.value.pending); assertFalse(controller.state.value.pending!!.hadUncertainDelivery)
        assertEquals(ChannelDelivery.Rejected, controller.state.value.failure!!.delivery)
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(1, transport.mutations.size); assertNull(controller.state.value.pending); assertTrue(store.records.isEmpty())
        assertEquals("watch_state_initialization_required", controller.state.value.failure!!.code)
        assertEquals(ChannelDelivery.Rejected, controller.state.value.failure!!.delivery); assertEquals(ChannelFeatureStatus.Failed, controller.state.value.status)
        assertFalse(controller.retryPending()); assertTrue(effects.playback.isEmpty())
    }
    @Test fun aForecastTickWaitsForAnExplicitRefreshAndItsResult() = runTest {
        val base = FakeChannelTransport()
        val release = CompletableDeferred<Unit>()
        var reads = 0
        var refusal: ChannelFailure? = null
        val transport = object : ChannelTransport by base {
            override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation,
                limit: Int): ChannelResult<ChannelForecast> {
                reads++
                release.await()
                refusal?.let { return ChannelResult.Failure(it) }
                return base.forecast(binding, channelId, negotiation, limit)
            }
        }
        val controller = ChannelController(transport, ReviewChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(channelBinding()); runCurrent()
        controller.open(CH_CHANNEL); runCurrent()
        val interval = base.capability.personal_channels!!.refresh_after_ms.coerceIn(1_000, 60_000)
        base.forecastFailure = true
        controller.setForecastVisible(true)
        controller.refreshForecast(); runCurrent()
        advanceTimeBy(3 * interval); runCurrent()
        assertEquals(1, reads)
        release.complete(Unit); runCurrent()
        assertNotNull(controller.state.value.forecastFailure)
        base.forecastFailure = false
        advanceTimeBy(interval); runCurrent()
        assertEquals(2, reads)
        assertNull(controller.state.value.forecastFailure)
        refusal = ChannelFailure("channel_access_denied", 403, ChannelDelivery.ReadOnly)
        advanceTimeBy(interval); runCurrent()
        assertEquals(refusal, controller.state.value.forecastFailure)
        controller.setForecastVisible(false)
    }

    @Test fun forecastPollingSilentlyExpiresThePreviewAndLeavesExplicitFailuresUntilRecovery() = runTest {
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, ReviewChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(channelBinding()); runCurrent()
        controller.open(CH_CHANNEL); runCurrent()
        fun board() = requireNotNull(controller.admittedState().board { _, _, _ -> null })
        val current = board().current
        val interval = transport.capability.personal_channels!!.refresh_after_ms.coerceIn(1_000, 60_000)
        fun poll() { advanceTimeBy(interval); runCurrent() }
        assertFalse(board().forecastStale)
        transport.forecastFailure = true
        controller.setForecastVisible(true); runCurrent()
        repeat(3) {
            poll()
            assertTrue(board().forecastStale)
            assertTrue(board().future.isEmpty())
            assertEquals(current, board().current)
            assertTrue(board().canPlay)
            assertNull(controller.state.value.forecastFailure)
            assertNull(controller.state.value.failure)
        }
        controller.refreshForecast(); runCurrent()
        val explicit = requireNotNull(controller.state.value.forecastFailure)
        poll()
        assertEquals(explicit, controller.state.value.forecastFailure)
        transport.forecastFailure = false
        poll()
        assertNull(controller.state.value.forecastFailure)
        assertFalse(board().forecastStale)
        controller.setForecastVisible(false)
    }

    @Test fun forecastFailureAndRecoveryKeepCurrentTurnControlsAndNeverEraseMutationErrors() = runTest {
        val transport = FakeChannelTransport(); val binding = channelBinding(); val controller = ChannelController(transport, ReviewChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val current = (controller.state.value.session as ChannelSessionDocument.Personal).session.current_turn
        transport.forecastFailure = true; controller.refreshForecast(); runCurrent()
        assertNotNull(controller.state.value.forecastFailure); assertNull(controller.state.value.failure)
        assertEquals(ChannelFeatureStatus.Ready, controller.state.value.status)
        assertTrue(controller.admittedState().board { _, _, _ -> null }!!.canPlay)
        assertTrue(controller.admittedState().board { _, _, _ -> null }!!.canSkip)
        transport.forecastFailure = false; controller.refreshForecast(); runCurrent()
        assertNull(controller.state.value.forecastFailure); assertEquals(ChannelFeatureStatus.Ready, controller.state.value.status)
        assertEquals(current, (controller.state.value.session as ChannelSessionDocument.Personal).session.current_turn)
        for (delivery in listOf(ChannelDelivery.Rejected, ChannelDelivery.Uncertain)) {
            val nextTransport = FakeChannelTransport()
            nextTransport.answer = { ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409, delivery, it.operationId)) }
            val next = ChannelController(nextTransport, ReviewChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
            next.bind(binding); runCurrent(); next.open(CH_CHANNEL); runCurrent()
            next.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
            val error = next.state.value.failure; val phase = next.state.value.status; val pending = next.state.value.pending
            nextTransport.forecastFailure = true; next.refreshForecast(); runCurrent()
            nextTransport.forecastFailure = false; next.refreshForecast(); runCurrent()
            assertNull(next.state.value.forecastFailure); assertEquals(error, next.state.value.failure)
            assertEquals(phase, next.state.value.status); assertEquals(pending, next.state.value.pending)
            assertEquals(1, nextTransport.mutations.size)
        }
    }
}
