@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.content.Intent
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.view.KeyEvent
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.service.FerrexPlaybackService
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import com.ferrex.android.core.playback.service.keepsAwake
import com.ferrex.android.core.playback.service.onHeadphonesGone
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowPowerManager

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlaybackMediaServiceTest {
    private val dispatcher = StandardTestDispatcher()
    private val retained = PlaybackServiceConnection::class.java.getDeclaredField("retained").apply { isAccessible = true }
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { retained.set(null, null); Dispatchers.resetMain() }

    /** While nothing plays, the system announces no noise. The device itself is gone all the same. */
    @Test fun headphonesThatComeOffAreHeardWithoutAPlayer() {
        val app = RuntimeEnvironment.getApplication()
        val audio = org.robolectric.Shadows.shadowOf(app.getSystemService(AudioManager::class.java))
        fun unplug(type: Int) {
            val output = AudioDeviceInfoBuilder.newBuilder().setType(type).build()
            audio.addOutputDevice(output, true); audio.removeOutputDevice(output, true); ShadowLooper.idleMainLooper()
        }
        var gone = 0
        val end = onHeadphonesGone(app) { gone++ }
        unplug(AudioDeviceInfo.TYPE_HDMI)
        assertEquals("a television is nobody's headphones", 0, gone)
        unplug(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
        assertEquals(1, gone)
        unplug(AudioDeviceInfo.TYPE_WIRED_HEADPHONES)
        assertEquals(2, gone)
        end()
        unplug(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
        assertEquals(2, gone)
    }

    @Test fun aWaitKeepsTheDeviceAwakeAndNeverForGood() {
        val awake = keepsAwake(RuntimeEnvironment.getApplication())
        awake(false)
        awake(true); awake(true)
        val lock = requireNotNull(ShadowPowerManager.getLatestWakeLock())
        assertTrue(lock.isHeld)
        awake(false)
        assertFalse("once is enough, however often it was asked for", lock.isHeld)
        awake(true)
        ShadowLooper.idleMainLooper(151, java.util.concurrent.TimeUnit.SECONDS)
        assertFalse(lock.isHeld)
    }

    /** What plays loads from the server that is away as well. Next waits all the same, like Next on the screen. */
    @Test fun aNextFromOutsideTheScreenOutlivesAnEpisodeThatStops() = runTest(dispatcher) {
        val changes = MutableStateFlow(0)
        val app = RuntimeEnvironment.getApplication()
        val exo = ExoPlayer.Builder(app).build()
        exo.setMediaItem(MediaItem.Builder().setMediaId("local").setUri("https://example.test/unused").build())
        fun id(n: Int) = "00000000-0000-4000-8000-%012d".format(n)
        fun route(n: Int) = PlaybackRouteContract(id(100 + n), id(n), BrowseMediaType.Episode, 0.0, false, "source")
        fun row(n: Int) = QueueItem(id(n), id(n), "Episode $n", "S01 E0$n", null, 10_000uL, 0uL, false, false, true)
        lateinit var events: SessionPlayer.Events
        val host = PlaybackSessionHost({ null }, changes, {
            object : SessionPlayer {
                override val media3 = exo
                override val positionMs = 0L
                override val durationMs = 0L
                override val playing = false
                override fun prepare(playback: PreparedPlayback) {} // Do not fetch or decode a stream in this service fixture.
                override fun listen(value: SessionPlayer.Events) { events = value }
                override fun release() { exo.release() }
            }
        }, serviceReady = false)
        val waiting = mutableListOf<() -> Boolean>()
        val queue = PlaybackQueueBinding(host, read = {
            PlaybackQueueSnapshot(QueueFacts(QueueSource.SERIES, "Series", id(1), 2u, null, row(2), false, upNext = null, channelNextTurn = false),
                listOf(row(1), row(2)), mapOf(id(2) to route(2)))
        }, start = { _, current, _ -> waiting += current; true })
        host.queueBinding = queue
        retained.set(null, host)
        val controller = Robolectric.buildService(FerrexPlaybackService::class.java).create()
        try {
            assertTrue(host.launchExecution(PlaybackExecution(object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }, route(1),
                BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                    preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route(1), "https://example.test/unused", 0, 60)) }), changes)))
            runCurrent(); queue.refresh(); ShadowLooper.idleMainLooper(); runCurrent()
            val notifications = org.robolectric.Shadows.shadowOf(controller.get().getSystemService(android.app.NotificationManager::class.java))
            val next = notifications.getNotification(1001).actions.single { it.title == "Next" }
            controller.get().onStartCommand(org.robolectric.Shadows.shadowOf(next.actionIntent).savedIntent, 0, 1)
            assertTrue(waiting.single()())
            events.error(PlaybackFailure(PlaybackFailureKind.Unavailable, "It stopped")); runCurrent()
            assertFalse("the notification has nothing more to offer", host.notificationControlsCurrent)
            assertTrue(waiting.single()())
            host.finish(); runCurrent()
            assertFalse(waiting.single()())
        } finally {
            controller.destroy()
            host.close()
        }
    }

    @Test fun coldServiceStartDoesNotCreateAPlaybackSessionOrRestoreMedia() {
        assertNull(PlaybackServiceConnection.current())
        val controller = Robolectric.buildService(FerrexPlaybackService::class.java).create()
        try {
            val shadow = org.robolectric.Shadows.shadowOf(controller.get())
            assertEquals(android.app.Service.START_NOT_STICKY, controller.get().onStartCommand(null, 0, 1))
            // The possible foreground start is answered before the ownerless service stops itself.
            assertEquals(1001, shadow.lastForegroundNotificationId)
            assertTrue(shadow.isForegroundStopped)
            assertTrue(shadow.isStoppedBySelf)
            assertEquals(1, shadow.stopSelfId)
            assertNull(PlaybackServiceConnection.current())
        } finally { controller.destroy() }
    }

    @Test fun warmServiceWithRetainedPlaceStopsOnlyAfterOnStartCommandAnswersTheStart() = runTest(dispatcher) {
        val changes = MutableStateFlow(0)
        val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 0.0, false, "source")
        val host = PlaybackSessionHost({ BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
            preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", 0, 60)) }) },
            changes, {
                object : SessionPlayer {
                    override val media3: Player? = null // Nothing loaded, as after a failed preparation.
                    override val positionMs = 0L
                    override val durationMs = 0L
                    override val playing = false
                    override fun prepare(playback: PreparedPlayback) {}
                    override fun listen(events: SessionPlayer.Events) {}
                    override fun release() {}
                }
            }, ownerScope = backgroundScope)
        try {
            assertTrue(host.launch(route, startPaused = true)); runCurrent()
            host.serviceDetached() // The earlier service instance was destroyed; the process stays warm.
            retained.set(null, host)
            for (start in listOf(Intent(Intent.ACTION_MEDIA_BUTTON), Intent())) {
                assertTrue(host.hasRetainedPlace)
                val controller = Robolectric.buildService(FerrexPlaybackService::class.java, start).create()
                try {
                    val shadow = org.robolectric.Shadows.shadowOf(controller.get())
                    ShadowLooper.idleMainLooper()
                    // Stopping before onStartCommand would leave a foreground start unanswered.
                    assertFalse(shadow.isStoppedBySelf)
                    controller.startCommand(0, 1)
                    if (start.action == Intent.ACTION_MEDIA_BUTTON) {
                        assertEquals(1001, shadow.lastForegroundNotificationId)
                        assertTrue(shadow.isForegroundStopped)
                    }
                    assertTrue(shadow.isStoppedBySelf)
                } finally { controller.destroy() }
            }
        } finally { host.close() }
    }

    @Test fun oneRealMediaSessionChangesDelegateWithoutStoppingLocalAndIgnoresForgedServiceIntents() = runTest(dispatcher) {
        val changes = MutableStateFlow(0)
        val app = RuntimeEnvironment.getApplication()
        val local = ExoPlayer.Builder(app).build()
        val remote = ExoPlayer.Builder(app).build()
        local.setMediaItem(MediaItem.Builder().setMediaId("local").setUri("https://example.test/unused").build())
        remote.setMediaItem(MediaItem.Builder().setMediaId("remote").setUri("https://example.test/unused").build())
        val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 0.0, false, "source")
        val host = PlaybackSessionHost({ null }, changes, {
            object : SessionPlayer {
                override val media3 = local
                override val positionMs = 0L
                override val durationMs = 0L
                override val playing = false
                override fun prepare(playback: PreparedPlayback) {} // Do not fetch or decode a stream in this service fixture.
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() { local.release() }
            }
        }, serviceReady = false)
        val notificationBitmap = android.graphics.Bitmap.createBitmap(32, 18, android.graphics.Bitmap.Config.ARGB_8888)
        val bytes = java.io.ByteArrayOutputStream().apply {
            notificationBitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, this)
        }.toByteArray()
        host.notificationArtwork = {
            if (host.notificationPlayer === local) PlaybackArtworkSource("local-art", { host.notificationPlayer === local }) {
                PlaybackArtwork(notificationBitmap, bytes)
            } else null
        }
        retained.set(null, host)
        val controller = Robolectric.buildService(FerrexPlaybackService::class.java).create()
        try {
            assertTrue(host.launchExecution(PlaybackExecution(object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }, route,
                BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                    preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/unused", 0, 60)) }), changes)))
            runCurrent(); ShadowLooper.idleMainLooper()
            assertTrue(host.notificationControlsCurrent)
            val service = controller.get()
            val notifications = org.robolectric.Shadows.shadowOf(service.getSystemService(android.app.NotificationManager::class.java))
            assertNotNull(notifications.getNotification(1001).getLargeIcon())
            val sessionField = FerrexPlaybackService::class.java.getDeclaredField("session").apply { isAccessible = true }
            val session = sessionField.get(service)
            assertNotNull(session)
            fun playAction(): Intent {
                val play = notifications.getNotification(1001).actions.single { it.title == "Play" }
                return org.robolectric.Shadows.shadowOf(play.actionIntent).savedIntent
            }
            val oldPlay = playAction()
            val forged = Intent("com.ferrex.android.playback.TRANSPORT")
                .putExtra("transport", "Play").putExtra("notificationNonce", "unrecognized")
            service.onStartCommand(forged, 0, 1)
            service.onStartCommand(Intent(Intent.ACTION_MEDIA_BUTTON).putExtra(Intent.EXTRA_KEY_EVENT,
                KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY)), 0, 2)
            ShadowLooper.idleMainLooper()
            assertFalse(local.playWhenReady)
            var closed = 0
            assertTrue(host.selectRemote(object : RemotePlaybackBinding {
                override val player: Player = remote
                override val changes = changes
                override fun isCurrent() = true
                override fun expiresInMillis() = 60000L
                override fun close() { closed++; remote.release() }
            }))
            runCurrent(); ShadowLooper.idleMainLooper()
            assertSame(session, sessionField.get(service))
            assertSame(local, host.player)
            assertSame(remote, host.notificationPlayer)
            service.onStartCommand(oldPlay, 0, 3)
            assertFalse(local.playWhenReady)
            assertFalse(remote.playWhenReady)
            assertNull(notifications.getNotification(1001).getLargeIcon())
            host.selectLocal()
            assertEquals(1, closed)
            assertSame(local, host.notificationPlayer)
            service.onStartCommand(playAction(), 0, 4)
            assertTrue(local.playWhenReady)
        } finally {
            controller.destroy()
            host.close()
        }
    }
}
