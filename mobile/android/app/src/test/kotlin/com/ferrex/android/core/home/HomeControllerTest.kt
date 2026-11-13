package com.ferrex.android.core.home

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.diagnostics.DiagnosticLog
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.Test
import org.junit.Assert.*
import java.nio.file.*
import java.io.IOException
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.atomic.AtomicInteger

private class HomeHarness(val ops: HomeFileOps = HomeFileOps()) {
    val server = MockWebServer()
    val origin get() = server.url("/").newBuilder().host("127.0.0.1").build().toString()
    val parent = Files.createTempDirectory("home-controller-")
    val root = parent.resolve("v1")
    val current = AtomicReference<HomeBinding?>(null)
    val invalidations = AtomicInteger()
    val writes = Collections.synchronizedList(mutableListOf<Pair<String, String>>())
    val reads = Collections.synchronizedList(mutableListOf<String>())
    @Volatile var home = homeFixture()
    @Volatile var sourceHome: HomeResponse? = null
    @Volatile var sourceRead: (() -> MockResponse)? = null
    @Volatile var legacyRead: (() -> MockResponse)? = null
    @Volatile private var capabilityOverride: HomeCapabilities? = null
    var capabilities: HomeCapabilities
        get() = capabilityOverride ?: HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(1, home.row_sources))
        set(value) { capabilityOverride = value }
    @Volatile var mutation: (RecordedRequest, JsonObject) -> MockResponse = { _, body ->
        home = home.copy(layout_revision = 1, suggestions = HomeSuggestions(1, HomeEnrollment.Configured))
        homeResponse(homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content))
    }
    lateinit var controller: HomeController
    init {
        server.start(); current.set(homeBinding(origin, "login#1"))
        server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
            request.path == "/api/v1/native-capabilities" -> homeResponse(capabilities)
            request.method == "GET" -> {
                reads.add(requireNotNull(request.path))
                if (request.requestUrl?.queryParameter("sources_version") == "2") sourceRead?.invoke() ?: homeResponse(sourceHome ?: home)
                else legacyRead?.invoke() ?: homeResponse(home)
            }
            else -> {
                val body = request.body.readUtf8(); writes.add(request.path!! to body)
                mutation(request, homeJson.parseToJsonElement(body).jsonObject)
            }
        } }
        create(ops)
    }
    fun create(files: HomeFileOps = HomeFileOps()) {
        // A refusal is reported with the credential the request sent; the host then judges it (D6).
        controller = HomeController(OkHttpHomeTransport({ b -> if (current.get() != b) null else HomeCredentials(b.route.sessionKey,
            { status -> if (status in setOf(401, 403) && current.get() == b) invalidations.incrementAndGet() }) { current.get() == b } }),
            HomePendingStore(root, files), { current.get() == it })
        controller.bind(current.get())
    }
    suspend fun ready() { assertEquals(HomeActionResult.Done, controller.load().await()) }
    suspend fun reopen(session: String = "new-login") {
        controller.close(); controller.awaitClosed()
        current.set(homeBinding(origin, session)); create()
    }
    suspend fun close() { controller.close(); controller.awaitClosed(); server.shutdown(); parent.toFile().deleteRecursively() }
}
class HomeControllerTest {
    @Test fun channelResumeOptInIsSentOnlyWhenTheServerAdvertisesItsExactVersion() = runBlocking {
        for (version in listOf(null, 1, 99)) {
            val h = HomeHarness()
            try {
                h.home = homeFixture().copy(row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)))
                h.sourceHome = h.home.copy(schema_version = 2, channels_config_v1 = HomeChannelsConfigState.NotConfigured)
                h.capabilities = HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(1, h.home.row_sources, version))
                h.ready()
                assertEquals(listOf("/api/v1/home?include_hidden=true&limit=20&sources_version=2" +
                    if (version == 1) "&channel_resume_version=1" else ""), h.reads.toList())
            } finally { h.close() }
        }
    }

    @Test fun sourceAwareHomeKeepsUnavailableIdsAndReplaysExactSelectionBeyondOneSummaryWindow() = runBlocking {
        val h = HomeHarness()
        try {
            h.home = homeFixture(enrollment = HomeEnrollment.Configured).copy(
                row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)))
            val channels = HomeRow("channels", HomeRowKind.Channels, "Channels", 2, false, false,
                HomeRowState.Unavailable, emptyList(), false, source = HomeSource.Channels(1, emptyList()))
            h.sourceHome = h.home.copy(schema_version = 2, rows = h.home.rows + channels,
                channels_config_v1 = HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, listOf(HOME_ACCOUNT, HOME_SERVER))))
            h.ready()
            assertEquals(2, h.controller.state.value.home!!.schema_version)
            assertEquals(1, h.reads.size)
            assertTrue(h.reads.single().endsWith("sources_version=2"))
            h.controller.beginChoices().await()
            val originalDraft = h.controller.state.value.draft!!
            assertEquals(listOf(HOME_ACCOUNT, HOME_SERVER), (originalDraft.savedChannels as HomeChannelsConfigState.Configured).config.channel_ids)
            h.controller.editChoices(originalDraft.rows.map { it.copy(pinned = true) }, originalDraft.id).await()
            val keepDraft = h.controller.state.value.draft!!
            h.mutation = { _, body ->
                assertEquals("keep", body.getValue("channels").jsonObject.getValue("kind").jsonPrimitive.content)
                assertFalse(body.getValue("channels").jsonObject.containsKey("channel_ids"))
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 1)
                MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
            }
            assertTrue(h.controller.saveLayout(keepDraft.rows, expectedDraftId = keepDraft.id).await() is HomeActionResult.RecoveryRequired)
            val operation = h.controller.state.value.recovery!!.operation
            val originalBody = h.writes.single()
            h.reopen(); h.ready()
            val currentSaved = HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, listOf(HOME_SERVER, HOME_COLLECTION)))
            h.mutation = { _, body ->
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 2, catalog_revision = "catalog-current", channels_config_v1 = currentSaved)
                homeResponse(HomeLayoutResponse(2, 2, "catalog-current", h.sourceHome!!.rows.map { it.preference() },
                    HomeReceipt(body.getValue("mutation_id").jsonPrimitive.content, 1, "catalog-1"), true, channels_config_v1 = currentSaved))
            }
            assertEquals(HomeActionResult.Done, h.controller.recover(operation).await())
            assertEquals(listOf(originalBody, originalBody), h.writes.toList())

            h.controller.beginChoices().await()
            val before = h.controller.state.value.draft!!
            assertEquals(currentSaved, before.savedChannels) // Current projection, independent of the original receipt.
            val ids = (1..21).map { "50000000-0000-0000-0000-${it.toString().padStart(12, '0')}" }.reversed()
            assertEquals(HomeActionResult.Done, h.controller.editChannels(HomeChannelsChange.Set(ids), before.id).await())
            assertTrue(h.controller.editChannels(HomeChannelsChange.Remove(), before.id).await() is HomeActionResult.Rejected)
            val selected = h.controller.state.value.draft!!
            assertEquals(2, h.writes.size) // Selection edits are local until the existing Save.
            h.mutation = { request, body ->
                assertEquals("/api/v1/home/layout", request.path)
                val typed = homeStrictJson.decodeFromJsonElement<HomeLayoutRequestV2>(body)
                assertEquals(ids, (typed.channels as HomeChannelsChange.Set).channel_ids)
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 3, catalog_revision = "catalog-2",
                    channels_config_v1 = HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, ids)),
                    rows = h.sourceHome!!.rows.map { if (it.row_key == "channels") it.copy(state = HomeRowState.Ready,
                        source = HomeSource.Channels(1, ids)) else it })
                homeResponse(HomeLayoutResponse(2, 3, "catalog-2", typed.rows,
                    HomeReceipt(typed.mutation_id, 3, "catalog-2"), false,
                    channels_config_v1 = h.sourceHome!!.channels_config_v1))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(selected.rows, expectedDraftId = selected.id).await())
            assertEquals(ids, (h.controller.state.value.home!!.rows.last().source as HomeSource.Channels).channel_ids)
            assertNull(h.controller.state.value.recovery)
        } finally { h.close() }
    }

    @Test fun sourceAwareReadRequiresExactCapabilityAndNeverFallsBackAfterV2Failure() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready()
            h.home = h.home.copy(row_sources = HomeRowSources(1, 33, 16, HomeChannelsCapability(99, 2, 2, 20)))
            h.ready()
            assertFalse(h.reads.any { "sources_version" in it })
            h.home = h.home.copy(row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)))
            h.sourceHome = h.home.copy(schema_version = 2, server_id = HOME_ACCOUNT)
            assertTrue(h.controller.load().await() is HomeActionResult.Rejected)
            assertTrue(h.reads.last().endsWith("sources_version=2"))
            assertEquals(HomeStatus.Error, h.controller.state.value.status)
            assertNull(h.controller.state.value.home)
            assertTrue(h.writes.isEmpty())
        } finally { h.close() }
    }

    @Test fun futureOrMalformedChannelsCapabilityPreservesLegacyHomeWithoutSourceOrSetAdmission() = runBlocking {
        val h = HomeHarness()
        try {
            h.home = homeFixture(enrollment = HomeEnrollment.Configured).copy(row_sources = HomeRowSources(1, 33, 16))
            for (raw in listOf(
                """{"version":2,"future":true}""",
                """{"version":1,"read_version":2}""",
                """{"version":1,"read_version":2,"layout_version":2,"summary_window_limit":20,"future":true}""",
                """{"version":"1","read_version":2,"layout_version":2,"summary_window_limit":20}""",
                "null", "[]", "true",
            )) {
                h.legacyRead = {
                    val body = homeJson.encodeToJsonElement(h.home).jsonObject
                    val sources = JsonObject(body.getValue("row_sources").jsonObject +
                        ("channels" to homeJson.parseToJsonElement(raw)))
                    val data = JsonObject(body + ("row_sources" to sources))
                    MockResponse().setBody(buildJsonObject { put("status", "success"); put("data", data) }.toString())
                }
                h.ready()
                val observed = requireNotNull(h.controller.state.value.home)
                assertEquals(h.home.rows, observed.rows)
                assertEquals(1, observed.schema_version)
                assertNull(observed.row_sources?.channels)
                assertNull(observed.channelsManagement)
                assertFalse(h.reads.any { "sources_version" in it })
                assertEquals(HomeActionResult.Done, h.controller.beginChoices().await())
                val draft = requireNotNull(h.controller.state.value.draft)
                assertNull(draft.savedChannels)
                assertTrue(h.controller.editChannels(HomeChannelsChange.Set(listOf(HOME_SERVER)), draft.id).await() is HomeActionResult.Rejected)
                assertTrue(h.writes.isEmpty())
            }
            val draft = requireNotNull(h.controller.state.value.draft)
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(draft.rows, expectedDraftId = draft.id).await())
            val body = homeJson.parseToJsonElement(h.writes.single().second).jsonObject
            assertEquals(1, body.getValue("schema_version").jsonPrimitive.int)
            assertFalse("channels" in body)
        } finally { h.close() }
    }

    @Test fun optionalChannelsCreationAndRemovalUseOnlyExplicitExistingLayoutSave() = runBlocking {
        val h = HomeHarness()
        try {
            h.home = homeFixture(enrollment = HomeEnrollment.Configured).copy(
                row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)))
            h.sourceHome = h.home.copy(schema_version = 2, channels_config_v1 = HomeChannelsConfigState.NotConfigured)
            h.ready(); h.controller.beginChoices().await()
            val first = h.controller.state.value.draft!!
            assertTrue(h.writes.isEmpty())
            assertTrue(h.controller.editChannels(HomeChannelsChange.Set(emptyList()), first.id).await() is HomeActionResult.Rejected)
            assertEquals(HomeActionResult.Done, h.controller.editChannels(HomeChannelsChange.Set(listOf(HOME_SERVER)), first.id).await())
            val added = h.controller.state.value.draft!!
            assertEquals("channels", added.rows.last().row_key)
            assertFalse(h.controller.state.value.home!!.rows.any { it.row_key == "channels" })
            val management = com.ferrex.android.ui.home.phoneHomeManagementBinding(h.controller.state.value,
                { h.controller.state.value }, { true }, { _, _ -> }, { _, _, _ -> }, {})
            assertTrue(management.canEdit); assertEquals("channels", management.rows.last().source.row_key)
            h.mutation = { _, body ->
                val request = homeStrictJson.decodeFromJsonElement<HomeLayoutRequestV2>(body)
                assertTrue(request.channels is HomeChannelsChange.Set)
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 1,
                    channels_config_v1 = HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, listOf(HOME_SERVER))), rows = h.sourceHome!!.rows +
                    HomeRow("channels", HomeRowKind.Channels, "Channels", 2, false, false, HomeRowState.Ready,
                        emptyList(), false, source = HomeSource.Channels(1, listOf(HOME_SERVER))))
                homeResponse(HomeLayoutResponse(2, 1, "catalog-1", request.rows, HomeReceipt(request.mutation_id, 1, "catalog-1"), false))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(added.rows, expectedDraftId = added.id).await())
            h.controller.beginChoices().await()
            assertEquals(HomeActionResult.Done, h.controller.editChannels(HomeChannelsChange.Remove(), h.controller.state.value.draft!!.id).await())
            val removed = h.controller.state.value.draft!!
            assertFalse(removed.rows.any { it.row_key == "channels" })
            h.mutation = { _, body ->
                val request = homeStrictJson.decodeFromJsonElement<HomeLayoutRequestV2>(body)
                assertTrue(request.channels is HomeChannelsChange.Remove)
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 2, channels_config_v1 = HomeChannelsConfigState.NotConfigured,
                    rows = h.sourceHome!!.rows.filterNot { it.row_key == "channels" })
                homeResponse(HomeLayoutResponse(2, 2, "catalog-1", request.rows, HomeReceipt(request.mutation_id, 2, "catalog-1"), false))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(removed.rows, expectedDraftId = removed.id).await())
            assertEquals(2, h.writes.size); assertTrue(h.writes.all { it.first == "/api/v1/home/layout" })
            assertFalse(h.controller.state.value.home!!.rows.any { it.row_key == "channels" })
        } finally { h.close() }
    }

    @Test fun completeSavedProjectionIsRequiredForSetAndInvalidDescriptorsStillAllowKeep() = runBlocking {
        val h = HomeHarness()
        try {
            h.home = homeFixture(enrollment = HomeEnrollment.Configured).copy(
                row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)))
            h.sourceHome = h.home.copy(schema_version = 2, rows = h.home.rows +
                HomeRow("channels", HomeRowKind.Channels, "Channels", 2, false, false, HomeRowState.Ready,
                    emptyList(), false, source = HomeSource.Channels(1, listOf(HOME_SERVER))))
            h.ready(); h.controller.beginChoices().await()
            assertNull(h.controller.state.value.draft!!.savedChannels)
            val unsupported = listOf(
                """{"state":"future","config":{"private_title":"must not become a label"}}""",
                """{"state":"not_configured","config":{"version":1,"channel_ids":[]}}""",
                """{"state":"configured","config":{"version":99,"channel_ids":[]}}""",
                """{"state":"configured","config":{"version":1,"channel_ids":["00000000-0000-0000-0000-000000000000"]}}""",
                """{"state":"configured","config":{"version":1,"channel_ids":["$HOME_SERVER","$HOME_SERVER"]}}""",
                """{"state":"configured","config":{"version":1,"channel_ids":[],"ambiguous":true}}""",
            )
            for (raw in unsupported) {
                h.sourceRead = {
                    val data = JsonObject(homeJson.encodeToJsonElement(h.sourceHome!!).jsonObject +
                        ("channels_config_v1" to homeJson.parseToJsonElement(raw)))
                    MockResponse().setBody(buildJsonObject { put("status", "success"); put("data", data) }.toString())
                }
                h.ready()
                assertEquals(HomeChannelsConfigState.Unsupported, h.controller.state.value.home!!.channels_config_v1)
                assertTrue(h.controller.editChannels(HomeChannelsChange.Set(listOf(HOME_SERVER)), h.controller.state.value.draft!!.id).await() is HomeActionResult.Rejected)
                assertTrue(h.writes.isEmpty())
            }
            val draft = h.controller.state.value.draft!!
            h.mutation = { _, body ->
                assertEquals("keep", body.getValue("channels").jsonObject.getValue("kind").jsonPrimitive.content)
                h.sourceHome = h.sourceHome!!.copy(layout_revision = 1)
                homeResponse(HomeLayoutResponse(2, 1, "catalog-1", h.sourceHome!!.rows.map { it.preference() },
                    HomeReceipt(body.getValue("mutation_id").jsonPrimitive.content, 1, "catalog-1"), false))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(draft.rows, expectedDraftId = draft.id).await())
            h.controller.beginChoices().await()
            val old = h.controller.state.value.draft!!
            h.sourceRead = null
            val saved = HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, listOf(HOME_SERVER, HOME_ACCOUNT)))
            h.sourceHome = h.sourceHome!!.copy(channels_config_v1 = saved)
            h.ready()
            assertTrue(h.controller.editChannels(HomeChannelsChange.Set(listOf(HOME_SERVER)), old.id).await() is HomeActionResult.Rejected)
            h.controller.discardDraft(old.id).await(); h.controller.beginChoices().await()
            assertEquals(saved, h.controller.state.value.draft!!.savedChannels)
            assertEquals(listOf(HOME_SERVER), (h.controller.state.value.home!!.rows.last().source as HomeSource.Channels).channel_ids)
        } finally { h.close() }
    }

    @Test fun phoneRecoveryReplaysOnlyTheDisplayedLostAcknowledgementCommand() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready()
            h.mutation = { _, _ -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
            assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
            val rendered = h.controller.state.value
            val operation = requireNotNull(rendered.recovery).operation
            var recovered: Deferred<HomeActionResult>? = null
            val controls = requireNotNull(com.ferrex.android.ui.home.phoneHomeRecoveryBinding(rendered, { h.controller.state.value }, { true }, false) {
                recovered = h.controller.recover(expectedOperation = it)
            })
            h.mutation = { _, body ->
                h.home = h.home.copy(layout_revision = 1, suggestions = HomeSuggestions(1, HomeEnrollment.Configured))
                homeResponse(homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content, replay = true))
            }
            controls.onRecover()
            assertEquals(HomeActionResult.Done, requireNotNull(recovered).await())
            assertEquals(operation, controls.operation)
            assertEquals(2, h.writes.size)
            assertEquals(h.writes[0], h.writes[1])
            assertNull(h.controller.state.value.recovery)
            controls.onRecover()
            assertEquals(2, h.writes.size)
            assertEquals(HomeActionResult.Rejected("Home recovery operation changed"), h.controller.recover(expectedOperation = operation).await())
        } finally { h.close() }
    }

    @Test fun queuedRefreshCannotUpgradeAnOldManagementSaveToTheNewHomeRevisions() = runBlocking {
        val h = HomeHarness()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        try {
            h.ready(); h.controller.beginChoices().await()
            val original = requireNotNull(h.controller.state.value.draft)
            val previous = h.server.dispatcher
            h.home = h.home.copy(layout_revision = h.home.layout_revision + 1, catalog_revision = "fresh-home-catalog")
            h.server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.method == "GET" && request.path?.startsWith("/api/v1/home?") == true) {
                        entered.countDown()
                        check(release.await(5, TimeUnit.SECONDS))
                    }
                    return previous.dispatch(request)
                }
            }
            val refresh = h.controller.load()
            assertTrue(withContext(Dispatchers.IO) { entered.await(5, TimeUnit.SECONDS) })
            val staleSave = h.controller.saveLayout(original.rows, HomeSuggestionAction.SaveChoices, expectedDraftId = original.id)
            release.countDown()
            assertEquals(HomeActionResult.Done, refresh.await())
            assertEquals(HomeActionResult.Rejected("Home choices changed; reload the original draft"), staleSave.await())
            val retained = requireNotNull(h.controller.state.value.draft)
            assertEquals(original.id, retained.id)
            assertTrue(retained.staleBase)
            assertEquals(0, h.writes.size)
            assertTrue(HomePendingStore(h.root).read(h.current.get()!!.scope) is HomeStored.Empty)
            h.controller.discardDraft(retained.id).await()
            h.controller.beginChoices().await()
            val fresh = requireNotNull(h.controller.state.value.draft)
            assertNotEquals(original.id, fresh.id)
            assertEquals(h.home.layout_revision, fresh.baseRevision)
            assertEquals(h.home.catalog_revision, fresh.baseCatalogRevision)
        } finally { release.countDown(); h.close() }
    }

    @Test fun attachmentIntentCannotAdoptNewHomeDraftOrChangedSavedPreferences() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); val home = requireNotNull(h.controller.state.value.home)
            val expected = HomeSourceExpectation(home.layout_revision, home.catalog_revision)
            val sourceRow = HomeRow(HomeCommand.collectionKey(HOME_COLLECTION), HomeRowKind.Collection, "Saved", home.rows.size,
                false, false, HomeRowState.Unavailable, emptyList(), false, collection_id = HOME_COLLECTION,
                source = HomeSource.Collection(HOME_COLLECTION, 3, "2026-10-10T00:00:00Z", window_limit = 20, membership_fingerprint = "bounded"))
            val rows = (home.rows + sourceRow).map { it.preference() }
            h.controller.beginChoices().await()
            val draft = requireNotNull(h.controller.state.value.draft)
            assertEquals(HomeActionResult.Rejected("Home attachment state changed"),
                h.controller.attach(HOME_COLLECTION, rows, expected).await())
            assertEquals(draft, h.controller.state.value.draft)
            h.controller.discardDraft(draft.id).await()
            h.home = h.home.copy(layout_revision = home.layout_revision + 1)
            assertEquals(HomeActionResult.Done, h.controller.load().await())
            assertEquals(HomeActionResult.Rejected("Home attachment state changed"),
                h.controller.attach(HOME_COLLECTION, rows, expected).await())
            assertEquals(HomeActionResult.Rejected("Home attachment state changed"),
                h.controller.detach(HOME_COLLECTION, expected).await())
            assertEquals(0, h.writes.size)
            assertTrue(HomePendingStore(h.root).read(h.current.get()!!.scope) is HomeStored.Empty)
            val current = requireNotNull(h.controller.state.value.home)
            h.mutation = { _, body ->
                h.home = homeFixture(current.rows + sourceRow, revision = current.layout_revision + 1, enrollment = HomeEnrollment.Configured)
                val result = homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content)
                homeResponse(HomeSourceResponse(1, HOME_COLLECTION, true, result.copy(
                    layout_revision = h.home.layout_revision, rows = h.home.rows.map { it.preference() },
                    receipt = result.receipt.copy(revision = h.home.layout_revision))))
            }
            assertEquals(HomeActionResult.Done, h.controller.attach(HOME_COLLECTION, rows,
                HomeSourceExpectation(current.layout_revision, current.catalog_revision)).await())
            assertEquals(1, h.writes.size)
        } finally { h.close() }
    }

    @Test fun copyNameFromAnOlderCatalogCannotMintACommandForTheNewSource() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); val origin = requireNotNull(h.controller.state.value.home).catalog_revision
            h.home = h.home.copy(catalog_revision = "catalog-after-refresh")
            assertEquals(HomeActionResult.Done, h.controller.load().await())
            assertNotEquals(origin, requireNotNull(h.controller.state.value.home).catalog_revision)
            assertEquals(HomeActionResult.Rejected("Home source catalog changed"),
                h.controller.copy("movies_up_to_90", "Independent copy", expectedCatalogRevision = origin).await())
            assertEquals(0, h.writes.size)
            assertTrue(HomePendingStore(h.root).read(h.current.get()!!.scope) is HomeStored.Empty)
            h.mutation = { _, body -> homeResponse(HomeCopyResponse(1,
                body.getValue("request_id").jsonPrimitive.content, HomeCopyOutcome.Unavailable)) }
            val current = requireNotNull(h.controller.state.value.home).catalog_revision
            assertEquals(HomeActionResult.Done,
                h.controller.copy("movies_up_to_90", "Independent copy", expectedCatalogRevision = current).await())
            assertEquals(1, h.writes.size)
        } finally { h.close() }
    }

    @Test fun queuedStaleEditAndSaveCannotReplaceTheNewerDraftOrCreateAJournal() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.controller.beginChoices().await()
            val old = requireNotNull(h.controller.state.value.draft)
            val changedRows = old.rows.map { if (it.row_key == "movies_up_to_90") it.copy(hidden = !it.hidden) else it }
            val newer = h.controller.editChoices(changedRows, expectedDraftId = old.id)
            val staleSave = h.controller.saveLayout(old.rows, HomeSuggestionAction.SaveChoices, expectedDraftId = old.id)
            val staleEdit = h.controller.editChoices(old.rows, expectedDraftId = old.id)
            assertEquals(HomeActionResult.Done, newer.await())
            assertEquals(HomeActionResult.Rejected("Draft changed"), staleSave.await())
            assertEquals(HomeActionResult.Rejected("Draft changed"), staleEdit.await())
            val current = requireNotNull(h.controller.state.value.draft)
            assertEquals(changedRows, current.rows)
            assertNotEquals(old.id, current.id)
            assertEquals(0, h.writes.size)
            assertNull(h.controller.state.value.recovery)
            assertTrue(HomePendingStore(h.root).read(h.current.get()!!.scope) is HomeStored.Empty)
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(current.rows,
                HomeSuggestionAction.SaveChoices, expectedDraftId = current.id).await())
            assertEquals(1, h.writes.size)
        } finally { h.close() }
    }

    @Test fun homeEntryDoesNotReloadReadyOrFailedStateAndExplicitRefreshKeepsRowsDuringIo() = runBlocking {
        val h = HomeHarness(); val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            assertEquals(HomeActionResult.Done, h.controller.loadIfNeeded().await())
            val admitted = h.controller.state.value.home
            repeat(3) { assertEquals(HomeActionResult.Done, h.controller.loadIfNeeded().await()) }
            assertEquals(2, h.server.requestCount)
            h.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (request.path == "/api/v1/native-capabilities") return homeResponse(h.capabilities)
                entered.countDown(); check(release.await(3, TimeUnit.SECONDS))
                return MockResponse().setResponseCode(503).setBody("unavailable")
            } }
            val refresh = h.controller.load()
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            assertEquals(HomeStatus.Loading, h.controller.state.value.status)
            assertEquals(admitted, h.controller.state.value.home)
            val session = com.ferrex.android.core.connection.testSession(h.origin,
                com.ferrex.android.core.api.CurrentUser(HOME_ACCOUNT, "fixture"))
            assertEquals(HomeStatus.Ready, HomeFeatureState.project(h.controller, session, null).status)
            assertNull(HomeFeatureState.openRow(h.controller, session, "movies_up_to_90"))
            release.countDown(); assertTrue(refresh.await() is HomeActionResult.Rejected)
            assertEquals(HomeStatus.Error, h.controller.state.value.status)
            assertNull(h.controller.state.value.home)
            val requests = h.server.requestCount
            repeat(3) { assertTrue(h.controller.loadIfNeeded().await() is HomeActionResult.Rejected) }
            assertEquals(requests, h.server.requestCount)
            assertTrue(DiagnosticLog.recentEntries().any { it.tag == "HomeRead" &&
                it.message.contains("stage=home outcome=http_503") })
        } finally { release.countDown(); h.close() }
    }
    @Test fun savedSkipSurvivesControllerRecreationAndReopeningChoicesWithoutAWrite() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.controller.beginChoices().await()
            assertFalse(h.controller.state.value.draft!!.rows[1].hidden)
            h.mutation = { _, body ->
                val rows = homeJson.decodeFromJsonElement<List<HomePreference>>(body.getValue("rows"))
                h.home = homeFixture(revision = 1, enrollment = HomeEnrollment.Skipped)
                homeResponse(homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content)
                    .copy(rows = rows, suggestion_enrollment = HomeEnrollment.Skipped))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.Skip).await())
            assertEquals("skip", homeJson.parseToJsonElement(h.writes.single().second).jsonObject["suggestion_action"]!!.jsonPrimitive.content)
            h.reopen(); h.ready()
            assertEquals(HomeEnrollment.Skipped, h.controller.state.value.home!!.suggestions!!.enrollment)
            assertEquals(HomeActionResult.Done, h.controller.beginChoices().await())
            assertEquals(homeRows().map { it.preference() }, h.controller.state.value.draft!!.rows)
            assertEquals(1, h.writes.size)
        } finally { h.close() }
    }
    @Test fun authorityMismatchClearsHomeAndRecordsOnlySanitizedReadRevisions() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.home = h.home.copy(authority = HomeAuthority(2, 3))
            assertTrue(h.controller.load().await() is HomeActionResult.Rejected)
            assertEquals(HomeStatus.Error, h.controller.state.value.status); assertNull(h.controller.state.value.home)
            val entry = DiagnosticLog.recentEntries().last { it.tag == "HomeRead" }
            assertTrue(entry.message.contains("stage=authority outcome=parse"))
            assertTrue(entry.message.contains("binding_policy=1 binding_corpus=1"))
            assertTrue(entry.message.contains("response_policy=2 response_corpus=3"))
            listOf(h.origin, HOME_SERVER, HOME_ACCOUNT, h.current.get()!!.route.sessionKey).forEach {
                assertFalse(entry.message.contains(it))
            }
        } finally { h.close() }
    }
    @Test fun cancelledEntryWaiterAndFailedReadPreserveUncertainMutationWithoutStorageFailure() = runBlocking {
        val h = HomeHarness(); val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            h.ready(); h.mutation = { _, _ -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
            assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
            val pending = h.controller.state.value.recovery
            val journal = Files.walk(h.root).use { paths -> paths.filter { it.fileName.toString() == "record.json" }.findFirst().orElseThrow() }
            val original = Files.readAllBytes(journal)
            val reads = AtomicInteger()
            h.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (request.path == "/api/v1/native-capabilities") return homeResponse(h.capabilities)
                if (reads.incrementAndGet() == 1) {
                    entered.countDown(); check(release.await(3, TimeUnit.SECONDS)); return MockResponse().setResponseCode(503)
                }
                return homeResponse(h.home)
            } }
            val entry = h.controller.load()
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            entry.cancel(); release.countDown()
            val failed = withTimeout(2000) { h.controller.state.first { it.status == HomeStatus.Error } }
            assertFalse(failed.storageBlocked); assertEquals(pending, failed.recovery)
            assertArrayEquals(original, Files.readAllBytes(journal))
            h.ready(); assertFalse(h.controller.state.value.storageBlocked)
            assertEquals(pending, h.controller.state.value.recovery)
            assertArrayEquals(original, Files.readAllBytes(journal))
            assertEquals(listOf("PUT"), List(h.server.requestCount) { h.server.takeRequest().method }.filter { it != "GET" })
        } finally { release.countDown(); h.close() }
    }
    @Test fun defaultsDraftAndZeroChoicesAreServerOwnedAndNeverSaveOnBind() = runBlocking {
        val h = HomeHarness()
        try {
            delay(50); assertEquals(0, h.server.requestCount)
            h.ready(); assertTrue(h.controller.state.value.home!!.rows[1].hidden)
            assertEquals(HomeActionResult.Done, h.controller.beginChoices().await())
            assertFalse(h.controller.state.value.draft!!.rows[1].hidden)
            assertTrue(h.controller.state.value.home!!.rows[1].hidden); assertEquals(0, h.writes.size)
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await())
            assertEquals(1, h.writes.size)
            assertEquals("save_choices", homeJson.parseToJsonElement(h.writes.single().second).jsonObject["suggestion_action"]!!.jsonPrimitive.content)
            h.controller.beginChoices().await(); assertTrue(h.controller.state.value.draft!!.rows[1].hidden)
            h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.Skip).await()
            assertEquals(1, h.writes.size) // Configured even with no suggestions; Skip cannot overwrite it.
        } finally { h.close() }
    }
    @Test fun actualLostAcknowledgementRestoresExactExplicitReplayAndCurrentLayout() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready()
            h.mutation = { _, _ -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
            assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
            val body = h.writes.single().second
            assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
            assertEquals(1, h.writes.size)
            h.reopen(); delay(50); assertEquals(1, h.writes.size)
            h.home = homeFixture(revision = 7, enrollment = HomeEnrollment.Configured)
            h.ready(); assertNotNull(h.controller.state.value.recovery); assertEquals(1, h.writes.size)
            h.mutation = { _, request -> homeResponse(homeLayoutResult(request.getValue("mutation_id").jsonPrimitive.content, replay = true, revision = 7)) }
            assertEquals(HomeActionResult.Done, h.controller.recover().await())
            assertEquals(body, h.writes.last().second); assertEquals(2, h.writes.size)
            assertEquals(7, h.controller.state.value.home!!.layout_revision)
            assertNull(h.controller.state.value.recovery)
            assertEquals(HomeStored.Empty, HomePendingStore(h.root).read(h.current.get()!!.scope))
        } finally { h.close() }
    }
    @Test fun callerCancellationAndRebindDoNotRollbackAcceptedHttpOrPublishOldAuth() = runBlocking {
        val h = HomeHarness(); val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            h.ready(); val old = h.current.get()!!
            h.mutation = { _, _ -> entered.countDown(); check(release.await(3, TimeUnit.SECONDS)); MockResponse().setResponseCode(401) }
            val waiter = h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices)
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            waiter.cancel()
            val replacement = homeBinding(h.origin, "replacement", HOME_COLLECTION)
            h.current.set(replacement); h.controller.bind(replacement)
            assertNull(h.controller.state.value.home)
            release.countDown(); h.ready()
            assertEquals(0, h.invalidations.get()); assertNull(h.controller.state.value.recovery)
            assertTrue(HomePendingStore(h.root).read(old.scope) is HomeStored.Record)
            h.current.set(homeBinding(h.origin, "renewed")); h.controller.bind(h.current.get()); h.ready()
            assertNotNull(h.controller.state.value.recovery); assertEquals(1, h.writes.size)
        } finally { release.countDown(); h.close() }
    }
    @Test fun currentAuthFailuresInvalidateOnlyCurrentBindingWithoutRetry() = runBlocking {
        for (status in listOf(401,403)) {
            val h = HomeHarness()
            try {
                h.ready(); h.mutation = { _, _ -> MockResponse().setResponseCode(status) }
                assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
                assertEquals(1, h.invalidations.get()); assertEquals(1, h.writes.size)
            } finally { h.close() }
        }
    }
    @Test fun freshCasConflictKeepsEditableChoicesOrderAndPinsUntilExplicitSave() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready()
            val attempted = listOf(HomePreference("movies_up_to_90", false, true, 0), HomePreference("continue_watching", false, false, 1))
            h.mutation = { _, _ ->
                h.home = homeFixture(revision = 7, enrollment = HomeEnrollment.Configured).copy(catalog_revision = "catalog-2")
                MockResponse().setResponseCode(409).setBody("""{"error":{"message":"home_layout_conflict","status":409}}""")
            }
            assertTrue(h.controller.saveLayout(attempted, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.Rejected)
            val conflicted = h.controller.state.value
            assertNull(conflicted.recovery); assertTrue(conflicted.draft!!.staleBase)
            assertEquals(attempted, conflicted.draft.rows); assertEquals(0L, conflicted.draft.baseRevision)
            assertEquals("catalog-1", conflicted.draft.baseCatalogRevision)
            assertEquals(7L, conflicted.home!!.layout_revision); assertEquals("catalog-2", conflicted.home.catalog_revision)
            assertEquals(homeRows(), conflicted.home.rows) // No old preference application to authoritative Home.
            h.ready(); h.controller.beginChoices().await()
            assertEquals(conflicted.draft, h.controller.state.value.draft); assertEquals(1, h.writes.size)
            val edited = attempted.map { if (it.row_key == "continue_watching") it.copy(hidden = true) else it }
            h.controller.editChoices(edited).await()
            assertEquals(edited, h.controller.state.value.draft!!.rows); assertTrue(h.controller.state.value.draft!!.staleBase)
            h.mutation = { _, request ->
                val rows = homeJson.decodeFromJsonElement<List<HomePreference>>(request.getValue("rows"))
                assertEquals(edited, rows); assertEquals(7L, request.getValue("expected_revision").jsonPrimitive.long)
                assertEquals("catalog-2", request.getValue("expected_catalog_revision").jsonPrimitive.content)
                homeResponse(homeLayoutResult(request.getValue("mutation_id").jsonPrimitive.content, revision = 8).copy(rows = rows))
            }
            assertEquals(HomeActionResult.Done, h.controller.saveLayout(h.controller.state.value.draft!!.rows, HomeSuggestionAction.SaveChoices).await())
            assertEquals(2, h.writes.size); assertNull(h.controller.state.value.draft)
            val first = homeJson.parseToJsonElement(h.writes.first().second).jsonObject
            val second = homeJson.parseToJsonElement(h.writes.last().second).jsonObject
            assertNotEquals(first["mutation_id"], second["mutation_id"])
        } finally { h.close() }
    }
    @Test fun unknownReplayConflictKeepsExactIntentAndAcknowledgementCannotEraseANewerDraft() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.mutation = { _, _ -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
            h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await()
            val unknown = h.writes.last().second
            val edited = homeRows().map { it.preference().copy(pinned = false) }
            h.controller.editChoices(edited).await(); val newer = h.controller.state.value.draft
            h.mutation = { _, _ -> MockResponse().setResponseCode(409).setBody("""{"error":{"message":"home_mutation_conflict","status":409}}""") }
            assertTrue(h.controller.recover().await() is HomeActionResult.RecoveryRequired)
            assertNotNull(h.controller.state.value.recovery); assertEquals(unknown, h.writes.last().second)
            assertEquals(newer, h.controller.state.value.draft)
            h.mutation = { _, request -> homeResponse(homeLayoutResult(request.getValue("mutation_id").jsonPrimitive.content, replay = true)) }
            assertEquals(HomeActionResult.Done, h.controller.recover().await())
            assertEquals(newer, h.controller.state.value.draft); assertNull(h.controller.state.value.recovery)
            h.controller.bind(null); assertNull(h.controller.state.value.draft)
        } finally { h.close() }
    }
    @Test fun nonLayoutConflictPreservesTypedActionWithoutInventingLayoutPreferences() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.controller.beginChoices().await(); val draft = h.controller.state.value.draft
            h.mutation = { _, _ -> MockResponse().setResponseCode(409).setBody("""{"error":{"message":"home_catalog_conflict","status":409}}""") }
            assertTrue(h.controller.copy("movies_up_to_90", "My copy").await() is HomeActionResult.Rejected)
            val conflict = h.controller.state.value.conflict as HomeActionConflict.Copy
            assertEquals("My copy", conflict.request.title); assertEquals("movies_up_to_90", conflict.rowKey)
            assertEquals(draft, h.controller.state.value.draft); assertNull(h.controller.state.value.recovery)
            assertEquals(1, h.writes.size)
            h.controller.bind(null); assertNull(h.controller.state.value.conflict)
        } finally { h.close() }
    }
    @Test fun admissionFailureCannotSendAndSlowStoreDoesNotBlockAuthOrOverflowMailbox() = runBlocking {
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val h = HomeHarness(object : HomeFileOps() { override fun writeSync(path: Path, bytes: ByteArray) {
            entered.countDown(); check(release.await(3, TimeUnit.SECONDS)); throw IOException("disk full")
        } })
        try {
            h.ready(); val saving = h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices)
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            val queued = List(32) { h.controller.load() }
            assertTrue(h.controller.load().await() is HomeActionResult.Rejected)
            withTimeout(200) { h.current.set(null); h.controller.bind(null) }
            assertEquals(HomeStatus.Unbound, h.controller.state.value.status)
            release.countDown(); assertTrue(saving.await() is HomeActionResult.RecoveryRequired)
            queued.forEach { assertTrue(it.await() is HomeActionResult.Rejected) }
            assertEquals(0, h.writes.size)
        } finally { release.countDown(); h.close() }
    }
    @Test fun resolvedCleanupFailureRecoversLocallyAndNeverRepeatsHttp() = runBlocking {
        val h = HomeHarness(object : HomeFileOps() { override fun delete(path: Path) { throw IOException("cleanup blocked") } })
        try {
            h.ready(); assertTrue(h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await() is HomeActionResult.RecoveryRequired)
            assertEquals(HomeRecordState.Resolved, (HomePendingStore(h.root).read(h.current.get()!!.scope) as HomeStored.Record).value.state)
            h.reopen(); h.ready(); assertTrue(h.controller.state.value.recovery!!.resolved)
            assertEquals(HomeActionResult.Done, h.controller.recover().await()); assertEquals(1, h.writes.size)
            assertNull(h.controller.state.value.recovery)
        } finally { h.close() }
    }
    @Test fun unsupportedServiceSourceAndSuggestionsDisableActionsWithoutFabricatedSuccess() = runBlocking {
        val h = HomeHarness()
        try {
            h.capabilities = HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(2))
            assertTrue(h.controller.load().await() is HomeActionResult.Rejected); assertEquals(HomeStatus.Unsupported, h.controller.state.value.status)
            h.capabilities = HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(1))
            h.home = homeFixture().copy(suggestions = HomeSuggestions(77), row_sources = HomeRowSources(77))
            h.ready(); h.controller.beginChoices().await()
            h.controller.attach(HOME_COLLECTION, homeRows().map { it.preference() } + HomePreference(HomeCommand.collectionKey(HOME_COLLECTION), false, false, 2)).await()
            assertEquals(0, h.writes.size)
        } finally { h.close() }
    }
    @Test fun copyUnavailableAndAttachDetachPreserveActualSourceIdentity() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready()
            h.mutation = { _, body -> homeResponse(HomeCopyResponse(1, body.getValue("request_id").jsonPrimitive.content, HomeCopyOutcome.Unavailable)) }
            assertEquals(HomeActionResult.Done, h.controller.copy("movies_up_to_90", "Independent copy").await())
            assertEquals(HomeCopyOutcome.Unavailable, h.controller.state.value.lastCopy!!.outcome)
            assertEquals(1, h.writes.size)
            val sourceRow = HomeRow(HomeCommand.collectionKey(HOME_COLLECTION), HomeRowKind.Collection, "Saved", 2, false, false,
                HomeRowState.Unavailable, emptyList(), false, collection_id = HOME_COLLECTION,
                source = HomeSource.Collection(HOME_COLLECTION, 3, "2026-10-10T00:00:00Z", window_limit = 20, membership_fingerprint = "bounded"))
            h.mutation = { request, body ->
                val attach = request.path!!.endsWith(":attach")
                h.home = homeFixture(if (attach) homeRows() + sourceRow else homeRows(), revision = 1, enrollment = HomeEnrollment.Configured)
                homeResponse(HomeSourceResponse(1, HOME_COLLECTION, attach, homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content).copy(rows = h.home.rows.map { it.preference() })))
            }
            assertEquals(HomeActionResult.Done, h.controller.attach(HOME_COLLECTION, (homeRows() + sourceRow).map { it.preference() }).await())
            assertEquals(HOME_COLLECTION, (h.controller.state.value.home!!.rows.last().source as HomeSource.Collection).collection_id)
            assertEquals(HomeRowState.Unavailable, h.controller.state.value.home!!.rows.last().state)
            assertEquals(HomeActionResult.Done, h.controller.detach(HOME_COLLECTION).await())
            assertEquals(2, h.controller.state.value.home!!.rows.size); assertEquals(3, h.writes.size)
        } finally { h.close() }
    }
    @Test fun rebindCancelsObsoleteReadWithoutWaitingForItsHttpTimeout() = runBlocking {
        val h = HomeHarness(); val entered = CountDownLatch(1); val calls = AtomicInteger()
        try {
            h.server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (calls.incrementAndGet() == 1) { entered.countDown(); return MockResponse().setSocketPolicy(SocketPolicy.NO_RESPONSE) }
                return if (request.path == "/api/v1/native-capabilities") homeResponse(h.capabilities) else homeResponse(h.home)
            } }
            val old = h.controller.load()
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            assertEquals(HomeStatus.Loading, h.controller.state.value.status)
            val previous = h.current.get()!!
            val replacement = previous.copy(route = previous.route.copy(epoch = previous.route.epoch + 1, grantKey = "replacement"), policyRevision = 2)
            h.home = h.home.copy(authority = HomeAuthority(2, 1))
            h.current.set(replacement)
            assertEquals(HomeStatus.Unbound, h.controller.admittedState(h.origin, HOME_ACCOUNT, previous.route.sessionKey).status)
            h.controller.bind(replacement)
            assertEquals(HomeStatus.Idle, h.controller.admittedState(h.origin, HOME_ACCOUNT, previous.route.sessionKey).status)
            withTimeout(2000) { assertTrue(old.await() is HomeActionResult.Rejected); h.ready() }
            assertEquals(HomeStatus.Ready, h.controller.state.value.status)
        } finally { h.close() }
    }

    @Test fun storageRootProviderIsDeferredToTheIoOwner() = runBlocking {
        val parent = Files.createTempDirectory("home-root-provider-")
        val callerThread = Thread.currentThread()
        val called = AtomicInteger()
        val store = HomePendingStore({
            assertNotEquals(callerThread, Thread.currentThread()); called.incrementAndGet(); parent.resolve("v1")
        })
        assertEquals(0, called.get())
        val b = homeBinding("https://example.test")
        val controller = HomeController(object : HomeTransport {
            override suspend fun capabilities(binding: HomeBinding) = ApiResult.Success(HomeCapabilities(1, HOME_SERVER, HomeServiceVersion(1)))
            override suspend fun read(binding: HomeBinding) = ApiResult.Success(homeFixture())
            override suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult> = error("No mutation requested")
        }, store, { it == b })
        try {
            controller.bind(b); assertEquals(HomeActionResult.Done, controller.load().await()); assertEquals(1, called.get())
        } finally { controller.close(); controller.awaitClosed(); parent.toFile().deleteRecursively() }
    }

    @Test fun correlatedDraftDiscardCannotEraseNewerEditsOrUnresolvedJournal() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.controller.beginChoices().await(); val old = h.controller.state.value.draft!!.id
            h.controller.editChoices(homeRows().map { it.preference() }).await()
            assertTrue(h.controller.discardDraft(old).await() is HomeActionResult.Rejected)
            assertNotNull(h.controller.state.value.draft)
            h.mutation = { _, _ -> MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
            h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices).await()
            val pending = h.controller.state.value.recovery
            val id = h.controller.state.value.draft!!.id
            assertEquals(HomeActionResult.Done, h.controller.discardDraft(id).await())
            assertNull(h.controller.state.value.draft); assertEquals(pending, h.controller.state.value.recovery)
            assertTrue(HomePendingStore(h.root).read(h.current.get()!!.scope) is HomeStored.Record)
            assertEquals(1, h.writes.size)
        } finally { h.close() }
    }
    @Test fun conflictDismissalMatchesOperationAndLeavesLayoutDraftUntouched() = runBlocking {
        val h = HomeHarness()
        try {
            h.ready(); h.controller.beginChoices().await(); val draft = h.controller.state.value.draft
            h.mutation = { _, _ -> MockResponse().setResponseCode(409).setBody("""{"error":{"message":"home_catalog_conflict","status":409}}""") }
            h.controller.copy("movies_up_to_90", "First").await()
            val old = (h.controller.state.value.conflict as HomeActionConflict.Copy).request.request_id
            h.controller.copy("movies_up_to_90", "Second").await()
            val current = (h.controller.state.value.conflict as HomeActionConflict.Copy).request.request_id
            assertTrue(h.controller.dismissConflict(old).await() is HomeActionResult.Rejected)
            assertEquals(current, (h.controller.state.value.conflict as HomeActionConflict.Copy).request.request_id)
            assertEquals(HomeActionResult.Done, h.controller.dismissConflict(current).await())
            assertNull(h.controller.state.value.conflict); assertEquals(draft, h.controller.state.value.draft)
        } finally { h.close() }
    }
    @Test fun discardDuringAcceptedWriteCannotCancelOrRollbackThatWrite() = runBlocking {
        val h = HomeHarness(); val entered = CountDownLatch(1); val release = CountDownLatch(1)
        try {
            h.ready(); h.mutation = { _, body ->
                entered.countDown(); check(release.await(3, TimeUnit.SECONDS))
                homeResponse(homeLayoutResult(body.getValue("mutation_id").jsonPrimitive.content))
            }
            val saving = h.controller.saveLayout(homeRows().map { it.preference() }, HomeSuggestionAction.SaveChoices)
            assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
            val discarding = h.controller.discardDraft(h.controller.state.value.draft!!.id)
            assertFalse(discarding.isCompleted); assertEquals(1, h.writes.size)
            release.countDown(); assertEquals(HomeActionResult.Done, saving.await())
            assertTrue(discarding.await() is HomeActionResult.Rejected)
            assertNull(h.controller.state.value.recovery); assertEquals(1, h.writes.size)
        } finally { release.countDown(); h.close() }
    }

}
