package com.ferrex.android.core.playback

import com.ferrex.android.core.api.*
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmLanguages
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmScreen
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import java.time.Instant
import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.Collections
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewModelScope
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

@OptIn(ExperimentalCoroutinesApi::class)
class PlaybackSessionDispatchTest {
    private val server = MockWebServer()
    private val other = MockWebServer()
    private val auth = AuthInterceptor()
    private val sessions = MutableStateFlow<SignedInSession?>(null)
    private var logins = 0uL
    private val authorities = MutableStateFlow(ContentAccessState())
    private val movieId = "10000000-0000-4000-8000-000000000001"
    private val fileId = "20000000-0000-4000-8000-000000000001"
    private val libraryId = "30000000-0000-4000-8000-000000000001"
    private val source = MediaRouteArgs(BrowseMediaType.Movie, movieId, libraryId, BrowseSourceSurface.LibraryGrid)
    private val route = PlaybackRouteContract(fileId, movieId, BrowseMediaType.Movie, null, true, source.toRouteString())
    private var now = 1000L
    private var invalidated = 0
    private var committed = 0
    private val metadata = mutableListOf<PlaybackTargetAdmission>()
    private val grant = ContentAccessSnapshot("user", "server", 1, 1, listOf(libraryId),
        Instant.ofEpochMilli(0).toString(), Instant.ofEpochMilli(10000).toString())

    @Before fun setup() { server.start(); other.start(); login(server.url("/").toString(), "old", "login") }
    @After fun close() { server.shutdown(); other.shutdown() }
    private fun login(url: String, token: String, generation: String) {
        auth.beginAuthOperation(url); auth.setAccessToken(token)
        sessions.value = testSession(url, CurrentUser("user", "name"), ++logins, loginGeneration = generation)
        authorities.value = ContentAccessState(url.trimEnd('/'), "user", grant, authorities.value.epoch + 1)
        // This dispatch fixture supplies a fresh authorized Details read after each login.
        metadata.forEach(::retainMetadata)
    }
    private fun authority() = RouteRestoreBinding.current(sessions.value, authorities.value)?.let { LibraryIndexBinding(it, 1, 1) }
    private fun retainMetadata(targets: PlaybackTargetAdmission) {
        authority()?.let { targets.retain(it, DetailLoadResult.Movie(source, MovieDetail(movieId, libraryId, "Fixture", null, null,
            null, null, null, null, emptyList(), null, null, null, fileId, null, DetailImageSet()))) }
    }
    private fun dependencies(scope: CoroutineScope, dispatcher: CoroutineDispatcher, pauses: List<Long> = emptyList()): PlaybackSessionDependencies {
        val targets = PlaybackTargetAdmission(::authority, { LibraryRepositoryState() }, object : CollectionOccurrenceResolver {
            override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = error("No metadata IO in dispatch tests")
        })
        metadata += targets
        retainMetadata(targets)
        // A refusal is reported with the credential it answered; only a current one counts (the host's rule, D6).
        return PlaybackSessionDependencies(sessions, authorities, auth, scope, { credential, status ->
            if (status in setOf(401, 403) && auth.isCurrent(credential)) invalidated++ }, { committed++ }, dispatcher, { now }, targets, pauses)
    }
    private fun ticketResponse() = MockResponse().setBody("""{"status":"success","data":{"access_token":"ticket","expires_in":100}}""")

    @Test fun storyPinsThePlayingFileLoginAndContentGrant() = kotlinx.coroutines.runBlocking {
        val owner = dependencies(this, Dispatchers.IO)
        val story = requireNotNull(owner.story(route))
        server.enqueue(MockResponse().setBody(
            """{"status":"success","data":{"file_id":"$fileId","revision":"cut","enabled":false,"can_manage":true}}"""))
        assertFalse(story.source().enabled)
        val request = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))
        assertEquals("/api/v1/story/source/$fileId", request.path)
        assertEquals("Bearer old", request.getHeader("Authorization"))
        authorities.value = authorities.value.copy(epoch = authorities.value.epoch + 1)
        assertFalse(story.current())
        assertTrue(runCatching { story.setEnabled(true) }.isFailure)
        val fresh = requireNotNull(owner.story(route))
        login(other.url("/").toString(), "new", "next")
        assertFalse(fresh.current())
        assertTrue(runCatching { fresh.source() }.isFailure)
        assertEquals(0, other.requestCount)
        assertEquals(1, server.requestCount)
        assertEquals(0, committed)
    }

    /** What is seen once more is read, and nothing else: no place, no viewing, and not for another login. */
    @Test fun aMomentIsReadAgainForTheSameLoginAndToldToNobody() = kotlinx.coroutines.runBlocking {
        val owner = dependencies(this, Dispatchers.IO)
        val viewer = owner.login()
        val excerpt = requireNotNull(owner.excerpt(route))
        server.enqueue(ticketResponse())
        val prepared = (excerpt.open(1_234_000) as ApiResult.Success).data
        assertEquals(1_234_000L, prepared.startPositionMs)
        assertTrue(prepared.streamUrl.endsWith("/api/v1/stream/$fileId?access_token=ticket"))
        assertNull(prepared.episodeSequence)
        val request = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))
        assertEquals("GET /api/v1/stream/$fileId/ticket", "${request.method} ${request.path}")
        assertEquals("Bearer old", request.getHeader("Authorization"))
        assertEquals(1, server.requestCount)
        assertEquals(0, committed)

        // Another grant for the same login: this one is over, and whoever still sits there can ask for the next.
        authorities.value = authorities.value.copy(epoch = authorities.value.epoch + 1)
        assertFalse(excerpt.current())
        assertTrue(viewer())
        assertTrue(excerpt.open(0) !is ApiResult.Success)
        val fresh = requireNotNull(owner.excerpt(route))
        login(other.url("/").toString(), "new", "next")
        assertFalse(fresh.current())
        assertFalse(viewer())
        assertNull(fresh.calls(FilmPlaybackHandle(fileId).request(FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u), FilmLanguages(null, null, null), 0u)))
        assertTrue(fresh.open(0) !is ApiResult.Success)
        assertEquals(1, server.requestCount)
        assertEquals(0, other.requestCount)
        val next = owner.login()
        assertTrue(next())
        owner.close()
        assertFalse(next())
        assertNull(owner.excerpt(route))
    }

    @Test fun aFilmIsAskedForWithTheLoginThatPlaybackWasAdmittedWith() = runTest {
        val bound = dependencies(this, StandardTestDispatcher(testScheduler)).bind(route)!!
        val request = FilmPlaybackHandle(fileId).request(FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u), FilmLanguages(null, null, null), 0u)
        server.enqueue(MockResponse())
        bound.filmCalls(request)!!.execute().close()
        val sent = server.takeRequest()
        assertEquals("POST /api/v1/stream/$fileId/playback", "${sent.method} ${sent.path}")
        assertEquals("Bearer old", sent.getHeader("Authorization"))
        login(other.url("/").toString(), "new", "another login")
        assertNull(bound.filmCalls(request))
    }

    @Test fun promotedFollowerConsumesItsOriginalTerminalReceiptExactlyOnce() = runTest {
        val dependencies = dependencies(this, StandardTestDispatcher(testScheduler))
        var follower = true
        var advanced = 0
        dependencies.captureQueueEof = { _, _ -> if (follower) null else
            PlaybackQueueEofCapture(advance = { advanced++; true }, failed = { fail("Original receipt should succeed") }) }
        server.enqueue(MockResponse().setResponseCode(204))
        val bound = dependencies.bind(route)!!
        bound.ended(100_000, 100_000)
        runCurrent()
        assertEquals(0, advanced)
        follower = false
        assertTrue(bound.resumeEnded())
        runCurrent()
        assertEquals(1, advanced)
        assertFalse(bound.resumeEnded())
        assertEquals(1, server.requestCount)
    }

    @Test fun nativeEofWithoutDurationContinuesWithoutInventingProgress() = runTest {
        val dependencies = dependencies(this, StandardTestDispatcher(testScheduler))
        var continued = 0
        dependencies.captureQueueEof = { _, current ->
            PlaybackQueueEofCapture(advance = { assertTrue(current()); continued++; true }, failed = { fail("No progress was submitted") })
        }
        dependencies.bind(route)!!.ended(0, 0)
        runCurrent()
        assertEquals(1, continued)
        assertEquals(0, server.requestCount)
    }

    @Test fun uncertainEofReceiptRunsFailureWithoutReplayingItsOriginalWrite() = runBlocking {
        val process = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val dependencies = dependencies(process, Dispatchers.IO)
            val failed = CompletableDeferred<Unit>()
            dependencies.captureQueueEof = { _, _ ->
                PlaybackQueueEofCapture(advance = { fail("Uncertain progress cannot advance"); false }, failed = { failed.complete(Unit) })
            }
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            dependencies.bind(route)!!.ended(100_000, 100_000)
            withTimeout(7_000) { failed.await() }
            assertTrue(dependencies.bind(route)!!.progress!!.reportProgress(route, 2.0, 100.0) is ApiResult.NetworkError)
            assertEquals(1, server.requestCount)
        } finally { process.cancel() }
    }

    @Test fun whatFollowsATitleWaitsForAServerThatRestarts() = runBlocking {
        val process = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val dependencies = dependencies(process, Dispatchers.IO, List(50) { 20L })
            val advanced = CompletableDeferred<Unit>()
            dependencies.captureQueueEof = { _, _ ->
                PlaybackQueueEofCapture(advance = { advanced.complete(Unit) }, failed = { fail("The server came back") }, waits = { true })
            }
            val bound = dependencies.bind(route)!!
            // The report before the end was lost, and then there was nothing but a proxy.
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            server.enqueue(MockResponse().setResponseCode(502))
            server.enqueue(MockResponse().setResponseCode(204))
            server.enqueue(MockResponse().setResponseCode(503))
            server.enqueue(MockResponse().setResponseCode(204))
            val report = async { bound.progress!!.reportProgress(route, 90.0, 100.0) }
            withContext(Dispatchers.IO) { assertNotNull(server.takeRequest(2, TimeUnit.SECONDS)) }
            bound.ended(100_000, 100_000)
            withTimeout(7_000) { advanced.await() }
            assertTrue(report.await() is ApiResult.Success)
            val later = List(4) { server.takeRequest().body.readUtf8() }
            assertEquals("The lost report again, then the end", listOf(later[0], later[0], later[2], later[2]), later)
            assertTrue(later[2].contains("100.0")); assertFalse(later[0] == later[2])
            assertEquals(5, server.requestCount)
        } finally { process.cancel() }
    }

    @Test fun nobodyHasToLookAtAnEndThatTheServerDoesNotAnswer() = runTest {
        val dependencies = dependencies(this, Dispatchers.IO, List(50) { 1_000L })
        var failed = 0
        dependencies.captureQueueEof = { _, _ -> PlaybackQueueEofCapture(advance = { fail("No receipt"); false }, failed = { failed++ }, waits = { false }) }
        repeat(60) { server.enqueue(MockResponse().setResponseCode(503)) }
        dependencies.bind(route)!!.ended(100_000, 100_000)
        advanceTimeBy(3_100)
        assertEquals(1, failed)
        advanceUntilIdle()
        assertEquals(1, failed)
    }

    @Test fun queuedTicketResumeAndProgressCannotBorrowReplacementLoginOrOrigin() = runTest {
        for (replacementUrl in listOf(server.url("/").toString(), other.url("/").toString())) {
            for (operation in listOf("ticket", "resume", "progress")) {
                login(server.url("/").toString(), "old", "initial-$operation")
                val dispatcher = StandardTestDispatcher(testScheduler)
                val bound = dependencies(this, dispatcher).bind(route)!!
                // UNDISTPATCHED reaches the concrete adapter's IO hop after capturing the old bearer.
                val pending = async(start = CoroutineStart.UNDISPATCHED) {
                    when (operation) {
                        "ticket" -> bound.ticket!!.fetchTicket("file")
                        "resume" -> bound.resume!!.fetchResumeProgress("movie")
                        else -> bound.progress!!.reportProgress(route, 12.0, 100.0)
                    }
                }
                login(replacementUrl, "replacement-secret", "replacement-$operation")
                runCurrent()
                assertFalse(pending.await() is ApiResult.Success)
                assertEquals(0, server.requestCount)
                assertEquals(0, other.requestCount)
                assertFalse(bound.isCurrent())
            }
        }
    }

    @Test fun freshSameLoginDispatchUsesRefreshedBearerButQueuedDispatchKeepsItsCapturedBearer() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bound = dependencies(this, dispatcher).bind(route)!!
        server.enqueue(ticketResponse()); server.enqueue(ticketResponse())
        val queued = async(start = CoroutineStart.UNDISPATCHED) { bound.ticket!!.fetchTicket("file") }
        assertTrue(auth.setRefreshedAccessToken("fresh", auth.sessionEpoch))
        runCurrent()
        assertTrue(queued.await() is ApiResult.Success)
        assertEquals("Bearer old", server.takeRequest().getHeader("Authorization"))
        assertTrue(bound.ticket!!.fetchTicket("file") is ApiResult.Success)
        assertEquals("Bearer fresh", server.takeRequest().getHeader("Authorization"))
        assertTrue(bound.streamUrl!!.streamUrl("file", PlaybackTicket("ticket", 100)).startsWith(server.url("/").toString()))
    }

    @Test fun delayedHttpCompletionCannotPublishAcrossRevocation() = runTest {
        server.enqueue(ticketResponse().setBodyDelay(250, TimeUnit.MILLISECONDS))
        val bound = dependencies(this, Dispatchers.IO).bind(route)!!
        val pending = async { bound.ticket!!.fetchTicket("file") }
        withContext(Dispatchers.IO) { assertNotNull(server.takeRequest(2, TimeUnit.SECONDS)) }
        login(other.url("/").toString(), "new", "new-login")
        assertFalse(pending.await() is ApiResult.Success)
        assertEquals(0, other.requestCount)
    }

    @Test fun normalTerminalFlushOutlivesViewJobButRevokedFlushSendsNothing() = runTest {
        val processJob = SupervisorJob()
        val process = CoroutineScope(processJob + StandardTestDispatcher(testScheduler))
        try {
            val bound = dependencies(process, StandardTestDispatcher(testScheduler)).bind(route)!!
            server.enqueue(MockResponse().setResponseCode(204))
            bound.flush(12000, 100000); runCurrent()
            assertEquals("POST", server.takeRequest().method)
            assertEquals(1, committed)
            login(other.url("/").toString(), "new", "replacement")
            bound.flush(20000, 100000); runCurrent()
            assertEquals(1, server.requestCount)
            assertEquals(0, other.requestCount)
            assertEquals(1, committed)
        } finally { process.cancel() }
    }

    @Test fun progressLostAcknowledgementAndRedirectAreNeverReplayed() = runTest {
        val bound = dependencies(this, Dispatchers.IO).bind(route)!!
        server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
        assertFalse(bound.progress!!.reportProgress(route, 12.0, 100.0) is ApiResult.Success)
        assertEquals(1, server.requestCount)
        server.enqueue(MockResponse().setResponseCode(307).setHeader("Location", other.url("/redirect")))
        assertTrue(dependencies(this, Dispatchers.IO).bind(route)!!.ticket!!.fetchTicket("file") is ApiResult.HttpError)
        assertEquals(2, server.requestCount)
        assertEquals(0, other.requestCount)
    }

    @Test fun expiredOrUnpermittedSourceCannotBindOrDispatch() = runTest {
        val bound = dependencies(this, StandardTestDispatcher(testScheduler)).bind(route)!!
        // A lapsed grant is published as none (the lifecycle ends Ready at its lapse).
        val granted = authorities.value
        authorities.value = granted.copy(snapshot = null)
        assertNull(dependencies(this, Dispatchers.IO).bind(route))
        assertFalse(bound.ticket!!.fetchTicket("file") is ApiResult.Success)
        authorities.value = granted.copy(snapshot = grant.copy(permittedLibraryIds = emptyList()))
        assertNull(dependencies(this, Dispatchers.IO).bind(route))
        assertEquals(0, server.requestCount)
    }

    @Test fun processGraphDisposalImmediatelyFencesCapturedDispatchAndFlush() = runTest {
        val dependencies = dependencies(this, StandardTestDispatcher(testScheduler))
        val bound = dependencies.bind(route)!!
        dependencies.close()
        assertFalse(bound.isCurrent())
        assertNull(dependencies.bind(route))
        assertTrue(bound.ticket!!.fetchTicket("file") is ApiResult.HttpError)
        assertTrue(bound.resume!!.fetchResumeProgress("movie") is ApiResult.HttpError)
        assertTrue(bound.progress!!.reportProgress(route, 20.0, 100.0) is ApiResult.HttpError)
        bound.flush(20000, 100000)
        runCurrent()
        assertEquals(0, server.requestCount)
    }

    @Test fun blockedOldReportCannotBeOvertakenByEndedBackReplacementOrReplay() = runBlocking {
        for (transition in listOf("back", "ended", "replacement", "replay")) {
            withHttpOwner(transition) { owner, players, _, main ->
                val entered = CountDownLatch(1)
                val release = CountDownLatch(1)
                val expected = when (transition) {
                    "back" -> listOf(12.0, 40.0)
                    "ended" -> listOf(12.0, 100.0)
                    "replacement" -> listOf(12.0, 40.0, 8.0)
                    else -> listOf(12.0, 100.0, 25.0)
                }
                val completed = CountDownLatch(expected.size)
                val positions = Collections.synchronizedList(mutableListOf<Double>())
                server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        if (request.path!!.endsWith("/ticket")) return ticketResponse()
                        val position = Json.parseToJsonElement(request.body.readUtf8())
                            .jsonObject.getValue("position").jsonPrimitive.content.toDouble()
                        val first = positions.isEmpty()
                        positions.add(position)
                        if (first) {
                            entered.countDown()
                            check(release.await(3, TimeUnit.SECONDS))
                        }
                        completed.countDown()
                        return MockResponse().setResponseCode(204)
                    }
                }
                val testRoute = route
                try {
                    withContext(main) {
                        assertTrue(owner.launch(testRoute))
                        owner.state.first { it is PlaybackPlayerState.Ready }
                        players.single().position = 12000
                        players.single().events.paused()
                    }
                    assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
                    withContext(main) {
                        val player = players.single()
                        player.position = 15000
                        player.events.paused()
                        player.position = 20000
                        player.events.paused() // Both unsent positions may be superseded by the terminal.
                        player.position = 40000
                        when (transition) {
                            "back" -> owner.finish()
                            "ended" -> {
                                player.position = player.durationMs // Actual EOF sample; the test exercises write ordering.
                                player.events.ended()
                                owner.finish()
                                owner.finish()
                            }
                            "replacement" -> {
                                assertTrue(owner.launch(testRoute))
                                owner.state.first { it is PlaybackPlayerState.Ready }
                                players.last().position = 5000
                                players.last().events.paused()
                                players.last().position = 8000
                                owner.finish()
                            }
                            "replay" -> {
                                player.position = player.durationMs
                                player.events.ended()
                                player.position = 20000
                                player.events.activity()
                                player.events.paused()
                                player.position = 25000
                                owner.finish()
                            }
                        }
                    }
                    delay(100)
                    assertEquals(listOf(12.0), positions.toList())
                    release.countDown()
                    assertTrue(withContext(Dispatchers.IO) { completed.await(2, TimeUnit.SECONDS) })
                    assertEquals(expected, positions.toList())
                    assertTrue(players.all { it.releases == 1 })
                } finally {
                    release.countDown()
                }
            }
        }
    }

    @Test fun blockedOldReportRetainsItsBearerAndQueuedOldTerminalCannotUseReplacementLogin() = runBlocking {
        withHttpOwner("authority") { owner, players, _, main ->
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            val completed = CountDownLatch(2)
            val writes = Collections.synchronizedList(mutableListOf<Pair<Double, String?>>())
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.path!!.endsWith("/ticket")) return ticketResponse()
                    val position = Json.parseToJsonElement(request.body.readUtf8())
                        .jsonObject.getValue("position").jsonPrimitive.content.toDouble()
                    val first = writes.isEmpty()
                    writes.add(position to request.getHeader("Authorization"))
                    if (first) {
                        entered.countDown()
                        check(release.await(3, TimeUnit.SECONDS))
                    }
                    completed.countDown()
                    return MockResponse().setResponseCode(204)
                }
            }
            try {
                withContext(main) {
                    owner.launch(route)
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.single().position = 12000
                    players.single().events.paused()
                }
                assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
                withContext(main) {
                    players.single().position = 40000
                    owner.finish()
                    login(server.url("/").toString(), "replacement", "replacement")
                    owner.launch(route, expectedSessionKey = sessions.value!!.sessionKey)
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.last().position = 60000
                    players.last().events.paused()
                }
                delay(100)
                assertEquals(1, writes.size)
                release.countDown()
                assertTrue(withContext(Dispatchers.IO) { completed.await(2, TimeUnit.SECONDS) })
                assertEquals(listOf(12.0 to "Bearer old", 60.0 to "Bearer replacement"), writes.toList())
                withContext(main) { owner.finish(authorized = false) }
            } finally {
                release.countDown()
            }
        }
    }

    @Test fun lostOldAcknowledgementFencesQueuedTerminalAndLaterLaunchesWithoutReplay() = runBlocking {
        withHttpOwner("uncertain") { owner, players, dependencies, main ->
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            val writes = java.util.concurrent.atomic.AtomicInteger()
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    if (request.path!!.endsWith("/ticket")) return ticketResponse()
                    writes.incrementAndGet()
                    entered.countDown()
                    check(release.await(3, TimeUnit.SECONDS))
                    return MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
                }
            }
            try {
                withContext(main) {
                    owner.launch(route)
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.single().position = 12000
                    players.single().events.paused()
                }
                assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
                withContext(main) {
                    players.single().events.ended()
                    owner.finish()
                }
                release.countDown()
                // This shares the real process queue with the consumed owner. Waiting proves the
                // unknown outcome was classified before we assert that no later POST escaped.
                val result = dependencies.bind(route)!!.progress!!.reportProgress(route, 30.0, 100.0)
                assertTrue(result is ApiResult.NetworkError)
                assertTrue((result as ApiResult.NetworkError).message.contains("uncertain"))
                withContext(main) {
                    login(server.url("/").toString(), "replacement", "unknown-replacement")
                    owner.launch(route, expectedSessionKey = sessions.value!!.sessionKey)
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.last().position = 8000
                    owner.finish()
                }
                assertTrue(dependencies.bind(route)!!.progress!!.reportProgress(route, 9.0, 100.0) is ApiResult.NetworkError)
                assertEquals(1, writes.get())
            } finally {
                release.countDown()
            }
        }
    }

    @Test fun definitiveProgressAuthRejectionsInvalidateTheOriginatingOwner() = runBlocking {
        for (status in listOf(401, 403)) {
            login(server.url("/").toString(), "old", "origin-$status")
            withHttpOwner("auth-rejection-$status") { owner, players, dependencies, main ->
                val writes = Collections.synchronizedList(mutableListOf<Pair<Double, String?>>())
                server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        if (request.path!!.endsWith("/ticket")) return ticketResponse()
                        val position = Json.parseToJsonElement(request.body.readUtf8())
                            .jsonObject.getValue("position").jsonPrimitive.content.toDouble()
                        writes.add(position to request.getHeader("Authorization"))
                        return MockResponse().setResponseCode(if (writes.size == 1) status else 204)
                    }
                }
                withContext(main) {
                    val previousInvalidations = invalidated
                    assertTrue(owner.launch(route))
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.single().position = 12000
                    players.single().events.paused()
                    withTimeout(2000) {
                        // The HTTP refusal callback is not the native retirement acknowledgement.
                        while (invalidated == previousInvalidations || owner.activeRoute != null) delay(10)
                    }
                    assertEquals(previousInvalidations + 1, invalidated)
                    assertNull(owner.activeRoute)
                    assertEquals(1, players.single().releases)
                    owner.finish()
                    players.single().events.paused()
                }
                assertEquals(listOf(12.0 to "Bearer old"), writes.toList())
                withContext(main) {
                    login(server.url("/").toString(), "replacement", "recovered-$status")
                    assertTrue(owner.launch(route, expectedSessionKey = sessions.value!!.sessionKey))
                    owner.state.first { it is PlaybackPlayerState.Ready }
                    players.last().position = 60000
                    players.last().events.paused()
                }
                // A separate writer waits behind the consumed owner's newly captured position.
                assertTrue(dependencies.bind(route)!!.progress!!.reportProgress(route, 70.0, 100.0) is ApiResult.Success)
                assertEquals(listOf(12.0 to "Bearer old", 60.0 to "Bearer replacement", 70.0 to "Bearer replacement"), writes.toList())
                withContext(main) { owner.finish(authorized = false) }
            }
        }
    }

    @Test fun delayedProgressAuthRejectionsCannotInvalidateAReplacementOwner() = runBlocking {
        for (status in listOf(401, 403)) {
            login(server.url("/").toString(), "old", "origin-$status")
            withHttpOwner("late-auth-rejection-$status") { owner, players, dependencies, main ->
                val entered = CountDownLatch(1)
                val release = CountDownLatch(1)
                val writes = Collections.synchronizedList(mutableListOf<Pair<Double, String?>>())
                server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        if (request.path!!.endsWith("/ticket")) return ticketResponse()
                        val position = Json.parseToJsonElement(request.body.readUtf8())
                            .jsonObject.getValue("position").jsonPrimitive.content.toDouble()
                        writes.add(position to request.getHeader("Authorization"))
                        if (writes.size == 1) {
                            entered.countDown()
                            check(release.await(3, TimeUnit.SECONDS))
                            return MockResponse().setResponseCode(status)
                        }
                        return MockResponse().setResponseCode(204)
                    }
                }
                val previousInvalidations = withContext(main) { invalidated }
                try {
                    withContext(main) {
                        assertTrue(owner.launch(route))
                        owner.state.first { it is PlaybackPlayerState.Ready }
                        players.single().position = 12000
                        players.single().events.paused()
                    }
                    assertTrue(withContext(Dispatchers.IO) { entered.await(2, TimeUnit.SECONDS) })
                    withContext(main) {
                        players.single().position = 40000
                        players.single().events.paused()
                        owner.finish() // Unsent old-binding ordinary/terminal work must be retired.
                        login(server.url("/").toString(), "replacement", "replacement-$status")
                        assertTrue(owner.launch(route, expectedSessionKey = sessions.value!!.sessionKey))
                        owner.state.first { it is PlaybackPlayerState.Ready }
                        players.last().position = 60000
                        players.last().events.paused()
                    }
                    delay(100)
                    assertEquals(listOf(12.0 to "Bearer old"), writes.toList())
                    release.countDown()
                    // Wait behind both consumed-owner submissions in the same process lane.
                    // The replacement retains its own captured bearer and may now save.
                    val queued = dependencies.bind(route)!!.progress!!.reportProgress(route, 70.0, 100.0)
                    assertTrue(queued is ApiResult.Success)
                    withContext(main) {
                        assertEquals(previousInvalidations, invalidated)
                        assertNotNull(owner.activeRoute)
                        assertEquals(1, players.first().releases)
                        assertEquals(0, players.last().releases)
                        owner.finish(authorized = false)
                    }
                    assertEquals(listOf(12.0 to "Bearer old", 60.0 to "Bearer replacement", 70.0 to "Bearer replacement"), writes.toList())
                } finally {
                    release.countDown()
                }
            }
        }
    }

    private suspend fun withHttpOwner(
        name: String,
        block: suspend (PlaybackSessionViewModel, MutableList<HttpPlayer>, PlaybackSessionDependencies, CoroutineDispatcher) -> Unit,
    ) {
        val main = Executors.newSingleThreadExecutor { runnable -> Thread(runnable, "playback-$name") }
            .asCoroutineDispatcher()
        val process = CoroutineScope(SupervisorJob() + main)
        val store = ViewModelStore()
        val players = mutableListOf<HttpPlayer>()
        var ownerJob: Job? = null
        var host: PlaybackSessionHost? = null
        Dispatchers.setMain(main)
        try {
            val dependencies = dependencies(process, Dispatchers.IO)
            val owner = withContext(main) {
                PlaybackSessionViewModel(PlaybackSessionHost(
                    dependencies::bind,
                    combine(sessions, authorities) { session, authority -> session to authority },
                    { HttpPlayer().also(players::add) },
                    ownerScope = process,
                ).also { host = it }).also {
                    store.put("owner", it)
                    ownerJob = it.viewModelScope.coroutineContext[Job]
                }
            }
            withTimeout(10000) { block(owner, players, dependencies, main) }
        } finally {
            withContext(main) { store.clear(); host?.close() }
            ownerJob?.join()
            process.coroutineContext[Job]?.cancelAndJoin()
            Dispatchers.resetMain()
            main.close()
        }
    }

    private class HttpPlayer : SessionPlayer {
        override val media3: androidx.media3.common.Player? = null
        override val durationMs = 100000L
        override var playing = false
            private set
        override val positionMs get() = position
        var position = 0L
        var releases = 0
        lateinit var events: SessionPlayer.Events
        override fun prepare(playback: PreparedPlayback) {
            position = playback.startPositionMs
            // These dispatch tests simulate pause after playback has run.
            playing = playback.playWhenReady
            if (playing) events.activity()
            playing = false
        }
        override fun listen(events: SessionPlayer.Events) { this.events = events }
        override fun release() { releases++ }
    }

}
