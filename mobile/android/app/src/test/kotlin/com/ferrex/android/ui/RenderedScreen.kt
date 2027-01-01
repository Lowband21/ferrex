package com.ferrex.android.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.core.view.allViews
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
 * A screen [width] by [height] pixels showing production [content]: a television operated by remote keys
 * alone, or a phone that is tapped. Robolectric has no vsync, so [settle] drives recomposition, layout
 * and drawing itself, as in TvChannelManagementTest.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class RenderedScreen(val width: Int = 1920, val height: Int = 1080, television: Boolean = true,
    motionScale: Float = 1f, content: @Composable () -> Unit) : OpenPage {
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val clock = BroadcastFrameClock()
    private val dispatcher = StandardTestDispatcher()
    private val recomposer = Recomposer(dispatcher + clock + object : MotionDurationScale {
        override val scaleFactor = motionScale
    })
    private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
    private val root: View = activity.get().window.decorView
    private val dialogStack = mutableListOf<android.app.Dialog>()
    private var focusedWindow = root
    private var frame = 0L
    private val screen = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)

    init {
        // As in TvRowViewportTest, disable host tracing during Compose measure.
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        Shadows.shadowOf(activity.get().packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, television)
        root.dispatchWindowFocusChanged(true)
        activity.get().setContent(parent = recomposer, content = content)
        activity.visible()
        settle()
    }

    // A profile can sit over the Connections dialog. The latest dialog
    // remains the dismissed one until the next show, so track the stack.
    private val dialogs get() = dialogStack.filter { it.isShowing }

    private fun dialog(): android.app.Dialog? {
        dialogStack.removeAll { !it.isShowing }
        ShadowDialog.getLatestDialog()?.takeIf { it.isShowing && it !in dialogStack }?.let(dialogStack::add)
        return dialogStack.lastOrNull()
    }

    override fun settle() = advanceFrames(FRAMES)

    /** Re-enter the same activity and visit, as after a brief foreground interruption. */
    fun resumeVisit() {
        activity.pause().resume()
        settle()
    }

    /** Draw a particular point in an animation using the same layout and frame clock. */
    fun advanceFrames(count: Int) {
        val looper = Shadows.shadowOf(Looper.getMainLooper())
        val duration = Duration.ofMillis(FRAME_MILLIS)
        repeat(count) {
            Snapshot.sendApplyNotifications()
            // Animations follow the frame clock; delays follow the test scheduler. Both advance a frame.
            dispatcher.scheduler.advanceTimeBy(FRAME_MILLIS)
            dispatcher.scheduler.runCurrent()
            clock.sendFrame(++frame * FRAME_MILLIS * 1_000_000L)
            dispatcher.scheduler.runCurrent()
            looper.idleFor(duration)
            val front = dialog()?.window?.decorView ?: root
            if (front !== focusedWindow) {
                focusedWindow.dispatchWindowFocusChanged(false)
                front.dispatchWindowFocusChanged(true)
                focusedWindow = front
            }
            for (panel in listOf(root) + dialogs.mapNotNull { it.window?.decorView }) {
                panel.forceLayoutTree()
                // The page fills the screen; a dialog takes what it needs of it.
                val mode = if (panel === root) View.MeasureSpec.EXACTLY else View.MeasureSpec.AT_MOST
                panel.measure(View.MeasureSpec.makeMeasureSpec(width, mode), View.MeasureSpec.makeMeasureSpec(height, mode))
                panel.layout(0, 0, panel.measuredWidth, panel.measuredHeight)
            }
        }
        draw()
    }

    private fun draw() {
        val canvas = Canvas(screen)
        root.draw(canvas)
        for (dialog in dialogs) {
            val panel = dialog.window?.decorView ?: continue
            canvas.save()
            canvas.drawColor(0x99000000.toInt())
            canvas.translate((width - panel.width) / 2f, (height - panel.height) / 2f)
            panel.draw(canvas)
            canvas.restore()
        }
    }

    fun press(vararg codes: Int) = codes.forEach { code ->
        pressOnce(code)
        settle()
    }

    /** Send one key without advancing the clock past an in-flight transition. */
    fun pressOnce(code: Int) {
        key(KeyEvent.ACTION_DOWN, code)
        key(KeyEvent.ACTION_UP, code)
    }

    /** Half a press, for what happens under the finger before the other half. [repeat]: it is held, and says so again. */
    fun key(action: Int, code: Int, repeat: Int = 0) {
        val target: android.view.Window.Callback = dialog() ?: activity.get()
        target.dispatchKeyEvent(KeyEvent(0, 0, action, code, repeat))
    }

    /** A remote holds its activation key, then releases over the same card. */
    fun hold(code: Int) {
        val target: android.view.Window.Callback = dialog() ?: activity.get()
        val start = android.os.SystemClock.uptimeMillis()
        val release = start + android.view.ViewConfiguration.getLongPressTimeout() + 10L
        target.dispatchKeyEvent(KeyEvent(start, start, KeyEvent.ACTION_DOWN, code, 0))
        target.dispatchKeyEvent(KeyEvent(start, release, KeyEvent.ACTION_UP, code, 0))
        settle()
    }

    private var downTime = 0L

    /** What Compose does not draw, such as the buttons of Media3. */
    fun views() = root.allViews

    @androidx.annotation.RequiresApi(29)
    fun gestureExclusions() = root.allViews.flatMap { it.systemGestureExclusionRects }.toList()

    /** One physical pointer stream through the actual window and scroll containers. */
    fun touch(action: Int, x: Float, y: Float) {
        val time = android.os.SystemClock.uptimeMillis()
        if (action == MotionEvent.ACTION_DOWN) downTime = time
        val event = MotionEvent.obtain(downTime, time, action, x, y, 0)
        event.source = android.view.InputDevice.SOURCE_TOUCHSCREEN
        try {
            root.dispatchTouchEvent(event)
        } finally {
            event.recycle()
        }
    }

    /** Taps the control tagged [tag], which must be on screen and enabled. */
    fun tap(tag: String) {
        val node = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        check(node.config.getOrNull(SemanticsProperties.Disabled) == null) { "$tag is disabled" }
        requireNotNull(node.config[SemanticsActions.OnClick].action).invoke()
        settle()
    }

    /** What the control tagged [tag] says, or null when it is not drawn. */
    fun says(tag: String): String? = nodes().singleOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }?.label()

    /** Whether the control tagged [tag] has less than one line's width for its label. */
    fun cut(tag: String): Boolean {
        val node = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        val layouts = mutableListOf<androidx.compose.ui.text.TextLayoutResult>()
        requireNotNull(node.config[SemanticsActions.GetTextLayoutResult].action).invoke(layouts)
        // Not hasVisualOverflow: it is also true of a label narrower than the room it was offered.
        return layouts.single().let { it.multiParagraph.maxIntrinsicWidth > it.size.width }
    }

    fun nodes(): List<SemanticsNode> = nodes(dialog()?.window?.decorView ?: root)

    /** A card merges its children into a single focus target. Query the
     * individual text nodes to check the rendered lines within that target. */
    fun textLayouts() = (dialog()?.window?.decorView ?: root).composeOwners().first()
        .unmergedRootSemanticsNode.preorder().flatMap { node ->
            val lines = mutableListOf<androidx.compose.ui.text.TextLayoutResult>()
            node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(lines)
            lines
        }

    /** Compose dropdowns attach a popup window, separate from both the activity and its dialogs. */
    fun popupNodes(capture: String? = null): List<SemanticsNode> {
        val panel = windowRoots().last()
        check(panel !== root) { "No popup is open" }
        panel.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.AT_MOST),
            View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.AT_MOST))
        panel.layout(0, 0, panel.measuredWidth, panel.measuredHeight)
        if (capture != null && System.getenv("FERREX_TV_CAPTURE_DIR") != null) {
            val menu = Bitmap.createBitmap(panel.width, panel.height, Bitmap.Config.ARGB_8888)
            panel.draw(Canvas(menu))
            picture(capture, menu)
            menu.recycle()
        }
        return nodes(panel)
    }

    private fun nodes(panel: View): List<SemanticsNode> =
        panel.composeOwners().first().rootSemanticsNode.preorder()

    /** What the focused control says to a screen reader, or null when nothing holds focus. */
    fun focused(): String? = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.Focused) == true }?.label()

    /** Whether [text] is drawn entirely on screen. */
    fun visible(text: String): Boolean = nodes().any { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } &&
            node.size.height > 0 && node.boundsInRoot.height >= node.size.height - 1 && node.boundsInRoot.top >= 0f
    }

    /** Sample the final frame, including any clipping applied after layout. */
    fun pixel(x: Int, y: Int): Int = screen.getPixel(x, y)

    override fun shot(): Bitmap = screen.copy(Bitmap.Config.ARGB_8888, false)

    /** Writes what the television shows when FERREX_TV_CAPTURE_DIR names a folder. */
    fun picture(name: String) = picture(name, screen)

    private fun picture(name: String, bitmap: Bitmap) {
        val folder = System.getenv("FERREX_TV_CAPTURE_DIR")?.let(::File) ?: return
        folder.mkdirs()
        File(folder, "$name.jpg").outputStream().use { bitmap.compress(Bitmap.CompressFormat.JPEG, 82, it) }
    }

    override fun close() {
        activity.pause().stop().destroy()
        runner.cancel()
        recomposer.cancel()
        dispatcher.scheduler.runCurrent()
    }

    companion object {
        private const val FRAMES = 26
        private const val FRAME_MILLIS = 16L

        fun SemanticsNode.label(): String = (config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }).joinToString(" | ")
    }
}
