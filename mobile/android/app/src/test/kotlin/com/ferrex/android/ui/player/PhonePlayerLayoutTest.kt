package com.ferrex.android.ui.player

import android.app.Activity
import android.app.Application
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Looper
import android.view.View
import android.view.ContextThemeWrapper
import android.widget.HorizontalScrollView
import android.widget.TextView
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.media3.ui.PlayerControlView
import androidx.media3.ui.R as Media3R
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import java.time.Duration

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "mdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class PhonePlayerLayoutTest {
    @Test fun narrowSafePortraitKeepsTransportLineupAndUnlockReachableAtLargerFontScale() {
        for (fontScale in listOf(1f, 2f)) {
            val activity = Robolectric.buildActivity(Activity::class.java).setup().visible()
            val config = Configuration(activity.get().resources.configuration).apply { this.fontScale = fontScale; densityDpi = 160 }
            val context = ContextThemeWrapper(activity.get().createConfigurationContext(config), com.ferrex.android.R.style.Theme_Ferrex)
            val player = PhonePlayerView(context)
            var toggles = 0
            player.updateActions(null, true, true, { toggles++ }, "Fit", false, {})
            player.controllerShowTimeoutMs = 0
            player.setControllerAnimationEnabled(false)
            activity.get().setContentView(player)
            val controls = player.findViewById<PlayerControlView>(Media3R.id.exo_controller)
            ViewCompat.dispatchApplyWindowInsets(controls, WindowInsetsCompat.Builder()
                .setInsetsIgnoringVisibility(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(), Insets.of(16, 24, 16, 24)).build())
            player.findViewById<TextView>(Media3R.id.exo_position).text = "10:34:56"
            player.findViewById<TextView>(Media3R.id.exo_duration).text = "12:34:56"
            fun layout(width: Int, height: Int) = repeat(5) {
                player.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                player.layout(0, 0, width, height)
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
            }
            try {
                player.showController(); layout(240, 800) // 208 dp after real horizontal safe insets.
                val jumpBack = player.findViewById<View>(Media3R.id.exo_rew_with_amount)
                val jumpForward = player.findViewById<View>(Media3R.id.exo_ffwd_with_amount)
                val transport = listOf(player.findViewById<View>(Media3R.id.exo_prev), jumpBack,
                    player.findViewById<View>(Media3R.id.exo_play_pause), jumpForward, player.findViewById<View>(Media3R.id.exo_next))
                transport.forEach { button ->
                    assertTrue("font=$fontScale id=${button.id} hidden by minimal mode", button.isShown)
                    assertTrue(button.width >= 48 && button.height >= 48)
                    val rect = Rect(); assertTrue(button.getGlobalVisibleRect(rect)); assertTrue(rect.width() >= 48 && rect.height() >= 48)
                }
                assertTrue(player.findViewById<View>(Media3R.id.exo_bottom_bar).isShown)
                val footer = player.findViewById<android.view.ViewGroup>(Media3R.id.exo_bottom_bar)
                fun descendants(view: View): List<View> = listOf(view) + if (view is android.view.ViewGroup)
                    (0 until view.childCount).flatMap { descendants(view.getChildAt(it)) } else emptyList()
                val lock = descendants(footer).single { it.contentDescription == "Unlock player orientation" }
                val lineup = descendants(footer).single { it.contentDescription == "Open play queue" }
                if (!lock.isShown || !lineup.isShown) {
                    player.findViewById<View>(Media3R.id.exo_overflow_show).performClick(); layout(240, 800)
                    player.findViewById<HorizontalScrollView>(Media3R.id.exo_extra_controls_scroll_view).fullScroll(View.FOCUS_RIGHT)
                    layout(240, 800)
                }
                for (button in listOf(lock, lineup)) {
                    val rect = Rect(); assertTrue(button.isShown && button.getGlobalVisibleRect(rect))
                    assertTrue(rect.width() >= 48 && rect.height() >= 48)
                }
                lock.performClick(); assertEquals(1, toggles)
                // Reflow back to landscape uses the same stock buttons/amounts and seek bar.
                layout(640, 360)
                assertSame(jumpBack, player.findViewById<View>(Media3R.id.exo_rew_with_amount))
                assertSame(jumpForward, player.findViewById<View>(Media3R.id.exo_ffwd_with_amount))
                assertNotNull(player.findViewById<View>(Media3R.id.exo_progress))
            } finally { activity.pause().stop().destroy() }
        }
    }
}
