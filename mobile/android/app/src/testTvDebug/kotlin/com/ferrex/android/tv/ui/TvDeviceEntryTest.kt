package com.ferrex.android.tv.ui

import android.app.Application
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.*
import com.ferrex.android.tv.ui.channels.TvChannelPlayerPresentation
import com.ferrex.android.ui.theme.FerrexTheme
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

/** Use the largest TV setting, with the channel and stream tools all present. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class TvDeviceEntryTest {
    @Test
    fun devicesIsVisibleBetweenStreamDetailsAndNextAndRecoversFocusOnDismiss() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val root = activity.window.decorView
        val dispatcher = StandardTestDispatcher()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        val playback = FocusRequester()
        var opened by mutableStateOf(false)
        var storyOpened = false
        var exchanges = 0
        var timestamp = 0L
        fun frame() {
            repeat(10) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++timestamp * 16_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
                root.measure(View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(540, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, 960, 540)
            }
        }
        fun views(v: View): List<View> = listOf(v) +
            if (v is ViewGroup) (0 until v.childCount).flatMap { views(v.getChildAt(it)) } else emptyList()
        fun control(tag: String): SemanticsNode {
            val owner = views(root).firstNotNullOf { v ->
                v.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(v) as? SemanticsOwner
            }
            fun nodes(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::nodes)
            return nodes(owner.rootSemanticsNode).single { it.config.getOrNull(SemanticsProperties.TestTag) == "tv-player:$tag" }
        }
        fun press(key: Int) {
            activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, key))
            activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, key))
            frame()
        }
        try {
            activity.setContent(parent = recomposer) {
                FerrexTheme {
                    TvUiScaled(rows = 2) {
                        TvCompactPlayerControls(20_000, 60_000, true, "English", "Off", playback,
                            {}, {}, {}, {}, {}, {}, channelNext = TvChannelPlayerPresentation("Next", true, {}),
                            onQuality = {}, onDetails = {}, onDevices = { opened = true }, partyOpen = opened,
                            onStory = { storyOpened = true }, onExchange = { exchanges++ })
                    }
                }
            }
            controller.visible()
            root.dispatchWindowFocusChanged(true)
            frame()
            playback.requestFocus()
            frame()
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            assertTrue(control("backward").config[SemanticsProperties.Focused])
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            val exchange = control("exchange")
            assertTrue(exchange.config[SemanticsProperties.Focused])
            assertTrue(exchange.boundsInRoot.width >= 48 && exchange.boundsInRoot.right <= control("backward").boundsInRoot.left)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, exchanges)
            playback.requestFocus()
            frame()
            for (tag in listOf("forward", "audio", "subtitle", "quality", "status", "story", "devices")) {
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertTrue("Focus on $tag", control(tag).config[SemanticsProperties.Focused])
                if (tag == "story") {
                    press(KeyEvent.KEYCODE_DPAD_CENTER)
                    assertTrue(storyOpened)
                }
            }
            val device = control("devices").boundsInRoot
            val next = control("next").boundsInRoot
            assertTrue("Device action $device, next $next",
                device.width >= 48 && device.right <= next.left && next.width >= 48 && next.right <= 960)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertTrue(opened)
            playback.requestFocus()
            frame()
            opened = false
            frame()
            assertTrue(control("devices").config[SemanticsProperties.Focused])
        } finally {
            controller.pause().stop().destroy()
            runner.cancel()
            recomposer.cancel()
        }
    }
}
