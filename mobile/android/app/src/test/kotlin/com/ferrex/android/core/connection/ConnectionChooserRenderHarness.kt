package com.ferrex.android.core.connection

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.*
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.*
import org.robolectric.Robolectric
import org.robolectric.Shadows

/** Production Compose surfaces with controlled lookup completion; no server or device install. */
internal class ConnectionChooserRenderHarness(val name: String, val width: Int, val height: Int, val density: Float, val scale: Float) : AutoCloseable {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val activity = controller.get()
    private val root get() = activity.window.decorView
    // A clock of its own advances every frame. The one Compose shares between
    // tests can stop with the test before.
    private val clock = BroadcastFrameClock()
    private val dispatcher = StandardTestDispatcher()
    private val recomposer = Recomposer(dispatcher + clock)
    private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
    private var frames = 0L
    fun content(content: @Composable () -> Unit) {
        activity.setContent(parent = recomposer) {
            androidx.compose.runtime.CompositionLocalProvider(
                androidx.compose.ui.platform.LocalDensity provides androidx.compose.ui.unit.Density(density, scale),
                // Suppress only the application-owned background repository in this isolated leaf.
                androidx.compose.ui.platform.LocalInspectionMode provides true,
            ) {
                com.ferrex.android.ui.theme.FerrexTheme { content() }
            }
        }
        controller.visible()
        root.dispatchWindowFocusChanged(true)
        frame()
    }
    fun frame() { repeat(6) {
        Snapshot.sendApplyNotifications()
        dispatcher.scheduler.runCurrent()
        clock.sendFrame(++frames * 32_000_000L)
        dispatcher.scheduler.runCurrent()
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
        root.layout(0, 0, width, height)
    }
        // Attach/layout alone does not dispatch Compose's first-draw work in Robolectric.
        // Exercise the same draw path before every action, even when no PNG is requested.
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        root.draw(Canvas(bitmap))
        bitmap.recycle()
        Shadows.shadowOf(Looper.getMainLooper()).idle()
    }
    fun await(condition: () -> Boolean) {
        val deadline = System.nanoTime() + 5_000_000_000L
        while (!condition()) {
            frame()
            check(System.nanoTime() < deadline) { "Native chooser action did not settle" }
            Thread.sleep(5)
        }
        frame()
    }
    fun nodes(): List<SemanticsNode> {
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup) (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
        fun flatten(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::flatten)
        return views(root).mapNotNull { view -> view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }?.invoke(view) as? SemanticsOwner }
            .flatMap { flatten(it.rootSemanticsNode) }
    }
    fun click(label: String) {
        val node = nodes().single { it.text() == label && it.config.getOrNull(SemanticsActions.OnClick) != null }
        assertNull("$label must be enabled", node.config.getOrNull(SemanticsProperties.Disabled))
        assertTrue("$label must stay within the viewport", node.boundsInRoot.top >= 0 && node.boundsInRoot.bottom <= height)
        assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
        frame()
    }
    fun capture(scene: String) {
        val path = System.getenv("FERREX_DIRECT_CAPTURE_DIR") ?: return
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        root.draw(Canvas(bitmap))
        File(path).mkdirs()
        File(path, "$name-$scene.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        bitmap.recycle()
    }
    override fun close() {
        recomposer.cancel()
        runner.cancel()
        dispatcher.scheduler.runCurrent()
        controller.pause().stop().destroy()
        Shadows.shadowOf(Looper.getMainLooper()).idle()
    }
}
internal fun SemanticsNode.text() = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
