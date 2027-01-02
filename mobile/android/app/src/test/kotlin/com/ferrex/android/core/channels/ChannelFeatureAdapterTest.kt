package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.companion.CompanionStartTarget
import com.ferrex.android.core.library.LibraryRepositoryState
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.decodeFromString
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

private fun collectionSourceArtwork() = CollectionArtwork(poster_iid = CH_MEDIA, presentation = ArtworkPresentation(7,
    poster = ArtworkVariant(CH_OPERATION, "selected", ArtworkCrop(1000, 500, 8000, 9000), ArtworkImageSource("catalog", "backdrop")),
    backdrop = ArtworkVariant(CH_VIEWING, "uploaded", image_source = ArtworkImageSource("attached_blob"))))

private fun featurePreview(binding: ChannelBinding, request: PersonalPreviewRequest, disposition: InitializationDisposition = InitializationDisposition.Initialize) =
    previewResult(binding, request).copy(
        source_evidence = request.draft.sources.map { SourceEvidence(it.source_id, 1, "program", binding.policyRevision, binding.corpusRevision, complete = true, evaluated_at = 100) },
        initialization = request.draft.sources.filter { it.progress_policy == ProgressPolicy.Independent }.map {
            CursorInitialization(it.source_id, disposition = disposition, selected_start = it.independent_start,
                cursor_id = CH_VIEWING.takeIf { disposition == InitializationDisposition.RetainExisting }, cursor_revision = 4L.takeIf { disposition == InitializationDisposition.RetainExisting })
        },
        forecast = channelForecast(binding, (request.expected_definition_revision ?: 0) + 1).copy(turns = emptyList()),
    )
private class FeatureRuntime : ChannelRuntimeFeaturePort {
    var local = true
    var owned: ChannelPlaybackContext? = null
    var refused: ChannelPlaybackContext? = null
    val launchRetries = mutableListOf<ChannelPlaybackContext>()
    var changeBeforeRetry: (() -> Unit)? = null
    val received = mutableListOf<ChannelPlaybackContext>()
    var canSwitch = false
    val switches = mutableListOf<Pair<ChannelPlaybackContext, ChannelSwitchTarget>>()
    var changeBeforeNext: (() -> Unit)? = null
    override val changes: Flow<*> = emptyFlow<Unit>()
    override fun readState() = ChannelRuntimeReadState(local, owned, canSwitch, refused)
    override fun retryRefusedLaunch(expected: ChannelPlaybackContext): Boolean {
        launchRetries += expected; changeBeforeRetry?.invoke()
        if (refused != expected) return false
        refused = null; owned = expected; return true
    }
    override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> {
        received += expected; changeBeforeNext?.invoke()
        return if (owned == expected) ApiResult.Success(Unit) else ApiResult.HttpError(409, "stale")
    }
    override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> {
        switches += expected to target
        return if (owned == expected) ApiResult.Success(Unit) else ApiResult.HttpError(409, "stale")
    }
}
private class FeatureSources : ChannelSourceReader {
    var calls = 0
    var answer: suspend (ChannelBinding, ChannelSourceQuery) -> ChannelResult<ChannelSourcePage> = { binding, query ->
        ChannelResult.Success(ChannelSourcePage(binding, query, emptyList(), 0, null, ChannelSourceCoverage.CachedOnly))
    }
    override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> { calls++; return answer(binding, query) }
    var manualAnswer: suspend (ChannelBinding, ChannelManualMediaQuery) -> ChannelResult<ChannelManualMediaPage> = { _, _ ->
        ChannelResult.Failure(ChannelFailure("channel_manual_source_catalog_unavailable", null, ChannelDelivery.ReadOnly))
    }
    override suspend fun readManualMedia(binding: ChannelBinding, query: ChannelManualMediaQuery, refresh: Boolean) = manualAnswer(binding, query)
}
private class FeatureRig(val scope: CoroutineScope, transportPort: (FakeChannelTransport) -> ChannelTransport = { it }) {
    val transport = FakeChannelTransport()
    val store = MemoryChannelStore()
    val runtime = FeatureRuntime()
    val sources = FeatureSources()
    var identityResolver = ChannelMediaIdentityResolver { _, _, _ -> null }
    val events = mutableListOf<ChannelSavedEvent>()
    var active = channelBinding()
    lateinit var adapter: ChannelFeatureAdapter
    val controller = ChannelController(transportPort(transport), store, scope, { it == active }, object : ChannelEffects {
        override fun onPlayback(context: ChannelPlaybackContext) { runtime.owned = context }
        override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) { adapter.onAcknowledged(binding, mutation, value) }
    })
    init {
        transport.previewAnswer = { ChannelResult.Success(featurePreview(active, it)) }
        adapter = ChannelFeatureAdapter(controller, sources, runtime,
            { binding, media, series -> identityResolver.resolve(binding, media, series) }, scope, { 100 })
        scope.launch { adapter.savedEvents.collect { events += it } }
    }
    fun bind() { controller.bind(active) }
    fun fence() = adapter.snapshot().fence!!
    fun key() = adapter.snapshot().authoring!!.form.key
    fun new(draft: ChannelAuthoringDraft) = adapter.beginNew(fence(), draft)
}
/** The rendered detail tests drive the production controller with a delayed transport. */
internal fun detailChannelFeature(scope: CoroutineScope, transport: FakeChannelTransport, library: String): ChannelFeatureAdapter {
    val rig = FeatureRig(scope) { transport }
    val route = rig.active.route
    rig.active = rig.active.copy(route = route.copy(permittedLibraries = route.permittedLibraries + library))
    rig.controller.bind(rig.active, deferDirectory = true)
    return rig.adapter
}

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelFeatureAdapterTest {
    @Test fun episodeChoicesUseTheCurrentPreviewAndOnlyTheNewPreviewCanBeSaved() = runTest {
        val base = QualifiedEpisodes(CanonicalSeriesKey("tmdb", 42), IncludedEpisodes.All, 3, 2, 1,
            CollectionMediaId("series", CH_MEDIA), "Pacific", true)
        val requests = mutableListOf<EpisodePreviewRequest>()
        var available = true
        val rig = FeatureRig(backgroundScope) { fake -> object : ChannelTransport by fake {
            override suspend fun standardDesktopCapabilities(binding: ChannelBinding) =
                ChannelResult.Success(StandardDesktopChannelsCapabilityV1(1, emptyList(), independent_selection_version = 1))
            override suspend fun episodePreview(binding: ChannelBinding, request: EpisodePreviewRequest,
                negotiation: ChannelNegotiation): ChannelResult<EpisodePreviewResponse?> {
                requests += request
                if (!available) return ChannelResult.Success(null)
                val row = base.copy(selection = request.edits.singleOrNull()?.selection ?: IncludedEpisodes.All)
                return ChannelResult.Success(EpisodePreviewResponse(1, preview = featurePreview(binding, request.preview)
                    .copy(preview_id = if (requests.size == 1) CH_OPERATION else CH_VIEWING), selections = listOf(row)))
            }
        } }
        rig.bind(); runCurrent()
        assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        val original = rig.key()
        assertTrue(rig.adapter.previewCurrent(original)); runCurrent()
        val first = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertEquals(listOf(base), first.episodes)
        val choice = episodeUnion(listOf(EpisodeWindow(2, 1, 5)))
        assertFalse(rig.adapter.chooseEpisodes(original, CH_SESSION, base, choice))
        assertFalse(rig.adapter.chooseEpisodes(original, CH_OPERATION, base.copy(selection_revision = 2), choice))
        assertTrue(rig.adapter.editNavigation(original) { it.copy(reviewing = true, episodeEditor =
            EditingEpisodes(CH_OPERATION, base.canonical_series_key, base.selection, season = "2")) })
        assertFalse(rig.adapter.saveCurrent(original))
        assertTrue(rig.adapter.chooseEpisodes(original, CH_OPERATION, base, choice))
        assertFalse(rig.adapter.saveCurrent(original))
        assertFalse(rig.adapter.saveCurrent(rig.key()))
        runCurrent()
        assertEquals(2, requests.size)
        assertEquals(EpisodeEdit(base.series_id!!, 3, choice), requests.last().edits.single())
        val second = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertEquals(choice, second.episodes.single().selection)
        assertTrue(second.canSave)
        assertNull(second.form.navigation.episodeEditor)
        assertFalse(rig.adapter.chooseEpisodes(original, CH_OPERATION, base, null))
        available = false
        assertTrue(rig.adapter.chooseEpisodes(rig.key(), CH_VIEWING, second.episodes.single(), IncludedEpisodes.All))
        runCurrent()
        assertFalse(rig.adapter.snapshot().authoring!!.canSave)
        assertEquals("channel_episode_choices_unavailable", rig.adapter.snapshot().failure?.code)
        assertTrue(rig.adapter.chooseEpisodes(rig.key(), null, null, null))
        runCurrent()
        assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        assertTrue(rig.transport.mutations.isEmpty())
    }

    @Test fun reviewKeepsThePreviewUntilAnEditAndNeverCommitsSourceSettings() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.bind(); runCurrent()
        assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        val form = rig.key()
        assertTrue(rig.adapter.editNavigation(form) { it.copy(sourceEditor = CH_SOURCE) })
        val settings = ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Independent, IndependentStart.Beginning, CaughtUp.Wait)
        assertTrue(rig.adapter.edit(form, ChannelFormEdit.SourceSettings(CH_SOURCE, settings)))
        assertFalse(rig.adapter.editNavigation(form) { it.copy(reviewing = true) })
        assertTrue(rig.adapter.editNavigation(form) { it.copy(sourceEditor = null) })
        val ready = rig.key()
        assertTrue(rig.adapter.previewCurrent(ready))
        assertTrue(rig.adapter.editNavigation(ready) { it.copy(reviewing = true) }); runCurrent()
        val reviewed = rig.adapter.snapshot().authoring!!
        assertTrue(reviewed.form.navigation.reviewing)
        assertEquals(ready, reviewed.form.key)
        assertTrue(reviewed.canSave)
        assertTrue(rig.adapter.editNavigation(ready) { it.copy(reviewing = false) })
        assertTrue(rig.adapter.edit(ready, ChannelFormEdit.Title("A different name")))
        assertFalse(rig.adapter.saveCurrent(ready))
        assertFalse(rig.adapter.snapshot().authoring!!.canSave)
        assertTrue(rig.transport.mutations.isEmpty())
    }

    @Test fun sharingAllowsPlaybackAndFencesBothFormsOfProgrammeEditing() = runTest {
        val access = ChannelAccess("shared", false)
        val shared = ChannelDocument.Personal(personalDefinition().copy(access = access))
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelModeResponse(ChannelMode(3, null, null, 3), listOf(ChannelSessionDocument.Personal(
                    personalSession(binding).copy(ticket = null, status = PersonalSessionStatus.Paused)))))
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                ChannelResult.Success(listOf(shared))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(shared)
        } }
        rig.bind(); runCurrent()
        val item = rig.adapter.snapshot().directory!!.items.single()
        assertEquals(access, item.access)
        assertTrue(item.kindLabel.contains("View only"))
        assertFalse(rig.adapter.setArchived(rig.fence(), item))
        assertFalse(rig.controller.archiveFromDirectory(rig.fence(), item.copy(access = null)))
        assertTrue(rig.adapter.open(rig.fence(), item.id)); runCurrent()
        val board = rig.adapter.snapshot().board!!.board
        assertEquals(access, board.access)
        assertTrue(board.canPlay)
        assertFalse(board.sourceEditable)
        assertFalse(rig.controller.archiveSelected(true))
        assertFalse(rig.adapter.editSelected(rig.fence()))
        assertFalse(rig.controller.editSelected())
        assertNull(rig.adapter.snapshot().authoring)
        assertTrue(rig.transport.mutations.isEmpty())
    }

    @Test fun onlyTheSameLocalSelectionWithoutAnEngineCanExitFromTheGuide() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.bind(); runCurrent()
        assertFalse(rig.adapter.setArchived(rig.fence(), rig.adapter.snapshot().directory!!.items.single()))
        rig.controller.open(CH_CHANNEL); runCurrent()
        val fence = rig.fence()
        val mode = rig.controller.admittedState().mode!!
        assertFalse(rig.adapter.release(fence, mode.copy(revision = 1)))
        rig.runtime.owned = ChannelPlaybackContext.Personal(rig.active, 3, 2, personalTicket())
        assertFalse(rig.adapter.release(fence, mode))
        assertTrue(rig.transport.mutations.isEmpty())
        rig.runtime.owned = null
        assertTrue(rig.adapter.release(fence, mode)); runCurrent()
        assertEquals(PersonalCommand.Exit(), channelRequestJson.decodeFromString<PersonalCommandRequest>(rig.transport.mutations.single().body).command)
        assertNull(rig.controller.admittedState().mode?.active_channel_id)
        assertFalse(rig.adapter.release(fence, mode))
    }

    @Test fun archiveUsesOnlyTheConfirmedDirectoryRevisionAndDoesNotSelectOrPlay() = runTest {
        var definition = personalDefinition()
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelModeResponse(ChannelMode(3, null, null, 3), listOf(ChannelSessionDocument.Personal(
                    personalSession(binding).copy(ticket = null, status = PersonalSessionStatus.Paused)))))
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                ChannelResult.Success(listOf(ChannelDocument.Personal(definition)))
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                delegate.mutations += mutation
                val request = channelRequestJson.decodeFromString<ChannelArchiveRequest>(mutation.body)
                assertEquals(definition.revision, request.expected_revision)
                definition = definition.copy(archived = request.archived, revision = definition.revision + 1)
                return ChannelResult.Success(ChannelMutationValue.Archive(ChannelArchiveReceipt(definition.id, definition.revision, definition.archived)))
            }
        } }
        rig.bind(); runCurrent()
        val before = rig.adapter.snapshot().directory!!.items.single()
        assertEquals("Derek", before.place?.title)
        assertEquals(700L, before.place?.positionMs)
        definition = definition.copy(revision = 2)
        rig.controller.reload(); runCurrent()
        assertFalse(rig.adapter.setArchived(rig.fence(), before))
        assertTrue(rig.transport.mutations.isEmpty())
        val current = rig.adapter.snapshot().directory!!.items.single()
        assertTrue(rig.adapter.setArchived(rig.fence(), current)); runCurrent()
        val archived = rig.adapter.snapshot().directory!!
        assertTrue(archived.items.isEmpty())
        assertNull(archived.archived.single().place)
        assertFalse(rig.adapter.setArchived(rig.fence(), current))
        assertTrue(rig.adapter.setArchived(rig.fence(), archived.archived.single())); runCurrent()
        assertEquals(CH_CHANNEL, rig.adapter.snapshot().directory!!.items.single().id)
        assertEquals(listOf(ChannelMutationKind.Archive, ChannelMutationKind.Archive), rig.transport.mutations.map { it.kind })
        assertNull(rig.runtime.owned)
        assertNull(rig.adapter.snapshot().board)
    }

    @Test fun upcomingBeforeFirstPlayIncludesFirstOccurrenceAndReviewExpiresOnCheckpoint() = runTest {
        val first = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Repeated title", 1000, 0, finiteTicket().media_id, true)
        val second = first.copy(occurrence_id = CH_SOURCE, locked = false)
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 1, ChannelLineup(CH_TURN, 1, "hash", listOf(first, second)),
            0, false, 0, 1000, FiniteSessionStatus.Paused)
        val moved = UpcomingEdit(session).move(0, 1)
        assertEquals(listOf(CH_SOURCE, CH_OCCURRENCE), moved.ids)
        assertEquals(moved, moved.remove(1))
        assertEquals(listOf(CH_OCCURRENCE), moved.remove(0).ids)
        assertFalse(moved.remove(0).undo().undo().changed)
        assertFalse(session.acceptsUpcoming(listOf(CH_SOURCE)))
        assertEquals(listOf(second), session.copy(has_started = true).upcoming)
        val unlocked = session.copy(lineup = session.lineup.copy(entries = listOf(first.copy(locked = false), second)))
        val empty = UpcomingEdit(unlocked).remove(1).remove(0)
        assertFalse(empty.canReview)
        assertFalse(unlocked.acceptsUpcoming(empty.ids))
        assertTrue(empty.undo().canReview)
        assertTrue(UpcomingEdit(unlocked.copy(has_started = true)).remove(0).canReview)
    }
    @Test fun homeAdmissionFenceDoesNotResolveProgrammeAndRejectsRetiredAuthority() = runTest {
        val rig = FeatureRig(backgroundScope)
        var identityReads = 0
        rig.identityResolver = ChannelMediaIdentityResolver { _, _, _ -> identityReads++; null }
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val board = rig.adapter.snapshot()
        assertNotNull(board.board)
        assertTrue("fixture exercises real programme identity resolution", identityReads > 0)
        identityReads = 0
        repeat(100) { assertEquals(board.fence, rig.adapter.currentFence()) }
        assertEquals("Home/key admission must not rebuild the selected programme", 0, identityReads)
        rig.controller.open(CH_CHANNEL); runCurrent()
        assertNotEquals(board.fence, rig.adapter.currentFence())
        rig.active = channelBinding(login = "replacement")
        assertNull(rig.adapter.currentFence())
        rig.bind(); runCurrent()
        assertEquals(rig.active, rig.adapter.currentFence()?.binding)
        assertEquals(0, identityReads)
    }

    @Test fun directoryReadsAwaitCleanupAndRetiredCleanupCannotStartReadsAfterAuthorityReplacement() = runTest {
        val events = mutableListOf<String>()
        var gate: CompletableDeferred<Unit>? = null
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun beginDirectoryReadVisit() {
                events += "retire-start"
                gate?.let { held -> withContext(NonCancellable) { held.await() } }
                events += "retire-finished"
            }
            override suspend fun capabilities(binding: ChannelBinding): ChannelResult<ChannelCapabilities> {
                events += "capabilities"; return delegate.capabilities(binding)
            }
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
                events += "mode"; return delegate.mode(binding, negotiation)
            }
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
                events += "list"; return delegate.list(binding, negotiation)
            }
        } }
        rig.bind(); runCurrent(); events.clear()
        gate = CompletableDeferred()
        assertTrue(rig.adapter.refreshDirectory(rig.fence())); runCurrent()
        assertEquals(listOf("retire-start"), events)
        gate!!.complete(Unit); runCurrent()
        assertEquals(listOf("retire-start", "retire-finished", "mode", "list"), events)
        events.clear(); gate = CompletableDeferred()
        assertTrue(rig.adapter.refreshDirectory(rig.fence())); runCurrent()
        assertEquals(listOf("retire-start"), events)
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        val replacement = rig.fence()
        assertEquals(listOf("retire-start", "capabilities", "mode", "list"), events)
        gate!!.complete(Unit); runCurrent()
        assertEquals(listOf("retire-start", "capabilities", "mode", "list", "retire-finished"), events)
        assertEquals(replacement, rig.fence()); assertEquals(rig.active, replacement.binding)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun foregroundDirectoryVisitRenewsIdleConnectionWithoutCancellingOrReplayingACommand() = runBlocking {
        val server = MockWebServer()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val title = AtomicReference("Initially bound")
        val commandEntered = CountDownLatch(1)
        val commandRelease = CountDownLatch(1)
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val path = request.path?.substringBefore('?')
                if (request.method == "POST" && path == "/api/v1/channel-mode/commands") {
                    commandEntered.countDown()
                    check(commandRelease.await(5, TimeUnit.SECONDS))
                    return MockResponse().setResponseCode(503).setHeader("X-Ferrex-Boot", "fixture")
                        .setBody("""{"error":{"code":"channel_temporarily_unavailable"}}""")
                }
                return when (path) {
                    "/api/v1/channels/capabilities" -> channelResponse(channelCapabilities())
                    "/api/v1/channel-mode" -> channelResponse(ChannelModeResponse(ChannelMode(1, null, null, 1), emptyList()))
                    "/api/v1/channels" -> {
                        val currentTitle = title.get()
                        val response = channelResponse(listOf<ChannelDocument>(ChannelDocument.Personal(personalDefinition().copy(title = currentTitle))))
                        if (currentTitle == "Added while background") response else response.setSocketPolicy(SocketPolicy.DISCONNECT_AT_END)
                    }
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        server.start()
        try {
            val live = OkHttpChannelTransport({ ChannelCredentials("fixture") { true } })
            val rig = FeatureRig(scope) { live }
            rig.active = channelBinding(server.url("/").toString())
            suspend fun awaitTitle(expected: String) = withTimeout(5_000) {
                val state = rig.controller.state.first { it.failure != null || it.definitions.singleOrNull()?.title == expected && it.recoveryRestored }
                assertNull(state.failure)
                assertEquals(expected, state.definitions.single().title)
            }
            rig.bind(); awaitTitle(title.get())
            val visit = rig.adapter.directoryReadVisit()
            title.set("Newly entered")
            visit.bind(rig.active); visit.setForeground(true); awaitTitle(title.get())

            visit.setForeground(false)
            title.set("Added while background")
            visit.setForeground(true); awaitTitle(title.get())

            visit.setForeground(false)
            val command = async(Dispatchers.IO) { live.mutate(rig.active, personalSkip()) }
            assertTrue(commandEntered.await(5, TimeUnit.SECONDS))
            title.set("Foreground with active command")
            visit.setForeground(true); awaitTitle(title.get())
            assertFalse(command.isCompleted)
            commandRelease.countDown()
            val uncertain = (withTimeout(5_000) { command.await() } as ChannelResult.Failure).error
            assertEquals(ChannelDelivery.Uncertain, uncertain.delivery)
            assertEquals(503, uncertain.httpStatus)
            assertEquals("channel_temporarily_unavailable", uncertain.code)
            assertEquals(CH_OPERATION, uncertain.operationId)

            val requests = List(10) { server.takeRequest(2, TimeUnit.SECONDS)!! }
            val modes = requests.filter { it.path?.substringBefore('?') == "/api/v1/channel-mode" }
            val directories = requests.filter { it.path?.substringBefore('?') == "/api/v1/channels" }
            assertEquals(listOf(1, 0, 0, 0), modes.map { it.sequenceNumber })
            assertEquals(listOf(2, 1, 1, 1), directories.map { it.sequenceNumber })
            assertTrue((modes + directories).all { it.method == "GET" })
            val sentCommand = requests.single { it.method == "POST" }
            assertEquals(2, sentCommand.sequenceNumber)
            assertEquals(personalSkip().body, sentCommand.body.readUtf8())
            assertEquals(10, server.requestCount)
            visit.close()
        } finally { commandRelease.countDown(); scope.cancel(); server.shutdown() }
    }

    @Test fun directoryReadVisitFindsExternalAdditionsOncePerEntryAndForegroundWithLateBinding() = runTest {
        var title = "Before entry"
        var reads = 0
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
                reads++
                return ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition().copy(title = title))))
            }
        } }
        val visit = rig.adapter.directoryReadVisit()
        visit.setForeground(true); visit.bind(null); runCurrent()
        assertEquals(0, reads)
        rig.bind(); runCurrent()
        val directory = rig.fence()
        val initialReads = reads
        title = "Added before admission"
        visit.bind(rig.active); runCurrent()
        assertEquals(initialReads + 1, reads)
        assertEquals(listOf(title), rig.adapter.snapshot().directory!!.items.map { it.title })
        repeat(3) { visit.bind(rig.active); visit.setForeground(true) }
        runCurrent(); assertEquals(initialReads + 1, reads)

        visit.close()
        title = "Added before re-entry"
        visit.bind(rig.active); visit.setForeground(false); visit.setForeground(true)
        runCurrent(); assertEquals(initialReads + 1, reads) // Retired lifecycle callbacks are inert.
        val reentry = rig.adapter.directoryReadVisit()
        reentry.bind(rig.active); reentry.setForeground(true); runCurrent()
        assertEquals(initialReads + 2, reads)
        assertEquals(listOf(title), rig.adapter.snapshot().directory!!.items.map { it.title })
        reentry.setForeground(false)
        title = "Added while background"
        reentry.bind(rig.active); runCurrent(); assertEquals(initialReads + 2, reads)
        reentry.setForeground(true); reentry.setForeground(true); reentry.bind(rig.active); runCurrent()
        assertEquals(initialReads + 3, reads)
        assertEquals(listOf(title), rig.adapter.snapshot().directory!!.items.map { it.title })
        assertEquals(directory, rig.fence())
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun directoryReadVisitKeepsFailedForegroundReadTruthfulWithoutPublicationRetryLoop() = runTest {
        var reads = 0
        var answer: ChannelResult<List<ChannelDocument>> = ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition())))
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
                reads++; return answer
            }
        } }
        rig.bind(); runCurrent()
        val visit = rig.adapter.directoryReadVisit()
        visit.bind(rig.active); visit.setForeground(true); runCurrent()
        val before = rig.adapter.snapshot().directory!!.items
        val initialReads = reads
        val failure = ChannelFailure("channel_transport_unavailable", 503, ChannelDelivery.ReadOnly)
        answer = ChannelResult.Failure(failure)
        visit.setForeground(false); visit.setForeground(true); runCurrent()
        assertEquals(initialReads + 1, reads)
        assertEquals(failure, rig.controller.admittedState().failure)
        assertEquals(before, rig.adapter.snapshot().directory!!.items)
        answer = ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition().copy(title = "Fresh after next visit"))))
        repeat(3) { visit.bind(rig.active); visit.setForeground(true) }
        runCurrent()
        assertEquals(initialReads + 1, reads)
        assertEquals(failure, rig.controller.admittedState().failure)
        visit.setForeground(false); visit.setForeground(true); runCurrent()
        assertEquals(initialReads + 2, reads)
        assertNull(rig.controller.admittedState().failure)
        assertEquals(listOf("Fresh after next visit"), rig.adapter.snapshot().directory!!.items.map { it.title })
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun directoryRefreshFindsExternalAdditionsAndRetainsTheHiddenPickerCaller() = runTest {
        var definitions = emptyList<ChannelDocument>()
        var reads = 0
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
                reads++; return ChannelResult.Success(definitions)
            }
        } }
        rig.bind(); runCurrent()
        assertTrue(rig.adapter.snapshot().directory!!.items.isEmpty())
        val originalDirectory = rig.fence()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        assertTrue(rig.adapter.edit(rig.key(), ChannelFormEdit.Title("Retained draft")))
        val query = ChannelSourceQuery(ChannelSourceCatalogKind.Series, rig.active.route.permittedLibraries.first(), "Castle")
        val option = ChannelSourceOption("series:$CH_MEDIA", PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), "Castle", query.libraryId)
        rig.sources.answer = { binding, requested -> ChannelResult.Success(ChannelSourcePage(binding, requested, listOf(option), 1, null, ChannelSourceCoverage.CachedOnly)) }
        assertTrue(rig.adapter.editNavigation(rig.key()) { it.copy(picker = "personal",
            pickerState = ChannelAuthoringPickerState(text = query.text, catalog = "series", library = query.libraryId),
            pickerViewport = ChannelAuthoringViewport(2, 17)) })
        assertTrue(rig.adapter.loadSources(rig.fence(), query)); runCurrent()
        val beforeVisibleRefresh = reads
        assertFalse(rig.adapter.refreshDirectory(rig.fence())) // A local editor can still have a Directory controller scene.
        runCurrent(); assertEquals(beforeVisibleRefresh, reads)
        assertTrue(rig.adapter.hideEditor(rig.key())); runCurrent()
        val retained = rig.adapter.retainedForm()
        val picker = rig.adapter.sourcePicker.value
        val directory = rig.fence()
        definitions = listOf(ChannelDocument.Personal(personalDefinition().copy(title = "Added elsewhere")))
        rig.bind(); runCurrent() // Equal authority is still a no-op; visibility owns freshness.
        assertTrue(rig.adapter.snapshot().directory!!.items.isEmpty())
        assertFalse(rig.adapter.refreshDirectory(originalDirectory))
        assertTrue(rig.adapter.refreshDirectory(directory)); runCurrent()
        assertEquals(listOf("Added elsewhere"), rig.adapter.snapshot().directory!!.items.map { it.title })
        assertEquals(directory, rig.fence())
        assertEquals(retained, rig.adapter.retainedForm())
        assertEquals(picker, rig.adapter.sourcePicker.value)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun laterDirectoryRefreshRejectsAnUncancellableOlderListResponse() = runTest {
        var answer: suspend () -> ChannelResult<List<ChannelDocument>> = { ChannelResult.Success(emptyList()) }
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = answer()
        } }
        rig.bind(); runCurrent()
        val directory = rig.fence()
        val old = CompletableDeferred<ChannelResult<List<ChannelDocument>>>()
        answer = { withContext(NonCancellable) { old.await() } }
        try {
            val visit = rig.adapter.directoryReadVisit()
            visit.bind(rig.active); visit.setForeground(true); runCurrent()
            answer = { ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition().copy(title = "Newest directory")))) }
            visit.setForeground(false); visit.setForeground(true); runCurrent()
            assertEquals(listOf("Newest directory"), rig.adapter.snapshot().directory!!.items.map { it.title })
        } finally { old.complete(ChannelResult.Success(emptyList())) }
        runCurrent()
        assertEquals(listOf("Newest directory"), rig.adapter.snapshot().directory!!.items.map { it.title })
        assertEquals(directory, rig.fence())
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun obsoleteDirectorySceneAndAuthorityCannotRefreshOrReplaceTheBoardCaller() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val directory = rig.fence()
        val visit = rig.adapter.directoryReadVisit()
        visit.bind(directory.binding)
        assertTrue(rig.adapter.open(directory, CH_CHANNEL)); runCurrent()
        val board = rig.adapter.snapshot().board
        assertNotNull(board)
        val boardReads = rig.transport.reads
        visit.setForeground(true); runCurrent()
        assertEquals(boardReads, rig.transport.reads)
        assertFalse(rig.adapter.refreshDirectory(directory))
        assertFalse(rig.adapter.refreshDirectory(rig.fence()))
        runCurrent(); assertEquals(board, rig.adapter.snapshot().board)
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        val replacement = rig.fence()
        val replacementReads = rig.transport.reads
        visit.setForeground(false); visit.setForeground(true); runCurrent()
        assertEquals(replacementReads, rig.transport.reads)
        assertFalse(rig.adapter.refreshDirectory(replacement.copy(binding = directory.binding)))
        assertEquals(replacement, rig.fence())
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun directoryRefreshPreservesReconciledColdRecoveryWithoutJournalRescanOrAutoplay() = runTest {
        val rig = FeatureRig(backgroundScope)
        val pending = ChannelPendingRecord(ChannelJournalScope.from(rig.active), 1, 2,
            ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE,
                PersonalCommand.Resume(CH_CHANNEL)), ChannelNegotiation(true, true)), true)
        rig.store.records[pending.scope] = pending
        rig.bind(); runCurrent()
        rig.store.broken = true // A directory read must not reopen the already restored journal.
        val directory = rig.fence()
        val visit = rig.adapter.directoryReadVisit()
        visit.bind(rig.active); visit.setForeground(true); runCurrent()
        assertNull(rig.controller.admittedState().pending)
        assertEquals(ChannelFeatureStatus.Ready, rig.controller.admittedState().status)
        assertTrue(rig.store.records.isEmpty()); assertEquals(directory, rig.fence())
        assertEquals(pending.mutation.operationId, rig.transport.mutations.single().operationId)
        assertEquals(pending.mutation.body, rig.transport.mutations.single().body)
        assertTrue(rig.events.isEmpty()); assertNull(rig.runtime.owned)
    }

    @Test fun collectionSourceArtworkKeepsEntityPresentationWithoutChangingTheRetainedFormOrCrossingAuthority() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val source = personalDraft().sources.single().copy(source = PersonalSource.Collection(CH_SOURCE))
        val draft = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft().copy(sources = listOf(source))))
        assertTrue(rig.new(draft))
        val before = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        val artwork = collectionSourceArtwork()
        rig.sources.answer = { binding, query -> ChannelResult.Success(ChannelSourcePage(binding, query,
            listOf(ChannelSourceOption("collection:$CH_SOURCE", source.source, "Collection", collectionRevision = 3,
                collectionArtwork = artwork)), 1, null, ChannelSourceCoverage.CompleteDirectory)) }
        assertTrue(rig.adapter.loadSources(rig.fence(), ChannelSourceQuery(ChannelSourceCatalogKind.Collections))); runCurrent()
        val after = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertSame(before.form, after.form)
        assertEquals(source, after.sources.single().source)
        assertSame(artwork, after.sources.single().collectionArtwork)
        assertNull(after.sources.single().posterId)
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        assertNull(rig.adapter.snapshot().authoring)
        assertTrue(rig.new(draft))
        assertNull((rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal).sources.single().collectionArtwork)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun existingSeriesSourceUsesAdmittedMetadataWithoutOpeningThePickerOrEditingTheForm() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        rig.controller.open(CH_CHANNEL); runCurrent()
        assertTrue(rig.adapter.editSelected(rig.fence()))
        val before = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        val media = (before.sources.single().source.source as PersonalSource.Series).media_id
        assertNull(before.sources.single().posterId)
        val admitted = rig.active
        rig.identityResolver = ChannelMediaIdentityResolver { binding, requested, series ->
            if (binding == admitted && requested == media && series == null)
                ChannelMediaIdentity("12 Monkeys", null, null, CH_OPERATION) else null
        }
        val after = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertSame(before.form, after.form)
        assertEquals(before.sources.single().source, after.sources.single().source)
        assertEquals("12 Monkeys", after.sources.single().title)
        assertEquals(CH_OPERATION, after.sources.single().posterId)
        assertEquals(0, rig.sources.calls)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())

        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        assertNull(rig.adapter.snapshot().authoring)
        assertNull(rig.adapter.retainedForm())
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun nestedSourceSettingsStayWithTheFormWhileCatalogAdmissionAndAuthorityRemainLive() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        val key = rig.key()
        val query = ChannelSourceQuery(ChannelSourceCatalogKind.Series, rig.active.route.permittedLibraries.first(), "Castle")
        val option = ChannelSourceOption("series:$CH_MEDIA", PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), "Castle", query.libraryId)
        rig.sources.answer = { binding, requested -> ChannelResult.Success(ChannelSourcePage(binding, requested, listOf(option), 1, null, ChannelSourceCoverage.CachedOnly)) }
        val pickerState = ChannelAuthoringPickerState(text = query.text, catalog = "series", library = query.libraryId)
        assertTrue(rig.adapter.editNavigation(key) { it.copy(picker = "personal", pickerState = pickerState) })
        val pickerViewport = ChannelAuthoringViewport(3, 17)
        assertTrue(rig.adapter.editNavigation(key) { it.copy(pickerViewport = pickerViewport) })
        assertTrue(rig.adapter.loadSources(rig.fence(), query)); runCurrent()
        val selected = ChannelAuthoringSourceSelection(rig.adapter.sourcePicker.value.key!!, option)
        val settings = ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Independent, IndependentStart.Beginning, CaughtUp.Wait)
        assertTrue(rig.adapter.editNavigation(key) { it.copy(picker = null, pickedSource = selected, newSettings = settings) })
        assertTrue(rig.adapter.editNavigation(key) { it.copy(settingsViewport = ChannelAuthoringViewport(2, 40)) })
        val nested = rig.adapter.snapshot().authoring!!.form.navigation
        assertEquals(key, rig.key()) // View navigation neither rebases nor edits the draft.
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.Title("Unfinished series channel")))
        val updated = rig.adapter.snapshot().authoring!!.form
        assertEquals(nested, updated.navigation)
        assertTrue(rig.adapter.hideEditor(updated.key)); runCurrent()
        assertEquals(nested, rig.adapter.retainedForm()!!.navigation)
        assertTrue(rig.adapter.resumeAuthoring(rig.fence(), updated.key))
        assertEquals(nested, rig.adapter.snapshot().authoring!!.form.navigation)
        // A changed catalog read may invalidate Add, but cannot erase the visible settings.
        assertTrue(rig.adapter.loadSources(rig.fence(), query, refresh = true)); runCurrent()
        assertEquals(nested, rig.adapter.snapshot().authoring!!.form.navigation)
        assertFalse(rig.adapter.addPickedSource(updated.key, selected.key, option.key, settings))
        assertTrue((rig.adapter.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Personal).request.draft.sources.isEmpty())
        assertTrue(rig.adapter.editNavigation(updated.key) { it.copy(pickedSource = null, newSettings = null, picker = "personal") })
        assertEquals(pickerState, rig.adapter.snapshot().authoring!!.form.navigation.pickerState)
        assertEquals(pickerViewport, rig.adapter.snapshot().authoring!!.form.navigation.pickerViewport)
        assertTrue(rig.adapter.hideEditor(rig.key(), discard = true)); runCurrent()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        assertEquals(ChannelAuthoringNavigation(), rig.adapter.snapshot().authoring!!.form.navigation)
        assertFalse(rig.adapter.editNavigation(updated.key) { nested })
        val replacement = rig.key()
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        assertNull(rig.adapter.snapshot().authoring)
        assertFalse(rig.adapter.editNavigation(replacement) { nested })
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun existingSourceCancelBaselineSurvivesFormEditsAndCannotRetargetAMissingSource() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val draft = personalDraft()
        assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = draft))))
        val key = rig.key(); val source = draft.sources.first()
        val original = ChannelSourceSettings(source.collection_processing, source.progress_policy, source.independent_start, source.caught_up)
        assertTrue(rig.adapter.editNavigation(key) { it.copy(sourceEditor = source.source_id, originalSettings = original) })
        val changed = original.copy(progress = ProgressPolicy.Ordinary, startingPoint = null)
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.SourceSettings(source.source_id, changed)))
        val visible = rig.adapter.snapshot().authoring!!.form
        assertEquals(source.source_id, visible.navigation.sourceEditor)
        assertEquals(original, visible.navigation.originalSettings)
        // The source editor's actual Cancel path restores the retained baseline then closes.
        assertTrue(rig.adapter.edit(visible.key, ChannelFormEdit.SourceSettings(source.source_id, visible.navigation.originalSettings!!)))
        assertTrue(rig.adapter.editNavigation(visible.key) { it.copy(sourceEditor = null, originalSettings = null) })
        assertEquals(draft, (rig.adapter.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Personal).request.draft)
        assertFalse(rig.adapter.editNavigation(rig.key()) { it.copy(sourceEditor = CH_OCCURRENCE) })
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun remoteChannelStageKeepsTypedTargetsAndOriginalDisplayedFrameWithoutLocalCommands() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent(); rig.runtime.local = false
        val displayed = rig.adapter.snapshot(); val personal = displayed.board as ChannelBoardReadModel.Personal; val fence = displayed.fence!!
        val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Derek", 1000, 0, CollectionMediaId("series", CH_MEDIA))
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL,
            source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
        val finite = ChannelBoardReadModel.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false), null,
            personal.board.copy(title = "Finite"), ChannelLocalPlayPlan(null, "channel_selected_destination_requires_companion"), false)
        val frame = Any() // The frame stays opaque here; Companion's admitted cases prove its actual matching rules.
        val targets = mutableListOf<CompanionStartTarget>(); val titles = mutableListOf<String>(); var activeFrame: Any = frame
        for (board in listOf(finite, personal)) {
            val staged = ChannelDisplayedRemotePlay.capture(fence, board, frame, eligibleIdleTarget = true) { target, captured, title ->
                assertSame(frame, captured); targets += target; titles += title; captured === activeFrame
            }!!
            assertTrue(staged.stage(fence, board))
            activeFrame = Any(); assertFalse(staged.stage(fence, board)); activeFrame = frame
            val withheld = ChannelDisplayedRemotePlay.capture(fence, board, frame, eligibleIdleTarget = false) { _, _, _ -> error("Unavailable idle execution must not stage") }!!
            assertFalse(withheld.stage(fence, board))
        }
        assertEquals(listOf(CompanionStartTarget.FiniteChannel(CH_CHANNEL), CompanionStartTarget.FiniteChannel(CH_CHANNEL),
            CompanionStartTarget.PersonalChannel(CH_CHANNEL), CompanionStartTarget.PersonalChannel(CH_CHANNEL)), targets)
        assertEquals(listOf("Finite", "Finite", personal.board.title, personal.board.title), titles)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty()); assertNull(rig.runtime.owned)
        assertTrue(rig.runtime.received.isEmpty()); assertTrue(rig.runtime.switches.isEmpty()); assertTrue(rig.runtime.launchRetries.isEmpty())
    }
    @Test fun oldRemoteBoardCannotStageAfterDefinitionSceneOrAuthorityReplacementAndLocalChoiceStaysLocal() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent(); rig.runtime.local = false
        val displayed = rig.adapter.snapshot(); val board = displayed.board as ChannelBoardReadModel.Personal; val fence = displayed.fence!!; var calls = 0
        val staged = ChannelDisplayedRemotePlay.capture(fence, board, Any(), eligibleIdleTarget = true) { _, _, _ -> calls++; true }!!
        assertFalse(staged.stage(null, board)); assertFalse(staged.stage(fence, board.copy(definition = board.definition.copy(revision = 2))))
        rig.controller.open(CH_CHANNEL); runCurrent(); val reopened = rig.adapter.snapshot()
        assertFalse(staged.stage(reopened.fence, reopened.board!!))
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val replacement = rig.adapter.snapshot(); assertFalse(staged.stage(replacement.fence, replacement.board!!))
        rig.runtime.local = true; val local = rig.adapter.snapshot()
        assertNull(ChannelDisplayedRemotePlay.capture(local.fence!!, local.board!!, Any(), eligibleIdleTarget = true) { _, _, _ -> error("Explicit local choice has no remote stage") })
        assertFalse(staged.stage(local.fence, local.board)); assertNotNull(local.board.localPlay.action)
        assertEquals(0, calls); assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty()); assertNull(rig.runtime.owned)
    }
    private fun followTarget() = ChannelFollowTarget(CollectionMediaId("series", CH_MEDIA), CanonicalSeriesKey("tmdb", 999))
    private fun followReceipt(target: ChannelFollowTarget) = FollowChannelResponse(personalDefinition().copy(id = CH_SOURCE, revision = 7, follow_role = "normal_personal",
        sources = listOf(personalDraft().sources.single().copy(source_id = CH_OPERATION, source = PersonalSource.Series(CollectionMediaId("series", CH_SESSION)),
            progress_policy = ProgressPolicy.Ordinary, independent_start = null))), CH_OPERATION, target.canonicalSeriesKey, already_member = true)
    private fun FeatureRig.enableFollow() {
        transport.capability = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(follow = true)) }
        transport.followingAnswer = { ChannelResult.Success(FollowingResponse(emptyList())) }
    }
    @Test fun followingPickerCannotSubstituteASeriesOrTurnAnOutdatedOpenIntoFollow() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.enableFollow()
        val target = followTarget()
        val source = ChannelSourceOption("series", PersonalSource.Series(target.mediaId), "A series",
            rig.active.route.permittedLibraries.first(), canonicalSeries = target.canonicalSeriesKey)
        val query = ChannelSourceQuery(ChannelSourceCatalogKind.Series, source.libraryId)
        rig.sources.answer = { binding, request ->
            ChannelResult.Success(ChannelSourcePage(binding, request, listOf(source), 1, null, ChannelSourceCoverage.CachedOnly))
        }
        rig.bind()
        runCurrent()
        val guide = rig.fence()
        rig.adapter.loadSources(guide, query)
        rig.adapter.loadFollowing(rig.active)
        runCurrent()
        val old = rig.adapter.followControl(target).readKey!!
        val pick = ChannelAuthoringSourceSelection(rig.adapter.sourcePicker.value.key!!, source)
        assertFalse(rig.adapter.chooseFollowing(guide, pick.copy(option = source.copy(canonicalSeries = CanonicalSeriesKey("tmdb", 48))), old, null))
        assertFalse(rig.adapter.chooseFollowing(guide, pick, old, CH_CHANNEL))
        rig.transport.followingAnswer = { ChannelResult.Success(FollowingResponse(listOf(
            FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE),
            FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_OPERATION),
        ))) }
        rig.adapter.loadFollowing(rig.active, refresh = true)
        runCurrent()
        assertFalse(rig.adapter.chooseFollowing(guide, pick, old, null))
        val latest = rig.adapter.followControl(target).readKey!!
        assertFalse(rig.adapter.chooseFollowing(guide, pick, latest, null))
        assertTrue(rig.adapter.chooseFollowing(guide, pick, latest, CH_CHANNEL))
        runCurrent()
        assertEquals(CH_CHANNEL, rig.fence().scene.channelId)
        assertFalse(rig.adapter.chooseFollowing(guide, pick, latest, CH_CHANNEL))
        assertTrue(rig.transport.mutations.isEmpty())
        assertNull(rig.runtime.owned)
    }

    @Test fun followAckReloadsCurrentDefinitionAndFutureWithoutInstallingItsOlderSnapshot() = runTest {
        val initial = personalDefinition().copy(follow_role = "normal_personal")
        var actual = initial
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(ChannelDocument.Personal(actual)))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelDocument.Personal(actual))
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(
                ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(personalSession(binding).copy(revision = actual.revision + 1,
                    definition_revision = actual.revision, future = channelForecast(binding, actual.revision))))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(binding).copy(revision = actual.revision + 1,
                    definition_revision = actual.revision, future = channelForecast(binding, actual.revision))))
            override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int) =
                ChannelResult.Success(channelForecast(binding, actual.revision))
        } }
        rig.enableFollow(); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val committed = (rig.controller.admittedState().session as ChannelSessionDocument.Personal).session.current_turn
        val target = followTarget(); rig.adapter.loadFollowing(rig.active); runCurrent()
        val added = initial.sources.single().copy(source_id = CH_OPERATION, source = PersonalSource.Series(CollectionMediaId("series", CH_SESSION)),
            progress_policy = ProgressPolicy.Ordinary, independent_start = null)
        val historical = FollowChannelResponse(initial.copy(revision = 2, sources = initial.sources + added), CH_OPERATION, target.canonicalSeriesKey, false)
        rig.transport.answer = {
            actual = initial.copy(revision = 9) // A later edit removed the ordinary membership, retaining the independent source/turn.
            ChannelResult.Success(ChannelMutationValue.Follow(historical))
        }
        assertTrue(rig.adapter.follow(rig.adapter.followControl(target).readKey!!, target)); runCurrent()
        val state = rig.controller.admittedState()
        assertEquals(ChannelDocument.Personal(actual), state.selected); assertEquals(9L, state.forecast!!.definition_revision); assertNull(state.forecastFailure)
        assertEquals(committed, (state.session as ChannelSessionDocument.Personal).session.current_turn)
        assertEquals(ChannelFollowMembership.NotFollowing, rig.adapter.followControl(target).membership)
        assertNull(rig.runtime.owned); assertTrue(rig.events.isEmpty()); assertEquals(1, rig.transport.mutations.size)
    }
    @Test fun followingInvalidationCoalescesAndLateAuthorityCannotPublishMembership() = runTest {
        val rig = FeatureRig(backgroundScope); rig.enableFollow(); rig.bind(); runCurrent(); val target = followTarget()
        val first = CompletableDeferred<Unit>()
        rig.transport.followingAnswer = {
            if (rig.transport.followingReads.size == 1) { first.await(); ChannelResult.Success(FollowingResponse(listOf(FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE)))) }
            else ChannelResult.Success(FollowingResponse(emptyList()))
        }
        assertTrue(rig.adapter.loadFollowing(rig.active)); runCurrent()
        assertEquals(ChannelFollowMembership.Unknown, rig.adapter.followControl(target).membership)
        repeat(3) { assertTrue(rig.adapter.loadFollowing(rig.active, refresh = true)) }
        first.complete(Unit); runCurrent()
        assertEquals(2, rig.transport.followingReads.size)
        assertEquals(ChannelFollowMembership.NotFollowing, rig.adapter.followControl(target).membership)
        val before = rig.adapter.followControl(target).readKey!!
        rig.controller.open(CH_SOURCE); runCurrent() // An unrelated stale board cannot govern loaded-Detail Follow.
        assertNotNull(rig.controller.admittedState().failure); assertTrue(rig.adapter.followControl(target).canFollow)
        // Authored overlap is two sources, not an invalid duplicate canonical identity.
        rig.transport.followingAnswer = { ChannelResult.Success(FollowingResponse(listOf(
            FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE), FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_OPERATION)))) }
        rig.adapter.loadFollowing(rig.active, refresh = true); runCurrent()
        assertEquals(ChannelFollowMembership.Following, rig.adapter.followControl(target).membership)
        assertFalse(rig.adapter.follow(before, target)); assertFalse(rig.adapter.followControl(target).canFollow)
        val late = CompletableDeferred<Unit>()
        rig.transport.followingAnswer = { withContext(NonCancellable) { late.await() }; ChannelResult.Success(FollowingResponse(listOf(FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE)))) }
        rig.adapter.loadFollowing(rig.active, refresh = true); runCurrent()
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        rig.transport.followingAnswer = { ChannelResult.Success(FollowingResponse(emptyList())) }
        rig.adapter.loadFollowing(rig.active); runCurrent(); late.complete(Unit); runCurrent()
        assertEquals(rig.active, rig.adapter.followControl(target).readKey!!.binding)
        assertEquals(ChannelFollowMembership.NotFollowing, rig.adapter.followControl(target).membership)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty()); assertNull(rig.runtime.owned)
    }
    @Test fun submittedFollowIdentifiesTheRejectionEvenAfterTheJournalClears() = runTest {
        val rig = FeatureRig(backgroundScope); rig.enableFollow(); rig.bind(); runCurrent()
        rig.adapter.loadFollowing(rig.active); runCurrent()
        val target = followTarget()
        val read = requireNotNull(rig.adapter.followControl(target).readKey)
        rig.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_access_denied", 403, ChannelDelivery.Rejected, it.operationId)) }
        val attempts = mutableListOf<ChannelFollowOperationKey>()
        assertFalse(rig.adapter.follow(read.copy(generation = read.generation + 1), target) { attempts += it })
        assertTrue(rig.adapter.follow(read, target) { attempts += it })
        val key = attempts.single()
        assertEquals(rig.adapter.followControl(target).recovery, key)
        runCurrent()
        assertNull(rig.adapter.followControl(target).recovery)
        assertEquals(rig.transport.mutations.single().operationId, key.operationId)
        assertEquals(key.operationId, rig.controller.admittedState().failure?.operationId)
        assertTrue(rig.store.records.isEmpty())
    }

    @Test fun historicalFollowAckSettlesOriginalRetryButCannotResurrectRemovedMembership() = runTest {
        val rig = FeatureRig(backgroundScope); rig.enableFollow(); rig.bind(); runCurrent(); val target = followTarget()
        rig.controller.open(CH_CHANNEL); runCurrent(); val committed = (rig.controller.admittedState().session as ChannelSessionDocument.Personal).session.current_turn
        rig.adapter.loadFollowing(rig.active); runCurrent()
        val read = rig.adapter.followControl(target); assertTrue(read.canFollow)
        assertFalse(rig.adapter.follow(read.readKey!!, target.copy(mediaId = CollectionMediaId("movie", CH_MEDIA))))
        rig.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        assertTrue(rig.adapter.follow(read.readKey, target)); runCurrent()
        val original = rig.transport.mutations.single()
        assertEquals(ChannelMutationKind.Follow, original.kind); assertEquals(target, original.followTarget)
        assertFalse(rig.adapter.follow(read.readKey, target)); assertEquals(1, rig.transport.mutations.size)
        // A fresh membership GET is factual; it cannot retire the unsettled original operation.
        rig.adapter.loadFollowing(rig.active, refresh = true); rig.controller.showDirectory(); runCurrent()
        assertEquals(original.operationId, rig.controller.admittedState().pending!!.mutation.operationId)
        val callerScene = rig.controller.admittedState().scene
        rig.transport.answer = { ChannelResult.Success(ChannelMutationValue.Follow(followReceipt(target))) }
        val recovery = rig.adapter.followControl(target).recovery!!
        assertTrue(rig.adapter.retryFollow(recovery)); runCurrent()
        assertSame(original, rig.transport.mutations.last()); assertEquals(original.body, rig.transport.mutations.last().body)
        assertNull(rig.controller.admittedState().pending); assertTrue(rig.store.records.isEmpty())
        assertEquals(ChannelFollowMembership.NotFollowing, rig.adapter.followControl(target).membership)
        assertEquals(callerScene, rig.controller.admittedState().scene)
        assertFalse(rig.controller.admittedState().definitions.any { it.id == CH_SOURCE })
        assertTrue(rig.events.isEmpty()); assertNull(rig.runtime.owned)
        rig.controller.open(CH_CHANNEL); runCurrent()
        assertEquals(committed, (rig.controller.admittedState().session as ChannelSessionDocument.Personal).session.current_turn)
    }
    @Test fun followRequiresAdvertisedCapabilityAndRejectsWrongReceiptBeforeRecovery() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent(); val target = followTarget()
        assertFalse(rig.adapter.loadFollowing(rig.active)); assertFalse(rig.adapter.followControl(target).available)
        assertTrue(rig.transport.followingReads.isEmpty()); assertTrue(rig.transport.mutations.isEmpty())
        rig.enableFollow(); rig.active = rig.active.copy(route = rig.active.route.copy(epoch = 2)); rig.bind(); runCurrent()
        rig.adapter.loadFollowing(rig.active); runCurrent()
        rig.transport.answer = { ChannelResult.Success(ChannelMutationValue.Follow(followReceipt(target).copy(canonical_series_key = CanonicalSeriesKey("tmdb", 888)))) }
        assertTrue(rig.adapter.follow(rig.adapter.followControl(target).readKey!!, target)); runCurrent()
        val original = rig.transport.mutations.single()
        assertEquals("channel_response_invalid", rig.controller.admittedState().failure!!.code)
        assertEquals(original.operationId, rig.controller.admittedState().pending!!.mutation.operationId)
        assertTrue(rig.controller.admittedState().pending!!.hadUncertainDelivery)
        assertEquals(1, rig.transport.followingReads.size); assertNull(rig.runtime.owned)
        rig.transport.capability = channelCapabilities() // A same-journal authority renewal cannot promote disabled Follow.
        rig.active = rig.active.copy(route = rig.active.route.copy(epoch = 3)); rig.bind(); runCurrent()
        val withheld = rig.adapter.followControl(target).recovery!!
        assertFalse(rig.adapter.followControl(target).canRetryRecovery); assertFalse(rig.adapter.retryFollow(withheld)); assertEquals(1, rig.transport.mutations.size)
        rig.enableFollow(); rig.active = rig.active.copy(route = rig.active.route.copy(epoch = 4)); rig.bind(); runCurrent()
        rig.transport.answer = { ChannelResult.Success(ChannelMutationValue.Follow(followReceipt(target))) }
        assertFalse(rig.adapter.retryFollow(withheld))
        assertTrue(rig.adapter.retryFollow(rig.adapter.followControl(target).recovery!!)); runCurrent()
        assertSame(original, rig.transport.mutations.last()); assertNull(rig.controller.admittedState().pending)
        assertEquals(ChannelFollowMembership.NotFollowing, rig.adapter.followControl(target).membership); assertNull(rig.runtime.owned)
    }
    @Test fun episodeInputBlocksOldPreviewAndOnlySavesTheFreshAdvertisedCount() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.transport.capability = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(turn_lengths = listOf("one_item", "episode_count"), max_turn_items = 5)) }
        val requests = mutableListOf<PersonalPreviewRequest>()
        rig.transport.previewAnswer = { requests += it; ChannelResult.Success(featurePreview(rig.active, it)) }
        rig.bind(); runCurrent(); assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent(); assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        val typingKey = rig.key()
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnLengthKindEdit(ChannelTurnLengthKind.EpisodeCount)))
        assertTrue(rig.adapter.snapshot().authoring!!.issues.any { it.code == "channel_turn_count_required" })
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertFalse(rig.adapter.saveCurrent(rig.key()))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnEpisodeCountInput("6")))
        assertTrue(rig.adapter.snapshot().authoring!!.issues.any { it.code == "channel_turn_count_limit" })
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertEquals(1, requests.size)
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnEpisodeCountInput("3")))
        assertFalse(rig.adapter.saveCurrent(rig.key()))
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        assertEquals(TurnLength.EpisodeCount(3), requests.last().draft.turn_length); assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnEpisodeCountInput("-")))
        assertEquals("-", rig.adapter.snapshot().authoring!!.form.turnLengthInput!!.episodes)
        assertFalse(rig.adapter.saveCurrent(rig.key())); assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnEpisodeCountInput("2")))
        assertFalse(rig.adapter.saveCurrent(rig.key())); assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        val savedDraft = requests.last().draft
        rig.transport.answer = { ChannelResult.Success(ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition().copy(turn_length = savedDraft.turn_length)))) }
        assertTrue(rig.adapter.saveCurrent(rig.key())); runCurrent()
        assertEquals(TurnLength.EpisodeCount(2), savedDraft.turn_length)
        assertEquals(1, rig.transport.mutations.size); assertEquals(ChannelMutationKind.SavePersonal, rig.transport.mutations.single().kind)
        assertEquals(TurnLength.EpisodeCount(2), (rig.events.single().definition as ChannelDocument.Personal).definition.turn_length)
    }
    @Test fun durationInputIsExactRetainedAndCannotReuseAnEditedOrOldAuthorityPreview() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.transport.capability = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(turn_lengths = listOf("one_item", "approximate_time"), max_turn_items = 5)) }
        val requests = mutableListOf<PersonalPreviewRequest>(); val gate = CompletableDeferred<Unit>()
        rig.transport.previewAnswer = { requests += it; withContext(NonCancellable) { gate.await() }; ChannelResult.Success(featurePreview(rig.active, it)) }
        rig.bind(); runCurrent(); assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        val typingKey = rig.key()
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnLengthKindEdit(ChannelTurnLengthKind.ApproximateTime)))
        assertFalse(rig.adapter.previewCurrent(rig.key()))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnMinutesInput("9999999999999999999")))
        assertFalse(rig.adapter.previewCurrent(rig.key()))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnMinutesInput("30")))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnSecondsInput("2.005")))
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        assertEquals(TurnLength.ApproximateTime(1_802_005), requests.single().draft.turn_length)
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnSecondsInput("2.")))
        gate.complete(Unit); runCurrent()
        assertFalse(rig.adapter.snapshot().authoring!!.canSave); assertFalse(rig.adapter.saveCurrent(rig.key()))
        val hidden = rig.key(); assertTrue(rig.adapter.hideEditor(hidden)); runCurrent()
        assertEquals("2.", rig.adapter.retainedForm()!!.turnLengthInput!!.seconds)
        assertTrue(rig.adapter.resumeAuthoring(rig.fence(), hidden))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnSecondsInput("60"))); assertFalse(rig.adapter.previewCurrent(rig.key()))
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnSecondsInput("2.005")))
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent(); assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        // Reopening a stored wire duration retains every millisecond, including the largest signed value.
        assertTrue(rig.adapter.edit(typingKey, ChannelFormEdit.TurnLengthEdit(TurnLength.ApproximateTime(Long.MAX_VALUE))))
        assertTrue(rig.adapter.snapshot().authoring!!.issues.isEmpty())
        assertEquals(ChannelTurnLengthInput(ChannelTurnLengthKind.ApproximateTime, minutes = "153722867280912", seconds = "55.807"), rig.adapter.snapshot().authoring!!.form.turnLengthInput)
        val old = rig.key(); rig.active = rig.active.copy(route = rig.active.route.copy(epoch = 4)); rig.bind(); runCurrent()
        assertNull(rig.adapter.snapshot().authoring); assertNull(rig.adapter.retainedForm())
        assertFalse(rig.adapter.edit(old, ChannelFormEdit.TurnMinutesInput("1"))); assertFalse(rig.adapter.saveCurrent(old))
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun oneItemSeedRefusesPreparedUnsupportedTurnInputsWithoutDispatch() = runTest {
        val rig = FeatureRig(backgroundScope); var previews = 0
        rig.transport.previewAnswer = { previews++; ChannelResult.Success(featurePreview(rig.active, it)) }
        rig.bind(); runCurrent(); assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))))
        val seed = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertEquals(listOf(ChannelTurnLengthKind.OneItem), seed.choices.turnLengths); assertEquals(1, seed.choices.maxTurnItems)
        assertEquals(ChannelTurnLengthKind.OneItem, seed.form.turnLengthInput!!.kind)
        val key = rig.key()
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.TurnLengthKindEdit(ChannelTurnLengthKind.EpisodeCount)))
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.TurnEpisodeCountInput("1")))
        assertTrue(rig.adapter.snapshot().authoring!!.issues.any { it.code == "channel_turn_unavailable" })
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertFalse(rig.adapter.saveCurrent(rig.key()))
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.TurnLengthKindEdit(ChannelTurnLengthKind.ApproximateTime)))
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.TurnMinutesInput("30")))
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertFalse(rig.adapter.saveCurrent(rig.key())); assertEquals(0, previews)
        assertTrue(rig.adapter.edit(key, ChannelFormEdit.TurnLengthKindEdit(ChannelTurnLengthKind.OneItem)))
        assertEquals("1", rig.adapter.snapshot().authoring!!.form.turnLengthInput!!.episodes)
        assertEquals("30", rig.adapter.snapshot().authoring!!.form.turnLengthInput!!.minutes)
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        assertEquals(1, previews); assertEquals(TurnLength.OneItem, (rig.adapter.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Personal).request.draft.turn_length)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun incompleteAndOversizeUtf8FormsRemainEditableWithoutARequestOrJournal() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.ShuffledRounds, TurnLength.OneItem)))
        val initial = rig.key()
        assertFalse(rig.adapter.previewCurrent(initial)); assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
        val settings = ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Ordinary, null, CaughtUp.Wait)
        assertTrue(rig.adapter.edit(initial, ChannelFormEdit.Title("💙".repeat(51))))
        // Both rapid native edits use the same form identity, without dropping the second edit.
        assertTrue(rig.adapter.edit(initial, ChannelFormEdit.AddSource(PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), settings)))
        assertEquals("💙".repeat(51), rig.adapter.snapshot().authoring!!.form.draft.title())
        assertTrue(rig.adapter.snapshot().authoring!!.issues.any { it.code == "channel_title_too_long" })
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertEquals(0, rig.transport.mutations.size)
        assertTrue(rig.adapter.edit(initial, ChannelFormEdit.Title("💙".repeat(50))))
        assertFalse(rig.adapter.previewCurrent(initial)) // asynchronous preflight requires the actual revision.
        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun editedRetainedFormReentersItsAdmittedChannelFromDirectoryBeforePreviewWithoutReplacingDraftOrPendingSave() = runTest {
        var listed = true
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(
                listOf(ChannelDocument.Personal(personalDefinition().copy(id = if (listed) CH_CHANNEL else CH_VIEWING))))
        } }
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val session = rig.controller.admittedState().session
        assertTrue(rig.adapter.editSelected(rig.fence()))
        val original = rig.key()
        assertTrue(rig.adapter.edit(original, ChannelFormEdit.SourceOrderEdit(SourceOrder.Ordered)))
        assertTrue(rig.adapter.editNavigation(rig.key()) { it.copy(pickerViewport = ChannelAuthoringViewport(2, 17)) })
        val edited = rig.adapter.snapshot().authoring!!.form
        assertTrue(rig.adapter.hideEditor(edited.key)); runCurrent()
        rig.controller.showDirectory(); runCurrent()
        assertNull(rig.controller.admittedState().selected)
        assertFalse(rig.adapter.resumeAuthoring(rig.fence(), original))
        assertNull(rig.controller.admittedState().selected)
        val requests = mutableListOf<PersonalPreviewRequest>()
        rig.transport.previewAnswer = { requests += it; ChannelResult.Success(featurePreview(rig.active, it)) }
        assertTrue(rig.adapter.resumeAuthoring(rig.fence(), edited.key))
        assertEquals(CH_CHANNEL, rig.controller.admittedState().selected!!.id)
        val resumed = rig.adapter.snapshot().authoring!!
        assertEquals(edited.key, resumed.form.key); assertEquals(edited.draft, resumed.form.draft)
        assertEquals(edited.navigation, resumed.form.navigation); assertEquals(edited.turnLengthInput, resumed.form.turnLengthInput)
        assertTrue(resumed.canPreview); assertTrue(rig.adapter.previewCurrent(edited.key)); runCurrent()
        assertEquals((edited.draft as ChannelAuthoringDraft.Personal).request, requests.single())
        assertTrue(rig.adapter.snapshot().authoring!!.canSave)
        assertEquals(session, rig.controller.admittedState().session)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())

        assertTrue(rig.adapter.hideEditor(edited.key)); runCurrent()
        listed = false; rig.controller.showDirectory(); runCurrent()
        assertFalse(rig.adapter.resumeAuthoring(rig.fence(), edited.key))
        assertNull(rig.adapter.snapshot().authoring); assertNull(rig.controller.admittedState().selected)
        assertEquals(edited.draft, rig.adapter.retainedForm()!!.draft)
        listed = true; rig.controller.reload(); runCurrent()
        assertTrue(rig.adapter.resumeAuthoring(rig.fence(), edited.key))
        assertTrue(rig.adapter.previewCurrent(edited.key)); runCurrent()
        rig.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        assertTrue(rig.adapter.saveCurrent(edited.key)); runCurrent()
        val pending = rig.controller.admittedState().pending!!
        val records = rig.store.records.toMap()
        assertTrue(rig.adapter.hideEditor(edited.key)); rig.controller.showDirectory(); runCurrent()
        assertFalse(rig.adapter.resumeAuthoring(rig.fence(), edited.key))
        assertEquals(pending, rig.controller.admittedState().pending)
        assertEquals(records, rig.store.records); assertEquals(1, rig.transport.mutations.size)
        assertNull(rig.adapter.snapshot().authoring); assertNull(rig.controller.admittedState().selected)
    }

    @Test fun hiddenIncompleteDraftResumesExactlyAndCannotCrossReplacementAuthority() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.ShuffledRounds, TurnLength.OneItem)))
        val key = rig.key(); assertTrue(rig.adapter.edit(key, ChannelFormEdit.Title("Unfinished mix")))
        val current = rig.adapter.snapshot().authoring!!.form
        assertTrue(rig.adapter.hideEditor(current.key)); runCurrent()
        assertEquals(current.draft, rig.adapter.retainedForm()!!.draft)
        assertFalse(rig.adapter.resumeAuthoring(rig.fence(), key)) // Old revision cannot reopen a later input.
        assertTrue(rig.adapter.resumeAuthoring(rig.fence(), current.key))
        assertEquals(current.draft, rig.adapter.snapshot().authoring!!.form.draft)
        assertTrue(rig.adapter.hideEditor(current.key)); runCurrent()
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        assertNull(rig.adapter.retainedForm()); assertFalse(rig.adapter.resumeAuthoring(rig.fence(), current.key))
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun overlappingReferencesKeepDistinctSourceIdsAndServerRetainedCursorEvidence() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val original = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))
        val settings = ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Independent, IndependentStart.Beginning, CaughtUp.Wait)
        val added = applyChannelFormEdit(original, ChannelFormEdit.AddSource(original.request.draft.sources.single().source, settings)) { CH_OPERATION }!!
        val reordered = applyChannelFormEdit(added, ChannelFormEdit.SourceOrderIds(listOf(CH_OPERATION, CH_SOURCE))) as ChannelAuthoringDraft.Personal
        assertEquals(listOf(CH_OPERATION, CH_SOURCE), reordered.request.draft.sources.map { it.source_id })
        assertEquals(1, reordered.request.draft.sources.map { it.source }.distinct().size)
        rig.transport.previewAnswer = { ChannelResult.Success(featurePreview(rig.active, it, InitializationDisposition.RetainExisting)) }
        assertTrue(rig.new(reordered)); assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        val model = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertTrue(model.sources.all { it.startingPointState == ChannelStartingPointState.Retained })
        assertTrue(model.sources.all { it.initialization.single().cursor_id == CH_VIEWING })
        assertTrue(model.canSave); assertTrue(rig.transport.mutations.isEmpty())
    }
    @Test fun newCursorChoiceIsRequiredAndUnadvertisedPoliciesNeverBecomeAvailable() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        rig.transport.previewAnswer = { ChannelResult.Success(featurePreview(rig.active, it, InitializationDisposition.RequiresChoice)) }
        assertTrue(rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft(start = null)))))
        rig.adapter.previewCurrent(rig.key()); runCurrent()
        val model = rig.adapter.snapshot().authoring as ChannelAuthoringReadModel.Personal
        assertEquals(ChannelStartingPointState.RequiresChoice, model.sources.single().startingPointState)
        assertEquals(listOf("one_item"), model.choices.turnLengthKinds)
        assertEquals(listOf(CollectionProcessing.AfterTurn), model.choices.processing)
        assertEquals(listOf(CaughtUp.Wait), model.choices.caughtUp)
        assertFalse(model.canSave); assertFalse(rig.adapter.saveCurrent(rig.key()))
        rig.adapter.edit(rig.key(), ChannelFormEdit.TurnLengthEdit(TurnLength.EpisodeCount(3)))
        assertFalse(rig.adapter.previewCurrent(rig.key())); assertTrue(rig.transport.mutations.isEmpty())
    }
    @Test fun coldCrossKindPlayUsesTypedTakeoverAndRetainsOwnedRefusedAndUnknownOutcomeFences() = runTest {
        for (personalTarget in listOf(true, false)) {
            val delegate = FakeChannelTransport(); val binding = channelBinding(); val runtime = FeatureRuntime()
            val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Finite", 1000, 0, finiteTicket().media_id)
            val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash",
                FinitePreviewRequest("Finite", CH_CHANNEL, source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
            val finite = ChannelDocument.Finite(FiniteChannelDefinition(CH_SOURCE, 1, 1, preview, false))
            val personal = ChannelDocument.Personal(personalDefinition())
            val finiteSession = ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_SOURCE, 2,
                ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 0, true, 700, 1000, FiniteSessionStatus.Paused))
            val personalSession = ChannelSessionDocument.Personal(personalSession().copy(status = PersonalSessionStatus.Paused, ticket = null))
            val target = if (personalTarget) CH_CHANNEL else CH_SOURCE
            val outgoing = if (personalTarget) CH_SOURCE else CH_CHANNEL
            val requests = mutableListOf<ChannelMutation>()
            val answer = CompletableDeferred<ChannelResult<ChannelMutationValue>>()
            val transport = object : ChannelTransport by delegate {
                override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(finite, personal))
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(
                    ChannelModeResponse(ChannelMode(3, outgoing, CH_DEVICE, 3), listOf(finiteSession, personalSession)))
                override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(
                    if (channelId == CH_SOURCE) finite else personal)
                override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(
                    if (channelId == CH_SOURCE) finiteSession else personalSession)
                override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                    requests += mutation; return answer.await()
                }
            }
            val effects = RecordingChannelEffects()
            val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { it == binding }, effects)
            val feature = ChannelFeatureAdapter(controller, FeatureSources(), runtime, { _, _, _ -> null }, backgroundScope)
            controller.bind(binding); runCurrent(); controller.open(target); runCurrent()
            val fence = feature.snapshot().fence!!
            runtime.owned = if (personalTarget) ChannelPlaybackContext.Finite(binding, 3, 2, finiteTicket().copy(channel_id = CH_SOURCE))
                else ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
            assertEquals("channel_cross_kind_switch_unavailable", feature.snapshot().board!!.localPlay.reason)
            assertTrue(feature.playLocal(fence) is ApiResult.HttpError); assertTrue(requests.isEmpty())
            runtime.owned = null
            runtime.refused = if (personalTarget) ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket())
                else ChannelPlaybackContext.Finite(binding, 3, 2, finiteTicket().copy(channel_id = CH_SOURCE))
            assertEquals("channel_launch_retry_stale", feature.snapshot().board!!.localPlay.reason)
            assertTrue(feature.playLocal(fence) is ApiResult.HttpError); assertTrue(requests.isEmpty())
            runtime.refused = null
            assertEquals(ChannelLocalPlayAction.TakeOver, feature.snapshot().board!!.localPlay.action)
            assertTrue(feature.playLocal(fence) is ApiResult.Success); runCurrent()
            val original = controller.admittedState().pending!!
            assertEquals(original.mutation, requests.single())
            if (personalTarget) {
                val request = channelRequestJson.decodeFromString<PersonalCommandRequest>(original.mutation.body)
                assertEquals(PersonalCommand.TakeOver(target), request.command)
                assertEquals(3L, request.expected_mode_revision); assertEquals(2L, request.expected_session_revision)
            } else {
                val request = channelRequestJson.decodeFromString<FiniteCommandRequest>(original.mutation.body)
                assertEquals(FiniteCommand.TakeOver(target), request.command)
                assertEquals(3L, request.expected_mode_revision); assertEquals(2L, request.expected_session_revision)
            }
            assertTrue(feature.playLocal(fence) is ApiResult.HttpError); assertEquals(1, requests.size)
            answer.complete(ChannelResult.Failure(ChannelFailure("fixture_unknown", null, ChannelDelivery.Uncertain, original.mutation.operationId)))
            runCurrent()
            assertEquals(original.mutation, controller.admittedState().pending!!.mutation)
            assertTrue(feature.playLocal(fence) is ApiResult.HttpError); assertEquals(1, requests.size)
            assertTrue(runtime.switches.isEmpty()); assertTrue(effects.playback.isEmpty())
        }
    }

    @Test fun finiteAndPersonalRoutesRemainTypedAndReadTicketsCannotEnableRuntimeSteering() {
        val binding = channelBinding(); val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Derek", 1000, 0, CollectionMediaId("series", CH_MEDIA))
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL, source = FiniteSource.Manual(listOf(entry.source_media_id))), listOf(entry), emptyList())
        val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", listOf(entry)), 1, true, 0, 1000, FiniteSessionStatus.Exhausted)
        val state = ChannelFeatureState(binding, ChannelScene(1, ChannelSurface.TurnBoard, CH_CHANNEL), ChannelFeatureStatus.Ready, channelCapabilities(),
            listOf(definition, ChannelDocument.Personal(personalDefinition().copy(id = CH_SOURCE))), definition, ChannelMode(3, null, null, 3), ChannelSessionDocument.Finite(session), recoveryRestored = true)
        val read = channelFeatureReadModel(state, null, emptyList(), ChannelRuntimeReadState(true), { _, _, _ -> null }, 100)
        assertTrue(read.board is ChannelBoardReadModel.Finite); assertEquals(ChannelLocalPlayAction.Start, read.board!!.localPlay.action)
        assertEquals(listOf(ChannelProgramKind.Finite, ChannelProgramKind.Personal), read.directory!!.items.map { it.kind })
        assertFalse(read.board.canNextTurn)
        val remote = channelFeatureReadModel(state, null, emptyList(), ChannelRuntimeReadState(false), { _, _, _ -> null }, 100)
        assertNull(remote.board!!.localPlay.action)
        val conflict = state.copy(mode = ChannelMode(3, CH_SOURCE, CH_DEVICE, 3))
        assertEquals(ChannelLocalPlayAction.TakeOver, channelFeatureReadModel(conflict, null, emptyList(), ChannelRuntimeReadState(true), { _, _, _ -> null }, 100).board!!.localPlay.action)
        val owned = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket().copy(ticket = personalTicket().ticket.copy(channel_id = CH_SOURCE)))
        assertEquals("channel_cross_kind_switch_unavailable", channelFeatureReadModel(conflict, null, emptyList(), ChannelRuntimeReadState(true, owned), { _, _, _ -> null }, 100).board!!.localPlay.reason)
    }
    @Test fun applyUpcomingRetainsProtectedOccurrencesAndSendsOneOrderedCommandWithCurrentCas() = runTest {
        val current = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "Current", 1000, 0, finiteTicket().media_id)
        val locked = current.copy(occurrence_id = CH_SOURCE, title = "Protected", locked = true)
        val removed = current.copy(occurrence_id = CH_VIEWING, title = "Remove")
        val moved = current.copy(occurrence_id = CH_OPERATION, title = "Move")
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL,
            source = FiniteSource.Manual(listOf(current.source_media_id))), listOf(current, locked, removed, moved), emptyList())
        val definition = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1, preview, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", preview.entries), 0,
            false, 0, 1000, FiniteSessionStatus.Playing, finiteTicket())
        val rig = FeatureRig(backgroundScope) { delegate -> object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(definition))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(definition)
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(
                ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Finite(session))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Finite(session))
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
                delegate.mutations += mutation
                return ChannelResult.Failure(ChannelFailure("channel_reconcile_required", 409, ChannelDelivery.Rejected, mutation.operationId))
            }
        } }
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val board = rig.adapter.snapshot().board!!.board
        assertFalse(board.current!!.items.single().required)
        assertEquals(listOf(true, false, false), board.future.map { it.items.single().required })
        assertFalse(rig.adapter.applyUpcoming(rig.fence(), CH_TURN, listOf(CH_OPERATION))) // cannot remove protected
        assertFalse(rig.adapter.applyUpcoming(rig.fence(), CH_TURN, listOf(CH_SOURCE, CH_OCCURRENCE))) // current is immutable
        assertFalse(rig.adapter.applyUpcoming(rig.fence(), CH_TURN, listOf(CH_SOURCE, CH_SOURCE)))
        assertFalse(rig.adapter.applyUpcoming(rig.fence(), CH_SESSION, listOf(CH_SOURCE))) // stale lineup
        assertFalse(rig.adapter.applyUpcoming(rig.fence(), CH_TURN, listOf(CH_SOURCE), session.copy(revision = 1)))
        assertTrue(rig.transport.mutations.isEmpty())
        assertTrue(rig.adapter.applyUpcoming(rig.fence(), CH_TURN, listOf(CH_OPERATION, CH_SOURCE))); runCurrent()
        val request = channelRequestJson.decodeFromString<FiniteCommandRequest>(rig.transport.mutations.single().body)
        assertEquals(FiniteCommand.ApplyUpcoming(CH_CHANNEL, listOf(CH_OPERATION, CH_SOURCE)), request.command)
        assertEquals(3L, request.expected_mode_revision); assertEquals(2L, request.expected_session_revision)
        assertNull(rig.runtime.owned)
    }
    @Test fun onlyCorrelatedDefinitionAcknowledgementCompletesSaveNotAnEqualRead() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        rig.new(ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft())))
        rig.adapter.previewCurrent(rig.key()); runCurrent()
        rig.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        assertTrue(rig.adapter.saveCurrent(rig.key())); runCurrent()
        val mutation = rig.transport.mutations.single(); assertEquals(mutation.operationId, rig.adapter.snapshot().authoring!!.form.saveOperationId)
        rig.controller.reload(); runCurrent()
        assertTrue(rig.events.isEmpty()); assertNotNull(rig.adapter.snapshot().authoring)
        val fake = ChannelMutation.save(CH_OPERATION, true, ChannelNegotiation(true, true), CH_SESSION)
        rig.adapter.onAcknowledged(rig.active, fake, ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition())))
        assertTrue(rig.events.isEmpty()); assertNotNull(rig.adapter.snapshot().authoring)
        rig.transport.answer = { ChannelResult.Success(ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition()))) }
        assertTrue(rig.adapter.retryRecovery(rig.fence())); runCurrent()
        assertEquals(1, rig.events.size); assertEquals(mutation.operationId, rig.events.single().operationId)
        assertNull(rig.adapter.snapshot().authoring); assertEquals(mutation.body, rig.transport.mutations.last().body)
    }
    @Test fun discardedSaveSettlesWithoutEditorEventAndAuthorityResetRetainsOriginalRecovery() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val draft = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))
        assertTrue(rig.new(draft)); assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        val delayed = CompletableDeferred<ChannelResult<ChannelMutationValue>>()
        rig.transport.answer = { delayed.await() }
        val firstKey = rig.key(); assertTrue(rig.adapter.saveCurrent(firstKey)); runCurrent()
        val first = rig.transport.mutations.single()
        assertTrue(rig.adapter.hideEditor(firstKey, discard = true)); runCurrent()
        assertNull(rig.adapter.snapshot().authoring)
        assertEquals(first.operationId, rig.controller.admittedState().pending!!.mutation.operationId)
        assertEquals(first.operationId, rig.store.records.values.single().mutation.operationId)
        assertFalse(rig.new(draft)); assertTrue(rig.events.isEmpty())
        delayed.complete(ChannelResult.Success(ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition())))); runCurrent()
        assertNull(rig.controller.admittedState().pending); assertTrue(rig.store.records.isEmpty()); assertTrue(rig.events.isEmpty())
        assertTrue(rig.new(draft)) // Settled capture cannot block a new form after discard.

        assertTrue(rig.adapter.previewCurrent(rig.key())); runCurrent()
        rig.transport.answer = { ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.Uncertain, it.operationId)) }
        val secondKey = rig.key(); assertTrue(rig.adapter.saveCurrent(secondKey)); runCurrent()
        val oldBinding = rig.active; val second = rig.transport.mutations.last()
        assertTrue(rig.adapter.hideEditor(secondKey, discard = true)); runCurrent()
        assertEquals(second.operationId, rig.controller.admittedState().pending!!.mutation.operationId)
        rig.active = channelBinding(login = "replacement"); rig.bind(); runCurrent()
        assertTrue(rig.new(draft)) // Authority replacement clears even a capture with no remaining form.
        val newKey = rig.key()
        rig.adapter.onAcknowledged(oldBinding, second, ChannelMutationValue.Definition(ChannelDocument.Personal(personalDefinition())))
        assertEquals(newKey, rig.key()); assertTrue(rig.events.isEmpty())
        assertEquals(second.operationId, rig.store.records.values.single().mutation.operationId)
        assertTrue(rig.store.records.values.single().hadUncertainDelivery)
        assertEquals(listOf(first, second), rig.transport.mutations)
    }
    @Test fun existingEmptyPersonalReadAndUpdateKeepCommittedTurnWhileNewEmptyCreationIsRefused() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); val store = MemoryChannelStore()
        var document = ChannelDocument.Personal(personalDefinition().copy(sources = emptyList()))
        val session = personalSession(binding).copy(future = channelForecast(binding).copy(turns = emptyList(), has_more = false))
        val previewRequests = mutableListOf<PersonalPreviewRequest>()
        val transport = object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(document))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(document)
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Personal(session))
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(ChannelSessionDocument.Personal(session))))
            override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int) = ChannelResult.Success(channelForecast(binding, document.revision).copy(turns = emptyList(), has_more = false))
            override suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation): ChannelResult<PersonalChannelPreview> {
                previewRequests += request
                return ChannelResult.Success(PersonalChannelPreview(2, CH_OPERATION, Long.MAX_VALUE, "hash", request.channel_id,
                    request.expected_definition_revision, request.draft, emptyList(), emptyList(),
                    channelForecast(binding, request.expected_definition_revision!! + 1).copy(turns = emptyList(), has_more = false), emptyList()))
            }
        }
        lateinit var feature: ChannelFeatureAdapter
        val playback = mutableListOf<ChannelPlaybackContext>()
        val controller = ChannelController(transport, store, backgroundScope, { it == binding }, object : ChannelEffects {
            override fun onPlayback(context: ChannelPlaybackContext) { playback += context }
            override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) { feature.onAcknowledged(binding, mutation, value) }
        })
        feature = ChannelFeatureAdapter(controller, FeatureSources(), FeatureRuntime(), { _, _, _ -> null }, backgroundScope)
        controller.bind(binding); runCurrent()
        assertEquals(ChannelFeatureStatus.Ready, controller.admittedState().status)
        assertTrue((controller.admittedState().definitions.single() as ChannelDocument.Personal).definition.sources.isEmpty())
        val create = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft().copy(sources = emptyList())))
        assertFalse(validDraft(create, channelCapabilities()))
        assertFalse(validDraft(create.copy(request = create.request.copy(channel_id = CH_CHANNEL)), channelCapabilities()))
        assertFalse(validDraft(create.copy(request = create.request.copy(expected_definition_revision = 1)), channelCapabilities()))
        assertTrue(feature.beginNew(feature.snapshot().fence!!, create))
        val createForm = feature.snapshot().authoring!!
        assertTrue(createForm.issues.any { it.code == "channel_source_required" })
        assertFalse(feature.previewCurrent(createForm.form.key)); assertFalse(feature.saveCurrent(createForm.form.key))
        assertTrue(previewRequests.isEmpty()); assertTrue(delegate.mutations.isEmpty()); assertTrue(store.records.isEmpty())
        assertTrue(feature.hideEditor(createForm.form.key, discard = true)); runCurrent()
        controller.open(CH_CHANNEL); runCurrent()
        val board = feature.snapshot().board as ChannelBoardReadModel.Personal
        val current = board.board.current!!
        assertEquals(session.current_turn!!.turn_id, current.key)
        assertEquals(session.position_ms, current.items.first().positionMs)
        assertTrue(feature.editSelected(feature.snapshot().fence!!))
        val edit = feature.snapshot().authoring!!
        assertTrue(edit.issues.isEmpty()); assertTrue(edit.canPreview)
        assertTrue(feature.previewCurrent(edit.form.key)); runCurrent(); assertTrue(feature.snapshot().authoring!!.canSave)
        delegate.answer = { mutation ->
            assertEquals(ChannelMutationKind.UpdatePersonal, mutation.kind)
            val request = channelRequestJson.decodeFromString<ChannelUpdateRequest>(mutation.body)
            assertEquals(1L, request.expected_revision); assertEquals(CH_OPERATION, request.preview_id)
            document = ChannelDocument.Personal(document.definition.copy(revision = 2))
            ChannelResult.Success(ChannelMutationValue.Definition(document))
        }
        assertTrue(feature.saveCurrent(edit.form.key)); runCurrent()
        assertEquals(1, previewRequests.size); assertEquals(CH_CHANNEL, previewRequests.single().channel_id)
        assertEquals(1L, previewRequests.single().expected_definition_revision); assertTrue(previewRequests.single().draft.sources.isEmpty())
        assertEquals(1, delegate.mutations.size); assertNull(controller.admittedState().pending)
        assertEquals(2L, controller.admittedState().selected!!.revision)
        assertEquals(session, (controller.admittedState().session as ChannelSessionDocument.Personal).session)
        assertTrue(playback.isEmpty()); assertTrue(store.records.isEmpty()); assertNull(feature.snapshot().authoring)
    }
    @Test fun cancelingAnOwnedSourceReadRejectsItsLateReplyWithoutCancelingTheReplacementOrCompletedSelection() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        val release = CompletableDeferred<Unit>()
        rig.sources.answer = { binding, query ->
            if (query.text == "old") withContext(NonCancellable) { release.await() }
            ChannelResult.Success(ChannelSourcePage(binding, query, listOf(ChannelSourceOption(query.text,
                PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)), query.text)), 1, null, ChannelSourceCoverage.CachedOnly))
        }
        val query = ChannelSourceQuery(ChannelSourceCatalogKind.Series, rig.active.route.permittedLibraries.first(), text = "old")
        assertTrue(rig.adapter.loadSources(rig.fence(), query)); runCurrent()
        val old = rig.adapter.sourcePicker.value.key!!
        assertTrue(rig.adapter.sourcePicker.value.loading)
        assertTrue(rig.adapter.cancelSourceRead(old)); assertNull(rig.adapter.sourcePicker.value.key)
        assertTrue(rig.adapter.loadSources(rig.fence(), query.copy(text = "new"))); runCurrent()
        val replacement = rig.adapter.sourcePicker.value.key!!
        assertFalse(rig.adapter.cancelSourceRead(old))
        assertFalse(rig.adapter.cancelSourceRead(replacement)) // Completed options must still enroll normally.
        release.complete(Unit); runCurrent()
        assertEquals(replacement, rig.adapter.sourcePicker.value.key)
        assertEquals("new", rig.adapter.sourcePicker.value.page!!.items.single().title)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }

    @Test fun stalePickerRepliesAndCallbacksCannotEnrollIntoAChangedScope() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)); val form = rig.key()
        val blocked = CompletableDeferred<ChannelResult<ChannelSourcePage>>()
        rig.sources.answer = { binding, query -> if (query.text == "old") withContext(NonCancellable) { blocked.await() }
            else ChannelResult.Success(ChannelSourcePage(binding, query, listOf(ChannelSourceOption("new", PersonalSource.Collection(CH_SOURCE), "New")), 1, null, ChannelSourceCoverage.CompleteDirectory)) }
        val old = ChannelSourceQuery(ChannelSourceCatalogKind.Collections, text = "old")
        rig.adapter.loadSources(rig.fence(), old); runCurrent(); val oldKey = rig.adapter.sourcePicker.value.key!!
        rig.adapter.loadSources(rig.fence(), old.copy(text = "new")); runCurrent(); val current = rig.adapter.sourcePicker.value.key!!
        blocked.complete(ChannelResult.Success(ChannelSourcePage(rig.active, old, listOf(ChannelSourceOption("old", PersonalSource.Collection(CH_CHANNEL), "Old")), 1, null, ChannelSourceCoverage.CompleteDirectory))); runCurrent()
        assertEquals("new", rig.adapter.sourcePicker.value.page!!.items.single().key)
        val settings = ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Ordinary, null, CaughtUp.Wait)
        assertFalse(rig.adapter.addPickedSource(form, oldKey, "old", settings)); assertTrue(rig.adapter.addPickedSource(form, current, "new", settings))
        val fence = rig.fence(); rig.active = channelBinding(login = "new-login"); rig.bind(); runCurrent()
        assertNull(rig.adapter.snapshot().authoring); assertNull(rig.adapter.sourcePicker.value.page)
        assertFalse(rig.adapter.loadSources(fence, old)); assertFalse(rig.adapter.edit(form, ChannelFormEdit.Title("Late")))
    }
    @Test fun changingLibrariesKeepsPicksButOnlyManualReviewNeedsTheirLibraries() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.active = rig.active.copy(route = rig.active.route.copy(permittedLibraries = setOf(CH_CHANNEL, CH_SOURCE)))
        rig.transport.binding = rig.active
        rig.bind(); runCurrent()
        val draft = ChannelAuthoringDraft.Finite(FinitePreviewRequest("North coast", CH_CHANNEL, listOf(CH_SOURCE),
            source = FiniteSource.Manual(emptyList())))
        assertTrue(rig.new(draft))
        val coast = ChannelManualMediaOption("a", CollectionMediaId("movie", CH_MEDIA), CH_CHANNEL, "The Coast")
        val road = ChannelManualMediaOption("b", CollectionMediaId("movie", CH_VIEWING), CH_SOURCE, "The Road")
        rig.sources.manualAnswer = { binding, query ->
            val movie = if (query.libraryId == CH_CHANNEL) coast else road
            ChannelResult.Success(ChannelManualMediaPage(binding, query, listOf(movie), 1, null))
        }
        for (movie in listOf(coast, road)) {
            val query = ChannelManualMediaQuery(ChannelManualMediaKind.Movies, movie.libraryId)
            assertTrue(rig.adapter.loadManualMedia(rig.fence(), query)); runCurrent()
            assertTrue(rig.adapter.addPickedManualMedia(rig.key(), rig.adapter.manualMediaPicker.value.key!!, movie.key))
        }
        fun current() = rig.adapter.snapshot().authoring!!
        fun change(edit: ChannelFormEdit) = assertTrue(rig.adapter.edit(rig.key(), edit))
        val reordered = listOf(road.mediaId, coast.mediaId)
        change(ChannelFormEdit.ManualMedia(reordered))
        change(ChannelFormEdit.Libraries(CH_SOURCE))
        assertEquals(mapOf(coast.mediaId to CH_CHANNEL), current().form.outOfScopePicks())
        assertEquals("The Coast", current().form.lineup!!.origins[coast.mediaId]?.label)
        assertEquals("channel_pick_library_required", current().issues.single().code)
        assertFalse(current().canPreview)
        assertFalse(rig.adapter.previewCurrent(rig.key()))
        change(ChannelFormEdit.LineupMethod(true))
        assertTrue(current().canPreview)
        change(ChannelFormEdit.LineupMethod(false))
        assertFalse(current().canPreview)
        change(ChannelFormEdit.Libraries(CH_SOURCE, listOf(CH_CHANNEL)))
        assertEquals(reordered, current().form.lineup!!.titles)
        assertTrue(current().canPreview)
        change(ChannelFormEdit.Libraries(CH_SOURCE))
        change(ChannelFormEdit.ManualMedia(listOf(road.mediaId)))
        assertEquals(setOf(road.mediaId), current().form.lineup!!.origins.keys)
        assertTrue(current().canPreview)
        assertTrue(rig.transport.mutations.isEmpty())
    }

    @Test fun finiteManualMediaEnrollOnceAndLateRepliesCannotBecomePersonalOrCrossScopeSources() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent()
        val draft = emptyFiniteManualDraft(CH_CHANNEL, FiniteChannelPolicy())
        assertTrue(rig.new(draft)); val form = rig.key()
        val query = ChannelManualMediaQuery(ChannelManualMediaKind.Movies, CH_CHANNEL)
        val item = ChannelManualMediaOption("movie", CollectionMediaId("movie", CH_MEDIA), CH_CHANNEL, "Movie")
        val blocked = CompletableDeferred<ChannelResult<ChannelManualMediaPage>>()
        rig.sources.manualAnswer = { binding, q -> if (q.text == "old") withContext(NonCancellable) { blocked.await() }
            else ChannelResult.Success(ChannelManualMediaPage(binding, q, listOf(item), 1, null)) }
        assertTrue(rig.adapter.loadManualMedia(rig.fence(), query.copy(text = "old"))); runCurrent()
        val oldKey = rig.adapter.manualMediaPicker.value.key!!
        assertTrue(rig.adapter.loadManualMedia(rig.fence(), query)); runCurrent()
        val currentKey = rig.adapter.manualMediaPicker.value.key!!
        blocked.complete(ChannelResult.Success(ChannelManualMediaPage(rig.active, query.copy(text = "old"), listOf(item.copy(title = "Old")), 1, null))); runCurrent()
        assertEquals("Movie", rig.adapter.manualMediaPicker.value.page!!.items.single().title)
        assertFalse(rig.adapter.addPickedManualMedia(form, oldKey, item.key))
        assertTrue(rig.adapter.addPickedManualMedia(form, currentKey, item.key))
        assertFalse(rig.adapter.addPickedManualMedia(form, currentKey, item.key))
        val selected = (rig.adapter.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Finite).request.source as FiniteSource.Manual
        assertEquals(listOf(item.mediaId), selected.media_ids)
        assertFalse(rig.adapter.loadManualMedia(rig.fence(), query.copy(libraryId = CH_SOURCE)))

        assertTrue(rig.new(emptyPersonalDraft(SourceOrder.Ordered, TurnLength.OneItem)))
        assertFalse(rig.adapter.loadManualMedia(rig.fence(), query))
        assertFalse(rig.adapter.addPickedManualMedia(rig.key(), currentKey, item.key))
        assertTrue((rig.adapter.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Personal).request.draft.sources.isEmpty())
        assertTrue(rig.new(draft))
        val late = CompletableDeferred<ChannelResult<ChannelManualMediaPage>>()
        rig.sources.manualAnswer = { _, _ -> withContext(NonCancellable) { late.await() } }
        assertTrue(rig.adapter.loadManualMedia(rig.fence(), query)); runCurrent()
        val lateKey = rig.adapter.manualMediaPicker.value.key!!; val oldBinding = rig.active
        rig.active = channelBinding(login = "replaced"); rig.bind(); runCurrent()
        late.complete(ChannelResult.Success(ChannelManualMediaPage(oldBinding, query, listOf(item), 1, null))); runCurrent()
        assertNull(rig.adapter.manualMediaPicker.value.key); assertNull(rig.adapter.manualMediaPicker.value.page)
        assertTrue(rig.new(draft)); assertFalse(rig.adapter.addPickedManualMedia(rig.key(), lateKey, item.key))
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun theNextDeliveryAfterPreviousStaysAheadOfForecastAndUsesItemNavigation() = runTest {
        val initial = personalSession()
        val replay = initial.current_turn!!.items.single()
        val next = replay.copy(occurrence_id = CH_OPERATION, viewing_id = CH_OPERATION, title = "Back to the coast")
        val doc = ChannelSessionDocument.Personal(initial.copy(next_item = next))
        val rig = FeatureRig(backgroundScope) { source ->
            source.capability = source.capability.copy(item_navigation_version = 1)
            object : ChannelTransport by source {
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) =
                    ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(doc)))
                override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                    ChannelResult.Success(doc)
            }
        }
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val programme = rig.adapter.snapshot().board as ChannelBoardReadModel.Personal
        assertEquals(listOf(replay.title, next.title), programme.board.current!!.items.map { it.title })
        assertTrue(programme.board.future.isNotEmpty())
        assertTrue(programme.canNextTurn)
        assertEquals("Next title", programme.advanceLabel)
        assertTrue(rig.adapter.nextTurn(rig.fence()) is ApiResult.Success)
        runCurrent()
        val request = channelJson.decodeFromString<PersonalCommandRequest>(rig.transport.mutations.single().body)
        assertEquals(PersonalCommand.NextItem(initial.ticket!!), request.command)
        assertFalse(initial.advanceOne(rig.transport.capability))
        assertTrue(initial.copy(item_replay = true).advanceOne(rig.transport.capability))
        assertFalse(doc.session.advanceOne(rig.transport.capability.copy(item_navigation_version = null)))
        assertFalse(initial.copy(current_turn = initial.current_turn!!.copy(items = listOf(replay, next)))
            .advanceOne(rig.transport.capability))
    }

    @Test fun delayedGuideActionsCannotUseANewerTicketOrTakeOverAfterASourceChange() = runTest {
        val rig = FeatureRig(backgroundScope)
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val shown = rig.adapter.snapshot()
        val board = shown.board as ChannelBoardReadModel.Personal
        assertTrue(board.canNextTurn)
        assertNotNull(board.localPlay.action)
        val expired = shown.copy(board = board.copy(session = board.session!!.copy(
            ticket = personalTicket().copy(ticket = personalTicket().ticket.copy(directive_id = CH_SOURCE)))))
        assertTrue(rig.adapter.nextTurn(rig.fence(), expired) is ApiResult.HttpError)
        val moved = shown.copy(playbackMode = shown.playbackMode!!.copy(device_id = CH_SOURCE))
        assertTrue(rig.adapter.playLocal(rig.fence(), moved) is ApiResult.HttpError)
        rig.runtime.owned = ChannelPlaybackContext.Personal(rig.active, 3, 2, personalTicket())
        assertTrue(rig.adapter.nextTurn(rig.fence(), shown) is ApiResult.HttpError)
        assertTrue(rig.transport.mutations.isEmpty())
        assertTrue(rig.runtime.received.isEmpty())
    }

    @Test fun nextTurnUsesTheCapturedActualRuntimeContextWithoutCreatingAnotherCommand() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val expected = ChannelPlaybackContext.Personal(rig.active, 3, 2, personalTicket())
        assertTrue(rig.adapter.snapshot().board!!.canNextTurn)
        rig.runtime.owned = expected; assertTrue(rig.adapter.snapshot().board!!.canNextTurn)
        rig.runtime.changeBeforeNext = { rig.runtime.owned = null }
        assertTrue(rig.adapter.nextTurn(rig.fence()) is ApiResult.HttpError)
        assertEquals(listOf(expected), rig.runtime.received); assertTrue(rig.transport.mutations.isEmpty())
    }
    @Test fun refusedLaunchRetriesOnlyRuntimeAndNeverIssuesAChannelCommand() = runTest {
        val rig = FeatureRig(backgroundScope); rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val expected = ChannelPlaybackContext.Personal(rig.active, 3, 2, personalTicket())
        assertNotEquals(ChannelLocalPlayAction.RetryRefusedLaunch, rig.adapter.snapshot().board!!.localPlay.action)
        rig.runtime.refused = expected
        assertEquals(ChannelLocalPlayAction.RetryRefusedLaunch, rig.adapter.snapshot().board!!.localPlay.action)
        rig.runtime.changeBeforeRetry = { rig.runtime.refused = null }
        assertTrue(rig.adapter.playLocal(rig.fence()) is ApiResult.HttpError)
        assertEquals(listOf(expected), rig.runtime.launchRetries)
        rig.runtime.changeBeforeRetry = null
        rig.runtime.refused = expected.copy(binding = channelBinding(login = "replaced"))
        assertEquals("channel_launch_retry_stale", rig.adapter.snapshot().board!!.localPlay.reason)
        assertTrue(rig.adapter.playLocal(rig.fence()) is ApiResult.HttpError)
        assertEquals(1, rig.runtime.launchRetries.size)
        rig.runtime.refused = expected
        assertTrue(rig.adapter.playLocal(rig.fence()) is ApiResult.Success)
        assertEquals(listOf(expected, expected), rig.runtime.launchRetries); assertEquals(expected, rig.runtime.owned)
        assertTrue(rig.transport.mutations.isEmpty()); assertTrue(rig.store.records.isEmpty())
    }
    @Test fun lateSessionReadFinishesLoadingWithoutEnablingPlaybackOrBorrowingAnotherVisit() = runTest {
        val delegate = FakeChannelTransport()
        var revision = 1L
        val transport = object : ChannelTransport by delegate {
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) =
                ChannelResult.Success(ChannelSessionDocument.Personal(personalSession(binding, revision = revision)))
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        val feature = ChannelFeatureAdapter(controller, FeatureSources(), FeatureRuntime(), { _, _, _ -> null }, backgroundScope)
        controller.bind(channelBinding()); runCurrent()
        controller.open(CH_CHANNEL)
        val initial = feature.snapshot()
        assertEquals(ChannelFeatureStatus.Loading, controller.admittedState().status)
        assertNull(initial.board!!.localPlay.action)
        assertFalse(initial.board!!.canNextTurn)
        runCurrent()
        assertEquals(ChannelFeatureStatus.Failed, controller.admittedState().status)
        assertEquals("channel_session_revision_changed", feature.snapshot().failure?.code)
        assertEquals(2L, controller.retainedSession(CH_CHANNEL)!!.revision)
        assertTrue(feature.playLocal(initial.fence!!) is ApiResult.HttpError)
        assertFalse(feature.snapshot().board!!.canNextTurn)
        controller.playbackDispatchFailed(initial.fence!!)
        assertEquals("channel_session_revision_changed", feature.snapshot().failure?.code)
        revision = 2
        assertTrue(feature.reload(initial.fence!!)); runCurrent()
        assertNotNull(feature.snapshot().board!!.localPlay.action)
        controller.playbackDispatchFailed(initial.fence!!)
        assertEquals("channel_dispatch_failed", feature.snapshot().failure?.code)
        controller.open(CH_CHANNEL); runCurrent()
        controller.playbackDispatchFailed(initial.fence!!)
        assertNull(feature.snapshot().failure)
        assertTrue(delegate.mutations.isEmpty())
    }

    @Test fun updatedOrderRequiresAnExplicitCurrentReviewAndResumeKeepsTheOldRun() = runTest {
        val media = CollectionMediaId("movie", CH_MEDIA)
        val first = FiniteEntry(CH_OCCURRENCE, media, "Before", 100_000, 0, media)
        val next = first.copy(occurrence_id = CH_VIEWING, title = "After", locked = true)
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "after",
            FinitePreviewRequest("Movies", CH_CHANNEL, source = FiniteSource.Manual(listOf(media))), listOf(next), emptyList())
        val saved = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 4, preview, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 19, ChannelLineup(CH_TURN, 1, "before", listOf(first)),
            0, true, 13_000, status = FiniteSessionStatus.Paused)
        val loaded = ChannelSessionDocument.Finite(session)
        val mode = ChannelMode(8, null, null, 3)
        for (startNew in listOf(false, true)) {
            val delegate = FakeChannelTransport().apply { answer = { awaitCancellation() } }
            val transport = object : ChannelTransport by delegate {
                override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(saved))
                override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(saved)
                override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(mode, listOf(loaded)))
                override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(loaded)
            }
            val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
            val runtime = FeatureRuntime()
            val feature = ChannelFeatureAdapter(controller, FeatureSources(), runtime, { _, _, _ -> null }, backgroundScope)
            controller.bind(channelBinding()); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
            val board = feature.snapshot().board as ChannelBoardReadModel.Finite
            val choice = requireNotNull(board.updated)
            assertTrue(choice.canResume)
            assertTrue(choice.definition.preview.entries.single().locked)
            assertEquals("Before", board.board.current!!.items.single().title)
            assertEquals(ChannelLocalPlayAction.Resume, board.localPlay.action)
            assertNull(controller.admittedState().copy(mode = mode.copy(active_channel_id = CH_CHANNEL)).updatedLineup())
            assertNull(controller.admittedState().copy(sending = true).updatedLineup())
            assertTrue(feature.playUpdated(choice.copy(session = session.copy(revision = 18))) is ApiResult.HttpError)
            assertTrue(feature.playUpdated(choice.copy(definition = saved.definition.copy(revision = 3))) is ApiResult.HttpError)
            runtime.local = false
            assertNull((feature.snapshot().board as ChannelBoardReadModel.Finite).updated)
            assertTrue(feature.playUpdated(choice) is ApiResult.HttpError)
            runtime.local = true
            controller.showDirectory(); controller.open(CH_CHANNEL); runCurrent()
            assertTrue(feature.playUpdated(choice) is ApiResult.HttpError)
            assertTrue(delegate.mutations.isEmpty())
            val review = (feature.snapshot().board as ChannelBoardReadModel.Finite).updated!!
            val result = if (startNew) feature.playUpdated(review) else feature.playLocal(review.fence)
            assertTrue(result is ApiResult.Success)
            assertTrue(feature.playUpdated(review) is ApiResult.HttpError)
            runCurrent()
            val sent = channelJson.decodeFromString<FiniteCommandRequest>(delegate.mutations.single().body)
            assertEquals(if (startNew) FiniteCommand.Start(CH_CHANNEL) else FiniteCommand.Resume(CH_CHANNEL), sent.command)
            assertEquals(8L, sent.expected_mode_revision)
            assertEquals(19L, sent.expected_session_revision)
            assertEquals(4L, sent.expected_definition_revision)
        }
    }

    @Test fun replacingSavedProgrammingRequiresCurrentConfirmationAndASeparatePreviewBeforeSave() = runTest {
        val source = FiniteSource.Proposal(CH_OPERATION)
        val request = FinitePreviewRequest("Original", CH_CHANNEL, source = source)
        val entry = FiniteEntry(CH_OCCURRENCE, finiteTicket().media_id, "First", 1000, 0, CollectionMediaId("series", CH_MEDIA), true)
        val saved = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "old", request, listOf(entry), emptyList())
        val doc = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 4, saved, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 4, "old", listOf(entry)),
            0, false, 0, status = FiniteSessionStatus.Paused)
        val rig = FeatureRig(backgroundScope) { transport -> object : ChannelTransport by transport {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(doc))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(doc)
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(
                ChannelModeResponse(ChannelMode(3, null, null, 3), listOf(ChannelSessionDocument.Finite(session))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Finite(session))
            override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview> =
                ChannelResult.Success(saved.copy(request = request, preview_id = CH_VIEWING, content_hash = "new",
                    entries = listOf(if (request.source is FiniteSource.Proposal) entry else entry.copy(locked = false, source_media_id = entry.media_id))))
        } }
        rig.transport.capability = channelCapabilities().copy(proposal_authoring = true)
        rig.bind(); runCurrent(); rig.controller.open(CH_CHANNEL); runCurrent()
        val adapter = rig.adapter
        assertTrue(adapter.editSelected(rig.fence()))
        val original = rig.key()
        assertTrue(adapter.edit(original, ChannelFormEdit.Title("Renamed")))
        assertFalse(adapter.edit(original, ChannelFormEdit.ReplaceSource))
        assertTrue(adapter.previewCurrent(rig.key())); runCurrent()
        assertTrue(adapter.snapshot().authoring!!.canSave)
        val before = rig.key()
        assertTrue(adapter.edit(before, ChannelFormEdit.ReplaceSource))
        assertFalse(adapter.saveCurrent(before))
        assertFalse(adapter.edit(before, ChannelFormEdit.Title("Late")))
        assertFalse(adapter.previewCurrent(rig.key()))
        assertTrue(adapter.edit(rig.key(), ChannelFormEdit.ManualMedia(listOf(entry.media_id))))
        assertTrue(adapter.previewCurrent(rig.key())); runCurrent()
        val replaced = adapter.snapshot().authoring as ChannelAuthoringReadModel.Finite
        assertTrue(replaced.canSave)
        val preview = requireNotNull(replaced.preview)
        assertTrue(preview.request.source is FiniteSource.Manual)
        assertFalse(preview.matchesSavedSource(doc.definition.copy(revision = 5), replaced.form.draft))
        assertFalse(preview.copy(entries = listOf(entry)).matchesSavedSource(doc.definition, replaced.form.draft))
        assertTrue(adapter.edit(replaced.form.key, ChannelFormEdit.RestoreSource))
        assertFalse(adapter.saveCurrent(replaced.form.key))
        assertFalse(adapter.snapshot().authoring!!.canSave)
        assertTrue(adapter.previewCurrent(rig.key())); runCurrent()
        val restored = adapter.snapshot().authoring as ChannelAuthoringReadModel.Finite
        assertEquals(request.copy(title = "Renamed"), restored.preview?.request)
        assertTrue(restored.preview!!.entries.single().locked)
        assertTrue(restored.canSave)
        assertTrue(rig.transport.mutations.isEmpty())
    }
    @Test fun reopeningAnEditedFiniteDefinitionDoesNotRebaseTheLocalDraftOntoANewerRevision() = runTest {
        val binding = channelBinding(); val delegate = FakeChannelTransport(); var revision = 1L
        val preview = FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("Finite", CH_CHANNEL,
            source = FiniteSource.Manual(listOf(CollectionMediaId("series", CH_MEDIA)))), emptyList(), emptyList())
        fun definition() = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, revision, preview, false))
        val session = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 2, ChannelLineup(CH_TURN, 1, "hash", emptyList()), 0, false, 0, status = FiniteSessionStatus.Paused)
        val transport = object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(definition()))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(definition())
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, null, null, 3), listOf(ChannelSessionDocument.Finite(session))))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Finite(session))
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        val feature = ChannelFeatureAdapter(controller, FeatureSources(), FeatureRuntime(), { _, _, _ -> null }, backgroundScope)
        controller.bind(binding); runCurrent(); controller.open(CH_CHANNEL); runCurrent()
        assertTrue(feature.editSelected(feature.snapshot().fence!!)); val key = feature.snapshot().authoring!!.form.key
        feature.edit(key, ChannelFormEdit.Title("My retained draft")); feature.hideEditor(key); runCurrent()
        revision = 2; controller.reload(); runCurrent(); assertTrue(feature.editSelected(feature.snapshot().fence!!))
        val read = feature.snapshot().authoring!!
        assertEquals("My retained draft", read.form.draft.title()); assertEquals(1L, read.form.expectedDefinitionRevision)
        assertTrue(read.issues.any { it.code == "channel_definition_changed" }); assertFalse(feature.previewCurrent(read.form.key))
        assertTrue(delegate.mutations.isEmpty())
    }
    @Test fun anOwnedOutgoingPlayerRequiresTheCapturedTypedSwitchPort() = runTest {
        val delegate = FakeChannelTransport(); val binding = channelBinding(); val runtime = FeatureRuntime()
        val target = personalDefinition().copy(id = CH_SOURCE)
        val transport = object : ChannelTransport by delegate {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition()), ChannelDocument.Personal(target)))
            override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3),
                listOf(ChannelSessionDocument.Personal(personalSession()), ChannelSessionDocument.Personal(personalSession().copy(channel_id = CH_SOURCE, current_turn = null, ticket = null)))))
            override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelDocument.Personal(target))
            override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation) = ChannelResult.Success(ChannelSessionDocument.Personal(personalSession().copy(channel_id = CH_SOURCE, current_turn = null, ticket = null)))
        }
        val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope, { true }, RecordingChannelEffects())
        val feature = ChannelFeatureAdapter(controller, FeatureSources(), runtime, { _, _, _ -> null }, backgroundScope)
        controller.bind(binding); runCurrent(); controller.open(CH_SOURCE); runCurrent()
        val outgoing = ChannelPlaybackContext.Personal(binding, 3, 2, personalTicket()); runtime.owned = outgoing
        assertEquals("channel_switch_capture_unavailable", feature.snapshot().board!!.localPlay.reason)
        assertTrue(feature.playLocal(feature.snapshot().fence!!) is ApiResult.HttpError); assertTrue(delegate.mutations.isEmpty())
        runtime.canSwitch = true
        assertTrue(feature.playLocal(feature.snapshot().fence!!) is ApiResult.Success)
        assertEquals(listOf(outgoing to ChannelSwitchTarget.Personal(CH_SOURCE)), runtime.switches)
        assertTrue(delegate.mutations.isEmpty()) // only the runtime port may capture and submit the actual Switch.
    }
    @Test fun collectionReaderReusesTheRealDirectoryAndFencesLateAuthorityWithoutMutations() = runTest {
        val binding = channelBinding(); var current = true; var calls = 0; var captured: CollectionAuthority? = null
        var gate: CompletableDeferred<Unit>? = null
        val artwork = collectionSourceArtwork()
        val transport = object : CollectionTransport {
            override suspend fun directory(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> {
                calls++; captured = authority; gate?.await()
                return ApiResult.Success(listOf(CollectionSummary(CollectionIdentity(CH_SOURCE), "A", "manual", CollectionOwner("user", CH_CHANNEL), CollectionVersion(1), artwork),
                    CollectionSummary(CollectionIdentity(CH_CHANNEL), "B", "dynamic", CollectionOwner("user", CH_CHANNEL), CollectionVersion(2))))
            }
            override suspend fun destinations(authority: CollectionAuthority) = directory(authority)
            override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> = error("unexpected membership read")
            override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = error("unexpected mutation")
            override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("unexpected mutation")
        }
        val reader = ReadOnlyChannelSources(transport, { LibraryRepositoryState() }, { current }, StandardTestDispatcher(testScheduler))
        val query = ChannelSourceQuery(ChannelSourceCatalogKind.Collections, limit = 1)
        val first = reader.read(binding, query) as ChannelResult.Success
        assertEquals(ChannelSourceCoverage.CompleteDirectory, first.value.coverage); assertEquals(2, first.value.matchingCount); assertEquals(1, first.value.nextOffset)
        assertSame(artwork, first.value.items.single().collectionArtwork)
        assertNull(first.value.items.single().posterId)
        assertEquals(7L, first.value.items.single().collectionArtwork!!.presentationOrLegacy().revision)
        assertEquals(com.ferrex.android.core.image.BrowseImageCategory.Backdrop,
            first.value.items.single().collectionArtwork!!.presentationOrLegacy().imageSource(ArtworkSlot.Poster)!!.key!!.category)
        assertEquals(binding.route.grantKey, captured!!.contentAccessKey); assertEquals(binding.route.epoch, captured!!.contentAccessEpoch)
        val next = reader.read(binding, query.copy(text = "B")) as ChannelResult.Success
        assertEquals("B", next.value.items.single().title); assertEquals(1, calls)
        gate = CompletableDeferred(); val pending = async { reader.read(binding, query, refresh = true) }; runCurrent()
        current = false; gate!!.complete(Unit)
        assertTrue(pending.await() is ChannelResult.Failure)
        assertTrue(reader.read(binding, query) is ChannelResult.Failure); assertEquals(2, calls)
    }
}
