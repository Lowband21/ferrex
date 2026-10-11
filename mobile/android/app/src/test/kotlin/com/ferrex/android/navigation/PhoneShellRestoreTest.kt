package com.ferrex.android.navigation

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.library.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.Assert.*
import java.time.Instant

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
    private fun owner(handle: SavedStateHandle, resolve: suspend (RouteRestoreBinding, PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope? = { _, it -> it }): PhoneShellViewModel =
        PhoneShellViewModel(handle, sessions, authorities, resolve) { clock }.also { owners.put("owner", it) }
    private fun handle(value: PhoneShellRestoreEnvelope = candidate()) = SavedStateHandle(mapOf(PhoneShellRestoreEnvelope.KEY to PhoneShellRestoreEnvelope.encode(value)))
    private fun authorize() {
        sessions.value = authenticated
        authorities.value = ContentAccessState("http://server", "user", grant, 1)
    }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun close() { owners.clear(); Dispatchers.resetMain() }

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
        assertFalse(saved.get<String>(PhoneShellRestoreEnvelope.KEY).orEmpty().contains("movie"))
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

    @Test fun productionResolverPreservesDetailAndCallerWhenRequiredMediaSyncFails() = runTest(dispatcher) {
        for (series in listOf(false, true)) {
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
                    return if (fail && !series && movieSyncs > 1) LibrarySyncResult.Failure(LibrarySyncFailure.Network("required movie sync offline"))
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
                val owner = owner(saved, PhoneShellViewModel.resolver(repository))
                runCurrent()
                assertTrue(movieSyncs >= 2)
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
        val controller = CollectionSaveController(transport, backgroundScope)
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
        val restore = async { owner.restoreCollections(controller) }
        runCurrent()
        assertFalse(restore.isCompleted)
        owner.recordCollections(emptyList())
        owner.recordViewport(anchor.copy(index = 0, offset = 0))
        assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
        directoryFails = false
        controller.loadDirectory()
        runCurrent()
        assertEquals(1, inspections)
        assertFalse(restore.isCompleted)
        assertTrue(owner.collectionsPending)
        owner.recordCollections(emptyList())
        assertEquals(original, saved.get<String>(PhoneShellRestoreEnvelope.KEY))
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
        assertNull(PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(candidate().copy(version = 2))))
        val bounded = candidate().copy(viewports = (0..100).map { PhoneViewport("key-$it", index = it) },
            libraries = (0..30).map { PhoneLibraryView("library-$it", "Movies") })
        val restored = PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(bounded))!!
        assertEquals(32, restored.viewports.size)
        assertEquals(16, restored.libraries.size)
    }
}
