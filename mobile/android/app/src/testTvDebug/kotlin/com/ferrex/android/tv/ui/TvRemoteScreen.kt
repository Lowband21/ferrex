package com.ferrex.android.tv.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsOwner
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import org.robolectric.Robolectric
import org.robolectric.Shadows
import org.robolectric.shadows.ShadowDialog

/**
 * A 1080p television showing [content], operated by remote keys alone. Robolectric has no vsync, so
 * [settle] drives recomposition, layout and drawing itself, as in TvChannelManagementTest.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class TvRemoteScreen(content: @Composable () -> Unit) : AutoCloseable {
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val clock = BroadcastFrameClock()
    private val dispatcher = StandardTestDispatcher()
    private val recomposer = Recomposer(dispatcher + clock)
    private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
    private val root: View = activity.get().window.decorView
    private var focusedWindow = root
    private var frame = 0L
    private val screen = Bitmap.createBitmap(WIDTH, HEIGHT, Bitmap.Config.ARGB_8888)

    init {
        // As in TvRowViewportTest, disable host tracing during Compose measure.
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        Shadows.shadowOf(activity.get().packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true)
        root.dispatchWindowFocusChanged(true)
        activity.get().setContent(parent = recomposer, content = content)
        activity.visible()
        settle()
    }

    private fun dialog(): android.app.Dialog? = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }

    fun settle() {
        repeat(FRAMES) {
            Snapshot.sendApplyNotifications()
            dispatcher.scheduler.runCurrent()
            clock.sendFrame(++frame * 16_000_000L)
            dispatcher.scheduler.runCurrent()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            val front = dialog()?.window?.decorView ?: root
            if (front !== focusedWindow) {
                focusedWindow.dispatchWindowFocusChanged(false)
                front.dispatchWindowFocusChanged(true)
                focusedWindow = front
            }
            for (panel in listOfNotNull(root, front.takeIf { it !== root })) {
                views(panel).forEach { it.forceLayout() }
                panel.measure(View.MeasureSpec.makeMeasureSpec(WIDTH, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(HEIGHT, View.MeasureSpec.EXACTLY))
                panel.layout(0, 0, WIDTH, HEIGHT)
            }
        }
        draw()
    }

    private fun draw() {
        val canvas = Canvas(screen)
        for (panel in listOfNotNull(root, dialog()?.window?.decorView)) panel.draw(canvas)
    }

    fun press(vararg codes: Int) = codes.forEach { code ->
        val target: android.view.Window.Callback = dialog() ?: activity.get()
        target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
        target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
        settle()
    }

    fun nodes(): List<SemanticsNode> {
        fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
        val owner = views(dialog()?.window?.decorView ?: root).firstNotNullOf { view ->
            view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                ?.invoke(view) as? SemanticsOwner
        }
        return tree(owner.rootSemanticsNode)
    }

    /** What the focused control says to a screen reader, or null when nothing holds focus. */
    fun focused(): String? = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.Focused) == true }?.label()

    /** Writes what the television shows when FERREX_TV_CAPTURE_DIR names a folder. */
    fun picture(name: String) {
        val folder = System.getenv("FERREX_TV_CAPTURE_DIR")?.let(::File) ?: return
        folder.mkdirs()
        File(folder, "$name.jpg").outputStream().use { screen.compress(Bitmap.CompressFormat.JPEG, 82, it) }
    }

    override fun close() {
        activity.pause().stop().destroy()
        runner.cancel()
        recomposer.cancel()
        dispatcher.scheduler.runCurrent()
    }

    companion object {
        const val WIDTH = 1920
        const val HEIGHT = 1080
        private const val FRAMES = 8

        private fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

        fun SemanticsNode.label(): String = (config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }).joinToString(" | ")
    }
}
