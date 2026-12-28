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
import com.ferrex.android.core.playback.StoryMoment
import com.ferrex.android.core.playback.StorySceneStart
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
@Config(sdk = [35], application = Application::class, qualifiers = "w240dp-h800dp-mdpi")
@LooperMode(LooperMode.Mode.PAUSED)
class PhonePlayerLayoutTest {
    @Test fun scenePickerLabelsUseEditTimeAndAnOptionalEpisode() {
        assertEquals("Scene 1 · 0:00", sceneStartLabel(StorySceneStart(1, 0)))
        assertEquals("Scene 3 · 1:02:03 · S0 E9", sceneStartLabel(StorySceneStart(3, 3_723_888, 0, 9)))
    }

    @Test fun replayOriginShowsOnlyTheEpisodeAndOriginalStartTime() {
        assertEquals("S1 E2 · 02:03", storyOrigin(StoryMoment(5_000, 123_000, 1, 2)))
        assertEquals("Earlier · 02:03", storyOrigin(StoryMoment(5_000, 123_999)))
        assertEquals("Earlier · 1:02:03", storyOrigin(StoryMoment(5_000, 3_723_000)))
    }

    @Test fun storyControlOnlyAppearsForAnAvailableSource() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().visible()
        try {
            val context = ContextThemeWrapper(activity.get(), com.ferrex.android.R.style.Theme_Ferrex)
            val player = PhonePlayerView(context)
            val row = player.findViewById<android.view.ViewGroup>(Media3R.id.exo_basic_controls)
            var opened = false
            player.updateActions(null, false, false, {}, "Fit", false, {})
            val story = (0 until row.childCount).map(row::getChildAt).single { it.contentDescription == "Story replays" }
            assertEquals(View.GONE, story.visibility)
            val transport = player.findViewById<android.view.ViewGroup>(Media3R.id.exo_center_controls)
            val exchange = (0 until transport.childCount).map(transport::getChildAt)
                .single { it.contentDescription == "Replay exchange with captions" }
            assertEquals(View.GONE, exchange.visibility)
            player.updateActions(null, false, false, {}, "Fit", false, {}, onStory = { opened = true })
            assertEquals(View.GONE, exchange.visibility)
            assertEquals(View.VISIBLE, story.visibility)
            story.performClick()
            assertTrue(opened)
        } finally { activity.pause().stop().destroy() }
    }

    @Test fun narrowSafePortraitKeepsTransportLineupAndUnlockReachableAtLargerFontScale() {
        for (fontScale in listOf(1f, 2f)) {
            val activity = Robolectric.buildActivity(Activity::class.java).setup().visible()
            val config = Configuration(activity.get().resources.configuration).apply { this.fontScale = fontScale; densityDpi = 160 }
            val context = ContextThemeWrapper(activity.get().createConfigurationContext(config), com.ferrex.android.R.style.Theme_Ferrex)
            val player = PhonePlayerView(context)
            var toggles = 0
            var exchanges = 0
            var qualities = 0; var details = 0; var barHeight = 0
            player.updateActions(null, true, true, { toggles++ }, "Fit", false, {}, onQuality = { qualities++ },
                onDetails = { details++ }, onExchange = { exchanges++ })
            player.onBarHeight = { barHeight = it }
            player.controllerShowTimeoutMs = 0
            player.setControllerAnimationEnabled(false)
            activity.get().setContentView(player)
            val controls = player.findViewById<PlayerControlView>(Media3R.id.exo_controller)
            val safeInsets = WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.systemBars(), Insets.of(16, 24, 16, 24))
                .setInsetsIgnoringVisibility(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(), Insets.of(16, 24, 16, 24)).build()
            player.findViewById<TextView>(Media3R.id.exo_position).text = "10:34:56"
            player.findViewById<TextView>(Media3R.id.exo_duration).text = "12:34:56"
            fun layout(width: Int, height: Int) {
                // Measure the attached window, not an oversized child clipped by a smaller
                // Activity. Reapply the modeled cutout after framework inset dispatch settles.
                val decor = activity.get().window.decorView
                activity.get().window.setLayout(width, height)
                fun measureWindow() {
                    assertEquals("modeled system bars sdk=${android.os.Build.VERSION.SDK_INT}", Insets.of(16, 24, 16, 24), safeInsets.getInsetsIgnoringVisibility(WindowInsetsCompat.Type.systemBars()))
                    ViewCompat.dispatchApplyWindowInsets(controls, safeInsets)
                    assertEquals("dispatch left sdk=${android.os.Build.VERSION.SDK_INT}", 16, controls.paddingLeft)
                    decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    decor.layout(0, 0, width, height)
                }
                repeat(5) {
                    measureWindow()
                    Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
                }
                measureWindow()
                assertEquals(width, player.width)
                assertEquals(height, player.height)
                assertEquals(16, controls.paddingLeft)
                assertEquals(24, controls.paddingBottom)
            }
            try {
                player.showController(); layout(240, 800) // 208 dp after real horizontal safe insets.
                val jumpBack = player.findViewById<View>(Media3R.id.exo_rew_with_amount)
                val jumpForward = player.findViewById<View>(Media3R.id.exo_ffwd_with_amount)
                val transport = listOf(player.findViewById<View>(Media3R.id.exo_prev), jumpBack,
                    player.findViewById<View>(Media3R.id.exo_play_pause), jumpForward, player.findViewById<View>(Media3R.id.exo_next))
                fun assertTarget(button: View) {
                    val rect = Rect(); val visible = button.getGlobalVisibleRect(rect)
                    val ancestors = generateSequence(button as View?) { it.parent as? View }.joinToString { "${it.javaClass.simpleName}[${it.left},${it.top} ${it.width}x${it.height} scroll=${it.scrollX},${it.scrollY} alpha=${it.alpha}]" }
                    assertTrue("sdk=${android.os.Build.VERSION.SDK_INT} font=$fontScale id=${button.id} action=${button.contentDescription} shown=${button.isShown} visible=$visible rect=$rect ancestors=$ancestors", button.isShown && visible && rect.width() >= 48 && rect.height() >= 48)
                }
                transport.forEach { button ->
                    assertTrue("font=$fontScale id=${button.id} hidden by minimal mode", button.isShown)
                    assertTrue(button.width >= 48 && button.height >= 48)
                    assertTarget(button)
                }
                assertTrue(player.findViewById<View>(Media3R.id.exo_bottom_bar).isShown)
                val footer = player.findViewById<android.view.ViewGroup>(Media3R.id.exo_bottom_bar)
                fun descendants(view: View): List<View> = listOf(view) + if (view is android.view.ViewGroup)
                    (0 until view.childCount).flatMap { descendants(view.getChildAt(it)) } else emptyList()
                val exchange = descendants(controls).single { it.contentDescription == "Replay exchange with captions" }
                assertTarget(exchange)
                assertTrue(jumpBack in descendants(exchange.parent as View))
                exchange.performClick()
                assertEquals(1, exchanges)
                val lock = descendants(footer).single { it.contentDescription == "Unlock player orientation" }
                val lineup = descendants(footer).single { it.contentDescription == "Open play queue" }
                if (!lock.isShown || !lineup.isShown) {
                    player.findViewById<View>(Media3R.id.exo_overflow_show).performClick(); layout(240, 800)
                    player.findViewById<HorizontalScrollView>(Media3R.id.exo_extra_controls_scroll_view).fullScroll(View.FOCUS_RIGHT)
                    layout(240, 800)
                }
                for (button in listOf(lock, lineup)) {
                    assertTarget(button)
                }
                lock.performClick(); assertEquals(1, toggles)
                // Reflow back to landscape uses the same stock buttons/amounts and seek bar.
                layout(640, 360)
                assertSame(jumpBack, player.findViewById<View>(Media3R.id.exo_rew_with_amount))
                assertSame(jumpForward, player.findViewById<View>(Media3R.id.exo_ffwd_with_amount))
                assertTrue(jumpBack in descendants(exchange.parent as View))
                exchange.performClick()
                assertEquals(2, exchanges)
                assertNotNull(player.findViewById<View>(Media3R.id.exo_progress))
                // What a film can be chosen as opens above the time bar.
                val bar = Rect().also(player.findViewById<View>(Media3R.id.exo_progress)::getGlobalVisibleRect)
                assertEquals(360 - bar.top, barHeight)
                val gear = player.findViewById<View>(Media3R.id.exo_settings)
                val row = gear.parent as android.view.ViewGroup
                assertEquals(listOf("Quality", "About this playback"), (row.indexOfChild(gear) - 2 until row.indexOfChild(gear))
                    .map(row::getChildAt).onEach(View::performClick).map { it.contentDescription })
                assertEquals(1 to 1, qualities to details)
            } finally { activity.pause().stop().destroy() }
        }
    }
}
