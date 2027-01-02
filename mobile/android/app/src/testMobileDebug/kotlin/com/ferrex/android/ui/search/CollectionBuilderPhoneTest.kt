package com.ferrex.android.ui.search

import android.app.Application
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.components.LocalRestorations
import com.ferrex.android.ui.theme.FerrexTheme
import java.nio.file.Files
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.ui.home.PhoneBuilderEntry
import com.ferrex.android.ui.collections.PhoneCollectionsScreen
import androidx.compose.runtime.*
import com.ferrex.android.core.search.*
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.collections.CollectionAuthoringBinding
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.ui.home.rememberCollectionBuilderPresentation
import com.ferrex.android.ui.home.rememberPhoneSearchPresentation
import kotlinx.coroutines.*
import com.ferrex.android.ui.home.PhoneCollectionBuilderScreen
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h720dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class CollectionBuilderPhoneTest {
    @Test fun emptyCollectionsOffersAnEditableIdeaBeforeAnySubmission() {
        var opened by mutableStateOf(false)
        var builds = 0
        val original = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, { builds++ }, {}, {}, {}, {}))
        val builder = original.copy(state = original.state.copy(mode = PhoneSearchMode.CollectionIdea, query = "",
            review = DiscoveryReviewState(phase = DiscoveryReviewPhase.Ready)))
        BuilderScreen {
            val jobs = rememberCoroutineScope()
            val controller = remember { CollectionSaveController(SaveServer(), jobs) }
            if (opened) PhoneCollectionBuilderScreen(PaddingValues(), builder, true) { opened = false }
            else PhoneCollectionsScreen(controller.state.collectAsState().value, controller, emptyMap(), null,
                "https://library.invalid", rememberLazyGridState(), { _, _ -> }, { null }, {}, {},
                builderEntry = { PhoneBuilderEntry(builder) { opened = true } })
        }.use { screen ->
            screen.capture("phone-collections")
            screen.tap("open-collection-builder")
            assertTrue(screen.displays("collection-idea"))
            assertEquals(0, builds)
            screen.tap("Back to collections")
            assertTrue(screen.displays("open-collection-builder"))
        }
    }

    @Test fun anEpisodeOpensIndependentlyWithinItsSeriesMatch() {
        var opened = ""
        val search = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, { opened = it }, {}))
            .episodeMatches()
        BuilderScreen { PhoneSearchPanel(search) }.use { screen ->
            screen.capture("phone-series")
            assertTrue(screen.displays("1 matching series"))
            screen.tap("Lost at Sea")
            assertEquals(search.state.rows.last().key, opened)
        }
    }

    @Test fun lookupAcceptsTextEvenWithAStaleDraftAndRecoveryOnlyRunsFromCollections() {
        var query = ""
        var checked = 0
        var cancelled = 0
        var saves = 0
        var reviews = 0
        var submitted = 0
        var building by mutableStateOf(false)
        val original = builderScreenPresentation(PhoneSearchActions({ query = it }, {}, {}, {}, {}, {}, {}, { cancelled++ },
            {}, {}, {}, onCheckDiscovery = { checked++ }, onCheckProposalSave = { saves++ },
            onReviewSave = { reviews++ }, onSaveProposal = { submitted++ }))
        var draft by mutableStateOf(original)
        BuilderScreen {
            if (building) PhoneCollectionBuilderScreen(PaddingValues(), draft, true) {}
            else PhoneSearchPanel(original.copy(state = original.state.copy(query = "", mode = PhoneSearchMode.Search,
                phase = PhoneSearchPhase.Idle)))
        }.use { screen ->
            assertFalse(screen.displays("Resume draft"))
            assertFalse(screen.displays("Check again"))
            screen.capture("phone-search")
            screen.type("The lighthouse")
            assertEquals("The lighthouse", query)
            building = true
            screen.capture("phone-blocked")
            screen.tap("phone-discovery-check")
            assertEquals(1, checked)
            assertTrue(screen.displays("Set aside"))
            draft = original.building()
            screen.capture("phone-running")
            assertTrue(screen.displays("Library review"))
            screen.tap("cancel-collection-build")
            assertEquals(1, cancelled)
            draft = original.copy(proposalSave = PhoneDiscoveryCollectionSaveState(
                busy = true, canCheckPending = true, message = "Save unconfirmed."))
            screen.tap("phone-discovery-save-check")
            assertEquals(1, saves)
            assertEquals(1, checked)
            draft = original.reviewing()
            screen.capture("phone-review")
            screen.tap("phone-discovery-review-save")
            assertEquals(1, reviews)
            assertEquals(0, submitted)
            draft = original.reviewing("Seaside mysteries")
            screen.capture("phone-save")
            screen.tap("phone-discovery-save")
            assertEquals(1, submitted)
            draft = original.copy(state = original.state.copy(mode = PhoneSearchMode.CollectionIdea, query = "",
                review = DiscoveryReviewState(phase = DiscoveryReviewPhase.Ready)))
            screen.capture("phone-idea")
            screen.type("Late-night comedies")
            assertEquals("Late-night comedies", query)
        }
    }

    @Test fun oneTapOpensTheVerifiedDraftAndNewIdeaStaysEditableWhenTheServerIsOff() {
        withBuilderAccess { jobs, _, scope, _, binding ->
            val saved = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}))
                .reviewing().state.review!!.record!!
            val store = object : DiscoveryReviewStore {
                override fun read(scope: DiscoveryReviewScope) = saved
                override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) =
                    error("The previous draft must stay intact")
            }
            var reads = 0
            var checks = 0
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int) = error("Unexpected lookup")
                override suspend fun checkBuilder(scope: ServerCacheScope): ApiResult<Boolean> {
                    checks++
                    return ApiResult.Success(false)
                }
                override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> {
                    reads++
                    return ApiResult.Success(saved.current!!)
                }
                override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand) =
                    error("An unavailable builder cannot accept a request")
            }
            val review = DiscoveryReviewController(jobs, transport, store, { ContentAccessAuthority.isCurrent(it.scope) },
                io = Dispatchers.Main.immediate)
            val editor = PhoneSearchController(jobs, { _, _, _, _ -> error("Unexpected builder lookup") }, review = review)
            var open by mutableStateOf(false)
            BuilderScreen {
                val builder = rememberCollectionBuilderPresentation(editor, scope, binding, null, null, null, null,
                    open, true, { open }, {}, { _, _ -> }, directoryVisible = !open)
                if (open) PhoneCollectionBuilderScreen(PaddingValues(), builder, true) { open = false }
                else PhoneBuilderEntry(builder) { open = true }
            }.use { screen ->
                assertTrue(screen.displays("Resume draft"))
                screen.tap("open-collection-builder")
                assertTrue(screen.displays("phone-discovery-refine-results"))
                assertFalse(screen.displays("phone-discovery-resume"))
                assertEquals(saved.query, editor.state.value.query)
                screen.tap("New idea")
                screen.tap("Back to collections")
                assertTrue(screen.displays("Build a collection"))
                screen.tap("open-collection-builder")
                screen.type(saved.query)
                screen.tap("collection-build")
                assertEquals(PhoneSearchMode.CollectionIdea, editor.state.value.mode)
                assertTrue(screen.displays("collection-idea"))
                assertTrue(screen.displays("This server doesn’t currently offer collection drafts. Your idea hasn’t been sent."))
                screen.type("A short comedy series")
                assertEquals("A short comedy series", editor.state.value.query)
                assertEquals(1, checks)
                assertEquals(1, reads)
            }
            editor.close()
        }
    }

    @Test fun restoredPendingCommandUsesOnlyBuilderCallbacksAndDoesNotOwnTheLookupField() {
        withBuilderAccess { jobs, grant, scope, route, binding ->
            val idea = "Quiet mysteries"
            val command = DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = idea, pipeline = DiscoveryPipelineOptions()))
            val saved = DiscoveryReviewRecord(origin = route.identity.serverUrl,
                authority = DiscoveryAuthority(grant.accountId, grant.serverId, 3, 4),
                query = idea, filters = SearchMediaFilters(), pending = command)
            var journal = saved
            val store = object : DiscoveryReviewStore {
                override fun read(scope: DiscoveryReviewScope) = journal
                override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) { journal = record }
            }
            val reads = mutableListOf<String>()
            var expired = false
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int) = error("Unexpected lookup")
                override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand) =
                    error("Checking a draft must not start it again")
                override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> {
                    reads += requestId
                    return ApiResult.HttpError(if (expired) 410 else 409, "fixture response")
                }
            }
            val review = DiscoveryReviewController(jobs, transport, store, { ContentAccessAuthority.isCurrent(it.scope) },
                io = Dispatchers.Main.immediate)
            val editor = PhoneSearchController(jobs, { _, _, _, _ -> error("Unexpected builder lookup") }, review = review)
            val lookups = mutableListOf<String>()
            val search = PhoneSearchController(jobs, { _, text, _, _ -> lookups += text; MediaSearchOutcome.NoResults(text) },
                debounceMillis = 0)
            var query by mutableStateOf("")
            var inBuilder by mutableStateOf(false)
            BuilderScreen {
                val lookup = rememberPhoneSearchPresentation(null, null, scope, route, query, PhoneSearchResultTab.Movies,
                    !inBuilder, true, null, null, { !inBuilder }, { query = it }, {}, {}, retainedController = search)
                val builder = rememberCollectionBuilderPresentation(editor, scope, binding, null, null, null, null,
                    inBuilder, true, { inBuilder }, {}, { _, _ -> })
                if (inBuilder) PhoneCollectionBuilderScreen(PaddingValues(), builder, true) { inBuilder = false }
                else PhoneSearchPanel(lookup)
            }.use { screen ->
                screen.type("The lighthouse")
                assertFalse(screen.displays("Resume draft"))
                assertEquals(listOf("The lighthouse"), lookups)
                assertTrue(reads.isEmpty())
                inBuilder = true
                assertTrue(screen.displays("phone-discovery-check"))
                assertTrue(review.state.value.stalled)
                assertEquals(listOf(command.requestId), reads)
                inBuilder = false
                screen.type("A second title")
                assertFalse(screen.displays("Resume draft"))
                assertEquals(listOf(command.requestId), reads)
                assertTrue(review.state.value.stalled)
                inBuilder = true
                expired = true
                screen.tap("phone-discovery-check")
                assertTrue(screen.displays("collection-idea"))
                assertEquals(listOf(command.requestId, command.requestId), reads)
                assertNull(journal.pending)
                screen.type("A comedy series")
                assertTrue(screen.displays("collection-build"))
                assertEquals("A comedy series", editor.state.value.query)
                inBuilder = false
                screen.type("Another title")
                assertFalse(screen.displays("collection-build"))
                assertEquals(listOf("The lighthouse", "A second title", "Another title"), lookups)
                assertEquals("A comedy series", editor.state.value.query)
            }
            editor.close()
            search.close()
        }
    }

    @Test fun aSearchThatAnOutageCutShortRunsAgainOnceTheServerIsBack() {
        withBuilderAccess { jobs, _, scope, route, _ ->
            var away = true
            val lookups = mutableListOf<String>()
            val search = PhoneSearchController(jobs, { _, text, _, _ ->
                lookups += text
                if (away) MediaSearchOutcome.Failure(text, SearchFailureKind.NetworkOffline, "offline", true)
                else MediaSearchOutcome.NoResults(text)
            }, debounceMillis = 0)
            var online by mutableStateOf(true)
            var returns by mutableLongStateOf(0)
            BuilderScreen {
                CompositionLocalProvider(LocalRestorations provides returns) {
                    PhoneSearchPanel(rememberPhoneSearchPresentation(null, null, scope, route, "The lighthouse",
                        PhoneSearchResultTab.Movies, true, online, null, null, { true }, {}, {}, {}, retainedController = search))
                }
            }.use { screen ->
                screen.capture("phone-search-unanswered")
                assertEquals(1, lookups.size)
                online = false
                screen.capture("phone-search-offline")
                away = false
                online = true; returns++
                screen.capture("phone-search-again")
                assertEquals(listOf("The lighthouse", "The lighthouse"), lookups)
                online = false
                screen.capture("phone-search-offline")
                online = true; returns++
                screen.capture("phone-search-again")
                assertEquals("an answer is not asked for twice", 2, lookups.size)
            }
            search.close()
        }
    }

    @Test fun confirmSetAsideAndReopenFromThePhoneRechecksTheSameOperation() {
        withBuilderAccess { jobs, grant, scope, _, binding ->
            val directory = Files.createTempDirectory("collection-review")
            val store = FileDiscoveryReviewStore { directory }
            val namespace = DiscoveryReviewScope(scope.canonicalServerUrl, grant.serverId, grant.accountId)
            val saved = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}))
                .state.review!!.record!!
            val command = saved.pending!!
            val reads = mutableListOf<String>()
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int) = error("Unexpected lookup")
                override suspend fun checkBuilder(scope: ServerCacheScope) = error("Recovery needs no new build")
                override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand) =
                    error("Reopening a draft must never submit it")
                override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> {
                    reads += requestId
                    return ApiResult.HttpError(401, "expired")
                }
            }
            val review = DiscoveryReviewController(jobs, transport, store, { ContentAccessAuthority.isCurrent(it.scope) },
                io = Dispatchers.Main.immediate)
            val editor = PhoneSearchController(jobs, { _, _, _, _ -> error("Unexpected builder lookup") }, review = review)
            try {
                store.write(namespace, saved)
                // The confirmation lives in a separate window. Only the front
                // window may accept taps, including the second Set aside.
                RenderedScreen(720, 1440, television = false) {
                    FerrexTheme(tv = false) {
                        val builder = rememberCollectionBuilderPresentation(editor, scope, binding, null, null, null, null,
                            true, true, { true }, {}, { _, _ -> })
                        PhoneCollectionBuilderScreen(PaddingValues(), builder, true) {}
                    }
                }.use { screen ->
                    fun tapLabel(label: String) {
                        val button = screen.nodes().single {
                            it.config.getOrNull(SemanticsProperties.Text)?.any { text -> text.text == label } == true &&
                                it.config.getOrNull(SemanticsActions.OnClick) != null
                        }
                        assertTrue(button.boundsInRoot.height > 0)
                        assertFalse(SemanticsProperties.Disabled in button.config)
                        assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
                        screen.settle()
                    }
                    assertEquals(listOf(command.requestId), reads)
                    screen.tap("builder-set-aside")
                    tapLabel("Go back")
                    assertEquals(command, store.read(namespace)?.pending)
                    screen.tap("builder-set-aside")
                    tapLabel("Set aside")
                    assertNull(store.read(namespace))
                    assertNotNull(screen.says("collection-idea"))
                    val paused = store.paused(namespace).single()
                    screen.tap("builder-reopen")
                    tapLabel("Reopen · " + paused.label)
                    assertEquals(listOf(command.requestId, command.requestId), reads)
                    assertEquals(command, store.read(namespace)?.pending)
                    assertTrue(review.state.value.stalled)
                    assertTrue(store.paused(namespace).isEmpty())
                    screen.tap("phone-discovery-check")
                    assertEquals(List(3) { command.requestId }, reads)
                }
            } finally {
                editor.close()
                directory.toFile().deleteRecursively()
            }
        }
    }

    private fun withBuilderAccess(
        test: (CoroutineScope, ContentAccessSnapshot, ServerCacheScope, RouteRestoreBinding, CollectionAuthoringBinding) -> Unit,
    ) {
        val grant = ContentAccessSnapshot("00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000002", 3, 4, listOf("00000000-0000-4000-8000-000000000003"),
            "2026-10-18T00:00:00Z", "2026-10-19T00:00:00Z")
        val server = "https://library.invalid"
        val previous = ContentAccessAuthority.state.value
        val jobs = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        ContentAccessAuthority.publish(server, grant.accountId, grant, 7)
        try {
            val scope = ServerCacheScope.from(server, grant.accountId)
            val route = RouteRestoreBinding(RouteRestoreIdentity(scope.canonicalServerUrl, grant.accountId, "login", grant.serverId),
                "session", grant.cacheKey, 7, grant.permittedLibraryIds.toSet())
            val binding = CollectionAuthoringBinding(CollectionAuthority(route.identity.serverUrl, grant.accountId,
                "session", grant.cacheKey, 7), LibraryIndexBinding(route, 3, 4))
            test(jobs, grant, scope, route, binding)
        } finally {
            jobs.cancel()
            ContentAccessAuthority.publish(previous.serverUrl, previous.userId, previous.snapshot, previous.epoch)
        }
    }
}
