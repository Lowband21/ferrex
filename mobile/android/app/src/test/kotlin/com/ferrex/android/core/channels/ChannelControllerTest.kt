package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.coroutines.flow.collect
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
    override fun onPlayback(context: ChannelPlaybackContext) { playback += context }
    override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) { acknowledgements += mutation }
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
        val boundTicket = when (val command = request.command) {
            is PersonalCommand.Checkpoint -> command.observation.ticket
            is PersonalCommand.Pause -> command.observation.ticket
            is PersonalCommand.CompleteItem -> command.ticket
            is PersonalCommand.SkipTurn -> command.ticket
            is PersonalCommand.RetryCurrent -> command.ticket
            is PersonalCommand.LoadFailed -> command.ticket
            is PersonalCommand.Exit -> command.observation?.ticket
            else -> null
        } ?: personalTicket()
        val initial = personalSession(binding, ticket = boundTicket, revision = (request.expected_session_revision ?: 0) + 1)
        val session = when (request.command) {
            is PersonalCommand.LoadFailed -> initial.copy(status = PersonalSessionStatus.NeedsAttention)
            is PersonalCommand.Exit -> initial.copy(status = PersonalSessionStatus.Paused, ticket = null)
            is PersonalCommand.RetryCurrent -> initial.copy(ticket = initial.ticket!!.copy(ticket = initial.ticket!!.ticket.copy(directive_id = mutation.operationId)))
            else -> initial
        }
        val mode = if (request.command is PersonalCommand.Exit) ChannelMode(request.expected_mode_revision + 1, null, null, 4) else ChannelMode(request.expected_mode_revision + 1, CH_CHANNEL, CH_DEVICE, 3)
        return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(mode,
            ChannelSessionDocument.Personal(session), if (directive) ChannelDirective.Personal(session.ticket!!) else null,
            ChannelCommandReceipt(receiptId, request.expected_mode_revision + 1, session.revision, false, true))))
    }
    override suspend fun capabilities(binding: ChannelBinding): ChannelResult<ChannelCapabilities> { reads++; return ChannelResult.Success(capability) }
    var directoryReads = 0
    override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
        directoryReads++
        return ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition())))
    }
    override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelDocument.Personal(personalDefinition()))
    override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(binding)))))
    override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(binding)))
    override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int): ChannelResult<ChannelForecast> =
        if (forecastFailure) ChannelResult.Failure(ChannelFailure("channel_request_uncertain", 503, ChannelDelivery.ReadOnly)) else ChannelResult.Success(channelForecast(binding))
    override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview> = error("Unexpected finite preview")
    override suspend fun collectionPreview(binding: ChannelBinding, request: CollectionPreviewRequest): ChannelResult<FiniteChannelPreview> = error("Unexpected collection preview")
    override suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation) = previewAnswer(request)
    override suspend fun following(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<FollowingResponse> { followingReads += binding; return followingAnswer(binding) }
    val homeRequests = mutableListOf<Pair<ChannelBinding, HomeChannelSummariesRequestV1>>()
    var homeAnswer: suspend (ChannelBinding, HomeChannelSummariesRequestV1) -> ChannelResult<HomeChannelSummariesV1?> = { _, request -> ChannelResult.Success(homeSummaryFixture(request.channel_ids)) }
    override suspend fun standardDesktopCapabilities(binding: ChannelBinding) = ChannelResult.Success(StandardDesktopChannelsCapabilityV1(1, emptyList(), home_summaries_version = 1))
    override suspend fun homeSummaries(binding: ChannelBinding, request: HomeChannelSummariesRequestV1, negotiation: ChannelNegotiation): ChannelResult<HomeChannelSummariesV1?> {
        homeRequests += binding to request; return homeAnswer(binding, request)
    }
    override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> { mutations += mutation; return answer(mutation) }
}

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelControllerTest {
    @Test fun coldHomeAndBoardNeedNoDirectoryAndViewportReusesOnlyTheSameMode() = runTest {
        val binding = channelBinding()
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { it == binding }, RecordingChannelEffects())
        controller.bind(binding, deferDirectory = true)
        assertTrue(controller.loadHomeSummaries(binding, listOf(CH_CHANNEL)))
        runCurrent()
        assertTrue(controller.admittedHomeSummaries().fresh)
        assertEquals(0, transport.directoryReads)
        assertNull(controller.admittedState().mode)
        val both = listOf(CH_CHANNEL, CH_SOURCE)
        assertTrue(controller.loadHomeSummaries(binding, both))
        runCurrent()
        assertEquals(listOf(CH_SOURCE), transport.homeRequests.last().second.channel_ids)
        assertEquals(CH_CHANNEL, controller.admittedHomeSummaries().summaries!!.cards.single().channel_id)
        assertEquals(listOf(CH_SOURCE), controller.admittedHomeSummaries().summaries!!.unavailable_channel_ids)
        assertTrue(controller.loadHomeSummaries(binding, listOf(CH_CHANNEL)))
        runCurrent()
        assertEquals(2, transport.homeRequests.size)
        transport.homeAnswer = { _, request ->
            val reply = homeSummaryFixture(request.channel_ids)
            ChannelResult.Success(reply.copy(mode = reply.mode.copy(revision = 81)))
        }
        controller.loadHomeSummaries(binding, both)
        runCurrent()
        assertEquals(listOf(listOf(CH_SOURCE), both), transport.homeRequests.takeLast(2).map { it.second.channel_ids })
        assertEquals(81L, controller.admittedHomeSummaries().summaries!!.mode.revision)
        controller.open(CH_CHANNEL)
        runCurrent()
        assertEquals(ChannelFeatureStatus.Ready, controller.admittedState().status)
        assertEquals(CH_CHANNEL, controller.retainedDefinition(CH_CHANNEL)?.id)
        assertEquals(0, transport.directoryReads)
        controller.showDirectory()
        runCurrent()
        assertEquals(1, transport.directoryReads)
    }

    @Test fun measuringTheShelfDuringAColdReadNeverRequestsResumeTwice() = runTest {
        val binding = channelBinding()
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { it == binding }, RecordingChannelEffects())
        controller.bind(binding, deferDirectory = true)
        val first = CompletableDeferred<Unit>()
        val second = CompletableDeferred<Unit>()
        transport.homeAnswer = { _, request ->
            if (transport.homeRequests.size == 1) first.await() else second.await()
            ChannelResult.Success(homeSummaryFixture(request.channel_ids))
        }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL), refresh = true)
        runCurrent()
        val retired = controller.admittedHomeSummaries().key!!
        val target = listOf(CH_CHANNEL, CH_SOURCE)
        controller.loadHomeSummaries(binding, target)
        runCurrent()
        assertFalse(controller.hideHomeSummaries(retired))
        assertEquals(1, transport.homeRequests.size)
        first.complete(Unit)
        runCurrent()
        val partial = controller.admittedHomeSummaries()
        assertEquals(target, partial.key!!.channelIds)
        assertTrue(partial.fresh && partial.loading)
        assertEquals(CH_CHANNEL, partial.summaries!!.cards.single().channel_id)
        second.complete(Unit)
        runCurrent()
        val complete = controller.admittedHomeSummaries()
        assertTrue(complete.fresh && !complete.loading)
        assertEquals(listOf(CH_SOURCE), complete.summaries!!.unavailable_channel_ids)
        assertEquals(listOf(listOf(CH_CHANNEL), listOf(CH_SOURCE)), transport.homeRequests.map { it.second.channel_ids })
        assertEquals(0, transport.directoryReads)
    }

    @Test fun homeFactsKeepCommittedEpisodeEmptyWaitingAndStaleTruthWithoutSeedingRuntime() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val scene = controller.admittedState().scene; val mode = controller.admittedState().mode; val session = controller.admittedState().session
        assertTrue(controller.loadHomeSummaries(binding, listOf(CH_CHANNEL, CH_SOURCE))); runCurrent()
        val resolver = ChannelMediaIdentityResolver { actual, media, series ->
            assertEquals(binding, actual); assertEquals(CH_MEDIA, media.id); assertEquals(CanonicalSeriesKey("tmdb", 999), series)
            ChannelMediaIdentity("The Good Place", 2, 8, "poster")
        }
        val read = channelHomePresentation(controller.admittedHomeSummaries(), resolver)
        assertEquals("Leap to Faith", read.cards.single().current!!.title); assertEquals("The Good Place", read.cards.single().current!!.seriesTitle)
        assertEquals("S02 E08", read.cards.single().current!!.episodeLabel)
        val raw = controller.admittedHomeSummaries()
        val beforeArt = channelHomePresentation(raw) { _, _, _ -> null }.cards.single()
        val key = requireNotNull(read.key)
        assertNotEquals(beforeArt, read.cards.single())
        assertTrue(raw.matchesHomePlayback(key, beforeArt))
        assertFalse(raw.matchesHomePlayback(key, beforeArt.copy(sessionRevision = beforeArt.sessionRevision + 1)))
        assertFalse(raw.matchesHomePlayback(key, beforeArt.copy(current = null)))
        assertFalse(raw.copy(fresh = false).matchesHomePlayback(key, beforeArt))
        assertTrue(read.cards.single().futureEmpty); assertNotNull(read.cards.single().current); assertTrue(read.cards.single().previewStale)
        assertFalse(read.stale); assertEquals(listOf(CH_SOURCE), read.unavailableChannelIds)
        assertEquals(80L, read.acknowledgedMode!!.revision); assertEquals(mode, controller.admittedState().mode); assertEquals(session, controller.admittedState().session); assertEquals(scene, controller.admittedState().scene)
        transport.homeAnswer = { _, request -> ChannelResult.Success(homeSummaryFixture(request.channel_ids).let { value -> value.copy(cards = value.cards.map {
            it.copy(server_state = HomeChannelServerStateV1.Personal(PersonalSessionStatus.Waiting), current = null, preview_stale = false)
        }) }) }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL, CH_SOURCE), refresh = true); runCurrent()
        val waiting = channelHomePresentation(controller.admittedHomeSummaries(), resolver)
        assertTrue(waiting.cards.single().acknowledgedState is HomeChannelServerStateV1.Personal); assertNull(waiting.cards.single().current); assertTrue(waiting.cards.single().futureEmpty)
        transport.homeAnswer = { _, _ -> ChannelResult.Failure(ChannelFailure("channel_temporarily_unavailable", 503, ChannelDelivery.ReadOnly)) }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL, CH_SOURCE), refresh = true); runCurrent()
        val stale = channelHomePresentation(controller.admittedHomeSummaries(), resolver); assertTrue(stale.stale); assertEquals(waiting.cards, stale.cards); assertNotNull(stale.failure)
        assertEquals(mode, controller.admittedState().mode); assertTrue(transport.mutations.isEmpty()); assertTrue(store.records.isEmpty()); assertTrue(effects.playback.isEmpty())
    }
    @Test fun homeReadsDropDirtyHiddenAndOldAuthorityRepliesWithoutChangingSelectedChannel() = runTest {
        var binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects)
        controller.bind(binding); runCurrent(); val originalScene = controller.admittedState().scene
        val gate = CompletableDeferred<Unit>()
        transport.homeAnswer = { _, request ->
            if (transport.homeRequests.size == 1) { gate.await(); ChannelResult.Success(homeSummaryFixture(request.channel_ids)) }
            else ChannelResult.Success(homeSummaryFixture(request.channel_ids).copy(cards = emptyList(), unavailable_channel_ids = request.channel_ids))
        }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL)); runCurrent()
        repeat(3) { controller.loadHomeSummaries(binding, listOf(CH_CHANNEL), refresh = true) }
        gate.complete(Unit); runCurrent()
        assertEquals(2, transport.homeRequests.size); assertTrue(controller.admittedHomeSummaries().summaries!!.cards.isEmpty())
        assertEquals(listOf(CH_CHANNEL), controller.admittedHomeSummaries().summaries!!.unavailable_channel_ids)
        val late = CompletableDeferred<Unit>()
        transport.homeAnswer = { _, request -> withContext(NonCancellable) { late.await() }; ChannelResult.Success(homeSummaryFixture(request.channel_ids)) }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL), refresh = true); runCurrent(); val oldKey = controller.admittedHomeSummaries().key!!
        assertTrue(controller.hideHomeSummaries(oldKey)); late.complete(Unit); runCurrent()
        assertFalse(controller.admittedHomeSummaries().fresh); assertFalse(controller.admittedHomeSummaries().loading); assertTrue(controller.admittedHomeSummaries().summaries!!.cards.isEmpty())
        val other = CompletableDeferred<Unit>()
        transport.homeAnswer = { _, request -> withContext(NonCancellable) { other.await() }; ChannelResult.Success(homeSummaryFixture(request.channel_ids)) }
        controller.loadHomeSummaries(binding, listOf(CH_CHANNEL)); runCurrent()
        binding = channelBinding(login = "new-account-scope"); controller.bind(binding); runCurrent(); assertNull(controller.admittedHomeSummaries().key)
        transport.homeAnswer = { _, request -> ChannelResult.Success(homeSummaryFixture(request.channel_ids).copy(cards = emptyList(), unavailable_channel_ids = request.channel_ids)) }
        controller.loadHomeSummaries(binding, listOf(CH_SOURCE)); runCurrent(); other.complete(Unit); runCurrent()
        assertEquals(binding, controller.admittedHomeSummaries().key!!.binding); assertEquals(listOf(CH_SOURCE), controller.admittedHomeSummaries().summaries!!.unavailable_channel_ids)
        assertTrue(controller.admittedHomeSummaries().summaries!!.cards.isEmpty()); assertFalse(controller.hideHomeSummaries(oldKey))
        assertTrue(controller.admittedState().scene.generation > originalScene.generation); assertNull(controller.admittedState().selected)
        assertTrue(transport.mutations.isEmpty()); assertTrue(store.records.isEmpty()); assertTrue(effects.playback.isEmpty())
    }
    @Test fun personalSkipSourceRetainsPausedOriginalThroughWarmForceAndColdCanonicalRecovery() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val base = MemoryChannelStore(); val effects = RecordingChannelEffects()
        var failCapture = true; var failExternal = true; var failCanonical = true
        val store = object : ChannelPendingStore by base {
            override suspend fun write(record: ChannelPendingRecord) {
                if (record.source?.phase == ChannelSourcePhase.Captured && failCapture) { failCapture = false; error("capture force unavailable") }
                if (record.source?.phase == ChannelSourcePhase.External && failExternal) { failExternal = false; error("external force unavailable") }
                if (record.source?.phase == ChannelSourcePhase.Canonical && failCanonical) error("canonical force unavailable")
                base.write(record)
            }
        }
        val context = ChannelPlaybackContext.Personal(binding, 4, 3, personalTicket())
        val sample = ChannelSourceSample.Personal(PersonalObservation(context.ticket, 71, 83, 950, 1000)) // Actual paused sample; independent native/reporting counters.
        val sourceTransport = object : ChannelTransport by transport {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(
                ChannelMode(4, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(binding, revision = 3)))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(binding, revision = 3)))
        }
        val warmScope = CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler))
        val warm = ChannelController(sourceTransport, store, warmScope, { it == binding }, effects, { it is ChannelPlaybackContext.Personal && it.ticket == context.ticket })
        warm.bind(binding); runCurrent(); warm.open(CH_CHANNEL); runCurrent()
        assertTrue(warm.captureSource(context.copy(modeRevision = 3, sessionRevision = 2), sample, ChannelSourcePurpose.SkipTurn, CH_SOURCE) is ChannelResult.Failure)
        assertNull(warm.sourceRecovery()); assertTrue(base.records.isEmpty()); assertTrue(transport.mutations.isEmpty())
        assertTrue(warm.captureSource(context, sample, ChannelSourcePurpose.SkipTurn, CH_SOURCE) is ChannelResult.Failure)
        val unforced = warm.sourceRecovery()!!; val originalBody = unforced.mutation.body; val originalId = unforced.mutation.operationId
        assertNull(unforced.context); assertFalse(warm.retryPending())
        val original = (warm.captureSource(context, sample, ChannelSourcePurpose.SkipTurn, CH_SOURCE) as ChannelResult.Success).value
        assertEquals(originalId, original.mutation.operationId); assertEquals(originalBody, original.mutation.body); assertEquals(context, original.context)
        val request = channelRequestJson.decodeFromString<PersonalCommandRequest>(originalBody)
        assertEquals(context.modeRevision, request.expected_mode_revision); assertEquals(context.sessionRevision, request.expected_session_revision); assertEquals(1L, request.expected_definition_revision)
        val skip = request.command as PersonalCommand.SkipTurn
        assertEquals(sample.observation, skip.observation); assertEquals(context.ticket, skip.ticket); assertEquals(context.ticket.viewing_binding, skip.ticket.viewing_binding)
        assertEquals(950L, skip.observation!!.position_ms); assertEquals(71L, skip.observation.local_engine_generation); assertEquals(83L, skip.observation.event_sequence)
        val withoutSample = ChannelMutation.personal(CH_CHANNEL, request.copy(command = PersonalCommand.SkipTurn(context.ticket)), original.mutation.negotiation)
        assertFalse(validSourceAdmission(original.record.copy(mutation = withoutSample)))
        val serialized = channelRequestJson.decodeFromString<ChannelPendingRecord>(channelRequestJson.encodeToString(original.record))
        assertEquals(ChannelSourcePurpose.SkipTurn, serialized.source!!.purpose); assertEquals(originalBody, serialized.mutation.body)
        assertTrue(warm.forceSourceDispatched(original) is ChannelResult.Failure)
        assertFalse(warm.retryPending()); assertTrue(transport.mutations.isEmpty())
        assertTrue(warm.forceSourceDispatched(original) is ChannelResult.Success)
        assertEquals(originalBody, base.records.values.single().mutation.body)
        val fact = """{"version":1,"operation_id":"$CH_SOURCE"}"""
        assertTrue(warm.delegateSourceEof(original, fact, { error("Skip cannot claim normal EOF") }, { true }) is ChannelResult.Failure)
        warmScope.cancel()
        val cold = ChannelController(sourceTransport, store, backgroundScope, { it == binding }, effects, { true })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { cold.sourceOutcomes.collect { outcomes += it } }
        cold.bind(binding); runCurrent(); val recovered = cold.sourceRecovery()!!
        assertNull(recovered.context); assertEquals(original.key, recovered.key); assertEquals(originalBody, recovered.mutation.body)
        assertFalse(cold.retryPending())
        assertTrue(cold.delegateSourceEof(recovered, fact, { error("Cold Skip cannot delegate") }, { true }) is ChannelResult.Failure)
        assertTrue(cold.acceptCanonicalSource(recovered, fact) { action, _ -> action.key == original.key && action.mutation.body == originalBody } is ChannelResult.Failure)
        assertTrue(outcomes.isEmpty()); assertEquals(ChannelSourcePhase.Canonical, cold.admittedState().pending!!.source!!.phase)
        failCanonical = false; assertTrue(cold.retryPending()); runCurrent()
        val committed = outcomes.single() as ChannelSourceOutcome.CanonicalCommitted
        assertEquals(original.key, committed.original.key); assertNull(committed.original.context)
        assertTrue(base.records.isEmpty()); assertTrue(transport.mutations.isEmpty()); assertTrue(effects.playback.isEmpty()); assertTrue(effects.acknowledgements.isEmpty())
    }
    @Test fun liveSourceEofRetrySettlesOriginalReplayWithoutReusingItsFirstContinuation() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { controller.sourceOutcomes.collect { outcomes += it } }
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val original = (controller.captureSource(context, ChannelSourceSample.Personal(PersonalObservation(context.ticket, 6, 8, 950, 1000)), ChannelSourcePurpose.Eof, CH_SOURCE) as ChannelResult.Success).value
        controller.forceSourceDispatched(original)
        transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        controller.delegateSourceEof(original, """{"version":1,"operation_id":"$CH_SOURCE"}""", { true }, { true }); runCurrent()
        assertTrue(outcomes.isEmpty()); assertEquals(original.mutation.operationId, controller.admittedState().pending!!.mutation.operationId)
        advanceTimeBy(7_001); runCurrent()
        transport.answer = { command ->
            val value = (transport.acknowledge(command, directive = true) as ChannelResult.Success).value as ChannelMutationValue.Command
            ChannelResult.Success(value.copy(value = value.value.copy(receipt = value.value.receipt!!.copy(replayed = true))))
        }
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(5, transport.mutations.size); assertEquals(original.mutation.operationId, transport.mutations.last().operationId)
        assertEquals(original.mutation.body, transport.mutations.last().body)
        val replay = outcomes.single() as ChannelSourceOutcome.NormalAcknowledged
        assertTrue(replay.response.receipt!!.replayed); assertNull(replay.continuation); assertNull(replay.original.context)
        assertTrue(effects.playback.isEmpty()); assertTrue(store.records.isEmpty())
    }
    @Test fun finiteSourceCheckpointAndEofRetainLegacyTicketAndDistinctTerminalReason() = runTest {
        val binding = channelBinding(); val ticket = finiteTicket(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects(); val delegate = FakeChannelTransport()
        val entry = FiniteEntry(CH_OCCURRENCE, ticket.media_id, "Derek", 1000, 700, CollectionMediaId("series", CH_MEDIA))
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL,
            source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
        val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, false, 700, 1000, FiniteSessionStatus.Playing, ticket)
        val transport = object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(definition))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(definition)
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(
                ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(session))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Finite(session))
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                delegate.mutations += mutation
                val request = channelRequestJson.decodeFromString<FiniteCommandRequest>(mutation.body)
                return ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(ChannelMode(4, CH_CHANNEL, CH_DEVICE, 3),
                    ChannelSessionDocument.Finite(session.copy(revision = 3, cursor = 1, position_ms = 1000, status = FiniteSessionStatus.Exhausted, ticket = null)),
                    receipt = ChannelCommandReceipt(request.command_id, 4, 3, false, false))))
            }
        }
        val context = ChannelPlaybackContext.Finite(binding, 3, 2, ticket)
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { controller.sourceOutcomes.collect { outcomes += it } }
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val checkpoint = (controller.captureSource(context, ChannelSourceSample.Finite(FiniteObservation(ticket, 7, 8, 800, 1000)), ChannelSourcePurpose.Checkpoint, CH_SOURCE) as ChannelResult.Success).value
        assertTrue(channelRequestJson.decodeFromString<FiniteCommandRequest>(checkpoint.mutation.body).command is FiniteCommand.Checkpoint)
        assertTrue(checkpoint.identifiedObservationJson.contains("\"kind\":\"finite_channel\""))
        controller.forceSourceDispatched(checkpoint)
        assertTrue(controller.acceptCanonicalSource(checkpoint, """{"version":1,"operation_id":"$CH_SOURCE","state":"source_quiesced"}""") { _, _ -> true } is ChannelResult.Success)
        runCurrent(); assertTrue(delegate.mutations.isEmpty())
        val eof = (controller.captureSource(context, ChannelSourceSample.Finite(FiniteObservation(ticket, 7, 9, 1000, 1000)), ChannelSourcePurpose.Eof, CH_OPERATION) as ChannelResult.Success).value
        val advance = channelRequestJson.decodeFromString<FiniteCommandRequest>(eof.mutation.body).command as FiniteCommand.Advance
        assertEquals(FiniteAdvanceReason.Eof, advance.reason); assertEquals(ticket, advance.ticket); assertEquals(ticket, advance.observation!!.ticket)
        controller.forceSourceDispatched(eof)
        controller.delegateSourceEof(eof, """{"version":1,"operation_id":"$CH_OPERATION"}""", { true }, { true }); runCurrent()
        assertEquals(1, delegate.mutations.size); assertEquals(eof.mutation.body, delegate.mutations.single().body)
        val accepted = outcomes.last() as ChannelSourceOutcome.NormalAcknowledged
        assertNull(accepted.continuation); assertEquals(FiniteSessionStatus.Exhausted, (accepted.response.session as ChannelSessionDocument.Finite).session.status)
        assertTrue(effects.playback.isEmpty()); assertTrue(store.records.isEmpty())
    }
    @Test fun sourceEofCapturesOriginalViewingAndDelegatesOnlyItsFirstNormalDecision() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { controller.sourceOutcomes.collect { outcomes += it } }
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val sample = ChannelSourceSample.Personal(PersonalObservation(context.ticket, 9, 15, 950, 1000))
        val captured = (controller.captureSource(context, sample, ChannelSourcePurpose.Eof, CH_SOURCE) as ChannelResult.Success).value
        val again = (controller.captureSource(context, sample, ChannelSourcePurpose.Eof, CH_SOURCE) as ChannelResult.Success).value
        assertSame(captured, again); assertTrue(transport.mutations.isEmpty()); assertFalse(controller.retryPending())
        val body = channelRequestJson.decodeFromString<PersonalCommandRequest>(captured.mutation.body)
        assertEquals(3L, body.expected_mode_revision); assertEquals(2L, body.expected_session_revision)
        val eof = body.command as PersonalCommand.CompleteItem
        assertEquals(context.ticket, eof.ticket); assertEquals(sample.observation, eof.observation)
        assertEquals(context.ticket.viewing_binding, eof.ticket.viewing_binding)
        assertTrue(controller.forceSourceDispatched(captured) is ChannelResult.Success); assertFalse(controller.retryPending())
        val decision = """{"version":1,"operation_id":"$CH_SOURCE","state":"normal_advance_selected"}"""
        var claims = 0; transport.answer = { transport.acknowledge(it, directive = true) }
        assertTrue(controller.delegateSourceEof(captured, decision, { original -> claims++; original == captured.identifiedObservationJson }, { true }) is ChannelResult.Success)
        assertTrue(controller.delegateSourceEof(captured, decision, { claims++; true }, { true }) is ChannelResult.Failure)
        runCurrent()
        assertEquals(1, claims); assertEquals(1, transport.mutations.size); assertEquals(captured.mutation.body, transport.mutations.single().body)
        assertEquals(captured.mutation.operationId, transport.mutations.single().operationId)
        val accepted = outcomes.single() as ChannelSourceOutcome.NormalAcknowledged
        assertSame(captured, accepted.original); assertNotNull(accepted.continuation)
        assertEquals(context.ticket.viewing_binding, (accepted.continuation as ChannelPlaybackContext.Personal).ticket.viewing_binding)
        assertTrue(effects.playback.isEmpty()) // Sole native owner consumes the source outcome, not ordinary/local fallback.
        assertTrue(store.records.isEmpty()); assertNull(controller.sourceRecovery())
    }
    @Test fun canonicalSourceEofForcesAcceptanceAndRetriesOnlyLocalCleanup() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val base = MemoryChannelStore(); var rejectCanonical = true
        val store = object : ChannelPendingStore by base {
            override suspend fun write(record: ChannelPendingRecord) {
                if (record.source?.phase == ChannelSourcePhase.Canonical && rejectCanonical) error("canonical force unavailable")
                base.write(record)
            }
        }
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket()); val effects = RecordingChannelEffects()
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { controller.sourceOutcomes.collect { outcomes += it } }
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val committed = (controller.admittedState().session as ChannelSessionDocument.Personal).session.current_turn
        val original = (controller.captureSource(context, ChannelSourceSample.Personal(PersonalObservation(context.ticket, 7, 12, 1000, 1000)), ChannelSourcePurpose.Eof, CH_SOURCE) as ChannelResult.Success).value
        controller.forceSourceDispatched(original)
        val fact = """{"version":1,"operation_id":"$CH_SOURCE","eof_accepted":true}"""
        assertTrue(controller.acceptCanonicalSource(original, fact.replace(CH_SOURCE, CH_OPERATION)) { _, _ -> true } is ChannelResult.Failure)
        assertTrue(controller.acceptCanonicalSource(original, fact) { _, _ -> false } is ChannelResult.Failure)
        assertTrue(controller.acceptCanonicalSource(original, fact) { action, _ -> action.key == original.key } is ChannelResult.Failure)
        assertEquals(ChannelSourcePhase.Canonical, controller.admittedState().pending!!.source!!.phase)
        assertTrue(outcomes.isEmpty()); assertTrue(transport.mutations.isEmpty()); assertTrue(effects.playback.isEmpty())
        rejectCanonical = false
        assertTrue(controller.retryPending()); runCurrent()
        assertEquals(1, outcomes.size); assertTrue(outcomes.single() is ChannelSourceOutcome.CanonicalCommitted)
        assertTrue(transport.mutations.isEmpty()); assertTrue(effects.playback.isEmpty()); assertTrue(base.records.isEmpty())
        assertEquals(committed, (controller.admittedState().session as ChannelSessionDocument.Personal).session.current_turn)
    }
    @Test fun sourceLostReplyAndRestartKeepOriginalBytesButCannotRecreateNormalContinuation() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
        val first = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        first.bind(binding); runCurrent(); first.open(CH_CHANNEL); runCurrent()
        val captured = (first.captureSource(context, ChannelSourceSample.Personal(PersonalObservation(context.ticket, 3, 8, 999, 1000)), ChannelSourcePurpose.Eof, CH_SOURCE) as ChannelResult.Success).value
        first.forceSourceDispatched(captured)
        transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        val decision = """{"version":1,"operation_id":"$CH_SOURCE"}"""
        first.delegateSourceEof(captured, decision, { true }, { true }); runCurrent(); advanceTimeBy(7_001); runCurrent()
        val original = transport.mutations.first(); assertEquals(ChannelSourcePhase.NormalDelegated, store.records.values.single().source!!.phase)
        val restored = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { true })
        val outcomes = mutableListOf<ChannelSourceOutcome>(); backgroundScope.launch { restored.sourceOutcomes.collect { outcomes += it } }
        restored.bind(binding); runCurrent(); restored.open(CH_CHANNEL); runCurrent()
        val recovered = restored.sourceRecovery()!!
        assertNull(recovered.context); assertEquals(original.body, recovered.mutation.body); assertEquals(captured.key, recovered.key)
        assertTrue(restored.delegateSourceEof(recovered, decision, { error("Cold read cannot claim a first decision") }, { true }) is ChannelResult.Failure)
        transport.answer = { transport.acknowledge(it, directive = true) }
        advanceTimeBy(1_001); runCurrent()
        assertEquals(6, transport.mutations.size); assertEquals(original.operationId, transport.mutations.last().operationId); assertEquals(original.body, transport.mutations.last().body)
        val settled = outcomes.single() as ChannelSourceOutcome.NormalAcknowledged
        assertNull(settled.continuation); assertNull(settled.original.context); assertTrue(effects.playback.isEmpty()); assertTrue(store.records.isEmpty())
    }
    @Test fun sourceCheckpointKeepsChannelPolicyAndCannotBecomeSkipOrOrdinaryCompletion() = runTest {
        val binding = channelBinding(); val transport = FakeChannelTransport(); val store = MemoryChannelStore(); val effects = RecordingChannelEffects()
        val context = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, effects, { it == context })
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        val sample = ChannelSourceSample.Personal(PersonalObservation(context.ticket, 8, 9, 654, 1000))
        assertTrue(controller.captureSource(context, ChannelSourceSample.Personal(sample.observation.copy(ticket = context.ticket.copy(
            viewing_binding = context.ticket.viewing_binding.copy(viewing_id = CH_OPERATION)))), ChannelSourcePurpose.Checkpoint, CH_SOURCE) is ChannelResult.Failure)
        assertTrue(controller.captureSource(context, ChannelSourceSample.Finite(FiniteObservation(context.ticket.ticket, 8, 9, 654, 1000)), ChannelSourcePurpose.Checkpoint, CH_SOURCE) is ChannelResult.Failure)
        val captured = (controller.captureSource(context, sample, ChannelSourcePurpose.Checkpoint, CH_SOURCE) as ChannelResult.Success).value
        val body = channelRequestJson.decodeFromString<PersonalCommandRequest>(captured.mutation.body)
        assertEquals(sample.observation, (body.command as PersonalCommand.Checkpoint).observation)
        assertTrue(captured.identifiedObservationJson.contains("\"kind\":\"personal_channel\""))
        controller.forceSourceDispatched(captured)
        assertTrue(controller.delegateSourceEof(captured, """{"version":1,"operation_id":"$CH_SOURCE"}""", { true }, { true }) is ChannelResult.Failure)
        val skip = ChannelMutation.personal(CH_CHANNEL, body.copy(command = PersonalCommand.SkipTurn(context.ticket, sample.observation)), captured.mutation.negotiation)
        assertFalse(validSourceAdmission(captured.record.copy(mutation = skip)))
        val fact = """{"version":1,"operation_id":"$CH_SOURCE","state":"source_quiesced"}"""
        assertTrue(controller.acceptCanonicalSource(captured, fact) { original, _ -> original.mutation.body == captured.mutation.body } is ChannelResult.Success)
        runCurrent(); assertTrue(transport.mutations.isEmpty()); assertTrue(effects.playback.isEmpty()); assertTrue(store.records.isEmpty())
    }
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
        assertEquals(before + 1, transport.mutations.size)
        assertEquals(pending.mutation.operationId, transport.mutations.last().operationId)
        assertEquals(pending.mutation.body, transport.mutations.last().body)
        assertFalse(recovered.retryPending()); assertTrue(recoveredEffects.playback.isEmpty()); assertNull(recovered.state.value.pending)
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
        assertEquals(active, controller.state.value.binding); assertTrue(effects.playback.isEmpty())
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
    @Test fun playerAndFollowedLineupsOnlyShowFreshForecastsWithoutChangingTheTicket() = runTest {
        var time = 1000L
        var authorized = true
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { authorized },
            RecordingChannelEffects(), now = { time })
        controller.bind(channelBinding()); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        fun lineup() = (controller.queueSession(CH_CHANNEL) as ChannelSessionDocument.Personal).session
        val received = lineup()
        assertEquals("Leap to Faith", received.future.turns.single().items.single().title)
        time += received.future.refresh_after_ms
        assertTrue(lineup().future.turns.isEmpty())
        assertTrue(lineup().future.stale)
        assertEquals(received.current_turn, lineup().current_turn)
        assertEquals(received.ticket, lineup().ticket)
        controller.refreshForecast(); runCurrent()
        assertEquals(received.future, lineup().future)
        transport.forecastFailure = true
        controller.refreshForecast(); runCurrent()
        assertTrue(lineup().future.turns.isEmpty())
        assertEquals(received, (controller.retainedSession(CH_CHANNEL) as ChannelSessionDocument.Personal).session)
        assertTrue(transport.mutations.isEmpty())
        authorized = false
        assertNull(controller.queueSession(CH_CHANNEL))
    }

    @Test fun repeatedTitlesCanHaveDistinctRowsButConflictingRowKeysCannotEnterTheGuide() {
        val binding = channelBinding()
        val forecast = channelForecast(binding)
        val next = forecast.turns.single()
        assertTrue(validForecast(binding, forecast.copy(turns = listOf(next, next.copy(preview_turn_key = "later"))), 1))
        assertFalse(validForecast(binding, forecast.copy(turns = listOf(next, next)), 1))

        val saved = personalSession(binding)
        val turn = requireNotNull(saved.current_turn)
        val first = turn.items.first()
        fun personal(second: CommittedTurnItem) = ChannelSessionDocument.Personal(saved.copy(
            current_turn = turn.copy(items = listOf(first, second))))
        assertTrue(validSession(personal(first.copy(occurrence_id = CH_SOURCE, viewing_id = CH_CHANNEL))))
        assertFalse(validSession(personal(first)))

        val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Derek", 1000, 700, CollectionMediaId("series", CH_MEDIA))
        fun lineup(second: FiniteEntry) = ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 1,
            ChannelLineup(CH_TURN, 1, "hash", listOf(entry, second)), 0, false, 700, 1000, FiniteSessionStatus.Paused))
        assertTrue(validSession(lineup(entry.copy(occurrence_id = CH_SOURCE))))
        assertFalse(validSession(lineup(entry)))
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
        assertTrue(board.forecastStale)
        assertTrue(board.future.isEmpty())
        assertEquals(listOf(item.mediaId), channelBoardProgrammeMedia(controller.admittedState(), null))
        // A failed refresh cannot fall back to the older forecast nested in the session.
        assertTrue(controller.admittedState().copy(forecast = null).board { _, _, _ -> null }!!.future.isEmpty())
        transport.forecastFailure = false
        controller.refreshForecast(); runCurrent()
        val fresh = controller.admittedState().board { _, _, _ -> null }!!
        assertFalse(fresh.forecastStale)
        assertEquals(1, fresh.future.size)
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
