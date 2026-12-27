package com.ferrex.android.ui.player

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import androidx.activity.ComponentActivity
import android.view.MotionEvent
import android.view.ViewGroup
import androidx.compose.ui.semantics.*
import androidx.activity.ComponentDialog
import org.robolectric.shadows.ShadowDialog
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.playback.ChannelPlayerStatus
import com.ferrex.android.core.playback.ChannelRecovery
import com.ferrex.android.core.playback.ChannelLineupAction
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Production Compose recovery chrome, real D-pad/activation/Back events, no device/backend. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class ChannelRecoveryInputTest {
    @Test @Config(qualifiers = "w1280dp-h720dp-land-mdpi")
    fun tvRecoveryOwnsInitialFocusAndDpadActionsAndBack() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock()
        val dispatcher = StandardTestDispatcher()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        var frameNumber = 0L
        fun settle() {
            Snapshot.sendApplyNotifications()
            dispatcher.scheduler.runCurrent()
            clock.sendFrame(++frameNumber * 32_000_000L)
            dispatcher.scheduler.runCurrent()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        }
        var retries = 0; var skips = 0; var exits = 0; var discards = 0; var singles = 0; var reports = 0
        val last = ChannelRecovery(ChannelLineupAction.Kind.SkipLast, 12, 3, 1, 7, 8, "episode", null)
        val status = mutableStateOf(ChannelPlayerStatus("Weeknight favorites", "This programme couldn’t start.",
            false, false, position = 2, total = 3, recovery = last.copy(skip = ChannelLineupAction.Kind.NextTurn)))
        activity.get().setContent(parent = recomposer) { CompositionLocalProvider(LocalDensity provides Density(1f, 1f)) {
            FerrexTheme { ChannelRecoveryDialog {
                ChannelStatusChrome(status.value, { retries++ }, { skips++ }, { exits++ }, { discards++ }, tv = true,
                    onSkipTitle = { singles++ }, onDiagnostics = { reports++ })
            } }
        } }
        activity.visible()
        repeat(4) { settle() }
        val dialog = requireNotNull(ShadowDialog.getLatestDialog()) as ComponentDialog
        val root = requireNotNull(dialog.window).decorView
        root.dispatchWindowFocusChanged(true)
        fun frame() = repeat(4) {
            settle()
            root.measure(View.MeasureSpec.makeMeasureSpec(1280, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY))
            root.layout(0, 0, 1280, 720)
        }
        fun key(code: Int) {
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code)); frame()
        }
        try {
            frame(); frame()
            capture(root, "channel-recovery-tv-before-input.png")
            key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, retries)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, skips)
            key(KeyEvent.KEYCODE_DPAD_DOWN); key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, exits)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, reports)
            status.value = status.value.copy(personal = true, upNext = "Chapter three",
                recovery = last.copy(skip = ChannelLineupAction.Kind.NextTurn, canSkipTitle = true,
                    programme = "The hidden library · S01E02", savedPositionMs = 34_000))
            frame()
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            capture(root, "channel-recovery-single.png")
            key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, singles); assertEquals(1, skips)
            status.value = status.value.copy(position = 3, personal = false, upNext = null, recovery = last)
            frame()
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, skips)
            capture(root, "channel-recovery-last.png")
            dialog.onBackPressedDispatcher.onBackPressed(); frame(); assertEquals(1, exits)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER))
            status.value = status.value.copy(recovery = last.copy(generation = 4))
            frame()
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER))
            frame()
            assertEquals(1, skips)
            assertEquals(1, retries)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(2, skips)
            status.value = status.value.copy(pending = true, recovery = last.copy(skip = null, pendingOperation = "pending"),
                problem = "The server result is unconfirmed.")
            frame()
            key(KeyEvent.KEYCODE_DPAD_LEFT); key(KeyEvent.KEYCODE_DPAD_LEFT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(0, discards)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, discards)
            key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(2, retries)
            dialog.onBackPressedDispatcher.onBackPressed(); frame(); assertEquals(2, exits)
            capture(root, "channel-recovery-tv.png")
        } finally {
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
            activity.pause().stop().destroy()
        }
    }
    @Test fun phoneRecoveryRendersAtNarrowWidthWithLargeText() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        activity.get().setContent { CompositionLocalProvider(LocalDensity provides Density(1f, 2f)) {
            FerrexTheme { Surface(Modifier.fillMaxSize()) {
                ChannelStatusChrome(ChannelPlayerStatus("A deliberately long channel title that must wrap", "The server result is unconfirmed. Retry or discard and reload.", false, true,
                    position = 2, total = 3, upNext = "A deliberately long next episode title"), {}, {}, {}, {})
            } }
        } }
        activity.visible()
        try {
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(150))
            val view = activity.get().window.decorView
            view.measure(View.MeasureSpec.makeMeasureSpec(360, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY))
            view.layout(0, 0, 360, 960)
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(150))
            assertEquals(360, view.width); assertEquals(960, view.height)
            capture(view, "channel-recovery-phone-large-text.png")
        } finally { activity.pause().stop().destroy() }
    }
    @Test @Config(sdk = [28], qualifiers = "w392dp-h790dp-port-mdpi")
    fun phoneRecoveryTakesTouchAndNeverConfirmsAnOldEpisode() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        val clock = BroadcastFrameClock()
        val dispatcher = StandardTestDispatcher()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        val host = activity.get().window.decorView
        host.dispatchWindowFocusChanged(true)
        val last = ChannelRecovery(ChannelLineupAction.Kind.SkipLast, 16, 3, 1, 9, 10, "episode", null,
            programme = "The long road home", savedPositionMs = 2_785_000)
        val status = mutableStateOf(ChannelPlayerStatus("Late nights", "This programme couldn’t start.",
            false, false, position = 4, total = 4, recovery = last))
        var skips = 0; var retries = 0; var exits = 0
        activity.get().setContent(parent = recomposer) { CompositionLocalProvider(LocalDensity provides Density(1f, 1.3f)) {
            FerrexTheme { ChannelRecoveryDialog {
                ChannelStatusChrome(status.value, { retries++ }, { skips++ }, { exits++ }, {})
            } }
        } }
        activity.visible()
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
        var frameNumber = 0L
        val bitmap = Bitmap.createBitmap(392, 790, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        var front = host
        // Apply the state update to the actual dialog before the next touch.
        // Robolectric has no display clock for recomposition or placement.
        fun frame() {
            repeat(12) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++frameNumber * 32_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                val dialog = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView
                if (dialog != null && front !== dialog) {
                    front.dispatchWindowFocusChanged(false)
                    dialog.dispatchWindowFocusChanged(true)
                    front = dialog
                }
                for (view in listOfNotNull(host, dialog)) {
                    views(view).forEach { it.forceLayout() }
                    view.measure(View.MeasureSpec.makeMeasureSpec(392, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(790, View.MeasureSpec.EXACTLY))
                    view.layout(0, 0, 392, 790)
                    view.draw(canvas)
                }
            }
        }
        frame()
        val dialog = requireNotNull(ShadowDialog.getLatestDialog())
        val root = requireNotNull(dialog.window).decorView
        fun node(label: String): SemanticsNode {
            val owner = views(root).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            fun tree(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::tree)
            val nodes = tree(owner.rootSemanticsNode)
            return nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true
            } ?: error("Missing $label in " + nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text) })
        }
        fun press(label: String, held: (() -> Unit)? = null) {
            val hit = node(label).boundsInWindow
            assertTrue("Action must fit", hit.width > 0 && hit.height > 0 && hit.bottom <= root.height)
            val start = android.os.SystemClock.uptimeMillis()
            for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                val event = MotionEvent.obtain(start, android.os.SystemClock.uptimeMillis(), action, hit.center.x, hit.center.y, 0)
                event.source = android.view.InputDevice.SOURCE_TOUCHSCREEN
                try {
                    assertTrue("Dialog missed $label at $hit on action $action", dialog.dispatchTouchEvent(event))
                } finally { event.recycle() }
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                if (action == MotionEvent.ACTION_DOWN && held != null) { held(); frame() }
            }
            frame()
        }
        try {
            frame(); frame()
            capture(root, "channel-recovery-phone.png")
            press("Skip last title")
            assertEquals(0, skips)
            capture(root, "channel-recovery-phone-confirm.png")
            node("Cancel")
            status.value = status.value.copy(recovery = last.copy(generation = 4))
            frame()
            node("Retry")
            press("Skip last title")
            assertEquals(0, skips)
            press("Cancel")
            press("Retry")
            assertEquals(1, retries)
            press("Skip last title"); press("Skip last title")
            assertEquals(1, skips); assertEquals(0, exits)
            val next = last.copy(skip = ChannelLineupAction.Kind.NextTitle, generation = 5)
            status.value = status.value.copy(recovery = next)
            frame()
            press("Skip title") { status.value = status.value.copy(recovery = next.copy(generation = 6)) }
            assertEquals(1, skips)
            press("Skip title")
            assertEquals(2, skips)
        } finally {
            views(host).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
            bitmap.recycle()
            activity.pause().stop().destroy()
        }
    }

    private fun capture(view: View, name: String) {
        val directory = System.getenv("FERREX_CHANNEL_RECOVERY_CAPTURE_DIR")?.let(::File) ?: return
        directory.mkdirs()
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap)); File(directory, name).outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }; bitmap.recycle()
    }
}
