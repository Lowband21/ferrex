package com.ferrex.android.tv.ui

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.channels.*
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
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

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvChannelManagementTest {
    private val binding = channelBinding()
    private val scope = CoroutineScope(Dispatchers.Unconfined + SupervisorJob())
    private val transport = FakeChannelTransport()
    private val controller = ChannelController(transport, MemoryChannelStore(), scope, { it == binding }, object : ChannelEffects {
        override fun onPlayback(context: ChannelPlaybackContext) = error("Management cannot start playback")
        override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) =
            error("No automatic writes")
    })
    private val feature = ChannelFeatureAdapter(controller, object : ChannelSourceReader {
        override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean) =
            ChannelResult.Success(ChannelSourcePage(binding, query, emptyList(), 0, null, ChannelSourceCoverage.CompleteDirectory))
    }, object : ChannelRuntimeFeaturePort {
        override val changes = emptyFlow<Unit>()
        override fun readState() = ChannelRuntimeReadState(true)
        override suspend fun nextTurn(expected: ChannelPlaybackContext) = error("No player")
        override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget) = error("No switch")
        override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
    }, { _, _, _ -> null }, scope)
    private var visible = true
    private var playRequests = 0
    private val bindings = TvChannelFeatureBindings(feature,
        playLocal = { playRequests++; true },
        nextTurn = { error("Unrequested skip") },
        details = { error("Unrequested detail") })
    private fun presented() = tvChannelPresentation(bindings) { visible }

    @Test fun aCoveredOrReplacedVisitCannotEditOrReplaceTheDraft() {
        try {
            controller.bind(binding)
            val directory = presented().management!!
            visible = false
            val draft = newPersonalDraft(channelCapabilities())!!
            assertFalse(directory.begin(draft))
            visible = true
            controller.open(CH_CHANNEL)
            assertFalse(directory.begin(draft))
            val board = presented().management!!
            assertTrue(board.edit())
            val form = requireNotNull(feature.snapshot().authoring) { "Select did not open the focused channel editor" }.form
            assertTrue(feature.hideEditor(form.key))
            controller.showDirectory()
            val latest = presented().management!!
            assertFalse(latest.begin(draft))
            assertTrue(latest.resume(form.key))
            assertEquals(form.key, feature.snapshot().authoring!!.form.key)
            assertFalse(latest.discard(form.key))
            assertTrue(transport.mutations.isEmpty())
        } finally { scope.cancel() }
    }

    @Test(timeout = 60_000)
    fun openCreateKeepAndResumeFromTheTelevisionGuide() {
        // As in TvRowViewportTest, disable host tracing during Compose measure.
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Shadows.shadowOf(activity.get().packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true)
        val clock = BroadcastFrameClock()
        val dispatcher = StandardTestDispatcher()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        var frame = 0L
        val root = activity.get().window.decorView
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
        // Robolectric has no continuous vsync. Drive placement, drawing and
        // recomposition even when no screenshot is requested (see TvRowViewportTest).
        val screen = Bitmap.createBitmap(960, 540, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(screen)
        fun settle() {
            repeat(12) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++frame * 16_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
                views(root).forEach { it.forceLayout() }
                root.measure(View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(540, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, 960, 540)
                root.draw(canvas)
            }
        }
        fun picture(name: String) {
            val folder = System.getenv("FERREX_CHANNEL_CAPTURE_DIR")?.let(::File) ?: return
            folder.mkdirs()
            File(folder, "tv-$name.png").outputStream().use { screen.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
        fun press(code: Int) {
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            settle()
        }
        fun controls(): List<SemanticsNode> {
            fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
            val owner = views(root).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            return tree(owner.rootSemanticsNode)
        }
        fun assertFocused(label: String) {
            val targets = controls()
                .filter { it.config.getOrNull(SemanticsProperties.Focused) == true }
                .flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertTrue("Expected focus on $label, found $targets",
                targets.any { it == label || it.startsWith("$label.") })
        }
        fun select(label: String) {
            val nodes = controls()
            val match = nodes.firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(label) == true &&
                    node.config.getOrNull(SemanticsActions.OnClick) != null
            } ?: error("Missing TV action $label: " + nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() })
            assertTrue(match.config[SemanticsActions.OnClick].action!!.invoke())
            settle()
        }
        try {
            controller.bind(binding)
            val cache = ServerCacheScope.from(binding.origin, binding.route.identity.accountId)
            activity.get().setContent(parent = recomposer) {
                val changes = remember { feature.changes.runningFold(0L) { n, _ -> n + 1 } }
                val serial by changes.collectAsState(initial = 0L)
                val channels = remember(serial) { presented() }
                FerrexTheme {
                    // The shell already owns the selected background during a Channels visit.
                    CompositionLocalProvider(LocalSelectedBackground provides true) {
                        Surface(color = ModernBrowseTheme.Canvas) {
                            TvChannelsScreen(channels, rememberTvFocusRestorer("guide"), emptyMap(), null, cache,
                                onBack = {}, directoryAutoFocus = true)
                        }
                    }
                }
            }
            activity.visible()
            settle()
            picture("guide")
            select("New channel")
            picture("create")
            // The create panel must focus a safe choice as soon as it appears.
            assertFocused("Personal channel")
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            assertFocused("Build a lineup")
            picture("second-choice")
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            assertFocused("Personal channel")
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            val form = feature.snapshot().authoring!!.form
            assertTrue(form.draft is ChannelAuthoringDraft.Personal)
            picture("editor")
            // Opening the editor focuses Keep draft, without entering a text field.
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(form.key, feature.retainedForm()!!.key)
            select("Continue draft")
            assertEquals(form.key, feature.snapshot().authoring!!.form.key)
            select("Keep draft")
            select("Discard draft…")
            select("Discard draft")
            assertNull(feature.retainedForm())
            controller.open(CH_CHANNEL)
            settle()
            picture("programme")
            assertEquals(0, playRequests)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals("Focus returns to the primary playback action", 1, playRequests)
            select("Schedule")
            picture("schedule")
            select("Programme")
            select("Edit sources & schedule")
            assertEquals(CH_CHANNEL, feature.snapshot().authoring!!.form.editingChannelId)
            assertTrue(transport.mutations.isEmpty())
        } finally {
            screen.recycle()
            views(root).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
            scope.cancel()
            activity.pause().stop().destroy()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
        }
    }
}
