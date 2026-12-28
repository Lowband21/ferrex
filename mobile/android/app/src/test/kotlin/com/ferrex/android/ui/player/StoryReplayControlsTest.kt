package com.ferrex.android.ui.player

import android.app.Application
import android.view.KeyEvent
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.window.Dialog
import com.ferrex.android.ui.RenderedScreen
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class StoryReplayControlsTest {
    private var playing by mutableStateOf(false)
    private var label by mutableStateOf("End shared replay")
    private var clicks = 0

    private fun replay(tv: Boolean, quietStart: Boolean = false) = RenderedScreen(640, 360, television = tv) {
        Dialog(onDismissRequest = {}) {
            val first = remember { FocusRequester() }
            val text = label
            StoryReplayControls(tv, playing, first, { false }, quietStart) { visible ->
                if (visible) Row {
                    Button({ clicks++ }, Modifier.focusRequester(first).storyFocus(tv).testTag("action")) {
                        Text(text)
                    }
                }
            }
        }
    }

    private fun RenderedScreen.idle() = repeat(8) { settle() } // 3.33 seconds

    @Test fun waitingStaysVisibleAndTheFirstRemotePressOnlyWakesThePlayer() {
        replay(tv = true).use { screen ->
            screen.idle()
            assertEquals(label, screen.focused())
            playing = true
            screen.idle()
            assertNull(screen.says("action"))
            val dialog = requireNotNull(ShadowDialog.getLatestDialog())
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER))
            screen.settle()
            assertEquals(label, screen.focused())
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER))
            screen.settle()
            assertEquals(0, clicks)
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, clicks)
        }
    }

    @Test fun captionedReplayKeepsCancelWhileLoadingAndClearsTheFirstSpokenFrame() {
        label = "Cancel"
        replay(tv = false, quietStart = true).use { screen ->
            assertEquals("Cancel", screen.says("action"))
            label = "Return"
            playing = true
            screen.settle()
            assertNull(screen.says("action"))
            screen.tap("story:show-controls")
            assertEquals("Return", screen.says("action"))
            assertEquals(0, clicks)
        }
    }

    @Test fun changingEditTimeStaysHiddenUntilTapOrPause() {
        playing = true
        label = "0:00 / 8:00"
        replay(tv = false).use { screen ->
            assertEquals(label, screen.says("action"))
            screen.idle()
            label = "0:04 / 8:00"
            screen.settle()
            assertNull(screen.says("action"))
            screen.tap("story:show-controls")
            assertEquals(0, clicks)
            assertEquals(label, screen.says("action"))
            screen.idle()
            assertNull(screen.says("action"))
            playing = false
            screen.settle()
            assertEquals(label, screen.says("action"))
            screen.idle()
            assertEquals(label, screen.says("action"))
        }
    }
}
