@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.di

import android.app.Application
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.lang.reflect.Proxy
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class AndroidReceiverStopPublicationTest {
    @Test fun endedStopKeepsIdlePrivateUntilCanonicalClosureAndRestoresTransferCapability() = exercise(false, false)
    @Test fun lostStopReplyRetainsPrivateGenerationAndReconcilesOnlyOriginalClosure() = exercise(true, false)
    @Test fun historicalStopReplyCannotOverwriteANewerAuthoritativeEpoch() = exercise(false, true, modern = true)

    @Test fun stopUsesAdmittedLiveGenerationBeyondLastHttpAcknowledgement() = exercise(false, false, modern = true, staleHttp = true)

    @Test fun factualStopRetiresPrecedingLocalSettlementBeforeAnotherInput() = exercise(false, false, localPending = true)

    @Test fun newerLocalInputDuringStopRetainsItsOwnUnsettledAuthority() = exercise(false, false, localPending = true, newerInput = true)

    @Test fun localPauseResumePauseSettlesEpochBeforePublicationAndReceiverPauseDoesNotSelfFence() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, false, false, true, false)
        try {
            runCurrent(); f.runtime.bind(f.client, null, f.receiver.incarnation)
            await(f::diagnostics) { f.canonical.get()?.context != null && f.runtime.liveAuthority() != null }
            f.live.connected(); runCurrent()
            assertTrue(f.host.dispatchControl(PlaybackControl.SetPlaying(false), origin = PlaybackInputOrigin.Receiver))
            assertEquals(0L, f.host.localMutationSequence); assertTrue(f.localRequests.isEmpty())
            f.acceptLocal = true
            val published = f.published.size
            f.host.dispatchControl(PlaybackControl.SetPlaying(false))
            f.host.dispatchControl(PlaybackControl.SetPlaying(true))
            f.host.dispatchControl(PlaybackControl.SetPlaying(false))
            assertEquals(3L, f.host.localMutationSequence)
            assertTrue(f.runtime.nativePublicationWithheld()); f.live.refreshAuthority(); assertEquals(published, f.published.size)
            await(f::diagnostics) { f.enrollmentEpoch() == 1L && !f.runtime.nativePublicationWithheld() }
            assertEquals(1L, f.runtime.liveAuthority()!!.controlEpoch)
            assertTrue("Settlement must read current authority while the observation still has its old epoch", f.readAuthorityBeyondObservation)
            f.live.refreshAuthority(); assertEquals(1L, f.published.last().controlEpoch)
            assertEquals(0L, f.localRequests.single().expectedControlEpoch)
            assertEquals(1L, f.localRequests.single().localSequence)
        } finally { f.close(); runCurrent(); Dispatchers.resetMain() }
    }

    private fun exercise(lost: Boolean, newer: Boolean, modern: Boolean = false, staleHttp: Boolean = false, localPending: Boolean = false, newerInput: Boolean = false) = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val f = Fixture(backgroundScope, lost, newer, modern, delayedLocal = localPending)
        try {
            runCurrent(); f.runtime.bind(f.client, null, f.receiver.incarnation)
            await(f::diagnostics) { f.canonical.get()?.context != null }
            await(f::diagnostics) { f.runtime.liveAuthority() != null }
            assertEquals(1, f.registrations.single().passiveQuiescenceVersion)
            f.live.connected(); runCurrent()
            if (localPending) {
                f.host.beforeLocalMutation()
                await(f::diagnostics) { f.paths.any { it.contains("/local-events") } && f.enrollmentRequired() }
                assertTrue(f.localWorkerActive())
            }
            val originalHttpSequence = f.canonical.get()!!.sequence
            if (staleHttp) f.retainOlderHttpAcknowledgement()
            val before = requireNotNull(f.canonical.get())
            f.live.execute(f.stopCommand(), f.now.get() + 5_000)
            await(f::diagnostics) { f.entered.count == 0L }
            f.live.refreshAuthority()
            assertTrue(f.runtime.nativePublicationWithheld())
            assertTrue(f.published.none { it.state == RuntimeState.Idle })
            assertEquals(before.fence, f.canonical.get()!!.fence)
            if (newerInput) f.host.beforeLocalMutation()
            f.release.countDown()
            await(f::diagnostics) { f.outcomes.isNotEmpty() }
            if (newerInput) {
                assertEquals(LiveOutcome.Expired, f.outcomes.single())
                await(f::diagnostics) { f.localRequests.size == 2 }
                f.assertLocalHistoryAndNewInput()
                await(f::diagnostics) { !f.localWorkerActive() }
                f.acceptLocal = true; assertTrue(f.runtime.retryLocalSettlement())
                await(f::diagnostics) { f.enrollmentEpoch() == 2L && !f.runtime.nativePublicationWithheld() }
                return@runTest
            }
            if (lost) {
                assertEquals(LiveOutcome.Expired, f.outcomes.single())
                assertTrue(f.runtime.nativePublicationWithheld())
                f.live.refreshAuthority(); assertTrue(f.published.none { it.state == RuntimeState.Idle })
                f.live.disconnected(); f.client.liveProtocol(0)
                f.now.addAndGet(6_000); f.runtime.wake(); testScheduler.advanceTimeBy(1000)
            } else assertEquals(LiveOutcome.Observed, f.outcomes.single())
            testScheduler.advanceTimeBy(1000)
            await(f::diagnostics) { f.canonical.get()?.state == RuntimeState.Idle && ActionKind.Transfer in f.canonical.get()!!.capabilities.actions }
            assertFalse(f.runtime.nativePublicationWithheld())
            if (lost) { f.client.liveProtocol(3); f.live.connected() }
            assertEquals(if (newer) 2L else 1L, f.canonical.get()!!.fence.controlEpoch)
            assertEquals(if (newer) 2L else 1L, f.published.last().controlEpoch)
            assertEquals(1, f.players); assertEquals(1, f.releases); assertNull(f.host.player)
            assertEquals(if (lost) 2 else 1, f.requests.size)
            assertTrue(f.requests.all { it == f.requests.first() })
            if (staleHttp) assertEquals(originalHttpSequence + 1, f.requests.single().snapshot.sequence)
            if (localPending) {
                assertFalse(f.runtime.retryLocalSettlement())
                f.host.beforeLocalMutation()
                await(f::diagnostics) { f.localRequests.size == 2 }
                f.assertLocalHistoryAndNewInput()
                await(f::diagnostics) { !f.localWorkerActive() }
                f.acceptLocal = true; assertTrue(f.runtime.retryLocalSettlement())
                await(f::diagnostics) { f.enrollmentEpoch() == 2L && !f.runtime.nativePublicationWithheld() }
            }
        } finally { f.close(); runCurrent(); Dispatchers.resetMain() }
    }
    private suspend fun TestScope.await(diagnostics: () -> String = { "" }, predicate: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(8)
        while (!predicate() && System.nanoTime() < deadline) {
            testScheduler.advanceTimeBy(20); runCurrent()
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle(); Thread.sleep(5)
        }
        assertTrue("Native Stop did not settle: ${diagnostics()}", predicate())
    }

    private class Fixture(scope: CoroutineScope, val lost: Boolean, val newer: Boolean, val modern: Boolean, val delayedLocal: Boolean) {
        private val directory = Files.createTempDirectory("receiver-stop-publication-")
        private val server = MockWebServer().also { it.start() }
        private val origin = server.url("/").toString().trimEnd('/')
        private val endpoint = rxEndpoint().copy(serverOrigin = origin)
        private val lease = requireNotNull(ReceiverProcessLease.acquireExclusive(directory.resolve("lease")))
        private val queue = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        private val time = "2026-10-14T14:00:00Z"
        private val logical = PlaybackSessionFence(rxId(90), 1)
        private val epoch = AtomicLong()
        private val localSequence = AtomicLong()
        @Volatile var acceptLocal = false
        @Volatile var readAuthorityBeyondObservation = false
        private val committed = AtomicReference<StoppedReceiverPlayback?>()
        val now = AtomicLong(1000)
        val canonical = AtomicReference<ReceiverSnapshot?>()
        val paths = CopyOnWriteArrayList<String>()
        val requests = CopyOnWriteArrayList<StoppedReceiverPlayback>()
        val localRequests = CopyOnWriteArrayList<LocalSupersession>()
        val registrations = CopyOnWriteArrayList<RegisterReceiverExecutor>()
        val published = CopyOnWriteArrayList<LivePlaybackState>()
        val outcomes = CopyOnWriteArrayList<LiveOutcome>()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        var players = 0; var releases = 0
        private var ready = false
        private lateinit var events: SessionPlayer.Events
        private val changes = MutableStateFlow(0)
        private val commands = Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).add(Player.COMMAND_GET_VOLUME).add(Player.COMMAND_SET_VOLUME).build()
        private val native = Proxy.newProxyInstance(ExoPlayer::class.java.classLoader, arrayOf(ExoPlayer::class.java)) { self, method, args -> when (method.name) {
            "getApplicationLooper" -> queue.applicationLooper
            "getPlaybackLooper" -> queue.playbackLooper
            "createMessage" -> queue.createMessage(args!![0] as androidx.media3.exoplayer.PlayerMessage.Target)
            "getAvailableCommands" -> commands
            "isCommandAvailable" -> commands.contains(args!![0] as Int)
            "getPlaybackState" -> if (ready) Player.STATE_ENDED else Player.STATE_IDLE
            "getCurrentPosition" -> 120022L
            "getDuration" -> 120021L
            "getVolume" -> 1f
            "getPlayWhenReady", "isPlaying" -> false
            "getPlayerError" -> null
            "hashCode" -> System.identityHashCode(self)
            "equals" -> self === args?.get(0)
            else -> null
        } } as ExoPlayer
        val host = PlaybackSessionHost({ error("No legacy viewer") }, changes, {
            players++
            object : SessionPlayer {
                override val media3 = native
                override val positionMs = 120022L
                override val durationMs = 120021L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { ready = true; events.changed() }
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() { releases++ }
            }
        }, ownerScope = scope)
        val receiver = ReceiverPresence(rxId(8), endpoint.deviceSessionId, endpoint.clientDeviceId, "Phone", ReceiverPlatform.AndroidPhone,
            1, "2026-10-14T14:03:00Z", PresenceState.Fresh)
        val client = ConnectedCompanionClient(CompanionHttpBinding(CompanionAuthority(origin, endpoint.accountId.value, "login", "pub",
            endpoint.serverAuthSessionId.value, endpoint.deviceSessionId.value, endpoint.clientDeviceId.value), origin, "fixture", { true }),
            OkHttpClient(), CompanionCommandJournal(directory.resolve("commands").toFile()), reliablePlaybackRequested = true, nativeObservationRequested = true, playbackSessionRequested = modern, passiveQuiescenceRequested = true)
        private val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 0.0, false, "source")
        private val ordinary = OrdinaryPlaybackOwner(host, endpoint, object : OrdinaryViewingTransport {
            override val scope = endpoint
            override fun current() = true
            override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> = error("No Begin")
            override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("No watch mutation")
        }, OrdinaryViewingFileStore({ directory.resolve("watch") }), scope, changes, { true }, { _, _ -> true }, { _, _ -> error("No new media preparation") }, { 0 }, {}, {})
        val runtime = AndroidReceiverRuntimeRoot(host, scope, ReceiverExecutionFileStore({ directory.resolve("native") }),
            { endpoint }, { true }, ReceiverPlatform.AndroidPhone, now::get, { _, _ -> ordinary }, { route }, { true }, {}, { _, _ -> }, processLease = lease)
        val live = LivePlaybackTarget(host, scope, now::get, ::publish, { _, result, _ -> outcomes += result }, runtime::liveAuthority,
            runtime::stopLivePlayback, runtime::nativeObservationEnabled, runtime::nativePublicationWithheld)
        init {
            host.onLocalMutation = { _, sequence -> runtime.localMutation(sequence) }
            client.liveProtocol(3)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse = respond(request)
            }
            val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 0, 60))
            })
            check(host.launchExecution(PlaybackExecution(ServiceIssuedPlaybackContext(rxContext(), 1), route, binding, changes)))
        }
        private fun publish(state: LivePlaybackState) {
            published += state
            // Model the actual premature WS-generation hazard without conflating transport counters.
            canonical.get()?.takeIf { state.generation > it.fence.localGeneration }?.let { old -> canonical.set(old.copy(
                fence = old.fence.copy(localGeneration = state.generation, controlEpoch = state.controlEpoch), context = state.context,
                state = state.state, position = state.position, sequence = old.sequence + 1)) }
        }
        private inline fun <reified T> reply(value: T) = MockResponse().setBody("""{"status":"success","data":${connectedJson.encodeToString(value)}}""")
        private fun authority() = ReceiverPlaybackAuthority(receiver.incarnation, epoch.get(), logical.takeIf { canonical.get()?.context != null }, rxContext().takeIf { canonical.get()?.context != null })
        private fun respond(request: RecordedRequest): MockResponse {
            paths += "${request.method} ${request.path}"
            return when (request.requestUrl!!.encodedPath) {
            "/api/v1/companion/capabilities" -> reply(PresenceCapabilities(1, true, true, emptyList(), false, false, 60, 180, 60, 64, 64, 30, 256, time))
            "/api/v1/companion/connected/capabilities" -> reply(ConnectedServiceCapabilities(1, listOf(ContextKind.Ordinary), listOf(ActionKind.PlaySelected, ActionKind.Transfer),
                true, true, true, true, 64, 64, 15, 15, 2, nativeObservationVersion = 1, playbackSessionVersion = if (modern) 1 else null, passiveQuiescenceVersion = 1))
            "/api/v1/companion/receivers/current" -> reply<ReceiverPresence?>(receiver)
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/enrollment" -> reply(ReceiverEnrollment(1, receiver, epoch.get(), localSequence.get(), canonical.get()?.sequence, time))
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/executor" -> {
                val registration = connectedJson.decodeFromString<RegisterReceiverExecutor>(request.body.readUtf8())
                registrations += registration; reply(registration)
            }
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/authority" -> {
                if (epoch.get() > (canonical.get()?.fence?.controlEpoch ?: 0)) readAuthorityBeyondObservation = true
                reply(authority())
            }
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/playback" -> {
                val observation = canonical.get() ?: return MockResponse().setResponseCode(503)
                if (observation.fence.controlEpoch != epoch.get()) return MockResponse().setResponseCode(409)
                val session = if (observation.context != null) PlaybackSession(logical.id, logical.ownershipRevision,
                    endpoint.clientDeviceId, receiver.incarnation, rxContext(), 1) else null
                reply(SessionPlaybackProjection(1, session, PlaybackOutputBinding(endpoint.clientDeviceId, receiver.incarnation,
                    null, observation.fence, session?.ownershipRevision), observation, null, null, PlaybackClockSample(rxId(93), 100, 200)))
            }
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/state" -> {
                val value = connectedJson.decodeFromString<ReceiverSnapshot>(request.body.readUtf8()); canonical.set(value); reply(value)
            }
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/local-events" -> {
                val value = connectedJson.decodeFromString<LocalSupersession>(request.body.readUtf8())
                localRequests += value
                if (!acceptLocal) MockResponse().setResponseCode(503).setHeadersDelay(if (delayedLocal && localRequests.size == 1) 500 else 0, TimeUnit.MILLISECONDS) else {
                    check(value.expectedControlEpoch == epoch.get()); epoch.incrementAndGet(); localSequence.set(value.localSequence)
                    // Local supersession changes authority, not the last actual observation.
                    reply(epoch.get())
                }
            }
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/stopped" -> stopped(request)
            "/api/v1/companion/connected/receivers/${receiver.incarnation.value}/commands" -> reply(CommandEventPage(emptyList(), 0))
            else -> MockResponse().setResponseCode(404)
            }
        }
        fun retainOlderHttpAcknowledgement() {
            val field = runtime.javaClass.getDeclaredField("lastServerSnapshot").also { it.isAccessible = true }
            val acknowledged = requireNotNull(field.get(runtime) as? ReceiverSnapshot)
            check(acknowledged.fence.localGeneration == host.nativeGeneration)
            field.set(runtime, acknowledged.copy(fence = acknowledged.fence.copy(localGeneration = acknowledged.fence.localGeneration - 1)))
            canonical.set(canonical.get()!!.copy(sequence = acknowledged.sequence + 100))
        }
        private fun field(target: Any, name: String) = target.javaClass.getDeclaredField(name).also { it.isAccessible = true }.get(target)
        fun localWorkerActive() = (field(runtime, "localWork") as? Job)?.isActive == true
        fun enrollmentRequired() = (field(runtime, "supervisor") as ReceiverAuthoritySupervisor).state.value is ReceiverAuthorityState.EnrollmentRequired
        fun enrollmentEpoch() = ((field(runtime, "supervisor") as ReceiverAuthoritySupervisor).state.value as? ReceiverAuthorityState.Enrolled)?.facts?.controlEpoch
        fun assertLocalHistoryAndNewInput() {
            val history = field(runtime, "retiredLocal") as List<*>
            val original = requireNotNull(history.single())
            assertEquals(localRequests.first(), field(original, "request")); assertNull(field(original, "acceptedEpoch"))
            assertEquals(0L, localRequests.first().expectedControlEpoch)
            assertEquals(1L, localRequests.last().expectedControlEpoch)
            val pending = requireNotNull(field(runtime, "pendingLocal"))
            assertEquals(localRequests.last(), field(pending, "request"))
            assertEquals(host.localMutationSequence, field(pending, "target"))
            assertTrue((field(runtime, "settledIntent") as Long) < host.localMutationSequence)
            assertTrue(runtime.nativePublicationWithheld())
        }
        fun diagnostics() = "paths=$paths host=${host.state.value} context=${host.context} generation=${host.nativeGeneration} players=$players"
        private fun stopped(request: RecordedRequest): MockResponse {
            val value = connectedJson.decodeFromString<StoppedReceiverPlayback>(request.body.readUtf8()); requests += value
            if (requests.size == 1) { entered.countDown(); check(release.await(8, TimeUnit.SECONDS)) }
            if (committed.get() == null) {
                if (value.expected != canonical.get()?.fence) return MockResponse().setResponseCode(409)
                committed.set(value); epoch.set(if (newer) 2 else 1)
                canonical.set(value.snapshot.copy(fence = value.snapshot.fence.copy(controlEpoch = epoch.get())))
            } else check(value == committed.get())
            return if (lost && requests.size == 1) MockResponse().setResponseCode(503)
            else reply(ReceiverPlaybackAuthority(receiver.incarnation, 1, null, null))
        }
        fun stopCommand() = LiveServerMessage.Execute(rxId(91), rxId(92), receiver.incarnation, "2026-10-14T14:00:05Z", LiveControl.Stop, logical, 0)
        fun close() {
            release.countDown(); runtime.close(); live.disconnected(); host.close(); queue.release(); lease.releaseForTest(); server.shutdown(); directory.toFile().deleteRecursively()
        }
    }
}
