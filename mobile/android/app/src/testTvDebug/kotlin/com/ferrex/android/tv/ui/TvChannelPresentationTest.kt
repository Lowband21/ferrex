package com.ferrex.android.tv.ui

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.tv.ui.channels.*
import org.junit.Assert.*
import org.junit.Test

/** New view-to-owner admission behavior; no rerun of the shared command/engine suites. */
class TvChannelPresentationTest {
    private val resolver = ChannelMediaIdentityResolver { _, _, _ -> null }
    private fun personal() = ChannelFeatureState(binding = channelBinding(), capabilities = channelCapabilities(),
        scene = ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL), status = ChannelFeatureStatus.Ready,
        selected = ChannelDocument.Personal(personalDefinition()), session = ChannelSessionDocument.Personal(personalSession()),
        mode = ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), recoveryRestored = true)
    private fun finite(): ChannelFeatureState {
        val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Episode", 1000, 700, CollectionMediaId("series", CH_MEDIA))
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash",
            FinitePreviewRequest("Lineup", CH_CHANNEL, source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
        return personal().copy(selected = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false)),
            session = ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2,
                ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, true, 700, 1000, FiniteSessionStatus.Playing, finiteTicket())))
    }

    private fun model(state: ChannelFeatureState, runtime: ChannelRuntimeReadState = ChannelRuntimeReadState(true)) =
        channelFeatureReadModel(state, null, emptyList(), runtime, resolver, 100)
    private fun owned(state: ChannelFeatureState): ChannelPlaybackContext = when (val session = state.session) {
        is ChannelSessionDocument.Finite -> ChannelPlaybackContext.Finite(state.binding!!, 3, 2, session.session.ticket!!)
        is ChannelSessionDocument.Personal -> ChannelPlaybackContext.Personal(state.binding!!, 3, 2, session.session.ticket!!)
        null -> error("fixture needs session")
    }

    @Test fun aSoloPressCannotTurnIntoAConfirmedMoveBetweenRenderAndDispatch() {
        val access = ChannelAccess("private", true, com.ferrex.android.core.collections.ChannelProgress.Individual)
        val mode = ChannelMode(3, CH_CHANNEL, CH_SOURCE, 3)
        var state = personal().copy(mode = mode,
            selected = ChannelDocument.Personal(personalDefinition().copy(access = access)))
        val calls = mutableListOf<ChannelPlayChoice>()
        val ports = TvChannelPlaybackActions(playOption = { _, choice -> calls.add(choice) })
        fun view() = tvChannelPresentation({ state }, { model(state) }, ports, { true },
            { _, _ -> false }, { false }, { false }, {})
        val before = view()
        val offer = ChannelMoveOffer(state.scene, mode, "Living room")
        val move = ChannelPlayChoice.Move(offer)
        assertTrue(before.actions.playOption(ChannelPlayChoice.Solo))
        assertFalse(before.actions.playOption(move))
        state = state.copy(moveOffer = offer)
        assertFalse(before.actions.playOption(ChannelPlayChoice.Solo))
        assertFalse(before.actions.playOption(move))
        val busy = view()
        assertFalse(busy.actions.playOption(ChannelPlayChoice.Solo))
        assertTrue(busy.actions.playOption(move))
        state = state.copy(moveOffer = null)
        assertFalse(busy.actions.playOption(move))
        assertEquals(listOf(ChannelPlayChoice.Solo, move), calls)
    }

    @Test fun homePlayRequiresTheSameDeliveryAndCannotMovePlaybackOrResurrectAWithdrawnItem() {
        val shown = model(personal())
        val active = shown.board as ChannelBoardReadModel.Personal
        val run = active.session!!
        val current = run.current_turn!!.items.first()
        val read = ChannelHomeReadState(ChannelHomeReadKey(channelBinding(), 1, listOf(CH_CHANNEL)),
            supported = true, fresh = true, summaries = homeSummaryFixture(listOf(CH_CHANNEL)))
        val card = channelHomePresentation(read, resolver).cards.single().copy(
            definitionRevision = active.definition.revision, sessionRevision = run.revision)
        assertTrue(shown.canPlayFromHome(card))
        assertFalse(shown.copy(playbackMode = shown.playbackMode!!.copy(device_id = CH_SOURCE)).canPlayFromHome(card))
        assertFalse(shown.canPlayFromHome(card.copy(sessionRevision = card.sessionRevision + 1)))
        assertFalse(shown.canPlayFromHome(card.copy(current = card.current!!.copy(occurrenceId = CH_SOURCE))))
        val hidden = current.copy(notice = ChannelItemNotice("missing", "Unavailable"))
        assertFalse(shown.copy(board = active.copy(session = run.copy(next_item = hidden))).canPlayFromHome(card))
        val fixed = model(finite())
        val fixedCard = card.copy(kind = HomeChannelKindV1.Finite, definitionRevision = 1,
            current = card.current!!.copy(turnId = null, sourceId = null))
        assertTrue(fixed.canPlayFromHome(fixedCard))
        assertFalse(fixed.canPlayFromHome(fixedCard.copy(sessionId = CH_SOURCE)))
    }

    @Test fun onlyTheLastFiniteDeliveryExplainsThatSkippingEndsTheRun() {
        val active = model(finite()).board as ChannelBoardReadModel.Finite
        assertEquals("Skip last title", active.advanceLabel)
        assertNotNull(active.advanceConfirmation)
        val session = active.session!!
        val original = session.lineup.entries.first()
        val next = original.copy(occurrence_id = CH_SOURCE)
        val continuing = active.copy(session = session.copy(lineup = session.lineup.copy(entries = listOf(original, next))))
        assertEquals("Next title", continuing.advanceLabel)
        assertNull(continuing.advanceConfirmation)
    }

    @Test fun sourceRecoveryRequiresTheExactDisplayedPhaseAndMountedVisit() {
        val original = personal()
        val pending = ChannelPendingRecord(ChannelJournalScope.from(original.binding!!), 1, 2, personalSkip(), true,
            ChannelSourceAdmission(ChannelSourcePurpose.SkipTurn, CH_OPERATION, ChannelSourcePhase.Captured))
        var state = original.copy(pending = pending, status = ChannelFeatureStatus.RecoveryRequired)
        var visible = true; var retries = 0
        fun view() = tvChannelPresentation({ state }, { model(state) }, TvChannelPlaybackActions(),
            { visible }, { _, _ -> true }, { true }, { retries++; true }, {})
        val captured = view()
        state = state.copy(pending = pending.copy(source = pending.source!!.copy(phase = ChannelSourcePhase.External)))
        assertFalse(captured.actions.retryPending())
        val external = view()
        assertTrue(external.actions.retryPending())
        visible = false
        assertFalse(external.actions.retryPending())
        visible = true
        state = state.copy(pending = state.pending!!.copy(source = state.pending!!.source!!.copy(operationId = CH_SOURCE)))
        assertFalse(external.actions.retryPending())
        assertEquals(1, retries)
    }

    @Test fun finiteAndPersonalBoardsAndIntentsRemainDistinct() {
        var state = finite()
        val played = mutableListOf<TvChannelPlaybackIntent>()
        val inspected = mutableListOf<TvChannelItemIntent>()
        val ports = TvChannelPlaybackActions(play = { played += it; true }, details = { inspected += it })
        fun view() = tvChannelPresentation({ state }, { model(state) }, ports, { true }, { _, _ -> true }, { true }, { false }, {})
        val finite = view()
        assertTrue(finite.board is ChannelBoardReadModel.Finite)
        assertTrue(finite.actions.play())
        assertTrue(played.single() is TvChannelPlaybackIntent.Finite)
        assertTrue(finite.actions.details(CH_OCCURRENCE))
        assertTrue(inspected.single() is TvChannelItemIntent.Finite)
        state = personal()
        assertFalse(finite.actions.play())
        val personal = view()
        assertTrue(personal.board is ChannelBoardReadModel.Personal)
        assertTrue(personal.actions.play())
        assertTrue(played.last() is TvChannelPlaybackIntent.Personal)
        assertTrue(personal.actions.details(CH_OCCURRENCE))
        assertTrue(inspected.last() is TvChannelItemIntent.Personal)
        val unbound = tvChannelPresentation({ state }, { model(state) }, TvChannelPlaybackActions(), { true }, { _, _ -> true }, { true }, { false }, {})
        assertFalse(unbound.playBound)
        assertFalse(unbound.actions.play())
    }

    @Test fun missingCapabilitiesNeverExposePlaybackEvenWithASavedSession() {
        val state = personal().copy(capabilities = null)
        val board = model(state, ChannelRuntimeReadState(true, ownedContext = owned(state))).board!!
        assertNull(board.localPlay.action)
        assertFalse(board.canNextTurn)
    }

    @Test fun upcomingDetailsRequireTheDisplayedTurnAndFreshForecast() {
        var state = personal()
        val inspected = mutableListOf<TvChannelItemIntent>()
        val view = tvChannelPresentation({ state }, { model(state) },
            TvChannelPlaybackActions(play = { error("Inspection must not play") }, details = { inspected += it }),
            { true }, { _, _ -> false }, { false }, { false }, {})
        val turn = view.board!!.board.future.single()
        val item = turn.items.single()
        assertTrue(view.actions.details(item.key, turn.key))
        assertEquals(item, inspected.single().item)
        state = state.copy(forecast = channelForecast().copy(stale = true))
        assertFalse(view.actions.details(item.key, turn.key))
        assertEquals(1, inspected.size)
    }

    @Test fun capturedCallbacksCannotTargetAnotherVisitAuthorityOrHiddenView() {
        val original = personal(); var state = original; var visible = true; var calls = 0
        val p = tvChannelPresentation({ state }, { model(state) },
            TvChannelPlaybackActions(play = { calls++; true }, nextTurn = { calls++; true }),
            { visible }, { _, _ -> true }, { calls++; true }, { calls++; true }, {})
        state = original.copy(scene = original.scene.copy(generation = 2))
        assertFalse(p.actions.play()); assertFalse(p.actions.reload())
        state = original.copy(binding = original.binding!!.copy(policyRevision = 99))
        assertFalse(p.actions.nextTurn()); assertFalse(p.actions.reload())
        state = original; visible = false
        assertFalse(p.actions.play()); assertFalse(p.actions.nextTurn())
        assertEquals(0, calls)
    }

    @Test fun nextTurnRequiresCurrentSharedRuntimeOwnership() {
        val state = personal(); var ready = false; var calls = 0
        val ports = TvChannelPlaybackActions(nextTurn = { calls++; true })
        fun view() = tvChannelPresentation({ state }, { model(state, ChannelRuntimeReadState(true, ownedContext = owned(state).takeIf { ready })) }, ports, { true }, { _, _ -> true }, { true }, { false }, {})
        val cold = view()
        assertFalse(cold.nextTurnBound); assertFalse(cold.actions.nextTurn())
        assertTrue(cold.savedAdvanceBound)
        ready = true
        assertFalse(cold.actions.advanceSaved())
        val active = view()
        assertTrue(active.nextTurnBound); assertTrue(active.actions.nextTurn())
        ready = false
        assertFalse(active.actions.nextTurn()); assertEquals(1, calls)
    }

    @Test fun nativeNextMatchesTheDisplayedTicketAndCannotAdvanceAfterViewRetirement() {
        var state = finite(); var visible = true; var advances = 0
        fun view() = tvChannelPresentation({ state }, { model(state, ChannelRuntimeReadState(true, owned(state))) },
            TvChannelPlaybackActions(nextTurn = { advances++; true }), { visible }, { _, _ -> true }, { true }, { false }, {})
        val finiteContext = owned(state) as ChannelPlaybackContext.Finite
        val last = tvChannelPlayerPresentation(view(), finiteContext)!!
        assertEquals("Skip last title", last.nextLabel)
        assertTrue(last.nextEnabled)
        assertNotNull(last.confirmation)
        val session = (state.session as ChannelSessionDocument.Finite).session
        val entry = session.lineup.entries.single()
        val order = session.lineup.copy(entries = listOf(entry, entry.copy(occurrence_id = CH_SOURCE)))
        state = state.copy(session = ChannelSessionDocument.Finite(session.copy(lineup = order)))
        last.next()
        assertEquals(0, advances)
        val finiteNext = tvChannelPlayerPresentation(view(), finiteContext)!!
        assertEquals("Next title", finiteNext.nextLabel); assertTrue(finiteNext.nextEnabled)
        assertNull(finiteNext.confirmation)
        finiteNext.next(); assertEquals(1, advances)
        assertNull(tvChannelPlayerPresentation(view(), finiteContext.copy(binding = finiteContext.binding.copy(policyRevision = 99))))
        state = personal()
        assertNull(tvChannelPlayerPresentation(view(), finiteContext))
        val personalContext = owned(state) as ChannelPlaybackContext.Personal
        val personalNext = tvChannelPlayerPresentation(view(), personalContext)!!
        assertEquals("Next turn", personalNext.nextLabel); assertTrue(personalNext.nextEnabled)
        assertNull(tvChannelPlayerPresentation(view(), personalContext.copy(ticket = personalContext.ticket.copy(
            ticket = personalContext.ticket.ticket.copy(server_generation = 99)))))
        visible = false
        personalNext.next(); finiteNext.next(); assertEquals(1, advances)
    }

    @Test fun capturedRefusedLaunchRetryCannotBecomeANewResumeCommand() {
        val state = personal(); var refused: ChannelPlaybackContext? = owned(state); var calls = 0
        fun view() = tvChannelPresentation({ state }, { model(state, ChannelRuntimeReadState(true, refusedLaunchContext = refused)) },
            TvChannelPlaybackActions(play = { calls++; true }), { true }, { _, _ -> true }, { true }, { false }, {})
        val retry = view()
        assertEquals(ChannelLocalPlayAction.RetryRefusedLaunch, retry.board!!.localPlay.action)
        assertTrue(retry.actions.play())
        refused = null
        assertEquals(ChannelLocalPlayAction.Resume, view().board!!.localPlay.action)
        assertFalse(retry.actions.play())
        assertEquals(1, calls)
    }

    @Test fun futureReadFailurePreservesControlsButRecoveryGatesThemAndRetryStaysOriginal() {
        val original = personal(); var state = original; var plays = 0; var retries = 0
        fun view() = tvChannelPresentation({ state }, { model(state) }, TvChannelPlaybackActions(play = { plays++; true }),
            { true }, { _, _ -> true }, { true }, { retries++; true }, {})
        val ready = view()
        state = original.copy(forecastFailure = ChannelFailure("offline", null, ChannelDelivery.ReadOnly))
        assertTrue(ready.actions.play())
        val pending = ChannelPendingRecord(ChannelJournalScope.from(original.binding!!), 1, 2, personalSkip(), true)
        state = state.copy(pending = pending, status = ChannelFeatureStatus.RecoveryRequired)
        assertFalse(ready.actions.play())
        val recovery = view()
        val different = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_SOURCE, 3, 2, 1, CH_DEVICE,
            PersonalCommand.Resume(CH_CHANNEL)), ChannelNegotiation(personal = true, collection = false))
        state = state.copy(pending = pending.copy(mutation = different))
        assertFalse(recovery.actions.retryPending())
        state = state.copy(pending = pending)
        assertTrue(recovery.actions.retryPending())
        assertEquals(1, plays); assertEquals(1, retries)
    }
}
