@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.Density
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.android.ui.companion.*
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import com.ferrex.presentation.ffi.queueWindow
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.Rendering
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Real Material sheet and Media3 events, with a synthetic queue and account-free roster. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w360dp-h760dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneNowPlayingTest {
    private val tv = RemoteDeviceUi(DeviceKey("a", "tv"), "Living room", "tv", "TV · Ready", true, false)
    private val devices = listOf(tv,
        RemoteDeviceUi(DeviceKey("a", "desk"), "Office", "desktop", "Desktop · Paused · Drift", true, false),
        RemoteDeviceUi(DeviceKey("a", "other"), "Bedroom", "tv", "TV · Offline", false, true))
    private val item = QueueItem("one", "00000000-0000-4000-8000-000000000001", "The Crossing", "North Shore · S02 E04", null,
        2_880_000uL, 952_000uL, false, false, true)
    private val next = item.copy(key = "two", mediaId = "00000000-0000-4000-8000-000000000002",
        title = "First Light", subtitle = "North Shore · S02 E05")
    private val queue = queueWindow(QueueFacts(QueueSource.SERIES, "North Shore", "one", 2u, null, next,
        false, null, false), 0u, listOf(item, next))

    private class NativePlayer : SimpleBasePlayer(Looper.getMainLooper()) {
        private var playing = true
        override fun getState(): State = State.Builder()
            .setAvailableCommands(Player.Commands.Builder().addAll(Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_PLAY_PAUSE,
                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                Player.COMMAND_SEEK_BACK, Player.COMMAND_SEEK_FORWARD).build())
            .setSeekBackIncrementMs(15_000).setSeekForwardIncrementMs(30_000)
            .setPlaylist(listOf(MediaItemData.Builder("one").setMediaItem(MediaItem.fromUri("https://example.test/one"))
                .setDurationUs(2_880_000_000L).build()))
            .setContentPositionMs(952_000L)
            .setPlayWhenReady(playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setPlaybackState(Player.STATE_READY).build()
        fun pauseExternally() { playing = false; invalidateState() }
    }

    @Test fun destinationIsVisibleOnOpeningAndRemainsInPlaceThroughPauseMoveAndCancel() {
        val player = NativePlayer()
        var moved by mutableStateOf<RemoteDeviceUi?>(null)
        var dismissed = false
        var openedQueue = false
        render(360, 760, {
            LocalNowPlayingSheet(player, queue, null, null, { true }, { dismissed = true }, { openedQueue = true }) {
                PlaybackDestinations(devices, DeviceAction.Move, { moved = it },
                    notice = moved?.let { "Moving to ${it.name}…" },
                    onCancel = if (moved != null) ({ moved = null }) else null)
            }
        }) {
            capture("phone")
            val destination = tagged("remote-device:tv")
            assertTrue("destination=${destination.boundsInWindow} root=${destination.boundsInRoot}", destination.boundsInWindow.height >= 48f)
            assertTrue(destination.boundsInWindow.top >= tagged("local-toggle").boundsInWindow.bottom)
            assertTrue(tagged("local-previous").config.contains(SemanticsProperties.Disabled))
            assertFalse(tagged("local-next").config.contains(SemanticsProperties.Disabled))
            player.pauseExternally()
            settle()
            assertEquals("Play", tagged("local-toggle").config[SemanticsProperties.ContentDescription].single())
            tagged("remote-device:tv").click()
            settle()
            assertEquals(tv, moved)
            assertTrue(tagged("remote-device:desk").config.contains(SemanticsProperties.Disabled))
            assertFalse(dismissed)
            assertFalse(openedQueue)
            capture("moving")
            nodes().single { it.text() == "Cancel" }.click()
            settle()
            assertNull(moved)
            tagged("now-playing-queue").click()
            assertTrue(openedQueue)
        }
        player.release()
    }

    @Test
    @Config(qualifiers = "w740dp-h360dp-land-mdpi")
    fun landscapeHasSeparateReachableControlsAndDestinationsWithoutQueueData() {
        val player = NativePlayer()
        render(740, 360, {
            LocalNowPlayingSheet(player, null, CompanionDisplay("The Crossing", item.subtitle), null, { true }, {}, {}) {
                PlaybackDestinations(devices, DeviceAction.Move, {})
            }
        }) {
            capture("landscape")
            val control = tagged("local-toggle").boundsInWindow
            val target = tagged("remote-device:tv").boundsInWindow
            assertTrue("control=$control, device=$target", control.height >= 48f && target.height >= 48f && target.left > control.right)
            assertEquals("Back 15 seconds", tagged("local-back").config[SemanticsProperties.ContentDescription].single())
            assertEquals("Forward 30 seconds", tagged("local-forward").config[SemanticsProperties.ContentDescription].single())
        }
        player.release()
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-mdpi")
    fun expandedRemoteOffersThePhoneAsOneActionAndOfflineDevicesAreReadOnlyAtLargeType() {
        var choice: RemoteDeviceUi? = null
        val phone = RemoteDeviceUi(DeviceKey("a", "self"), "This phone", "phone", "Pixel · Ready", true, false)
        val ui = RemotePlayerUi(RemotePlayingUi("The extraordinarily long title of a journey across the ocean",
            item.subtitle, "Living room", "tv", Rendering.PAUSED, 952_000_000L, 2_880_000_000L, .7f, true),
            devices = listOf(phone, devices.last()))
        render(320, 640, {
            CompositionLocalProvider(LocalDensity provides Density(1f, 1.6f)) {
                PhoneRemoteNowPlayingPanel(ui, RemotePlayerActions({}, {}, {}, {}, {}, { choice = it }), {}, queue = queue, onOpenQueue = {})
            }
        }) {
            capture("large-type")
            val scroll = nodes().single { it.config.contains(SemanticsProperties.VerticalScrollAxisRange) }
            scroll.config[SemanticsActions.ScrollBy].action!!.invoke(0f, 640f)
            settle()
            assertTrue(tagged("remote-device:self").boundsInWindow.height >= 48f)
            tagged("remote-device:self").click()
            assertEquals(phone, choice)
            fun disclosure() = nodes().single { it.text().startsWith("Offline devices") }
            assertTrue(disclosure().boundsInWindow.height >= 48f)
            disclosure().click()
            settle()
            capture("offline")
            assertEquals("Expanded", disclosure().config[SemanticsProperties.StateDescription])
            val offline = tagged("remote-device:other")
            assertTrue("Expanded offline row at ${offline.boundsInRoot}", offline.boundsInWindow.height >= 48f)
            assertNull(offline.config.getOrNull(SemanticsActions.OnClick))
            assertEquals(phone, choice)
        }
    }

    @Test fun changedPlaybackRemovesReplacementConsentWithoutSendingAMove() {
        var title by mutableStateOf<String?>("Drift")
        var closed = false
        var replaced = false
        render(360, 760, {
            PlaybackReplacementDialog("Office", title, moving = true,
                onCancel = { closed = true }, onReplace = { replaced = true })
        }) {
            assertTrue(nodes().any { it.text().contains("Drift on Office") })
            assertTrue(nodes().any { it.text() == "Replace and move" })
            title = null
            settle()
            assertFalse(nodes().any { it.text() == "Replace and move" })
            nodes().single { it.text() == "Close" }.click()
            assertTrue(closed)
            assertFalse(replaced)
        }
    }

    private fun render(width: Int, height: Int, content: @Composable () -> Unit, inspect: Window.() -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        // Each test must advance its own Compose frames, even after Robolectric resets Choreographer.
        val frames = BroadcastFrameClock()
        val scope = CoroutineScope(Dispatchers.Main.immediate)
        val recomposer = Recomposer(scope.coroutineContext)
        try {
            scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
            controller.get().setContent(parent = recomposer, content = content)
            controller.visible()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val global = Class.forName("android.view.WindowManagerGlobal")
            @Suppress("UNCHECKED_CAST")
            val windows = global.getDeclaredField("mViews").apply { isAccessible = true }
                .get(global.getMethod("getInstance").invoke(null)) as List<View>
            Window(windows.toList(), width, height, frames).apply { settle() }.inspect()
        } finally {
            controller.pause().stop().destroy()
            recomposer.cancel()
            scope.cancel()
        }
    }

    private fun SemanticsNode.text() = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
    private fun SemanticsNode.click() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())

    private class Window(private val windows: List<View>, private val width: Int, private val height: Int,
        private val frames: BroadcastFrameClock) {
        private val root = windows.last()
        private var frame = 0L
        private val surface = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)

        // The Material sheet owns a second window. Lay out both through its opening animation.
        fun settle() {
            repeat(24) {
                Snapshot.sendApplyNotifications()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                frames.sendFrame(++frame * 32_000_000L)
                windows.forEach { view ->
                    view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    view.layout(0, 0, width, height)
                }
                // Dispatch draw also measures descendants subcomposed while scrolling.
                root.draw(Canvas(surface))
            }
        }

        fun nodes(): List<SemanticsNode> {
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            fun descendants(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::descendants)
            val owner = views(root).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            return descendants(owner.rootSemanticsNode)
        }
        fun tagged(tag: String): SemanticsNode {
            val nodes = nodes()
            return nodes.singleOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                ?: error("Expected $tag in ${nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.TestTag) }}")
        }

        fun capture(scene: String) {
            val directory = System.getenv("FERREX_NOW_PLAYING_CAPTURE_DIR")?.let(::File) ?: return
            directory.mkdirs()
            File(directory, "$scene.png").outputStream().use { surface.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }
}
