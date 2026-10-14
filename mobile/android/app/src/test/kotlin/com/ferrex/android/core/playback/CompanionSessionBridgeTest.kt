@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.playback.service.FerrexPlaybackService
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class CompanionSessionBridgeTest {
    private val dispatcher = StandardTestDispatcher()
    private val retained = PlaybackServiceConnection::class.java.getDeclaredField("retained").apply { isAccessible = true }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { retained.set(null, null); Dispatchers.resetMain() }

    private inner class Fixture(val test: TestScope) {
        val now get() = test.testScheduler.currentTime + 100
        val local = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build().apply {
            setMediaItem(MediaItem.Builder().setMediaId("local").setUri("https://example.test/unused").build())
        }
        var preparations = 0
        var progress = 0
        var exits = 0
        val sent = mutableListOf<CompanionOperation>()
        val controller = CompanionController(object : CompanionOperationTransport {
            override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) { sent += operation }
            override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {}
        }, { now })
        val host = PlaybackSessionHost({ null }, MutableStateFlow(0), {
            object : SessionPlayer {
                override val media3 = local
                override val positionMs = 12000L
                override val durationMs = 100000L
                override val playing = true
                override fun prepare(playback: PreparedPlayback) { preparations++ } // No fetch or decode in this fixture.
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() { local.release() }
            }
        }, serviceReady = false)
        val service: org.robolectric.android.controller.ServiceController<FerrexPlaybackService>
        val authority = CompanionAuthority("https://example.test", "account", "login")
        val remoteKey = ReceiverKey("tv", "inc")
        val localKey = ReceiverKey("phone", "local-inc")
        val capabilities = setOf(CompanionCapability.Play, CompanionCapability.Pause, CompanionCapability.Seek, CompanionCapability.NextEpisode, CompanionCapability.NextItem)
        val target = CompanionTarget(remoteKey, "TV", CompanionPlatform.AndroidTv, 30000, capabilities)
        val phone = CompanionTarget(localKey, "Phone", CompanionPlatform.AndroidPhone, 30000, capabilities)
        var fence: CompanionReadFence
        init {
            retained.set(null, host)
            service = Robolectric.buildService(FerrexPlaybackService::class.java).create()
            val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 0.0, false, "source")
            assertTrue(host.launchExecution(PlaybackExecution(object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }, route,
                BoundPlaybackSession(null, null, null,
                    object : PlaybackProgressReporter {
                        override suspend fun reportProgress(route: PlaybackRouteContract, positionSeconds: Double, durationSeconds: Double): ApiResult<Unit> {
                            progress++; return ApiResult.Success(Unit)
                        }
                    }, { true }, {}, {}, { _, _ -> exits++ },
                    preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", 0, 60)) }), MutableStateFlow(0))))
            controller.bindAuthority(authority)
            controller.publishTargets(controller.readFence()!!, listOf(target, phone))
            fence = controller.chooseDestination(remoteKey)!!
            controller.publishSelection(fence, CompanionSelection(authority, target, "grant", 1, 30000, capabilities))
            controller.publishObservation(fence, CompanionObservation(remoteKey, 1, "session", 1, 1, "context", "Movie",
                status = CompanionPlaybackStatus.Playing, positionMillis = 20000, durationMillis = 100000,
                observedAtMillis = 100, freshUntilMillis = 500, capabilities = capabilities))
            host.bindCompanion(controller, { now }, { it == localKey })
        }
        fun idle() { test.runCurrent(); Shadows.shadowOf(Looper.getMainLooper()).idle() }
        fun session(): Any? = FerrexPlaybackService::class.java.getDeclaredField("session").apply { isAccessible = true }.get(service.get())
        fun close() { service.destroy(); host.close() }
    }

    @Test fun displayedNotificationNextCannotRetargetANewContextAndFreshNextUsesTheTypedOneItemBridge() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.idle()
            val first = f.controller.state.value.observation!!.copy(sequence = 2, sessionId = "channel-session", contextReference = "ticket-a",
                localGeneration = 2, next = CompanionNext.Item, contextKind = CompanionContextKind.FiniteChannel)
            f.controller.publishObservation(f.fence, first); f.idle()
            val generation = f.host.controlGeneration
            val displayed = f.host.captureRemoteNext(generation)!!
            assertEquals(CompanionCommand.Next(CompanionNext.Item), displayed.command)
            val remote = f.host.notificationPlayer!!
            assertEquals(1, remote.currentTimeline.windowCount)
            assertFalse(remote.isCommandAvailable(Player.COMMAND_SEEK_TO_NEXT))
            val manager = RuntimeEnvironment.getApplication().getSystemService(android.app.NotificationManager::class.java)
            val notification = Shadows.shadowOf(manager).getNotification(1001)
            val oldNext = notification.actions.single { it.title.toString() == "Next item" }.actionIntent
            val oldIntent = Shadows.shadowOf(oldNext).savedIntent
            f.controller.publishObservation(f.fence, first.copy(sequence = 3, contextReference = "ticket-b", localGeneration = 3)); f.idle()
            assertEquals(generation, f.host.controlGeneration) // Same target; only the displayed source changed.
            f.service.get().onStartCommand(oldIntent, 0, 1)
            assertTrue(f.sent.isEmpty())
            assertTrue(runCatching { f.host.requestRemote(displayed, generation).get() }.isFailure)
            assertTrue(f.sent.isEmpty())
            val freshNotification = Shadows.shadowOf(manager).getNotification(1001)
            val currentNext = freshNotification.actions.single { it.title.toString() == "Next item" }.actionIntent
            assertNotEquals(oldIntent.data, Shadows.shadowOf(currentNext).savedIntent.data)
            f.service.get().onStartCommand(Shadows.shadowOf(currentNext).savedIntent, 0, 2)
            assertEquals(1, f.sent.size)
            assertEquals(CompanionCommand.Next(CompanionNext.Item), f.sent.single().command)
            assertEquals("channel-session", f.sent.single().expectedSessionId)
            assertEquals("ticket-b", f.sent.single().expectedObservation!!.contextReference)
            assertEquals(3L, f.sent.single().expectedObservation!!.localGeneration)
            assertEquals(1, remote.currentTimeline.windowCount)
            assertSame(f.local, f.host.player)
            assertEquals(1, f.preparations); assertEquals(0, f.exits)
        } finally { f.close() }
    }

    @Test fun serviceTickExpiresRemoteObservationWhileRetainingOneSessionAndLocalProgress() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.idle()
            val session = f.session()
            val remote = f.host.notificationPlayer!!
            assertTrue(remote is CompanionRemotePlayer)
            assertTrue(remote.isPlaying)
            assertEquals(20000, remote.currentPosition)
            assertEquals(1, f.preparations)
            advanceTimeBy(400); f.idle() // No Activity or incoming observation is needed for this deadline.
            assertFalse(f.controller.state.value.observationFresh)
            assertEquals(Player.STATE_IDLE, remote.playbackState)
            assertFalse(remote.isPlaying)
            assertFalse(remote.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
            assertEquals(20000, remote.currentPosition)
            advanceTimeBy(9600); f.idle()
            assertEquals(1, f.progress)
            assertEquals(0, f.exits)
            assertSame(f.local, f.host.player)
            assertSame(session, f.session())
            assertTrue(f.sent.isEmpty())
        } finally { f.close() }
    }

    @Test fun passiveFactsCannotRetryDeniedServiceStartAndNewExplicitSelectionCan() = runTest(dispatcher) {
        var starts = 0
        val now = { testScheduler.currentTime + 100 }
        val controller = CompanionController(object : CompanionOperationTransport {
            override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) { fail("No effect is authorized") }
            override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {}
        }, now)
        val host = PlaybackSessionHost({ null }, MutableStateFlow(0), { error("No local launch") },
            requestService = { starts++; false }, serviceReady = false)
        try {
            val authority = CompanionAuthority("https://example.test", "account", "login")
            val key = ReceiverKey("tv", "inc")
            val target = CompanionTarget(key, "TV", CompanionPlatform.AndroidTv, 1000)
            controller.bindAuthority(authority)
            controller.publishTargets(controller.readFence()!!, listOf(target))
            val first = controller.chooseDestination(key)!!
            controller.publishSelection(first, CompanionSelection(authority, target, "grant", 1, 1000, emptySet()))
            host.bindCompanion(controller, now, { false })
            runCurrent()
            assertEquals(1, starts)
            controller.publishObservation(first, CompanionObservation(key, 1, "session", 1, 1, "context", "Movie",
                status = CompanionPlaybackStatus.Paused, positionMillis = 20000, durationMillis = 100000,
                observedAtMillis = 100, freshUntilMillis = 500, capabilities = emptySet()))
            runCurrent()
            assertEquals(1, starts)
            val explicit = controller.chooseDestination(key)!!
            controller.publishSelection(explicit, CompanionSelection(authority, target, "new-grant", 1, 1000, emptySet()))
            runCurrent()
            assertEquals(2, starts)
            assertNull(host.activeRoute)
        } finally { host.close() }
    }

    @Test fun pendingCommandDoesNotMaskObservedStateAndChoosingPhoneOnlyChangesTheDelegate() = runTest(dispatcher) {
        val f = Fixture(this)
        try {
            f.idle()
            val session = f.session()
            val oldGeneration = f.host.controlGeneration
            val remote = f.host.notificationPlayer!!
            assertTrue(f.host.requestRemote(CompanionCommand.Pause, oldGeneration).isDone)
            assertEquals(CompanionOperationStatus.Sending, f.controller.state.value.operation!!.status)
            assertTrue(remote.isPlaying)
            val operation = f.sent.single()
            f.controller.publishObservation(f.fence, f.controller.state.value.observation!!.copy(sequence = 2,
                status = CompanionPlaybackStatus.Paused, positionMillis = 22000, causedByOperationId = operation.id))
            f.idle()
            assertFalse(remote.isPlaying)
            assertEquals(22000, remote.currentPosition)
            val localFence = f.controller.chooseDestination(f.localKey)!!
            f.controller.publishSelection(localFence, CompanionSelection(f.authority, f.phone, "local-grant", 1, 30000, f.capabilities))
            f.idle()
            assertSame(f.local, f.host.notificationPlayer)
            assertSame(f.local, f.host.player)
            assertSame(session, f.session())
            assertEquals(1, f.preparations)
            assertEquals(0, f.exits)
            assertTrue(f.controller.state.value.operationJournal.any { it.operation.id == operation.id && it.status == CompanionOperationStatus.Unknown })
            assertThrows(java.util.concurrent.ExecutionException::class.java) {
                f.host.requestRemote(CompanionCommand.Play, oldGeneration).get()
            }
            assertEquals(1, f.sent.size)
        } finally { f.close() }
    }
}
