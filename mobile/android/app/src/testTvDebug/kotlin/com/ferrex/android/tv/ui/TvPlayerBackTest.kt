@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.tv.ui

import android.app.Application
import android.os.Looper
import android.view.KeyEvent
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.detail.StoryReturnPoint
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import com.ferrex.android.ui.player.StoryReturnAction
import com.ferrex.android.ui.player.StoryReturnTicket
import com.ferrex.android.ui.player.TvPlayerOverlay
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The production player on a 1080p television, left with the remote. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvPlayerBackTest {
    private class Film : SimpleBasePlayer(Looper.getMainLooper()) {
        override fun getState(): State = State.Builder()
            .setAvailableCommands(Player.Commands.Builder().addAll(Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_GET_TRACKS).build())
            .setPlaylist(listOf(MediaItemData.Builder("film")
                .setMediaItem(MediaItem.fromUri("https://example.test/film")).setDurationUs(7_200_000_000).build()))
            .setPlayWhenReady(true, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setPlaybackState(Player.STATE_READY).build()
    }

    private var left = 0

    private fun watch(placeReturn: StoryReturnAction? = null, steps: RenderedScreen.() -> Unit) {
        val host = PlaybackSessionHost({ null }, MutableStateFlow(0), { error("Nothing is launched here") })
        val session = PlaybackSessionViewModel(host)
        val film = Film()
        try {
            RenderedScreen {
                FerrexTheme(tv = true) {
                    TvPlayerOverlay(session, attached = { true }, player = film, onBack = { left++ }, placeReturn = placeReturn,
                        tvControlsContent = { position, duration, buffered, playing, audio, subtitle, safeFocus,
                            back, seekBack, toggle, seekForward, openAudio, openSubtitle, _, _, _ ->
                            TvCompactPlayerControls(position, duration, playing, audio, subtitle, safeFocus,
                                back, seekBack, toggle, seekForward, openAudio, openSubtitle, bufferedPositionMs = buffered)
                        })
                }
            }.use(steps)
        } finally { host.close() }
    }

    @Test(timeout = 120_000) fun returnToResumeTakesUpThenOkAndDoesNotStealPlayFocus() {
        val old = PlaybackRouteContract("third", "e3", BrowseMediaType.Episode, 1160.0, false, "series")
        val chosen = old.copy(targetMediaId = "second", logicalMediaId = "e2", startPositionSeconds = 120.0)
        val ticket = StoryReturnTicket(2L, chosen, StoryReturnPoint(old, "S2 E3", 1_160_000))
        var returns = 0
        watch(StoryReturnAction(ticket) { returns++ }) {
            assertTrue(requireNotNull(focused()).startsWith("Pause playback"))
            assertTrue(requireNotNull(says("place:return")).contains("Return to S2 E3 · 19:20"))
            repeat(16) { settle() }
            assertNull("keep the film clear", says("place:return"))
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertTrue(requireNotNull(focused()).startsWith("Pause playback"))
            assertTrue(requireNotNull(says("place:return")).contains("S2 E3 · 19:20"))
            press(KeyEvent.KEYCODE_DPAD_UP)
            fun checkReturnFocus() {
                val expected = "Return to S2 E3 · 19:20"
                assertTrue("After Up, expected $expected but focused=${focused()}", focused()?.contains(expected) == true)
            }
            checkReturnFocus()
            repeat(16) { settle() }
            checkReturnFocus()
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertTrue(requireNotNull(focused()).startsWith("Pause playback"))
            press(KeyEvent.KEYCODE_DPAD_UP)
            checkReturnFocus()
            assertEquals(0, returns)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, returns)
            assertEquals(0, left)
        }
    }

    @Test(timeout = 120_000) fun onePressLeavesWhileTheControlsShow() = watch {
        assertTrue(requireNotNull(focused()).startsWith("Pause playback"))
        press(KeyEvent.KEYCODE_BACK)
        assertEquals(1, left)
    }

    @Test(timeout = 120_000) fun onePressLeavesOnceTheControlsAreGone() = watch {
        assertNotNull(says("tv-player:pause"))
        repeat(16) { settle() } // They go after five seconds. Each of these is 0.4.
        assertNull(says("tv-player:pause"))
        press(KeyEvent.KEYCODE_BACK)
        assertEquals(1, left)
    }

    @Test(timeout = 120_000) fun aListClosesFirst() = watch {
        press(KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_RIGHT)
        assertTrue(requireNotNull(focused()).startsWith("Audio track picker"))
        press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertNull("the list is in front", says("tv-player:pause"))
        press(KeyEvent.KEYCODE_BACK)
        assertEquals(0, left)
        assertNotNull(says("tv-player:pause"))
        press(KeyEvent.KEYCODE_BACK)
        assertEquals(1, left)
    }
}
