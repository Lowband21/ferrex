package com.ferrex.android.tv.ui

import android.app.Application
import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalDensity
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class TvScaledDialogTest {
    @Test(timeout = 60_000)
    fun aScaledDialogDrawsAtTheAppScaleWhereAPlainDialogWouldNot() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        val dispatcher = StandardTestDispatcher()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        var display: Float? = null
        var shell: Float? = null
        var scaled: Float? = null
        var plain: Float? = null
        var popup: Float? = null
        activity.setContentView(ComposeView(activity).apply {
            setParentCompositionContext(recomposer)
            setContent {
                display = LocalDensity.current.density
                TvUiScaled(rows = 2) {
                    shell = LocalDensity.current.density
                    TvScaledDialog(onDismissRequest = {}) { scaled = LocalDensity.current.density }
                    androidx.compose.ui.window.Dialog(onDismissRequest = {}) {
                        plain = LocalDensity.current.density
                    }
                    TvScaledPopup { popup = LocalDensity.current.density }
                }
            }
        })
        var frame = 0L
        repeat(12) {
            Snapshot.sendApplyNotifications()
            dispatcher.scheduler.runCurrent()
            frame += 16_000_000L
            clock.sendFrame(frame)
            dispatcher.scheduler.runCurrent()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
        }
        try {
            val base = requireNotNull(display)
            assertEquals(base * tvUiScale(2), requireNotNull(shell), 1e-4f)
            assertEquals("TvScaledDialog", shell!!, requireNotNull(scaled), 1e-4f)
            assertEquals("TvScaledPopup", shell!!, requireNotNull(popup), 1e-4f)
            // A plain dialog window re-provides the display density: the reason the wrappers exist.
            assertNotNull(plain)
            assertEquals(base, plain!!, 1e-4f)
        } finally {
            fun views(view: View): List<View> = listOf(view) + if (view is android.view.ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            views(activity.window.decorView).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
        }
    }
}
