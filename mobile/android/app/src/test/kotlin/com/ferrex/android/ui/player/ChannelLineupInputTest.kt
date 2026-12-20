package com.ferrex.android.ui.player

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.presentation.ffi.queueWindow
import java.io.File
import java.time.Duration
import kotlinx.coroutines.*
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class ChannelLineupInputTest {
    @Test @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun televisionOpensOnCloseAndOnlyTheTurnButtonAdvancesPlayback() =
        exercise(true, 960, 540, 1f)

    @Test @Config(qualifiers = "w360dp-h780dp-port-mdpi")
    fun phoneRetainsTheCurrentTitleAtLargeTextSizes() =
        exercise(false, 360, 780, 1.6f)

    @Test @Config(qualifiers = "w760dp-h360dp-land-mdpi")
    fun phoneRetainsTheCurrentTitleInLandscape() =
        exercise(false, 760, 360, 1.25f)

    private fun exercise(tv: Boolean, width: Int, height: Int, scale: Float) {
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        val original = personalSession()
        val current = original.current_turn!!.items.first().copy(title = "A long journey home")
        val next = current.copy(title = "The coast beyond the mountains", occurrence_id = CH_SOURCE, viewing_id = CH_SOURCE)
        val turn = original.current_turn!!.copy(items = listOf(current, next))
        val session = ChannelSessionDocument.Personal(original.copy(current_turn = turn, next_item = next))
        val snapshot = channelPlaybackQueue(ChannelDocument.Personal(
            personalDefinition().copy(title = "Late nights and weekend adventures")), session, current.occurrence_id, true)
        val queue = queueWindow(snapshot.facts, 0u, snapshot.items)
        val action = requireNotNull(channelLineupAction(
            ChannelPlaybackContext.Personal(channelBinding(), 1, 2, original.ticket!!), session, 3, true))
        var displayed by mutableStateOf(action)
        val advances = mutableListOf<ChannelLineupAction>()
        var closes = 0
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val root = activity.get().window.decorView
        val clock = BroadcastFrameClock()
        val dispatcher = StandardTestDispatcher()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        val picture = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(picture)
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
        var frame = 0L
        var front = root
        fun settle() {
            repeat(18) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++frame * 32_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                val dialog = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView
                if (dialog != null && front !== dialog) {
                    front.dispatchWindowFocusChanged(false)
                    dialog.dispatchWindowFocusChanged(true)
                    front = dialog
                }
                for (view in listOfNotNull(root, dialog)) {
                    views(view).forEach { it.forceLayout() }
                    view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    view.layout(0, 0, width, height)
                    view.draw(canvas)
                }
            }
        }
        fun key(code: Int) {
            val target = requireNotNull(ShadowDialog.getLatestDialog())
            target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            settle()
        }
        fun node(text: String): SemanticsNode {
            val owner = views(front).firstNotNullOf { v ->
                v.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(v) as? SemanticsOwner
            }
            fun tree(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::tree)
            val nodes = tree(owner.rootSemanticsNode)
            return nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.Text)?.any { t -> t.text == text } == true }
                ?: error("Missing $text in " + nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text) })
        }
        fun capture(name: String) {
            val directory = System.getenv("FERREX_CHANNEL_CAPTURE_DIR")?.let(::File) ?: return
            directory.mkdirs()
            File(directory, "lineup-$width-$name.png").outputStream().use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
        try {
            root.dispatchWindowFocusChanged(true)
            activity.get().setContent(parent = recomposer) {
                CompositionLocalProvider(LocalDensity provides Density(1f, scale)) {
                    FerrexTheme {
                        PlaybackQueueSheet(queue, tv, { closes++ }, { error("Channel rows are read-only") }, {},
                            channelStatus = ChannelPlayerStatus(queue.facts.title, null, false, false,
                                position = 1, total = 2, upNext = next.title, personal = displayed.kind == ChannelLineupAction.Kind.NextTurn, lineupAction = displayed),
                            onAdvance = { advances += it; true })
                    }
                }
            }
            activity.visible()
            settle()
            capture("opened")
            val title = node(current.title).boundsInWindow
            assertTrue("Current title must fit in the lineup: $title", title.width > 0 && title.height > 0 && title.bottom <= height)
            assertEquals(0, closes)
            if (tv) {
                assertTrue(node("Close").config.getOrNull(SemanticsProperties.Focused) == true)
                key(KeyEvent.KEYCODE_DPAD_DOWN)
                capture("action")
                assertTrue(node("Next turn").config.getOrNull(SemanticsProperties.Focused) == true)
                key(KeyEvent.KEYCODE_DPAD_DOWN)
                key(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(advances.isEmpty())
                key(KeyEvent.KEYCODE_DPAD_UP)
                key(KeyEvent.KEYCODE_DPAD_CENTER)
            } else {
                assertTrue(node("Next turn").config[SemanticsActions.OnClick].action!!.invoke())
            }
            assertEquals(listOf(action), advances)
            assertEquals(1, closes)
            // Exercise the final-delivery action using the same read-only
            // sheet. The previous prompt cannot carry over to a new ticket.
            val last = action.copy(kind = ChannelLineupAction.Kind.SkipLast)
            displayed = last
            settle()
            fun click(label: String) {
                assertTrue(node(label).config[SemanticsActions.OnClick].action!!.invoke())
                settle()
            }
            click("Skip last title")
            capture("confirm")
            if (tv) {
                assertTrue(node("Cancel").config.getOrNull(SemanticsProperties.Focused) == true)
                key(KeyEvent.KEYCODE_DPAD_CENTER)
            } else click("Cancel")
            assertEquals(listOf(action), advances)
            click("Skip last title")
            displayed = last.copy(generation = last.generation + 1)
            settle()
            node("Close")
            click("Skip last title")
            assertEquals(listOf(action), advances)
            click("Skip last title")
            assertEquals(listOf(action, displayed), advances)
            assertEquals(2, closes)
        } finally {
            views(root).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
            picture.recycle()
            activity.pause().stop().destroy()
        }
    }
}
