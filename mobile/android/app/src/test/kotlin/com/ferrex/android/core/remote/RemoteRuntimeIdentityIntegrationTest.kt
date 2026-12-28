@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.remote

import android.app.Application
import android.content.Context
import android.os.SystemClock
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionOccurrenceResolver
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.PreparedPlayback as NativePreparation
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import com.ferrex.remote.core.Action
import com.ferrex.remote.core.ClientFrame
import com.ferrex.remote.core.Command
import com.ferrex.remote.core.CommandBody
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.From
import com.ferrex.remote.core.IntentKey
import com.ferrex.remote.core.IntentOutcome
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.RemoteUpdate
import com.ferrex.remote.core.Rendering
import com.ferrex.remote.core.Role
import com.ferrex.remote.core.Start
import com.ferrex.remote.core.decodeRemoteClient
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSystemClock
import java.lang.reflect.Proxy
import java.time.Duration
import java.time.Instant
import java.util.UUID

/** Real auth -> Runtime identity loop -> private Adapter -> admitted installed host.
 * Only auth replies, the local socket peer and native output are fixtures. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class RemoteRuntimeIdentityIntegrationTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun reset() { ContentAccessAuthority.publish(null, null, null, 0); Dispatchers.resetMain() }

    @Test fun wakeRefreshesPresenceBeforeSwitchingToTheShorterForegroundDeadline() = runTest(dispatcher) {
        Fixture(backgroundScope).use { f ->
            f.holdWelcome = true
            f.connect()
            until("foreground Hello") { f.delayedWelcome != null }
            // Go into the background between Hello and Welcome. The hub
            // needs the new cadence even though it missed the transition.
            f.runtime.visible = false
            until("local background state") { f.runtime.state.value?.background == true }
            requireNotNull(f.delayedWelcome).invoke()
            until("published background state") { "background" in f.received }
            f.received.clear()

            // Still within the 45s background lease and the local 30s
            // watchdog, but already beyond the 15s foreground limit.
            ShadowSystemClock.advanceBy(Duration.ofSeconds(17))
            f.runtime.visible = true
            until("foreground update") { "foreground" in f.received && "ping" in f.received }
            val frames = f.received.toList()
            assertTrue(frames.indexOf("ping") < frames.indexOf("foreground"))
            assertEquals(1, f.connections.get())
        }
    }

    @Test fun nativeFailureAndHalfOpenIdleRecoverRosterWithoutReplacingRuntimeOrPlayer() = runTest(dispatcher) {
        Fixture(backgroundScope).use { f ->
            f.start(this)
            until("initial online roster") { f.runtime.roster.roster.value?.devices?.size == 1 }
            val identity = f.runtime.you.value
            val launch = f.host.launchId
            val initialConnections = f.connections.get()
            f.native.failNextPosition = true
            until("sampler failure reconnects instead of killing its loop") {
                f.connections.get() > initialConnections && f.runtime.roster.roster.value?.devices?.size == 1
            }
            assertEquals(identity, f.runtime.you.value)
            assertEquals(launch, f.host.launchId)
            assertEquals(0, f.native.releases)
            val beforeIdle = f.connections.get()
            f.respondToPings = false
            // Model a suspended main loop resuming after the peer silently
            // stopped answering, while OkHttp still accepts writes.
            ShadowSystemClock.advanceBy(Duration.ofSeconds(31))
            until("resume detects the half-open socket and reloads roster") {
                f.connections.get() > beforeIdle && f.runtime.roster.roster.value?.devices?.size == 1
            }
            assertEquals(identity, f.runtime.you.value)
            assertEquals(launch, f.host.launchId)
            assertEquals(1, f.native.preparations)
            assertEquals(0, f.native.releases)
        }
    }

    @Test fun persistentFollowerGainFailureRetiresOnlyBrokenPlaybackAndRecoversRoster() = runTest(dispatcher) {
        Fixture(backgroundScope).use { f ->
            f.start(this, Role.FOLLOWER)
            until("initial follower roster") { f.runtime.roster.roster.value?.devices?.size == 1 }
            val identity = f.runtime.you.value
            val before = f.connections.get()
            f.native.failGain = true
            f.respondToPings = false
            ShadowSystemClock.advanceBy(Duration.ofSeconds(31))
            until("broken follower cleanup cannot reject every new Welcome") {
                f.connections.get() > before && f.runtime.roster.roster.value?.devices?.size == 1 && f.host.activeRoute == null
            }
            assertEquals(identity, f.runtime.you.value)
            assertEquals(1, f.native.releases)
            assertNull(f.runtime.state.value?.session)
            assertTrue(f.native.failGain)
        }
    }

    @Test fun receivedPausedPlayerSurvivesMissingIdentityAndSameLoginRegrantThenResumesAndSeeks() = runTest(dispatcher) {
        Fixture(backgroundScope).use { f ->
            f.start(this)
            val originalIdentity = requireNotNull(f.auth.authenticatedDeviceIdentity())
            val originalSession = requireNotNull(f.sessions.value)
            val launch = f.host.launchId
            val generation = f.host.nativeGeneration
            val installed = requireNotNull(f.installed)
            assertTrue(installed.isCurrent())
            assertFalse(f.native.wanted)

            // The actual AuthManager reader returns null while connection verification
            // temporarily has no bound session. No definite sign-out was published.
            f.sessions.value = null
            ContentAccessAuthority.publish(f.origin, f.user.id, null, 1)
            assertNull(f.auth.authenticatedDeviceIdentity())
            until("identity lapse is consumed by Runtime") { f.runtime.state.value?.acceptsRemoteStart == false }
            assertEquals(launch, f.host.launchId)
            assertEquals(generation, f.host.nativeGeneration)
            assertNotNull(f.host.activeRoute)
            assertEquals(0, f.native.releases)
            assertFalse(installed.isCurrent())

            f.sessions.value = testSession(f.origin, f.user, 2uL, originalSession.loginGeneration)
            f.publishGrant(2)
            assertEquals(originalIdentity.loginGeneration, f.auth.authenticatedDeviceIdentity()?.loginGeneration)
            until("same-login identity and paused rendering return") {
                f.runtime.state.value?.acceptsRemoteStart == true &&
                    f.runtime.state.value?.session?.rendering == Rendering.PAUSED && installed.isCurrent()
            }
            // The lapse closed the link. Its next Welcome drops what is under way, and no server
            // sends a command before it.
            until("the link is back") { f.runtime.roster.roster.value?.devices?.size == 1 }
            assertEquals(f.sessionId, f.runtime.state.value?.session?.id)
            assertEquals(launch, f.host.launchId)
            assertEquals(generation, f.host.nativeGeneration)
            assertEquals(1, f.native.preparations)
            assertEquals(1, f.admissions)
            assertEquals(0, f.native.releases)

            val resume = f.control(30, Action.Play)
            until("Resume completes from actual native facts") { f.done(resume) }
            assertTrue(f.native.wanted)
            assertEquals(Rendering.PLAYING, f.runtime.state.value?.session?.rendering)
            val seek = f.control(31, Action.Seek(f.item.id, 63_000_000u))
            until("Seek completes from actual native facts") { f.done(seek) }
            assertEquals(63_000L, f.native.positionMs)
            assertEquals(63_000_000uL, f.runtime.state.value?.session?.timeline?.positionUs)
            assertEquals(listOf("play:true", "seek:63000"), f.native.controls)
            assertEquals(launch, f.host.launchId)
            assertEquals(generation, f.host.nativeGeneration)
            assertEquals(1, f.native.preparations)
            assertEquals(0, f.native.releases)
        }
    }

    @Test fun changedAccountRetiresTheInstalledBindingThroughTheRuntimeLoop() = retires(Boundary.Account)
    @Test fun changedServerRetiresTheInstalledBindingThroughTheRuntimeLoop() = retires(Boundary.Server)
    @Test fun changedLoginRetiresTheInstalledBindingThroughTheRuntimeLoop() = retires(Boundary.Login)
    @Test fun definiteSignedOutNullIdentityRetiresTheInstalledBindingThroughTheRuntimeLoop() = retires(Boundary.SignOut)

    private enum class Boundary { Account, Server, Login, SignOut }
    private fun retires(boundary: Boundary) = runTest(dispatcher) {
        Fixture(backgroundScope).use { f ->
            f.start(this)
            val previous = requireNotNull(f.auth.authenticatedDeviceIdentity())
            val installed = requireNotNull(f.installed)
            val launch = f.host.launchId
            when (boundary) {
                Boundary.Account -> f.user = CurrentUser(uuid(40), "Other fixture account")
                Boundary.Server -> assertTrue(f.auth.chooseServer(f.server.url("/").newBuilder()
                    .host("127.0.0.1").build().toString()) is ConnectResult.Success)
                Boundary.Login -> Unit
                Boundary.SignOut -> {
                    f.sessions.value = null
                    f.definiteLoss = true
                    f.auth.clearSession(connection = false)
                    ContentAccessAuthority.publish(null, null, null, 2)
                }
            }
            if (boundary != Boundary.SignOut) {
                assertTrue(f.auth.loginWithPassword("fixture", "fixture-password") is LoginResult.Success)
                val next = requireNotNull(f.auth.authenticatedDeviceIdentity())
                when (boundary) {
                    Boundary.Account -> assertNotEquals(previous.accountId, next.accountId)
                    Boundary.Server -> assertNotEquals(previous.serverUrl, next.serverUrl)
                    Boundary.Login -> {
                        assertEquals(previous.accountId, next.accountId)
                        assertEquals(previous.serverUrl, next.serverUrl)
                        assertNotEquals(previous.loginGeneration, next.loginGeneration)
                    }
                    else -> Unit
                }
                // Non-null changed identity must retire the renderer without the
                // definite-null callback doing the work for the Runtime.
                assertFalse(f.definiteLoss)
            } else assertNull(f.auth.authenticatedDeviceIdentity())
            until("$boundary retires the original native binding") {
                f.host.activeRoute == null && f.runtime.state.value?.session == null && f.native.releases == 1
            }
            assertFalse(installed.isCurrent())
            assertFalse(f.host.dispatchControl(PlaybackControl.SetPlaying(true)))
            f.control(32, Action.Play) // A late old-session command cannot revive it.
            tick()
            assertNull(f.host.activeRoute)
            assertEquals(launch, f.host.launchId)
            assertEquals(1, f.native.preparations)
            assertEquals(1, f.admissions)
            assertEquals(1, f.native.releases)
            assertTrue(f.native.controls.isEmpty())
        }
    }

    private suspend fun TestScope.tick() {
        ShadowSystemClock.advanceBy(Duration.ofMillis(25))
        advanceTimeBy(25); runCurrent()
        withContext(Dispatchers.IO) { Thread.sleep(5) } // The sockets are real and answer in their own time.
    }
    private suspend fun TestScope.until(label: String, done: () -> Boolean) {
        repeat(400) { runCurrent(); if (done()) return; tick() }
        fail("Did not settle: $label")
    }

    private class Fixture(parent: CoroutineScope) : AutoCloseable {
        private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]))
        val server = MockWebServer().apply { start() }
        val origin = server.url("/").toString().trimEnd('/')
        var user = CurrentUser(uuid(1), "Fixture")
        private val library = uuid(2)
        val item = Item(uuid(3), Kind.VIDEO)
        private val file = uuid(4)
        val sessionId = uuid(5)
        private val device = uuid(6)
        private val boot = uuid(7)
        private val you = DeviceKey(user.id, device)
        val sessions = MutableStateFlow<SignedInSession?>(testSession(origin, user, loginGeneration = "fixture-login"))
        private val context = RuntimeEnvironment.getApplication()
        private val storage = EncryptedAuthStorage { context.getSharedPreferences("runtime-identity-${UUID.randomUUID()}", Context.MODE_PRIVATE) }
        private val config = ServerConfig()
        private val credentials = AuthInterceptor()
        private val http = OkHttpClient()
        private val durability = AuthDurabilityCoordinator(storage)
        private val api = object : FerrexApi by unexpected<FerrexApi>() {
            override suspend fun devicePasswordLogin(username: String, password: String, deviceInfo: DeviceInfo,
                rememberDevice: Boolean, binding: AuthRequestBinding): ApiResult<AuthTokens> = ApiResult.Success(
                AuthTokens("fixture-token", "fixture-refresh", sessionId = uuid(8), deviceSessionId = uuid(9), userId = user.id))
            override suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser> = ApiResult.Success(user)
        }
        val auth = AuthManager(api, storage, config, credentials, TokenRefreshAuthenticator(config, credentials),
            "Fixture", "test", durability = durability, commandScope = scope, connected = { sessions.value },
            signedIn = { server, identity ->
                sessions.value = testSession(server, identity.user, 2uL, identity.loginGeneration)
                publishGrant(2)
            })
        val native = NativePlayer()
        val host = PlaybackSessionHost(bind = { error("Received load must carry its actual admitted binding") },
            changes = ContentAccessAuthority.state, ownerScope = scope, makePlayer = { native })
        private val targets = PlaybackTargetAdmission(
            { LibraryIndexBinding.current(sessions.value, ContentAccessAuthority.state.value) }, { LibraryRepositoryState() },
            unexpected<CollectionOccurrenceResolver>())
        private val dependencies = PlaybackSessionDependencies(sessions, ContentAccessAuthority.state, credentials, scope,
            onProgress = {}, targets = targets)
        lateinit var runtime: RemoteRuntime
        var installed: BoundPlaybackSession? = null
        var admissions = 0
        var definiteLoss = false
        val connections = java.util.concurrent.atomic.AtomicInteger()
        @Volatile var respondToPings = true
        @Volatile var holdWelcome = false
        @Volatile var delayedWelcome: (() -> Unit)? = null
        val received = java.util.concurrent.ConcurrentLinkedQueue<String>()

        init {
            check(storage.commitSession(AuthSessionRecord(origin, "fixture-token", "fixture-refresh", "Fixture", user.id,
                null, null, uuid(8), uuid(9), device, false, "fixture-login")))
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                    "/api/v1/remote" -> MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                        override fun onOpen(webSocket: WebSocket, response: Response) {
                            connections.incrementAndGet()
                            if (!holdWelcome) welcome(webSocket)
                        }
                        private fun welcome(webSocket: WebSocket) {
                            val key = { id: String -> "{\"account_id\":\"${you.accountId}\",\"client_device_id\":\"$id\"}" }
                            webSocket.send("{\"Welcome\":{\"you\":${key(you.clientDeviceId)},\"boot_id\":\"$boot\",\"server_us\":0}}")
                            webSocket.send("{\"Roster\":{\"boot_id\":\"$boot\",\"rev\":1,\"devices\":[{\"key\":${key(uuid(80))},\"presence\":\"Online\"," +
                                "\"caps\":{\"video\":true,\"audio\":false},\"state\":{\"name\":\"Other fixture device\",\"accepts_remote_start\":true," +
                                "\"background\":false,\"volume_ppm\":1000000,\"session\":null}}]}}")
                        }
                        override fun onMessage(webSocket: WebSocket, text: String) {
                            val frame = decodeRemoteClient(text.encodeToByteArray())
                            if (holdWelcome) {
                                if (frame is ClientFrame.Hello) delayedWelcome = { welcome(webSocket) }
                                if (frame is ClientFrame.Ping) received.add("ping")
                                if (frame is ClientFrame.State) {
                                    val state = org.json.JSONObject(text).getJSONObject("State")
                                    received.add(if (state.getBoolean("background")) "background" else "foreground")
                                }
                            }
                            if (respondToPings && frame is ClientFrame.Ping) webSocket.send("{\"Pong\":{\"c0\":${frame.c0},\"s1\":${frame.c0},\"s2\":${frame.c0}}}")
                        }
                    })
                    "/api/v1/stream/$file/ticket" -> MockResponse().setBody("""{"status":"success","data":{"access_token":"fixture-stream","expires_in":60}}""")
                    "/api/v1/watch/progress" -> MockResponse().setResponseCode(204)
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }

        fun publishGrant(epoch: Long) {
            val session = requireNotNull(sessions.value)
            ContentAccessAuthority.publish(session.serverUrl, session.user.id,
                ContentAccessSnapshot(session.user.id, uuid(10), epoch, epoch, listOf(library),
                    Instant.now().minusSeconds(1).toString(), Instant.now().plusSeconds(300).toString()), epoch)
        }
        suspend fun connect() {
            assertEquals(origin to user.id, auth.readStoredSession())
            assertNotNull(auth.authenticatedDeviceIdentity())
            publishGrant(1)
            val authority = requireNotNull(LibraryIndexBinding.current(sessions.value, ContentAccessAuthority.state.value))
            val detail = DetailLoadResult.Movie(MediaRouteArgs(BrowseMediaType.Movie, item.id, library, BrowseSourceSurface.LibraryGrid),
                MovieDetail(item.id, library, "Fixture", null, null, null, null, null, null, emptyList(), null, null, null, file, null, DetailImageSet()))
            assertNotNull(targets.retain(authority, detail))
            runtime = RemoteRuntime(context, auth, credentials, host, http, scope,
                admit = { selected ->
                    admissions++
                    dependencies.admitVideo(selected.id).also {
                        if (it is PlaybackAdmission.Ready) installed = it.value.session
                    }
                }, definiteIdentityLoss = { definiteLoss })
            runtime.visible = true
        }
        suspend fun start(test: TestScope, role: Role = Role.LEADER) {
            connect()
            with(test) {
                // Await the actual loop and local WebSocket Welcome before installing a
                // received session; no private Adapter or identity fields are replaced.
                awaitRuntime { runtime.you.value == you }
                frame(Command(uuid(20), IntentKey(you, uuid(21)), CommandBody.Load(
                    null, sessionId, 1u, item, From.At(37_000_000u), if (role == Role.FOLLOWER) Start.PREPARE else Start.PAUSED, emptyList(), role, null, null)))
                awaitRuntime { native.preparations == 1 && runtime.state.value?.session?.rendering == Rendering.PAUSED }
            }
            assertEquals(37_000L, native.positionMs)
            assertFalse(native.wanted)
            assertEquals(sessionId, runtime.state.value?.session?.id)
        }
        private suspend fun TestScope.awaitRuntime(done: () -> Boolean) {
            repeat(400) {
                runCurrent(); if (done()) return
                ShadowSystemClock.advanceBy(Duration.ofMillis(25)); advanceTimeBy(25); runCurrent()
                withContext(Dispatchers.IO) { Thread.sleep(5) } // The sockets are real and answer in their own time.
            }
            fail("Runtime did not settle: identity=${auth.authenticatedDeviceIdentity() != null}, state=${runtime.state.value}, prepared=${native.preparations}")
        }
        private fun frame(command: Command) = runtime.onUpdate(RemoteUpdate.Command(command), null, SystemClock.elapsedRealtimeNanos() / 1000)
        fun control(id: Int, action: Action): Command = Command(uuid(id), IntentKey(you, uuid(id + 100)),
            CommandBody.Control(sessionId, action)).also(::frame)
        fun done(command: Command) = runtime.state.value?.lastIntents?.any {
            it.intent == command.intent && it.outcome == IntentOutcome.Done
        } == true
        override fun close() {
            if (::runtime.isInitialized) runtime.close()
            host.close(); dependencies.close(); durability.close(); scope.cancel()
            http.dispatcher.executorService.shutdown(); http.connectionPool.evictAll(); server.shutdown()
        }
    }

    private class NativePlayer : SessionPlayer {
        var failNextPosition = false
        var failGain = false
        var wanted = false
        override var positionMs = 0L
        override val durationMs = 100_000L
        override val playing get() = wanted
        override val renderingObserved get() = preparations > 0
        val controls = mutableListOf<String>()
        var preparations = 0
        var releases = 0
        private var parameters = PlaybackParameters.DEFAULT
        private var gain = 1f
        override val media3 = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { self, method, args ->
            when (method.name) {
                "getPlaybackState" -> if (preparations > 0) Player.STATE_READY else Player.STATE_IDLE
                "getCurrentPosition" -> {
                    if (failNextPosition) { failNextPosition = false; error("Synthetic one-shot native read failure") }
                    positionMs
                }
                "getDuration" -> durationMs
                "getPlayWhenReady", "isPlaying" -> wanted
                "isCommandAvailable" -> true
                "getAvailableCommands" -> Player.Commands.Builder().addAll(Player.COMMAND_PLAY_PAUSE, Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM).build()
                "getPlaybackParameters" -> parameters
                "setPlaybackParameters" -> { parameters = args!![0] as PlaybackParameters; null }
                "getVolume" -> gain
                "setVolume" -> { if (failGain) error("Persistent synthetic native gain failure"); gain = args!![0] as Float; null }
                "setPlayWhenReady" -> { wanted = args!![0] as Boolean; controls += "play:$wanted"; null }
                "seekTo" -> { positionMs = (args!!.last() as Number).toLong(); controls += "seek:$positionMs"; null }
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self === args?.get(0)
                else -> null
            }
        } as Player
        override fun prepare(playback: NativePreparation) {
            preparations++; positionMs = playback.startPositionMs; wanted = playback.playWhenReady
        }
        override fun listen(events: SessionPlayer.Events) {}
        override fun release() { releases++ }
    }

    companion object {
        private fun uuid(n: Int) = UUID(0x1234000000004000L, Long.MIN_VALUE + n).toString()
        private inline fun <reified T> unexpected(): T = Proxy.newProxyInstance(T::class.java.classLoader, arrayOf(T::class.java)) { _, method, _ ->
            error("Unexpected fixture dependency ${method.name}")
        } as T
    }
}
