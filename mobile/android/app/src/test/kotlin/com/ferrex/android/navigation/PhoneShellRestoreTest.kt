package com.ferrex.android.navigation

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewModelScope
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.library.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.search.PhoneSearchResultTab
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.Assert.*
import java.time.Instant

/** A fixed host clock; the save controller never reads time for a decision. */
private val collectionSaveTestClock = { com.ferrex.presentation.core.Now(1_000_000uL, 1_762_700_000_000L) }

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneShellRestoreTest {
    private val dispatcher = StandardTestDispatcher()
    private val owners = ViewModelStore()
    private val identity = RouteRestoreIdentity("http://server", "user", "login", "server-id")
    private val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
    private val authenticated = SessionState.Authenticated("http://server", CurrentUser("user", "name"), false,
        sessionKey = "runtime", loginGeneration = "login")
    private val sessions = MutableStateFlow<SessionState>(SessionState.Loading)
    private val grant = ContentAccessSnapshot("user", "server-id", 1, 1, listOf("library", "other"),
        Instant.ofEpochMilli(0).toString(), Instant.ofEpochMilli(10000).toString())
    private val authorities = MutableStateFlow(ContentAccessState())
    private var clock = 1000L
    private fun candidate() = PhoneShellRestoreEnvelope(identity, destination = PhoneShellDestination.Libraries.name,
        movieLibraryId = "library", detail = MediaRoutePersistence.encode(detail))
    private fun owner(handle: SavedStateHandle, preferences: LayoutPreferenceRepository? = null, resolve: suspend (RouteRestoreBinding, PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope? = { _, it -> it }): PhoneShellViewModel =
        PhoneShellViewModel(handle, sessions, authorities, resolve, preferences) { clock }.also { owners.put("owner", it) }
    private fun handle(value: PhoneShellRestoreEnvelope = candidate()) = SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to PhoneShellRestoreEnvelope.encode(value)))
    private fun authorize() {
        sessions.value = authenticated
        authorities.value = ContentAccessState("http://server", "user", grant, 1)
    }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun close() { owners.clear(); Dispatchers.resetMain() }

    @Test fun nestedDetailSurvivesRecreationAndRejectsUnpermittedChildren() = runTest(dispatcher) {
        authorize()
        val saved = handle(); val first = owner(saved); runCurrent()
        val season = detail.copy(mediaType = BrowseMediaType.Season, mediaId = "season")
        val episode = detail.copy(mediaType = BrowseMediaType.Episode, mediaId = "episode")
        first.openNestedDetail(season); first.openNestedDetail(episode)
        val visit = first.detailVisit
        first.openNestedDetail(episode.copy(libraryId = "forbidden"))
        assertSame(visit, first.detailVisit)
        val encoded = saved.get<String>(PhoneShellRestoreEnvelope.KEY)!!; owners.clear()
        val restored = owner(SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to encoded))); runCurrent()
        assertEquals(episode, restored.state!!.detailRoute)
        restored.backFromDetail(); assertEquals(season, restored.state!!.detailRoute)
        restored.backFromDetail(); assertEquals(detail, restored.state!!.detailRoute)
        restored.backFromDetail(); assertNull(restored.state!!.detailRoute)
        assertTrue(restored.state!!.detailCallers.isEmpty())
    }

    @Test fun searchDraftSurvivesDetailsAndOwnerRecreationButNotAnotherLogin() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        first.change { it.copy(destination = PhoneShellDestination.Search.name,
            searchQuery = "S01E02", searchResultTab = PhoneSearchResultTab.Series.name) }
        first.selectDetail(detail)
        first.selectDetail(null)
        first.change { it.copy(destination = PhoneShellDestination.Home.name) }
        first.change { it.copy(destination = PhoneShellDestination.Search.name) }
        val captured = saved.get<String>(PhoneShellRestoreEnvelope.KEY)!!
        owners.clear()

        val recreated = owner(SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to captured)))
        runCurrent()
        assertEquals("S01E02", recreated.state!!.searchQuery)
        assertEquals(PhoneSearchResultTab.Series, recreated.state!!.selectedSearchResultTab)
        assertEquals(PhoneShellDestination.Search, recreated.state!!.selectedDestination)

        sessions.value = authenticated.copy(loginGeneration = "new-login", sessionKey = "new-runtime")
        runCurrent()
        assertEquals("", recreated.state!!.searchQuery)
        assertEquals(PhoneSearchResultTab.Movies, recreated.state!!.selectedSearchResultTab)
    }

    @Test fun browseAppliedAndDraftQueriesRestorePerLibraryAndTypeWithTheirOwnViewport() = runTest(dispatcher) {
        authorize(); val saved = handle(); var owner = owner(saved); runCurrent()
        fun routes() = PhoneRouteState({ owner.state!! }, owner::change, androidx.compose.runtime.mutableStateOf(null),
            detailAction = owner::selectDetail, libraryAction = owner::selectLibrary)
        val first = LibraryBrowseSelection(LibraryBrowseQuery(BrowseSortField.FileSize, BrowseSortDirection.Descending),
            LibraryBrowseQuery(genres = listOf("Drama"), watchStatus = BrowseWatchStatus.RecentlyWatched(14)),
            LibraryBrowseDraftInputs(yearMin = "2000", ratingMin = "7."))
        assertTrue(routes().retainMovieBrowse("library", first))
        val key = concreteBrowseViewportKey(HomeLibraryTab.Movies, "library", BrowseViewMode.Posters, first.applied)
        val anchor = PhoneViewport(key, "movie:retained", 27, 19); owner.recordViewport(anchor)
        routes().selectMovieLibrary("other")
        val other = LibraryBrowseSelection(LibraryBrowseQuery(ratingRange = ScalarRange(40, 90)))
        routes().retainMovieBrowse("other", other)
        routes().selectSeriesLibrary("other")
        val series = LibraryBrowseSelection(LibraryBrowseQuery(BrowseSortField.DateAdded), LibraryBrowseQuery(search = "series draft"))
        routes().retainSeriesBrowse("other", series)
        routes().selectMovieLibrary("library"); assertEquals(first.canonical(), routes().movieBrowse)
        val encoded = saved.get<String>(PhoneShellRestoreEnvelope.KEY)!!; owners.clear()
        owner = owner(SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to encoded))); runCurrent()
        assertEquals(first.canonical(), routes().movieBrowse); assertEquals(series, routes().seriesBrowse)
        assertEquals("7.", routes().movieBrowse.inputs!!.ratingMin)
        assertEquals("2000", routes().movieBrowse.inputs!!.yearMin)
        assertEquals(anchor, owner.viewport(key))
        assertNotEquals(key, concreteBrowseViewportKey(HomeLibraryTab.Movies, "library", BrowseViewMode.Posters, first.draft))
        routes().selectMovieLibrary("other"); assertEquals(other, routes().movieBrowse)
        assertEquals(series, routes().seriesBrowse)
        sessions.value = authenticated.copy(loginGeneration = "new-login", sessionKey = "replacement"); runCurrent()
        assertEquals(LibraryBrowseSelection(), routes().movieBrowse)
    }

    @Test fun primaryNavigationKeepsNonzeroTypedBrowseViewportAcrossNewLayoutVisit() = runTest(dispatcher) {
        authorize()
        val owner = owner(SavedStateHandle()); runCurrent()
        owner.selectLibrary("library", HomeLibraryTab.Movies)
        owner.change { it.copy(destination = PhoneShellDestination.Libraries.name) }
        val firstVisit = owner.state!!.browseVisit
        val key = browseViewportKey(owner.state!!.movieLibraryId, owner.state!!.seriesLibraryId,
            BrowseViewMode.Posters, MovieFilterMode.All, MovieSortMode.TitleAsc)
        val anchor = PhoneViewport(key, detail.stableKey, index = 43, offset = 27)
        owner.recordViewport(anchor)
        owner.change { it.copy(destination = PhoneShellDestination.Home.name) }
        owner.change { it.copy(destination = PhoneShellDestination.Libraries.name) }
        assertNotEquals(firstVisit, owner.state!!.browseVisit)
        val returnedKey = browseViewportKey(owner.state!!.movieLibraryId, owner.state!!.seriesLibraryId,
            BrowseViewMode.Posters, MovieFilterMode.All, MovieSortMode.TitleAsc)
        assertEquals(anchor, owner.viewport(returnedKey))
        assertEquals(detail.stableKey, owner.viewport(returnedKey)!!.itemId)
        assertEquals(43, owner.viewport(returnedKey)!!.index)
        assertEquals(27, owner.viewport(returnedKey)!!.offset)
    }

    @Test fun capturedCollectionBackModeNeverWritesOverNewerExplicitPreference() = runTest(dispatcher) {
        val root = java.nio.file.Files.createTempDirectory("phone-layout-")
        try {
            authorize()
            val current = RouteRestoreBinding.current(sessions.value, authorities.value, clock)!!
            val preferences = LayoutPreferenceRepository(LayoutPreferenceStore(root),
                { RouteRestoreBinding.current(sessions.value, authorities.value, clock) }, backgroundScope)
            preferences.bind(current)
            val owner = owner(SavedStateHandle(), preferences); runCurrent()
            owner.change { it.copy(destination = PhoneShellDestination.Collections.name) }
            val parent = "collection:${owner.state!!.collectionDirectoryVisit}"
            owner.recordLayoutVisit(current, owner.admissionGeneration, LayoutView.Collections, parent, LayoutChoice.Wide)
            owner.change { it.copy(collections = listOf(PhoneCollectionFrame("collection", "child", null, PhoneShellDestination.Collections.name))) }
            assertTrue(owner.selectLayout(current, owner.admissionGeneration, LayoutView.Collections, "collection:child", LayoutChoice.Posters))
            runCurrent()
            val intent = preferences.state.value.intentRevision
            owner.change { it.copy(collections = emptyList()) }
            assertEquals(LayoutChoice.Wide, owner.layoutMode(LayoutView.Collections, parent))
            assertEquals(intent, preferences.state.value.intentRevision)
            assertEquals(LayoutChoice.Posters, preferences.state.value.choices.collections)
            owner.change { it.copy(destination = PhoneShellDestination.Home.name) }
            owner.change { it.copy(destination = PhoneShellDestination.Collections.name) }
            val next = "collection:${owner.state!!.collectionDirectoryVisit}"
            assertNotEquals(parent, next)
            assertEquals(LayoutChoice.Posters, owner.layoutMode(LayoutView.Collections, next))
            assertFalse(owner.selectLayout(current, owner.admissionGeneration, LayoutView.Collections, parent, LayoutChoice.Wide))
            assertEquals(LayoutChoice.Posters, LayoutPreferenceStore(root).read(current.layoutScope()).record!!.choices.collections)
            preferences.close()
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun delayedPreferenceLoadCannotReplaceAlreadyCapturedVisibleVisit() = runTest(dispatcher) {
        authorize()
        val current = RouteRestoreBinding.current(sessions.value, authorities.value, clock)!!
        val release = CompletableDeferred<Unit>()
        val store = object : LayoutPreferenceStore({ error("fake store") }) {
            override suspend fun read(scope: LayoutPreferenceScope): LayoutPreferenceRead {
                release.await()
                return LayoutPreferenceRead(LayoutPreferenceRecord(scope = scope, revision = 1,
                    choices = LayoutChoices(browse = LayoutChoice.Wide)))
            }
        }
        val preferences = LayoutPreferenceRepository(store, { current }, backgroundScope)
        preferences.bind(current)
        val owner = owner(SavedStateHandle(), preferences); runCurrent()
        owner.change { it.copy(destination = PhoneShellDestination.Libraries.name) }
        val visit = "browse:${owner.state!!.browseVisit}"
        owner.recordLayoutVisit(current, owner.admissionGeneration, LayoutView.Browse, visit, owner.layoutMode(LayoutView.Browse, visit))
        release.complete(Unit); runCurrent()
        assertEquals(LayoutChoice.Posters, owner.layoutMode(LayoutView.Browse, visit))
        owner.change { it.copy(destination = PhoneShellDestination.Home.name) }
        owner.change { it.copy(destination = PhoneShellDestination.Libraries.name) }
        assertEquals(LayoutChoice.Wide, owner.layoutMode(LayoutView.Browse, "browse:${owner.state!!.browseVisit}"))
        assertEquals(preferences.state.value.intentRevision, preferences.state.value.durableIntentRevision)
        preferences.close()
    }

    @Test fun restoredReferencesWaitForGrantAndReadCompletion() = runTest(dispatcher) {
        val release = CompletableDeferred<Unit>()
        var reads = 0
        val owner = owner(handle()) { _, candidate -> reads++; release.await(); candidate }
        sessions.value = authenticated
        runCurrent()
        assertNull(owner.state)
        assertEquals(0, reads)
        authorize()
        runCurrent()
        assertNull(owner.state)
        assertEquals(1, reads)
        release.complete(Unit)
        runCurrent()
        assertEquals(detail, owner.state?.detailRoute)
        assertTrue(owner.isAdmitted())
    }

    @Test fun uncancellableOldReadCannotPublishAfterSameAccountRelogin() = runTest(dispatcher) {
        val release = CompletableDeferred<Unit>()
        val saved = handle()
        val owner = owner(saved) { _, candidate -> withContext(NonCancellable) { release.await() }; candidate }
        authorize()
        runCurrent()
        sessions.value = authenticated.copy(loginGeneration = "new-login", sessionKey = "new-runtime")
        runCurrent()
        release.complete(Unit)
        runCurrent()
        assertNull(owner.state?.detail)
        assertEquals("new-login", owner.state?.identity?.loginGeneration)
        assertNull(PhoneShellRestoreEnvelope.decode(saved.get<String>(PhoneShellRestoreEnvelope.KEY))?.detail)
    }

    @Test fun revokedOrExpiredGrantRejectsActionsBeforeCollectorRuns() = runTest(dispatcher) {
        val saved = handle()
        val owner = owner(saved)
        authorize()
        runCurrent()
        val before = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        clock = 10001
        owner.selectDetail(null)
        assertFalse(owner.isAdmitted())
        assertEquals(before, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        authorities.value = authorities.value.copy(snapshot = null, epoch = 2)
        runCurrent()
        assertNull(owner.state)
    }

    @Test fun serverReplacementAtSameUrlDiscardsProtectedRestore() = runTest(dispatcher) {
        var reads = 0
        val owner = owner(handle()) { _, candidate -> reads++; candidate }
        authorize()
        authorities.value = authorities.value.copy(snapshot = grant.copy(serverId = "replacement"))
        runCurrent()
        assertEquals(0, reads)
        assertNull(owner.state?.detail)
        assertEquals("replacement", owner.state?.identity?.serverId)
    }

    @Test fun libraryPreferencesAndAnchorsSurviveIndependentSelectionAndNewOwner() = runTest(dispatcher) {
        val saved = handle()
        var owner = owner(saved)
        authorize()
        runCurrent()
        fun routes() = PhoneRouteState({ owner.state!! }, owner::change, androidx.compose.runtime.mutableStateOf(null), detailAction = owner::selectDetail, libraryAction = owner::selectLibrary)
        routes().selectMovieSort(MovieSortMode.entries.last())
        owner.recordViewport(PhoneViewport("library:Movies:library", "movie", 9, 31))
        owner.change { it.copy(browseLayout = "Posters", collectionLayout = "Wide") }
        owner.recordViewport(PhoneViewport("collection:directory:Wide", "directory:first", 4, 19))
        owner.recordViewport(PhoneViewport("collection:directory:Posters", "directory:other", 8, 27))
        routes().selectMovieLibrary("other")
        assertEquals(MovieSortMode.TitleAsc, routes().movieSort)
        routes().selectMovieLibrary("library")
        assertEquals(MovieSortMode.entries.last(), routes().movieSort)
        owners.clear()
        owner = owner(SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to saved.get<String>(PhoneShellRestoreEnvelope.KEY))))
        runCurrent()
        assertEquals(PhoneViewport("library:Movies:library", "movie", 9, 31), owner.viewport("library:Movies:library"))
        assertEquals(MovieSortMode.entries.last(), routes().movieSort)
        assertEquals("Posters", owner.state!!.browseLayout)
        assertEquals("Wide", owner.state!!.collectionLayout)
        assertEquals(4, owner.viewport("collection:directory:Wide")!!.index)
        assertEquals(8, owner.viewport("collection:directory:Posters")!!.index)
    }

    @Test fun coldPlaybackIsRejectedWithoutDiscardingTheReadOnlySourceEnvelope() = runTest(dispatcher) {
        val route = PlaybackRouteContract("movie", "movie", BrowseMediaType.Movie, 42.0, false, detail.toRouteString())
        val live = PhonePlaybackScope("http://server", "user", "login", "runtime")
        val encoded = encodePhonePlayback(live, route)!!
        assertEquals(route, decodePhonePlayback(live, encoded))
        assertNull(decodePhonePlayback(live.copy(runtime = "cold-runtime"), encoded))
        assertNull(decodePhonePlayback(live.copy(login = "new-login"), encoded))
        assertNull(decodePhonePlayback(live.copy(server = "http://other"), encoded))
        assertNull(decodePhonePlayback(live, PlaybackRoutePersistence.encode(route)))
        val owner = owner(handle())
        authorize()
        sessions.value = authenticated.copy(sessionKey = "cold-runtime")
        runCurrent()
        assertEquals(detail, owner.state?.detailRoute)
        // The owner has only a read resolver; no player/Save/command callback exists to replay.
    }

    @Test fun refreshDoesNotRerunAdmissionButPolicyChangeDoes() = runTest(dispatcher) {
        var reads = 0
        val owner = owner(handle()) { _, candidate -> reads++; candidate }
        authorize()
        runCurrent()
        sessions.value = authenticated.copy(user = authenticated.user.copy(displayName = "updated"))
        runCurrent()
        assertEquals(1, reads)
        authorities.value = authorities.value.copy(epoch = 2, snapshot = grant.copy(policyRevision = 2))
        runCurrent()
        assertEquals(2, reads)
        assertEquals(detail, owner.state?.detailRoute)
    }

    @Test fun anOldViewCallbackCannotActOnAReplacementLogin() = runTest(dispatcher) {
        val owner = owner(handle())
        authorize()
        runCurrent()
        val captured = owner.actionBinding()
        val oldCallback = { owner.dispatch(captured) { owner.selectDetail(detail) } }
        sessions.value = authenticated.copy(loginGeneration = "replacement", sessionKey = "replacement-runtime")
        runCurrent()
        oldCallback()
        assertNull(owner.state?.detail)
        assertFalse(owner.accepts(captured))
    }

    @Test fun disposalFencesEvenAnUncancellableRead() = runTest(dispatcher) {
        val release = CompletableDeferred<Unit>()
        val saved = handle()
        val before = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        val owner = owner(saved) { _, candidate -> withContext(NonCancellable) { release.await() }; candidate.copy(detail = null) }
        authorize()
        runCurrent()
        owners.clear()
        release.complete(Unit)
        runCurrent()
        assertFalse(owner.isAdmitted())
        assertEquals(before, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
    }

    @Test fun failedReadKeepsCandidateUntilRetryAndAutomaticViewportDoesNotOverwriteIt() = runTest(dispatcher) {
        val saved = handle()
        var fail = true
        val owner = owner(saved) { _, candidate -> if (fail) null else candidate }
        authorize()
        runCurrent()
        val before = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        assertNull(owner.state?.detail)
        owner.recordViewport(PhoneViewport("home", index = 0))
        owner.recordCollections(emptyList())
        assertEquals(before, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        authorities.value = authorities.value.copy(epoch = 2, snapshot = grant.copy(policyRevision = 2))
        runCurrent()
        assertEquals(before, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        fail = false
        owner.retryAdmission()
        runCurrent()
        assertEquals(detail, owner.state?.detailRoute)
    }

    @Test fun cancelledCoalescedReadKeepsCandidateAndRecoversUntilExplicitRetry() = runTest(dispatcher) {
        val library = LibraryInfo("00000000-0000-0000-0000-000000000001", "Movies", LibraryKind.Movies)
        val scope = verifiedTestScope("http://server", "user", listOf(library.id))
        clock = System.currentTimeMillis()
        authorities.value = ContentAccessAuthority.state.value
        sessions.value = authenticated
        val frame = PhoneCollectionFrame("collection", "retained", null, "Libraries")
        val anchor = PhoneViewport("collection:retained:Wide", "member", 7, 29)
        val candidate = candidate().copy(identity = identity.copy(serverId = authorities.value.snapshot!!.serverId),
            movieLibraryId = library.id, detail = null, collections = listOf(frame), viewports = listOf(anchor),
            searchQuery = "retained query")
        val saved = handle(candidate)
        val original = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        var syncs = 0
        val transport = object : LibrarySyncTransport {
            override suspend fun fetchLibraries() = LibrarySyncResult.Success(libraryBytes(listOf(library)))
            override suspend fun syncMovieBatches(libraryId: String, cachedVersions: Map<Int, Long>): LibrarySyncResult<MovieBatchSyncPlan> {
                syncs++
                if (syncs == 1) awaitCancellation()
                return LibrarySyncResult.Success(MovieBatchSyncPlan(emptyList(), emptyList(), emptyMap()))
            }
            override suspend fun fetchMovieBatch(libraryId: String, batchId: Int): LibrarySyncResult<ByteArray> = error("No movie batches")
            override suspend fun syncSeriesBundles(libraryId: String, cachedVersions: Map<String, Long>): LibrarySyncResult<SeriesBundleSyncPlan> = error("No Series read")
            override suspend fun fetchSeriesBundles(libraryId: String, seriesIds: List<String>): LibrarySyncResult<ByteArray> = error("No Series archive")
        }
        val directory = java.nio.file.Files.createTempDirectory("phone-shared-restore").toFile()
        var initiatingRead: Deferred<LibraryRepositoryState>? = null
        try {
            val repository = LibraryRepository(transport, LibraryDiskCache(directory), dispatcher)
            initiatingRead = backgroundScope.async { repository.syncMovieLibrary(scope, library, listOf(library)) }
            runCurrent()
            assertEquals(1, syncs)
            val resolver = PhoneShellViewModel.resolver(repository)
            var activeAtReadCancellation: Boolean? = null
            val owner = owner(saved) { captured, value ->
                try { resolver(captured, value) } catch (cancelled: CancellationException) {
                    activeAtReadCancellation = currentCoroutineContext().isActive
                    throw cancelled
                }
            }
            runCurrent()
            assertTrue(owner.resolving)
            assertNull(owner.state)
            assertEquals(1, syncs) // Restore joined the first caller's real repository Deferred.
            val generation = owner.admissionGeneration

            initiatingRead.cancel()
            runCurrent()
            assertTrue(initiatingRead.isCancelled)
            assertEquals(true, activeAtReadCancellation)
            assertFalse("An active restore must leave loading when its shared read is cancelled", owner.resolving)
            assertTrue(owner.isAdmitted())
            assertEquals(PhoneShellDestination.Home, owner.state!!.selectedDestination)
            assertTrue(owner.hasPendingRestore)
            assertTrue(owner.collectionsPending)
            assertEquals(generation, owner.admissionGeneration)
            assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
            owner.recordViewport(anchor.copy(index = 0, offset = 0))
            owner.recordCollections(emptyList())
            sessions.value = authenticated.copy(user = authenticated.user.copy(displayName = "refreshed"))
            runCurrent()
            assertEquals(1, syncs) // Metadata/equal binding must not silently retry or replace the candidate.
            assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))

            owner.retryAdmission()
            runCurrent()
            assertEquals(2, syncs)
            assertFalse(owner.resolving)
            assertFalse(owner.hasPendingRestore)
            assertEquals(PhoneShellDestination.Libraries, owner.state!!.selectedDestination)
            assertEquals(candidate, owner.state!!.copy(layoutVisits = emptyList()))
            assertTrue(owner.admissionGeneration > generation)
        } finally {
            initiatingRead?.cancel()
            owners.clear()
            directory.deleteRecursively()
            ContentAccessAuthority.revoke()
        }
    }

    @Test fun cancellingRestoreJobOrOwnerScopeDoesNotPublishReadRecovery() = runTest(dispatcher) {
        authorize()
        for (cancelParent in listOf(false, true)) {
            val saved = handle()
            val original = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
            var restoreJob: Job? = null
            var activeAtCancellation: Boolean? = null
            val owner = owner(saved) { _, _ ->
                restoreJob = currentCoroutineContext().job
                try { awaitCancellation() } catch (cancelled: CancellationException) {
                    activeAtCancellation = currentCoroutineContext().isActive
                    throw cancelled
                }
            }
            runCurrent()
            assertTrue(owner.resolving)
            if (cancelParent) owner.viewModelScope.cancel() else restoreJob!!.cancel()
            runCurrent()
            assertEquals(false, activeAtCancellation)
            assertTrue(restoreJob!!.isCancelled)
            assertNull("Genuine owner cancellation must not admit a Home fallback", owner.state)
            assertFalse(owner.isAdmitted())
            assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
            owners.clear()
        }
    }

    @Test fun readCancellationCannotAdmitAnExpiredBindingBeforeItsCollectorRuns() = runTest(dispatcher) {
        val sharedRead = CompletableDeferred<Unit>()
        val saved = handle()
        val original = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        var reads = 0
        var activeAtReadCancellation: Boolean? = null
        val owner = owner(saved) { _, value ->
            reads++
            if (reads == 1) try { sharedRead.await() } catch (cancelled: CancellationException) {
                activeAtReadCancellation = currentCoroutineContext().isActive
                throw cancelled
            }
            value
        }
        authorize()
        runCurrent()
        clock = 10001 // Expiry changes currentBinding without a new authority emission/collector run.
        sharedRead.cancel()
        runCurrent()
        assertEquals(true, activeAtReadCancellation)
        assertNull(owner.state)
        assertFalse(owner.isAdmitted())
        assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        owner.retryAdmission()
        runCurrent()
        assertEquals(1, reads)
        authorities.value = authorities.value.copy(epoch = 2, snapshot = grant.copy(policyRevision = 2,
            expiresAt = Instant.ofEpochMilli(20000).toString()))
        runCurrent()
        assertEquals(2, reads)
        assertFalse(owner.resolving)
        assertTrue(owner.isAdmitted())
        assertEquals(detail, owner.state?.detailRoute)
    }

    @Test fun productionResolverPreservesDetailAndCallerWhenRequiredMediaSyncFails() = runTest(dispatcher) {
        for (series in listOf(false)) {
            val movieId = "00000000-0000-0000-0000-000000000001"
            val seriesId = "00000000-0000-0000-0000-000000000002"
            val libraries = listOf(
                LibraryInfo(movieId, "Movies", LibraryKind.Movies),
                LibraryInfo(seriesId, "Series", LibraryKind.Series),
            )
            com.ferrex.android.core.contentaccess.verifiedTestScope("http://server", "user", libraries.map { it.id })
            clock = System.currentTimeMillis()
            authorities.value = ContentAccessAuthority.state.value
            sessions.value = authenticated
            val route = detail.copy(libraryId = if (series) seriesId else movieId,
                mediaType = if (series) BrowseMediaType.Series else BrowseMediaType.Movie)
            val candidate = candidate().copy(identity = identity.copy(serverId = authorities.value.snapshot!!.serverId),
                movieLibraryId = movieId, detail = MediaRoutePersistence.encode(route),
                collections = listOf(PhoneCollectionFrame("collection", "old-frame", MediaRoutePersistence.encode(route), "Libraries")))
            val saved = handle(candidate)
            val original = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
            var fail = true
            var movieSyncs = 0
            var seriesSyncs = 0
            val transport = object : LibrarySyncTransport {
                override suspend fun fetchLibraries() = LibrarySyncResult.Success(libraryBytes(libraries))
                override suspend fun syncMovieBatches(libraryId: String, cachedVersions: Map<Int, Long>): LibrarySyncResult<MovieBatchSyncPlan> {
                    movieSyncs++
                    return if (fail && !series && movieSyncs >= 1) LibrarySyncResult.Failure(LibrarySyncFailure.Network("required movie sync offline"))
                    else LibrarySyncResult.Success(MovieBatchSyncPlan(emptyList(), emptyList(), emptyMap()))
                }
                override suspend fun fetchMovieBatch(libraryId: String, batchId: Int): LibrarySyncResult<ByteArray> = error("No batches in this fixture")
                override suspend fun syncSeriesBundles(libraryId: String, cachedVersions: Map<String, Long>): LibrarySyncResult<SeriesBundleSyncPlan> {
                    seriesSyncs++
                    return if (fail) LibrarySyncResult.Failure(LibrarySyncFailure.Network("required series sync offline"))
                    else LibrarySyncResult.Success(SeriesBundleSyncPlan(emptyList(), emptyList(), emptyMap()))
                }
                override suspend fun fetchSeriesBundles(libraryId: String, seriesIds: List<String>): LibrarySyncResult<ByteArray> = error("No bundles in this fixture")
            }
            val directory = java.nio.file.Files.createTempDirectory("phone-restore-test").toFile()
            try {
                val repository = LibraryRepository(transport,
                    LibraryDiskCache(directory), dispatcher)
                val owner = owner(saved, resolve = PhoneShellViewModel.resolver(repository))
                runCurrent()
                assertTrue(movieSyncs >= 1)
                if (series) assertEquals(1, seriesSyncs)
                assertTrue(owner.hasPendingRestore)
                assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
                fail = false
                owner.retryAdmission()
                runCurrent()
                assertFalse(owner.hasPendingRestore)
                assertNull(owner.state?.detail) // Only the successful complete empty sync proves removal.
                assertNull(owner.state?.collections?.single()?.callerDetail)
                owners.clear()
            } finally {
                directory.deleteRecursively()
                ContentAccessAuthority.revoke()
            }
        }
    }

    @Test fun productionRestoreKeepsPermittedSeriesRouteForTargetedHydrationWithoutBulkArchiveSync() = runTest(dispatcher) {
        val id = "00000000-0000-0000-0000-000000000002"
        val library = LibraryInfo(id, "Series", LibraryKind.Series)
        com.ferrex.android.core.contentaccess.verifiedTestScope("http://server", "user", listOf(id))
        clock = System.currentTimeMillis()
        authorities.value = ContentAccessAuthority.state.value
        sessions.value = authenticated
        val route = detail.copy(libraryId = id, mediaType = BrowseMediaType.Series)
        val candidate = candidate().copy(identity = identity.copy(serverId = authorities.value.snapshot!!.serverId), tab = HomeLibraryTab.Series.name,
            movieLibraryId = null, seriesLibraryId = id, detail = MediaRoutePersistence.encode(route))
        val transport = object : LibrarySyncTransport {
            override suspend fun fetchLibraries() = LibrarySyncResult.Success(libraryBytes(listOf(library)))
            override suspend fun syncMovieBatches(libraryId: String, cachedVersions: Map<Int, Long>): LibrarySyncResult<MovieBatchSyncPlan> = error("No movie read")
            override suspend fun fetchMovieBatch(libraryId: String, batchId: Int): LibrarySyncResult<ByteArray> = error("No movie archive read")
            override suspend fun syncSeriesBundles(libraryId: String, cachedVersions: Map<String, Long>): LibrarySyncResult<SeriesBundleSyncPlan> = error("No bulk Series sync for restored route")
            override suspend fun fetchSeriesBundles(libraryId: String, seriesIds: List<String>): LibrarySyncResult<ByteArray> = error("No bulk archive priming")
        }
        val directory = java.nio.file.Files.createTempDirectory("phone-series-restore").toFile()
        try {
            val repository = LibraryRepository(transport, LibraryDiskCache(directory), dispatcher)
            val owner = owner(handle(candidate), resolve = PhoneShellViewModel.resolver(repository))
            runCurrent()
            assertFalse(owner.hasPendingRestore)
            assertEquals(route, owner.state!!.detailRoute)
            assertEquals(id, owner.state!!.selectedLibraryId)
        } finally { directory.deleteRecursively(); ContentAccessAuthority.revoke() }
    }

    @Test fun collectionAdmissionAndTransientReadFailuresCannotEraseCallerOrAnchor() = runTest(dispatcher) {
        val frame = PhoneCollectionFrame("collection", "old-navigation", MediaRoutePersistence.encode(detail), "Libraries")
        val anchor = PhoneViewport("collection:old-navigation:Wide", "member", 7, 29)
        val saved = handle(candidate().copy(collections = listOf(frame), viewports = listOf(anchor)))
        val original = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        var admissionFails = true
        val owner = owner(saved) { _, value -> if (admissionFails) null else value }
        authorize()
        runCurrent()
        var directoryFails = true
        var inspectionFails = true
        var inspections = 0
        val transport = object : CollectionTransport {
            override suspend fun destinations(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> =
                if (directoryFails) ApiResult.NetworkError("offline") else ApiResult.Success(listOf(
                    CollectionSummary(CollectionIdentity("collection"), "Verified title", "static",
                        CollectionOwner("user", "user"), CollectionVersion(1))))
            override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
                inspections++
                return if (inspectionFails) ApiResult.NetworkError("offline") else
                    ApiResult.Success(CollectionSnapshot(collectionId, emptyList(), 1))
            }
            override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = error("Restoration must not Save")
            override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("Restoration must not Undo")
        }
        val controller = CollectionSaveController(transport, backgroundScope, clock = collectionSaveTestClock)
        val binding = owner.actionBinding()!!
        controller.bind(CollectionAuthority("http://server", "user", "runtime", binding.grantKey, binding.epoch))
        assertFalse(owner.restoreCollections(controller))
        owner.recordCollections(emptyList())
        assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        admissionFails = false
        val beforeGeneration = owner.admissionGeneration
        owner.retryAdmission()
        runCurrent()
        assertTrue(owner.admissionGeneration > beforeGeneration)
        val originalEnvelope = PhoneShellRestoreEnvelope.decode(original)!!
        assertTrue(originalEnvelope.layoutVisits.isEmpty())
        val admittedBytes = saved.get<String>(PhoneShellRestoreEnvelope.KEY)!!
        val admittedEnvelope = PhoneShellRestoreEnvelope.decode(admittedBytes)!!
        assertEquals(listOf(
            PhoneLayoutVisit("browse:${originalEnvelope.browseVisit}", LayoutView.Browse, LayoutChoice.Posters),
            PhoneLayoutVisit("collection:${frame.navigationId}", LayoutView.Collections, LayoutChoice.Wide),
        ), admittedEnvelope.layoutVisits)
        // Admission may migrate captured visit modes, but no identity, caller, frame or viewport.
        assertEquals(originalEnvelope, admittedEnvelope.copy(layoutVisits = originalEnvelope.layoutVisits))
        assertEquals(original, PhoneShellRestoreEnvelope.encode(admittedEnvelope.copy(layoutVisits = emptyList())))
        assertEquals(listOf(frame), admittedEnvelope.collections)
        assertEquals(listOf(anchor), admittedEnvelope.viewports)
        val restore = async { owner.restoreCollections(controller) }
        runCurrent()
        assertFalse(restore.isCompleted)
        owner.recordCollections(emptyList())
        owner.recordViewport(anchor.copy(index = 0, offset = 0))
        assertEquals(admittedBytes, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        directoryFails = false
        controller.loadDirectory()
        runCurrent()
        assertEquals(1, inspections)
        assertFalse(restore.isCompleted)
        assertTrue(owner.collectionsPending)
        owner.recordCollections(emptyList())
        assertEquals(admittedBytes, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        inspectionFails = false
        controller.refreshInspection()
        runCurrent()
        assertTrue(restore.await())
        val restored = owner.state!!.collections.single()
        assertEquals(frame.callerDetail, restored.callerDetail)
        assertEquals(anchor.copy(key = "collection:${restored.navigationId}:Wide"), owner.viewport("collection:${restored.navigationId}:Wide"))
        assertFalse(owner.collectionsPending)
        assertEquals(detail, controller.state.value.inspection!!.caller.route)
        // Revalidate a retained nested stack without duplicating its inspections or callers.
        controller.inspect("collection", "Verified title", CollectionCaller(detail, "Libraries"))
        runCurrent()
        val stack = controller.state.value.inspectionParents + listOfNotNull(controller.state.value.inspection)
        owner.recordCollections(stack.map { PhoneCollectionFrame(it.collectionId, it.navigationId,
            it.caller.route?.let(MediaRoutePersistence::encode), it.caller.surfaceKey) })
        val readsBefore = inspections
        owner.retryAdmission()
        runCurrent()
        assertTrue(owner.restoreCollections(controller))
        assertEquals(2, owner.state!!.collections.size)
        assertEquals(readsBefore, inspections)
    }

    private fun libraryBytes(libraries: List<LibraryInfo>): ByteArray {
        val builder = com.google.flatbuffers.FlatBufferBuilder(256)
        val offsets = libraries.map { library ->
            val name = builder.createString(library.name)
            val id = java.util.UUID.fromString(library.id)
            ferrex.library.Library.startLibrary(builder)
            ferrex.library.Library.addName(builder, name)
            ferrex.library.Library.addLibraryType(builder, if (library.kind == LibraryKind.Series) ferrex.common.LibraryType.Series else ferrex.common.LibraryType.Movies)
            ferrex.library.Library.addId(builder, id.toFlatBufferUuid(builder))
            ferrex.library.Library.endLibrary(builder)
        }.toIntArray()
        builder.finish(ferrex.library.LibraryList.createLibraryList(builder, ferrex.library.LibraryList.createItemsVector(builder, offsets)))
        return builder.sizedByteArray()
    }

    @Test fun corruptAndOversizeStateCannotBecomeExecutableOrUnboundedState() {
        assertNull(PhoneShellRestoreEnvelope.decode("{}"))
        assertNull(PhoneShellRestoreEnvelope.decode("x".repeat(PhoneShellRestoreEnvelope.MAX_BYTES + 1)))
        // I5: Rust refuses another format version; the stored text is Base64 of its bytes.
        val bytes = java.util.Base64.getDecoder().decode(PhoneShellRestoreEnvelope.encode(candidate()))
        bytes[4] = 2
        assertNull(PhoneShellRestoreEnvelope.decode(java.util.Base64.getEncoder().encodeToString(bytes)))
        val bounded = candidate().copy(viewports = (0..100).map { PhoneViewport("key-$it", index = it) },
            libraries = (0..30).map { PhoneLibraryView("library-$it", "Movies") })
        val restored = PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(bounded))!!
        assertEquals(32, restored.viewports.size)
        assertEquals(16, restored.libraries.size)
    }
}
