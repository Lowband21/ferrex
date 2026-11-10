@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.di.OrdinaryLaunchResult
import com.ferrex.android.core.di.OrdinaryLaunchOrigin
import com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot
import com.ferrex.android.core.di.OrdinaryRootAuthority
import com.ferrex.android.core.di.CompanionRootPublication
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.companion.CompanionAuthority
import com.ferrex.android.core.companion.CompanionHttpBinding
import com.ferrex.android.core.channels.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.MockResponse
import android.app.Application
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.serialization.encodeToString
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhoneRouteStateTest {
    /**
     * S10 on the phone through the controller host: from a scrolled library grid open a title, play
     * it, stop with Back, then Back again. Rust decides every Back (D14) and carries out Stop as
     * StopPlayback; the grid frame returns with the anchor it was left at (I6).
     */
    @Test fun s10BrowseDetailPlayStopBackReturnsToTheSameItemAndViewport() {
        val envelope = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("https://example.test", "user", "login", "server-id")))
        val playback = mutableStateOf<PlaybackRouteContract?>(null)
        val navigation = boundNavigation()
        val routes = phoneRoutes({ envelope.value }, { envelope.value = it(envelope.value).bounded() }, playback, navigation)
        navigation.stopPlayback = { routes.stopPlayback() }
        val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie-7", "library", BrowseSourceSurface.LibraryGrid)
        routes.selectDestination(PhoneShellDestination.Libraries)
        val grid = navigation.view.top.id
        val left = com.ferrex.presentation.core.ViewportAnchor("movie-7", 42u, 18u)
        navigation.anchorOf = { left }

        assertTrue(routes.openDetail(detail))
        navigation.anchorOf = { null }
        val visit = routes.caller
        assertTrue(routes.startPlayback(PlaybackRouteContract("file", detail.mediaId, BrowseMediaType.Movie, 0.0, false, detail.toRouteString()), visit))
        assertNotNull(playback.value)
        assertEquals(com.ferrex.presentation.core.BackAction.CLOSE_PLAYBACK, navigation.view.systemBack)
        navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM) // Stop.
        assertNull(playback.value)
        assertEquals(detail, routes.selectedDetailRoute)
        assertEquals("stop returns to the same Details visit", visit, routes.caller)
        assertEquals(com.ferrex.presentation.core.BackAction.POP_FRAME, navigation.view.systemBack)
        navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM)
        assertNull(routes.selectedDetailRoute)
        assertEquals(PhoneShellDestination.Libraries, routes.selectedDestination)
        assertEquals(grid, navigation.view.top.id)
        assertEquals("the grid returns where it was left", left, navigation.takeAnchor(grid))
        // D14: at the Libraries root Back goes Home, and at Home the system's own Back exits.
        assertEquals(com.ferrex.presentation.core.BackAction.RETURN_HOME, navigation.view.systemBack)
        navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM)
        assertEquals(PhoneShellDestination.Home, routes.selectedDestination)
        assertEquals(com.ferrex.presentation.core.BackAction.EXIT_APP, navigation.view.systemBack)
    }

    /** I2: a player's end ends the layer it was installed under. An older player whose end is read
     * after a newer Play never closes the newer layer: Rust drops the end of a layer no longer open. */
    @Test fun aPlayerEndEndsOnlyTheLayerItWasInstalledUnder() {
        val envelope = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("https://example.test", "user", "login", "server-id")))
        val playback = mutableStateOf<PlaybackRouteContract?>(null)
        val navigation = boundNavigation()
        val routes = phoneRoutes({ envelope.value }, { envelope.value = it(envelope.value).bounded() }, playback, navigation)
        navigation.stopPlayback = { routes.stopPlayback() }
        val first = MediaRouteArgs(BrowseMediaType.Movie, "movie-a", "library", BrowseSourceSurface.LibraryGrid)
        val second = MediaRouteArgs(BrowseMediaType.Movie, "movie-b", "library", BrowseSourceSurface.LibraryGrid)
        fun contract(route: MediaRouteArgs) = PlaybackRouteContract("file", route.mediaId, BrowseMediaType.Movie, 0.0, false, route.toRouteString())
        routes.selectDestination(PhoneShellDestination.Libraries)
        assertTrue(routes.openDetail(first))
        assertTrue(routes.startPlayback(contract(first), routes.caller))
        val a = navigation.playback!!
        assertEquals(a, navigation.installedLayer)
        navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM) // Stop: ClosePlayback.
        assertNull(playback.value)
        val ended = navigation.installedLayer // What the host reads when the first player ended.
        assertEquals(a, ended)
        assertTrue(routes.openDetail(second))
        assertTrue(routes.startPlayback(contract(second), routes.caller))
        val b = navigation.playback!!
        assertNotEquals(a, b)
        navigation.installedPlaybackEnded(ended!!) // The first player's end, handled late.
        assertEquals("the newer layer stays open", b, navigation.playback)
        assertEquals(b, navigation.installedLayer)
        navigation.installedPlaybackEnded(b)
        assertNull(navigation.playback)
        assertEquals(second, routes.selectedDetailRoute)
    }

    /** D15: Play from a card keeps the grid as its caller: it opens no Details visit, and a Play
     * taken there is dropped once another frame is on top or another destination was chosen. */
    @Test fun cardPlayKeepsItsSurfaceAndExpiresWhenTheSurfaceChanges() {
        val envelope = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("https://example.test", "user", "login", "server-id")))
        val playback = mutableStateOf<PlaybackRouteContract?>(null)
        val routes = phoneRoutes({ envelope.value }, { envelope.value = it(envelope.value) }, playback)
        val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
        routes.selectDestination(PhoneShellDestination.Libraries)
        var authorized = true
        val grid = PhoneDetailPlayEntry(routes.caller) { authorized }
        assertTrue(grid.current(routes))
        assertNull(routes.selectedDetailRoute) // Play from the card opened nothing.
        authorized = false
        assertFalse(grid.current(routes))
        authorized = true
        routes.openDetail(detail)
        assertFalse(grid.current(routes)) // Another frame is on top.
        val contract = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 0.0, false, detail.toRouteString())
        assertFalse("a late Play from the grid opens no layer", routes.startPlayback(contract, grid.caller))
        assertNull(playback.value)
        routes.navigation.back(com.ferrex.presentation.core.BackSource.SYSTEM)
        assertTrue(grid.current(routes)) // The same grid visit is on top again.
        routes.selectDestination(PhoneShellDestination.Channels)
        assertFalse(grid.current(routes)) // A destination choice starts a new visit.
    }

    @Test fun lateBeginAfterBackAndEqualDetailReopenCannotInstallWithoutANewPlay() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val directory = Files.createTempDirectory("phone-late-begin-")
        var preparations = 0
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy viewing writer") }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs = 0L
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { preparations++ }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() {}
            }
        })
        try {
            val issuedBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
            val detail = MediaRouteArgs(BrowseMediaType.Movie, issuedBinding.mediaId.id.value, "library", BrowseSourceSurface.LibraryGrid)
            val envelope = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("https://example.test", "user", "login", "server-id")))
            var legacyLaunches = 0
            val routes = PhoneRouteState({ envelope.value }, { envelope.value = it(envelope.value) }, boundNavigation(),
                readPlayback = { host.activeRoute },
                changePlayback = { selected ->
                    if (selected != null) { legacyLaunches++; host.launch(selected) } else host.finish()
                }, playbackAlreadyInstalled = { host.activeRoute == it && host.context != null })
            routes.openDetail(detail)
            val originalToken = routes.caller
            val originalCaller = { routes.isCurrent(originalToken) }
            // TV's retained Detail/tab/library can remain current while another received load installs.
            val tvCaller = { routes.selectedDetailRoute == detail }
            val originating = OrdinaryLaunchOrigin(host)
            val visit = routes.caller
            routes.openDetail(detail) // An equal surface over itself opens nothing; the visit stays.
            assertEquals(visit, routes.caller)
            val response = CompletableDeferred<OrdinaryViewingBinding>()
            var begins = 0
            val owner = OrdinaryPlaybackOwner(host, rxEndpoint(), object : OrdinaryViewingTransport {
                override val scope = rxEndpoint()
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> {
                    begins++
                    return OrdinaryHttpResult.Success(response.await())
                }
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("No viewing installed")
            }, OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), process, changes,
                { true }, { _, _ -> true }, { issued, _ -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/stream", 0, 60)) },
                { 60000 }, {}, {}, { rxId(20) })
            val route = PlaybackRouteContract("file", detail.mediaId, BrowseMediaType.Movie, 0.0, false, detail.toRouteString())
            val delayed = process.async {
                val issued = (owner.begin(route) as OrdinaryStartResult.Issued).playback
                if ((originalCaller() || tvCaller()) && originating.current()) owner.launch(issued)
                issued
            }
            runCurrent()
            assertEquals(1, begins)
            routes.closeDetails()
            routes.openDetail(detail)
            assertEquals(detail, routes.selectedDetailRoute)
            assertNotEquals(visit, routes.caller)
            val receivedBinding = issuedBinding.copy(viewingId = rxId(109), mediaId = MediaId(MediaId.Kind.Movie, rxId(110)), deliveryId = rxId(111))
            val receivedDetail = detail.copy(mediaId = receivedBinding.mediaId.id.value)
            val receivedRoute = PlaybackRouteContract("received-file", receivedDetail.mediaId, BrowseMediaType.Movie, 0.0, false, receivedDetail.toRouteString())
            val receivedOwner = OrdinaryPlaybackOwner(host, rxEndpoint(), object : OrdinaryViewingTransport {
                override val scope = rxEndpoint()
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("Received Prepared must not Begin")
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                    val request = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(body)
                    return OrdinaryHttpResult.Success(OrdinaryViewingReceipt(request.commandId, viewingId, request.eventSequence,
                        request.expectedViewingRevision + 1, 40, 41, false, request.terminal != OrdinaryTerminal.Heartbeat))
                }
            }, OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), process, changes,
                { true }, { _, _ -> true }, { playback, _ -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(playback.route, "https://example.test/received-stream", 0, 60)) },
                { 60000 }, {}, {}, { rxId(120) })
            val beforeAllocation = host.nativeGeneration
            val generation = requireNotNull(host.allocateIdleReceiverRuntime(beforeAllocation) { true })
            val allocated = ReceiverSnapshot(1, ReceiverFence(rxScope().incarnation, rxScope().controlEpoch, generation), 8,
                null, RuntimeState.Idle, null, null, emptyList(), emptyList(), null, null,
                ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
            val permit = ExecutionPermit(rxId(121), rxId(122), "2026-10-14T14:01:00Z", allocated.expected(),
                Action.PlaySelected(StartTarget.OrdinaryMedia(receivedBinding.mediaId, StartIntent.Resume), com.ferrex.android.core.companion.wire.Placement.Now),
                com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(receivedBinding, 17, 0))
            val receiverEnvelope = rxEnvelope().copy(permit = permit, originalJson = connectedJson.encodeToString(permit),
                authorizationJson = connectedJson.encodeToString(AuthorizeCommand("a".repeat(64), allocated)),
                originalExpected = allocated.expected().copy(fence = allocated.fence.copy(localGeneration = beforeAllocation), snapshotSequence = 7))
            val received = (receivedOwner.acceptFreshPrepared(receiverEnvelope, receivedRoute) as OrdinaryStartResult.Issued).playback
            assertTrue(receivedOwner.launchAllocated(received, generation) { true })
            runCurrent()
            val newerContext = host.context
            val newerGeneration = host.nativeGeneration
            val newerLaunch = host.launchId
            assertEquals(1, preparations)
            assertEquals(17L, received.context.initialViewingRevision)
            assertTrue(tvCaller())
            assertFalse(originating.current())
            response.complete(issuedBinding)
            runCurrent()
            val issued = delayed.await()
            assertFalse(originalCaller())
            assertSame(newerContext, host.context)
            assertEquals(newerGeneration, host.nativeGeneration)
            assertEquals(newerLaunch, host.launchId)
            assertEquals(received.route, host.activeRoute)
            assertEquals(1, preparations) // Delayed A cannot prepare/replace the actual newer received B.
            assertEquals(1, begins)
            // Only deliberate Back and a new explicit Play consume A's retained issuance, with no second Begin.
            routes.stopPlayback()
            runCurrent()
            assertTrue(routes.isCurrent(routes.caller))
            assertTrue(owner.launch(issued))
            runCurrent()
            val installedContext = host.context
            val installedGeneration = host.nativeGeneration
            routes.startPlayback(issued.route, routes.caller)
            runCurrent()
            assertSame(installedContext, host.context)
            assertEquals(installedGeneration, host.nativeGeneration)
            assertEquals(0, legacyLaunches)
            assertEquals(2, preparations)
            assertEquals(1, begins)
        } finally {
            host.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively()
        }
    }

    @Test fun renderedDestinationCannotBecomeLocalOrSurviveChoiceAbaDuringBegin() = runBlocking {
        val main = UnconfinedTestDispatcher()
        Dispatchers.setMain(main)
        try {
            for (scenario in listOf("remote-local", "local-remote", "local-aba", "remote-aba", "begin-remote", "begin-aba", "current", "rejected")) {
                val process = CoroutineScope(SupervisorJob() + main)
                val directory = Files.createTempDirectory("phone-destination-begin-")
                val server = MockWebServer()
                val entered = CountDownLatch(1); val release = CountDownLatch(1)
                val changes = MutableStateFlow(0)
                var preparations = 0
                val host = PlaybackSessionHost({ error("No legacy viewing") }, changes, {
                    object : SessionPlayer {
                        override val media3: androidx.media3.common.Player? = null
                        override val positionMs = 0L
                        override val durationMs = 1000L
                        override val playing = false
                        override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { preparations++ }
                        override fun listen(events: SessionPlayer.Events) {}
                        override fun release() {}
                    }
                }, ownerScope = process)
                try {
                    server.start()
                    val origin = server.url("/").toString().trimEnd('/')
                    val content = channelBinding(origin)
                    val endpoint = rxEndpoint().copy(serverOrigin = origin, serverId = WireUuid(content.route.identity.serverId),
                        accountId = WireUuid(content.route.identity.accountId), clientDeviceId = WireUuid(content.deviceId))
                    val issued = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(deviceId = endpoint.clientDeviceId)
                    val begins = AtomicInteger()
                    server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                        override fun dispatch(request: okhttp3.mockwebserver.RecordedRequest): MockResponse {
                            check(request.path == "/api/v1/watch/viewings")
                            begins.incrementAndGet(); entered.countDown(); check(release.await(5, TimeUnit.SECONDS))
                            if (scenario == "rejected") return MockResponse().setResponseCode(409).setBody(
                                """{"error":{"code":"watch_state_initialization_required","status":409,"delivery":"rejected"}}""")
                            return MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(issued)}}""")
                        }
                    }
                    val authority = CompanionAuthority(origin, endpoint.accountId.value, "login", "pub", endpoint.serverAuthSessionId.value,
                        endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
                    val controller = com.ferrex.android.core.companion.CompanionController(object : com.ferrex.android.core.companion.CompanionOperationTransport {
                        override fun submit(operation: com.ferrex.android.core.companion.CompanionOperation, complete: (com.ferrex.android.core.companion.CompanionReceipt) -> Unit) = error("No remote dispatch")
                        override fun readback(operation: com.ferrex.android.core.companion.CompanionOperation, complete: (com.ferrex.android.core.companion.CompanionReceipt) -> Unit) = error("No readback")
                    }, { 100 })
                    val local = com.ferrex.android.core.companion.ReceiverKey(endpoint.deviceSessionId.value, rxId(230).value)
                    val remote = com.ferrex.android.core.companion.ReceiverKey(rxId(231).value, rxId(232).value)
                    val targets = listOf(local, remote).map { com.ferrex.android.core.companion.CompanionTarget(it, it.deviceSessionId,
                        com.ferrex.android.core.companion.CompanionPlatform.AndroidPhone, 60000) }
                    controller.bindAuthority(authority); assertTrue(controller.publishTargets(controller.readFence()!!, targets))
                    fun choose(key: com.ferrex.android.core.companion.ReceiverKey) { assertNotNull(controller.chooseDestination(key)) }
                    fun localSelected() = controller.state.value.destination?.key == local
                    choose(if (scenario.startsWith("remote")) remote else local)
                    val displayed = com.ferrex.android.ui.home.PhonePlaybackDestination.capture(controller.state.value, localSelected())
                    fun current() = displayed.isCurrent(controller.state.value, localSelected())
                    val transport = FakeChannelTransport().apply { binding = content }
                    val channels = ChannelController(transport, MemoryChannelStore(), process, { true }, RecordingChannelEffects())
                    channels.bind(content)
                    withTimeout(5000) { channels.state.first { it.recoveryRestored && it.mode != null } }
                    val publication = CompanionRootPublication(CompanionHttpBinding(authority, origin, "fixture-never-live", { true }), content)
                    val device = AuthenticatedDeviceIdentity(origin, endpoint.accountId.value, "login", content.route.sessionKey,
                        endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
                    val captured = OrdinaryRootAuthority(device, content, publication, endpoint)
                    val route = PlaybackRouteContract(rxId(233).value, issued.mediaId.id.value, BrowseMediaType.Movie, 0.0, false,
                        MediaRouteArgs(BrowseMediaType.Movie, issued.mediaId.id.value, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
                    val root = AndroidOrdinaryPlaybackRoot(host, channels, process, changes,
                        OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), OkHttpClient(), { captured }, { true },
                        { _, _, _ -> true }, { _, playback, _ -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(playback.route, "https://example.test/stream", 0, 60)) },
                        ::localSelected, { 60000 }, {}, { PlaybackAdmission.Ready(Unit) })
                    when (scenario) {
                        "remote-local" -> choose(local)
                        "local-remote" -> choose(remote)
                        "local-aba" -> { choose(remote); choose(local) }
                        "remote-aba" -> { choose(local); choose(remote) }
                    }
                    if (!scenario.startsWith("begin") && scenario !in listOf("current", "rejected")) {
                        assertFalse(current())
                        assertFalse(root.request(route, callerCurrent = ::current) { error("Obsolete entry cannot complete") })
                        assertEquals(0, begins.get()); assertEquals(0, preparations); assertNull(host.context)
                    } else {
                        val completed = CompletableDeferred<OrdinaryLaunchResult>()
                        assertTrue(root.request(route, callerCurrent = ::current) { completed.complete(it) })
                        assertTrue(withContext(Dispatchers.IO) { entered.await(5, TimeUnit.SECONDS) })
                        if (scenario !in listOf("current", "rejected")) {
                            choose(remote); if (scenario == "begin-aba") choose(local)
                            assertFalse(current())
                        }
                        release.countDown()
                        if (scenario == "rejected") {
                            val result = withTimeout(5000) { completed.await() } as OrdinaryLaunchResult.Unavailable
                            assertEquals(409, result.failure?.status)
                            assertEquals("watch_state_initialization_required", result.failure?.code)
                            assertTrue(result.message.contains("watch history setup"))
                            assertEquals(0, preparations); assertNull(host.context)
                            assertTrue(com.ferrex.android.core.diagnostics.DiagnosticLog.recentEntries().any {
                                it.tag == "OrdinaryPlayback" && it.message.contains("status=409") &&
                                    it.message.contains("code=watch_state_initialization_required")
                            })
                        } else if (scenario == "current") {
                            assertEquals(OrdinaryLaunchResult.Started, withTimeout(5000) { completed.await() })
                            withTimeout(5000) { host.state.first { it is PlaybackPlayerState.Ready } }; assertEquals(1, preparations)
                        } else {
                            // A current explicit Play settles the retained original issuance only after the old launch exits.
                            choose(local)
                            val fresh = com.ferrex.android.ui.home.PhonePlaybackDestination.capture(controller.state.value, localSelected())
                            val recovered = CompletableDeferred<OrdinaryLaunchResult>()
                            withTimeout(5000) {
                                while (!root.request(route, callerCurrent = { fresh.isCurrent(controller.state.value, localSelected()) }) {
                                        recovered.complete(it)
                                    }) delay(10)
                            }
                            assertEquals(OrdinaryLaunchResult.Started, withTimeout(5000) { recovered.await() })
                            withTimeout(5000) { host.state.first { it is PlaybackPlayerState.Ready } }
                            assertFalse(completed.isCompleted); assertEquals(1, preparations)
                        }
                        assertEquals(1, begins.get())
                    }
                } finally {
                    release.countDown(); host.close(); process.coroutineContext[Job]?.cancelAndJoin()
                    server.shutdown(); directory.toFile().deleteRecursively()
                }
            }
        } finally { Dispatchers.resetMain() }
    }

    @Test fun ordinaryAfterOwnedChannelExitAcceptsOnlyItsImmediateFinishBaseline() = runBlocking {
        val main = UnconfinedTestDispatcher()
        Dispatchers.setMain(main)
        try {
            for (replacementAt in listOf<String?>(null, "exit", "begin")) {
                val process = CoroutineScope(SupervisorJob() + main)
                val directory = Files.createTempDirectory("ordinary-channel-exit-")
                val server = MockWebServer()
                val releaseBegin = CountDownLatch(1)
                val beginEntered = CountDownLatch(1)
                val exitEntered = CompletableDeferred<Unit>()
                val releaseExit = CompletableDeferred<Unit>()
                var preparations = 0
                val changes = MutableStateFlow(0)
                val host = PlaybackSessionHost({ error("No legacy viewing") }, changes, {
                    object : SessionPlayer {
                        override val media3: androidx.media3.common.Player? = null
                        override val positionMs = 700L
                        override val durationMs = 1000L
                        override val playing = false
                        override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { preparations++ }
                        override fun listen(events: SessionPlayer.Events) {}
                        override fun release() {}
                    }
                }, ownerScope = process)
                try {
                    server.start()
                    val origin = server.url("/").toString().trimEnd('/')
                    val content = channelBinding(origin)
                    val endpoint = rxEndpoint().copy(serverOrigin = origin, serverId = WireUuid(content.route.identity.serverId),
                        accountId = WireUuid(content.route.identity.accountId), clientDeviceId = WireUuid(content.deviceId))
                    val a = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding.copy(deviceId = endpoint.clientDeviceId)
                    val begins = AtomicInteger()
                    server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                        override fun dispatch(request: okhttp3.mockwebserver.RecordedRequest): MockResponse {
                            check(request.path == "/api/v1/watch/viewings")
                            begins.incrementAndGet(); beginEntered.countDown()
                            if (replacementAt == "begin") check(releaseBegin.await(5, TimeUnit.SECONDS))
                            return MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(a)}}""")
                        }
                    }
                    val channelTransport = FakeChannelTransport().apply { binding = content }
                    channelTransport.answer = { mutation ->
                        val command = channelJson.decodeFromString<PersonalCommandRequest>(mutation.body)
                        if (command.command is PersonalCommand.Exit) {
                            exitEntered.complete(Unit); releaseExit.await()
                            val session = personalSession(content, revision = command.expected_session_revision!! + 1).copy(status = PersonalSessionStatus.Paused)
                            ChannelResult.Success(ChannelMutationValue.Command(ChannelCommandResponse(
                                ChannelMode(command.expected_mode_revision + 1, null, null, 3), ChannelSessionDocument.Personal(session), null,
                                ChannelCommandReceipt(mutation.operationId, command.expected_mode_revision + 1, session.revision, false, true))))
                        } else channelTransport.acknowledge(mutation, directive = command.command is PersonalCommand.Resume)
                    }
                    val channel = ChannelRuntimeControllerBinding(host, channelTransport, MemoryChannelStore(), process, { true }, changes,
                        { 60000 }, { PlaybackRouteContract(rxId(220).value, CH_MEDIA, BrowseMediaType.Episode, 0.7, false, "source") },
                        { _, route, position -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/channel", position ?: 700, 60)) },
                        { _, _, _ -> }, {}, {}, { 100 })
                    withContext(main) { channel.controller.bind(content); channel.controller.open(CH_CHANNEL) }
                    withTimeout(5000) { channel.controller.state.first { it.recoveryRestored && it.mode != null } }
                    withContext(main) { assertTrue(channel.controller.personal(content, CH_CHANNEL, PersonalCommand.Resume(CH_CHANNEL))) }
                    withTimeout(5000) { host.state.first { it is PlaybackPlayerState.Ready } }
                    withContext(main) { assertTrue(host.context is ChannelExecutionContext) }
                    val authority = CompanionAuthority(origin, endpoint.accountId.value, "login", "pub", endpoint.serverAuthSessionId.value,
                        endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
                    val publication = CompanionRootPublication(CompanionHttpBinding(authority, origin, "fixture-never-live", { true }), content)
                    val device = AuthenticatedDeviceIdentity(origin, endpoint.accountId.value, "login", content.route.sessionKey,
                        endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value)
                    val captured = OrdinaryRootAuthority(device, content, publication, endpoint)
                    val route = PlaybackRouteContract(rxId(221).value, a.mediaId.id.value, BrowseMediaType.Movie, 0.0, false,
                        MediaRouteArgs(BrowseMediaType.Movie, a.mediaId.id.value, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
                    val root = AndroidOrdinaryPlaybackRoot(host, channel.controller, process, changes,
                        OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), OkHttpClient(), { captured }, { true },
                        { _, _, _ -> true }, { _, issued, position -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/ordinary", position ?: 0, 60)) },
                        { true }, { 60000 }, {}, { PlaybackAdmission.Ready(Unit) })
                    suspend fun installReceived(): PlaybackRouteContract = withContext(main) {
                        val b = a.copy(viewingId = rxId(209), mediaId = MediaId(MediaId.Kind.Movie, rxId(210)), deliveryId = rxId(211))
                        val bRoute = route.copy(targetMediaId = rxId(222).value, logicalMediaId = b.mediaId.id.value,
                            sourceDetailRoute = MediaRouteArgs(BrowseMediaType.Movie, b.mediaId.id.value, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
                        val receiver = OrdinaryPlaybackOwner(host, endpoint, object : OrdinaryViewingTransport {
                            override val scope = endpoint
                            override fun current() = true
                            override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("Received must not Begin")
                            override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> {
                                val observation = connectedJson.decodeFromString<OrdinaryViewingObservationRequest>(body)
                                return OrdinaryHttpResult.Success(OrdinaryViewingReceipt(observation.commandId, viewingId, observation.eventSequence,
                                    observation.expectedViewingRevision + 1, 40, 41, false, observation.terminal != OrdinaryTerminal.Heartbeat))
                            }
                        }, OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), process, changes, { true }, { _, _ -> true },
                            { issued, _ -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/received", 0, 60)) },
                            { 60000 }, {}, {}, { rxId(223) })
                        val before = host.nativeGeneration
                        val generation = requireNotNull(host.allocateIdleReceiverRuntime(before) { true })
                        val snapshot = ReceiverSnapshot(1, ReceiverFence(rxScope().incarnation, rxScope().controlEpoch, generation), 8, null, RuntimeState.Idle,
                            null, null, emptyList(), emptyList(), null, null, ReceiverCapabilities(listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected)))
                        val permit = ExecutionPermit(rxId(224), rxId(225), "2026-10-14T14:01:00Z", snapshot.expected(),
                            Action.PlaySelected(StartTarget.OrdinaryMedia(b.mediaId, StartIntent.Resume), com.ferrex.android.core.companion.wire.Placement.Now),
                            com.ferrex.android.core.companion.wire.PreparedPlayback.Ordinary(b, 17, 0))
                        val envelope = rxEnvelope().copy(scope = rxScope().copy(endpoint = endpoint), permit = permit, originalJson = connectedJson.encodeToString(permit),
                            authorizationJson = connectedJson.encodeToString(AuthorizeCommand("a".repeat(64), snapshot)),
                            originalExpected = snapshot.expected().copy(fence = snapshot.fence.copy(localGeneration = before), snapshotSequence = 7))
                        val issued = (receiver.acceptFreshPrepared(envelope, bRoute) as OrdinaryStartResult.Issued).playback
                        assertTrue(receiver.launchAllocated(issued, generation) { true }); bRoute
                    }
                    val complete = CompletableDeferred<OrdinaryLaunchResult>()
                    withContext(main) { assertTrue(root.request(route, callerCurrent = { true }, complete = { complete.complete(it) })) }
                    withTimeout(5000) { exitEntered.await() }
                    assertEquals(0, begins.get())
                    var receivedRoute: PlaybackRouteContract? = null
                    if (replacementAt == "exit") receivedRoute = installReceived()
                    releaseExit.complete(Unit)
                    if (replacementAt == "begin") {
                        assertTrue(withContext(Dispatchers.IO) { beginEntered.await(5, TimeUnit.SECONDS) })
                        receivedRoute = installReceived(); releaseBegin.countDown()
                    }
                    val newerContext = withContext(main) { host.context }
                    val newerGeneration = withContext(main) { host.nativeGeneration }
                    assertEquals(replacementAt == null, withTimeout(5000) { complete.await() } == OrdinaryLaunchResult.Started)
                    withContext(main) {
                        if (replacementAt == null) assertEquals(route, host.activeRoute)
                        else {
                            assertSame(newerContext, host.context); assertEquals(newerGeneration, host.nativeGeneration)
                            assertEquals(receivedRoute, host.activeRoute)
                        }
                    }
                    assertEquals(if (replacementAt == "exit") 0 else 1, begins.get())
                    if (replacementAt == "begin") {
                        val retry = CompletableDeferred<OrdinaryLaunchResult>()
                        withContext(main) { assertTrue(root.request(route, callerCurrent = { true }, complete = { retry.complete(it) })) }
                        assertEquals(OrdinaryLaunchResult.Started, withTimeout(5000) { retry.await() }); assertEquals(1, begins.get())
                        withContext(main) { assertEquals(route, host.activeRoute) }
                    }
                } finally {
                    releaseExit.complete(Unit); releaseBegin.countDown(); withContext(main) { host.close() }
                    process.coroutineContext[Job]?.cancelAndJoin(); server.shutdown(); directory.toFile().deleteRecursively()
                }
            }
        } finally { Dispatchers.resetMain() }
    }

    @Test
    fun callbacksReadTheCurrentRetainedValueWhilePlaybackHasOneIndependentHolder() {
        val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
        val current = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("http://server", "user", "login", "server-id")))
        val player = mutableStateOf<PlaybackRouteContract?>(PlaybackRouteContract("movie", "movie", BrowseMediaType.Movie, 42.0, false, detail.toRouteString()))
        val routes = phoneRoutes({ current.value }, { current.value = it(current.value) }, player)
        routes.openDetail(detail)
        val selected by routes::selectedDetailRoute
        val callback = { selected }
        assertEquals(detail, callback())
        routes.stopPlayback()
        assertNull(player.value)
        assertEquals(detail, callback())
        routes.closeDetails()
        assertNull(callback())
    }
}
