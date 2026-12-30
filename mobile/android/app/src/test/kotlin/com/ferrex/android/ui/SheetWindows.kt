package com.ferrex.android.ui

import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.robolectric.Robolectric
import org.robolectric.Shadows

/** Each sheet needs its own Compose clock after Robolectric resets Choreographer. */
internal fun renderSheet(width: Int, height: Int, content: @Composable () -> Unit, inspect: (SheetWindows) -> Unit) {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val frames = BroadcastFrameClock()
    val scope = CoroutineScope(Dispatchers.Main.immediate)
    val recomposer = Recomposer(scope.coroutineContext)
    try {
        scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
        controller.get().setContent(parent = recomposer, content = content)
        controller.visible()
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
        inspect(SheetWindows(width, height, frames))
    } finally {
        controller.pause().stop().destroy()
        recomposer.cancel()
        scope.cancel()
    }
}

internal class SheetWindows(val width: Int, val height: Int, private val frames: BroadcastFrameClock) {
    val roots = windowRoots()
    private var nanos = 0L

    /** The sheet and any later feedback popup have windows of their own. */
    fun advance(count: Int, millis: Long, draw: () -> Unit = {}) {
        val looper = Shadows.shadowOf(Looper.getMainLooper())
        val duration = Duration.ofMillis(millis)
        val w = View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY)
        val h = View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY)
        repeat(count) {
            Snapshot.sendApplyNotifications()
            looper.idleFor(duration)
            nanos += duration.toNanos()
            frames.sendFrame(nanos)
            for (view in roots.toList()) {
                view.measure(w, h)
                view.layout(0, 0, width, height)
            }
            draw()
        }
    }
}
