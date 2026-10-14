package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

internal fun channelForecast(binding: ChannelBinding = channelBinding(), revision: Long = 1) = ChannelForecast("forecast", revision, 1, 0,
    binding.policyRevision, binding.corpusRevision, 100, 30_000, false,
    listOf(ForecastTurn("next", CH_SOURCE, ProgressPolicy.Independent,
        listOf(ForecastItem(CollectionMediaId("episode", CH_MEDIA), CanonicalMediaKey.Episode("tmdb", 999, 2, 8), "Leap to Faith", 1000, 0)), false)), emptyList(), true)
internal fun personalDraft(title: String = "Weeknight mix", start: IndependentStart? = IndependentStart.Beginning) = PersonalChannelDraft(title, SourceOrder.ShuffledRounds,
    TurnLength.OneItem, listOf(ChannelSourceEntry(CH_SOURCE, PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), CollectionProcessing.AfterTurn,
        ProgressPolicy.Independent, start, CaughtUp.Wait)))
internal fun personalDefinition() = PersonalChannelDefinition(CH_CHANNEL, 2, 1, "Weeknight mix", false, SourceOrder.ShuffledRounds, TurnLength.OneItem, personalDraft().sources)
internal fun personalSession(binding: ChannelBinding = channelBinding(), ticket: PersonalPlaybackTicket = personalTicket(), revision: Long = 2) = PersonalChannelSession(
    CH_SESSION, CH_CHANNEL, 2, revision, 1, 1, PersonalSessionStatus.Playing, ChannelRound(CH_TURN, 1, listOf(CH_SOURCE), 1, listOf(CH_SOURCE)),
    CommittedTurn(CH_TURN, CH_SOURCE, CH_TURN, 1, 1, 0, ProgressPolicy.Independent, TurnLength.OneItem, CollectionProcessing.AfterTurn, CaughtUp.Wait, "turn",
        listOf(CommittedTurnItem(CH_OCCURRENCE, CH_VIEWING, ticket.ticket.media_id, ticket.viewing_binding.canonical_media_key, CanonicalSeriesKey("tmdb", 999),
            "Derek", 1000, 700, ProgressPolicy.Independent, CH_VIEWING, 0))), 0, 700, 1000, ticket, emptyList(), channelForecast(binding))
internal fun previewResult(binding: ChannelBinding, request: PersonalPreviewRequest, requiresChoice: Boolean = false) = PersonalChannelPreview(2, CH_OPERATION,
    Long.MAX_VALUE, "hash", request.channel_id, request.expected_definition_revision, request.draft,
    listOf(SourceEvidence(CH_SOURCE, 1, "program", binding.policyRevision, binding.corpusRevision, complete = true, evaluated_at = 100)),
    listOf(CursorInitialization(CH_SOURCE, disposition = if (requiresChoice) InitializationDisposition.RequiresChoice else InitializationDisposition.Initialize,
        selected_start = request.draft.sources[0].independent_start)), channelForecast(binding, (request.expected_definition_revision ?: 0) + 1), emptyList())
internal class MemoryChannelStore : ChannelPendingStore {
    val records = mutableMapOf<ChannelJournalScope, ChannelPendingRecord>()
    var broken = false
    override suspend fun read(scope: ChannelJournalScope) = records[scope].also { if (broken) error("disk") }
    override suspend fun write(record: ChannelPendingRecord) { if (broken) error("disk"); records[record.scope] = record }
    override suspend fun clear(scope: ChannelJournalScope, operationId: String) { if (broken) error("disk"); check(records[scope]?.mutation?.operationId == operationId); records.remove(scope) }
}
internal class RecordingChannelEffects : ChannelEffects {
    val playback = mutableListOf<ChannelPlaybackContext>()
    val acknowledgements = mutableListOf<ChannelMutation>()
    val auth = mutableListOf<ChannelBinding>()
    override fun onPlayback(context: ChannelPlaybackContext) { playback += context }
    override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) { acknowledgements += mutation }
    override fun onAuthFailure(binding: ChannelBinding) { auth += binding }
}
internal class FakeChannelTransport : ChannelTransport {
    var binding = channelBinding()
    val mutations = mutableListOf<ChannelMutation>()
    var reads = 0
    var capability = channelCapabilities()
    var forecastFailure = false
    var answer: suspend (ChannelMutation) -> ChannelResult<ChannelMutationValue> = { acknowledge(it) }
    var previewAnswer: suspend (PersonalPreviewRequest) -> ChannelResult<PersonalChannelPreview> = { ChannelResult.Success(previewResult(binding, it)) }
    val followingReads = mutableListOf<ChannelBinding>()
    var followingAnswer: suspend (ChannelBinding) -> ChannelResult<FollowingResponse> = {
        ChannelResult.Failure(ChannelFailure("channel_following_unavailable", null, ChannelDelivery.ReadOnly))
    }
    fun acknowledge(mutation: ChannelMutation, directive: Boolean = false, receiptId: String = mutation.operationId): ChannelResult<ChannelMutationValue> {
        val request = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
        val session = personalSession(binding, revision = (request.expected_session_revision ?: 0) + 1)
        return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(request.expected_mode_revision + 1, CH_CHANNEL, CH_DEVICE, 3),
            ChannelSessionDocument.Personal(session), if (directive) ChannelDirective.Personal(session.ticket!!) else null,
            ChannelCommandReceipt(receiptId, request.expected_mode_revision + 1, session.revision, false, true))))
    }
    override suspend fun capabilities(binding: ChannelBinding): ChannelResult<ChannelCapabilities> { reads++; return ChannelResult.Success(capability) }
    override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition())))
    override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelDocument.Personal(personalDefinition()))
    override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(binding)))))
    override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(binding)))
    override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int): ChannelResult<ChannelForecast> =
        if (forecastFailure) ChannelResult.Failure(ChannelFailure("channel_request_uncertain", 503, ChannelDelivery.ReadOnly)) else ChannelResult.Success(channelForecast(binding))
    override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview> = error("Unexpected finite preview")
    override suspend fun collectionPreview(binding: ChannelBinding, request: CollectionPreviewRequest): ChannelResult<FiniteChannelPreview> = error("Unexpected collection preview")
    override suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation) = previewAnswer(request)
    override suspend fun following(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<FollowingResponse> { followingReads += binding; return followingAnswer(binding) }
    override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> { mutations += mutation; return answer(mutation) }
}

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelControllerTest {
    @Test fun thresholdCheckpointAndSkipAndEofUseTheirOwnSingleCommandAndKeepTheBinding() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, effects)
        val binding = channelBinding(); controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val sample = PersonalObservation(personalTicket(), 1, 8, 950, 1000)
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Checkpoint(sample))); runCurrent()
        assertTrue(effects.playback.isEmpty())
        assertEquals(CH_VIEWING, ((controller.admittedState().session as ChannelSessionDocument.Personal).session.ticket!!).viewing_binding.viewing_id)
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.SkipTurn(sample.ticket, sample))); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.CompleteItem(sample.ticket, sample))); runCurrent()
        val commands = transport.mutations.map { channelJson.parseToJsonElement(it.body).jsonObject.getValue("command").jsonObject }
        assertEquals(listOf("checkpoint", "skip_turn", "complete_item"), commands.map { it.getValue("kind").jsonPrimitive.content })
        assertEquals("eof", commands[2].getValue("reason").jsonPrimitive.content)
        assertEquals(3, transport.mutations.size); assertTrue(effects.playback.isEmpty())
        assertTrue(transport.mutations.all { it.body.contains(CH_VIEWING) && it.body.contains("\"independent\"") })
    }
    @Test fun uncertainRetryCannotLoseIdentityOrBeSettledByARejection() = runTest {
        val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        var attempt = 0
        transport.answer = { ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409,
            if (attempt++ == 0) ChannelDelivery.Uncertain else ChannelDelivery.Rejected, it.operationId)) }
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        val binding = channelBinding(); controller.bind(binding); runCurrent()
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertFalse(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)))
        val original = controller.state.value.pending!!.mutation
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(original.operationId, controller.state.value.pending!!.mutation.operationId)
        assertEquals(original.body, transport.mutations[1].body); assertTrue(controller.state.value.pending!!.hadUncertainDelivery)
        assertEquals(ChannelFeatureStatus.RecoveryRequired, controller.state.value.status); assertTrue(effects.playback.isEmpty())
    }
    @Test fun liveExactRetryCanDeliverOnceButColdRecoveryNeverStartsThePlayer() = runTest {
        val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects(); var attempt = 0
        transport.answer = { if (attempt++ == 0) ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) else transport.acknowledge(it, true) }
        val binding = channelBinding(); val controller = ChannelController(transport, store, backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(1, effects.playback.size); assertEquals(transport.mutations[0].body, transport.mutations[1].body)
        assertFalse(controller.retryPending())
        val pending = ChannelPendingRecord(ChannelJournalScope.from(binding), 1, 2,
            ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE, PersonalCommand.Resume(CH_CHANNEL)), ChannelNegotiation(true, true)), true)
        store.records[pending.scope] = pending
        val recoveredEffects = RecordingChannelEffects(); val recovered = ChannelController(transport, store, backgroundScope, { true }, recoveredEffects)
        val before = transport.mutations.size; recovered.bind(binding); runCurrent()
        assertEquals(before, transport.mutations.size); assertEquals(ChannelFeatureStatus.RecoveryRequired, recovered.state.value.status)
        assertTrue(recovered.retryPending()); runCurrent()
        assertTrue(recoveredEffects.playback.isEmpty()); assertNull(recovered.state.value.pending)
    }
    @Test fun readinessRejectionClearsFreshActionAndExposesReloadWithoutOrdinaryFallback() = runTest {
        val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        transport.answer = { ChannelResult.Failure(ChannelFailure("watch_state_initialization_required", 409, ChannelDelivery.Rejected, it.operationId)) }
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects); val binding = channelBinding()
        controller.bind(binding); runCurrent(); controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        assertNull(controller.state.value.pending); assertFalse(controller.retryPending()); assertTrue(store.records.isEmpty())
        assertTrue(controller.state.value.failure!!.displayMessage.contains("Reload")); assertEquals(1, transport.mutations.size)
        assertTrue(effects.playback.isEmpty()); controller.reload(); runCurrent(); assertEquals(1, transport.mutations.size)
    }
    @Test fun forgedReceiptAndWrongViewingNeverDeliverAnEngineEffect() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val store = MemoryChannelStore()
        transport.answer = { transport.acknowledge(it, true, CH_OPERATION) }
        val controller = ChannelController(transport, store, backgroundScope, { true }, effects); val binding = channelBinding()
        controller.bind(binding); runCurrent(); controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        assertNotNull(controller.state.value.pending); assertTrue(effects.playback.isEmpty())
        transport.answer = { mutation ->
            val result = (transport.acknowledge(mutation, true) as ChannelResult.Success).value as ChannelMutationValue.Command
            val wrong = personalTicket().copy(viewing_binding = personalTicket().viewing_binding.copy(viewing_id = CH_SESSION))
            ChannelResult.Success(result.copy(value = result.value.copy(directive = ChannelDirective.Personal(wrong))))
        }
        controller.retryPending(); runCurrent(); assertNotNull(controller.state.value.pending); assertTrue(effects.playback.isEmpty())
        transport.answer = { mutation ->
            val result = (transport.acknowledge(mutation, true) as ChannelResult.Success).value as ChannelMutationValue.Command
            ChannelResult.Success(result.copy(value = result.value.copy(mode = result.value.mode.copy(revision = 1), receipt = result.value.receipt!!.copy(mode_revision = 1))))
        }
        controller.retryPending(); runCurrent(); assertNotNull(controller.state.value.pending); assertTrue(effects.playback.isEmpty())
    }
    @Test fun authorityAndSceneChangesFenceLateAcknowledgements() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val waiting = CompletableDeferred<ChannelResult<ChannelMutationValue>>()
        transport.answer = { waiting.await() }
        var active = channelBinding(); val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { it == active }, effects)
        controller.bind(active); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        controller.personal(active, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL)); runCurrent()
        val operation = transport.mutations.single(); active = channelBinding(login = "replacement"); controller.bind(active); runCurrent()
        waiting.complete(transport.acknowledge(operation, true)); runCurrent()
        assertEquals(active, controller.state.value.binding); assertTrue(effects.playback.isEmpty()); assertTrue(effects.auth.isEmpty())
    }
    @Test fun stalePreviewCannotReplaceEditedDraftAndStartingChoiceBlocksSave() = runTest {
        val transport = FakeChannelTransport(); val effects = RecordingChannelEffects(); val waiting = CompletableDeferred<ChannelResult<PersonalChannelPreview>>()
        transport.previewAnswer = { withContext(NonCancellable) { waiting.await() } }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, effects); val binding = channelBinding()
        controller.bind(binding); runCurrent()
        val original = PersonalPreviewRequest(draft = personalDraft(start = null))
        assertTrue(controller.beginAuthoring(ChannelAuthoringDraft.Personal(original))); controller.preview(); runCurrent()
        val next = original.copy(draft = original.draft.copy(title = "Edited"))
        assertTrue(controller.updateDraft(controller.state.value.draftRevision, ChannelAuthoringDraft.Personal(next)))
        waiting.complete(ChannelResult.Success(previewResult(binding, original))); runCurrent(); assertNull(controller.state.value.preview)
        transport.previewAnswer = { ChannelResult.Success(previewResult(binding, it, true)) }
        controller.preview(); runCurrent(); assertNotNull(controller.state.value.preview); assertFalse(controller.save()); assertTrue(transport.mutations.isEmpty())
        assertFalse(controller.updateDraft(controller.state.value.draftRevision, ChannelAuthoringDraft.Personal(next.copy(draft = next.draft.copy(turn_length = TurnLength.EpisodeCount(3))))))
    }
    @Test fun forecastFailurePreservesCurrentTurnAndEpisodeIdentityRemainsExplicit() = runTest {
        val transport = FakeChannelTransport(); val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(channelBinding()); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val current = (controller.state.value.session as ChannelSessionDocument.Personal).session.current_turn
        transport.forecastFailure = true; controller.refreshForecast(); runCurrent()
        assertEquals(current, (controller.state.value.session as ChannelSessionDocument.Personal).session.current_turn)
        assertTrue(controller.state.value.forecast!!.stale)
        val board = controller.admittedState().board { _, _, _ -> ChannelMediaIdentity("The Good Place", 99, 99, null) }!!
        val item = board.current!!.items.single()
        assertEquals("Derek", item.title); assertEquals("The Good Place", item.seriesTitle); assertEquals("S02 E04", item.episodeLabel)
        assertEquals(0, transport.mutations.size)
        val stale = controller.admittedState().copy(forecast = null, session = ChannelSessionDocument.Personal(personalSession().copy(future = channelForecast().copy(corpus_revision = 999))))
        assertTrue(stale.board { _, _, _ -> null }!!.future.isEmpty())
    }
    @Test fun finiteCreationAndViewingKeepTheLegacyResponseAndTicketPath() = runTest {
        val delegate = FakeChannelTransport(); val binding = channelBinding(); val effects = RecordingChannelEffects()
        val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Derek", 1000, 700, CollectionMediaId("series", CH_MEDIA))
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash",
            FinitePreviewRequest("Saved lineup", CH_CHANNEL, source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
        val definition = FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false)
        var latestPreview = preview
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, true, 700, 1000, FiniteSessionStatus.Playing, finiteTicket())
        val mutations = mutableListOf<ChannelMutation>()
        val transport = object : ChannelTransport by delegate {
            override suspend fun capabilities(binding: ChannelBinding) = ChannelResult.Success(channelCapabilities(false).copy(collection_source = null))
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(ChannelDocument.Finite(definition)))
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(session))))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelDocument.Finite(definition))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Finite(session))
            override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview> {
                latestPreview = preview.copy(request = request); return ChannelResult.Success(latestPreview)
            }
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                mutations += mutation
                if (mutation.kind in setOf(ChannelMutationKind.SaveFinite, ChannelMutationKind.UpdateFinite)) return ChannelResult.Success(ChannelMutationValue.Definition(
                    ChannelDocument.Finite(definition.copy(revision = if (mutation.kind == ChannelMutationKind.UpdateFinite) 2 else 1, preview = latestPreview))))
                val request = channelJson.decodeFromString<FiniteCommandRequest>(mutation.body)
                return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(request.expected_mode_revision + 1, CH_CHANNEL, CH_DEVICE, 3),
                    ChannelSessionDocument.Finite(session.copy(revision = (request.expected_session_revision ?: 0) + 1)), ChannelDirective.Finite(finiteTicket()))))
            }
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, effects)
        controller.bind(binding); runCurrent(); assertTrue(controller.beginAuthoring(ChannelAuthoringDraft.Finite(preview.request)))
        controller.preview(); runCurrent(); assertTrue(controller.save()); runCurrent(); assertNull(controller.state.value.pending)
        assertEquals(ChannelMutationKind.SaveFinite, mutations.single().kind); assertTrue(effects.playback.isEmpty())
        controller.open(CH_CHANNEL); runCurrent(); assertTrue(controller.finite(binding, CH_CHANNEL, FiniteCommand.Resume(CH_CHANNEL))); runCurrent()
        assertEquals(1, effects.playback.size); assertTrue(effects.playback.single() is ChannelPlaybackContext.Finite)
        assertFalse(mutations.last().personalNegotiated); assertFalse(mutations.last().body.contains("viewing_binding"))
        assertTrue(controller.editSelected())
        assertTrue(controller.updateDraft(controller.state.value.draftRevision, ChannelAuthoringDraft.Finite(preview.request.copy(title = "Edited lineup"))))
        controller.preview(); runCurrent(); assertTrue(controller.save()); runCurrent()
        assertEquals("Edited lineup", controller.state.value.selected!!.title); assertEquals(2L, controller.state.value.selected!!.revision)
        assertEquals(1L, channelJson.decodeFromString<ChannelUpdateRequest>(mutations.last().body).expected_revision)
        assertEquals(1, effects.playback.size)
    }
    @Test fun personalCreationAndEditingKeepSourceIdsAndRequireAReviewedPreview() = runTest {
        val transport = FakeChannelTransport(); var latest: PersonalPreviewRequest? = null
        transport.previewAnswer = { latest = it; ChannelResult.Success(previewResult(transport.binding, it)) }
        transport.answer = { mutation ->
            val request = latest!!
            ChannelResult.Success(ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition().copy(
                revision = if (mutation.kind == ChannelMutationKind.UpdatePersonal) 2 else 1,
                title = request.draft.title, sources = request.draft.sources))))
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(channelBinding()); runCurrent()
        val original = PersonalPreviewRequest(draft = personalDraft())
        assertTrue(controller.beginAuthoring(ChannelAuthoringDraft.Personal(original))); assertFalse(controller.save())
        controller.preview(); runCurrent(); assertTrue(controller.save()); runCurrent(); assertNull(controller.state.value.pending)
        assertEquals(ChannelMutationKind.SavePersonal, transport.mutations.single().kind)
        assertTrue(controller.editSelected())
        val edit = (controller.state.value.draft as ChannelAuthoringDraft.Personal).request
        assertEquals(CH_CHANNEL, edit.channel_id); assertEquals(1L, edit.expected_definition_revision)
        assertTrue(controller.updateDraft(controller.state.value.draftRevision, ChannelAuthoringDraft.Personal(edit.copy(draft = edit.draft.copy(title = "Edited channel")))))
        assertFalse(controller.save()); controller.preview(); runCurrent(); assertTrue(controller.save()); runCurrent()
        assertEquals(2L, controller.state.value.selected!!.revision); assertEquals("Edited channel", controller.state.value.selected!!.title)
        assertEquals(CH_SOURCE, (controller.state.value.selected as ChannelDocument.Personal).definition.sources.single().source_id)
        assertEquals(1L, channelJson.decodeFromString<ChannelUpdateRequest>(transport.mutations.last().body).expected_revision)
    }
    @Test fun switchingUsesOldSessionRevisionWithCapturedObservationAndTargetDefinition() = runTest {
        val delegate = FakeChannelTransport(); val binding = channelBinding(); val target = "11000000-0000-0000-0000-000000000001"
        val mutations = mutableListOf<ChannelMutation>()
        val transport = object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3),
                listOf(ChannelSessionDocument.Personal(personalSession()), ChannelSessionDocument.Personal(personalSession().copy(channel_id = target, revision = 88, definition_revision = 7, ticket = null)))))
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                mutations += mutation; return ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409, ChannelDelivery.Rejected, mutation.operationId))
            }
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        controller.bind(binding); runCurrent()
        assertTrue(controller.personal(binding, target, PersonalCommand.Switch(target, PersonalObservation(personalTicket(), 1, 9, 800, 1000)))); runCurrent()
        val request = channelJson.decodeFromString<PersonalCommandRequest>(mutations.single().body)
        assertEquals(2L, request.expected_session_revision); assertEquals(7L, request.expected_definition_revision)
        assertEquals(personalTicket(), (request.command as PersonalCommand.Switch).observation!!.ticket)
    }
    @Test fun journalFailurePreventsDispatch() = runTest {
        val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val controller = ChannelController(transport, store, backgroundScope, { true }, RecordingChannelEffects())
        val binding = channelBinding(); controller.bind(binding); runCurrent(); store.broken = true
        assertTrue(controller.personal(binding, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))); runCurrent()
        assertTrue(transport.mutations.isEmpty()); assertNotNull(controller.state.value.pending); assertFalse(controller.state.value.sending)
    }
}
