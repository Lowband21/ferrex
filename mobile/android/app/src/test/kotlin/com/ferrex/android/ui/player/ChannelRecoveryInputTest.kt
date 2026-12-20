package com.ferrex.android.ui.player

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.playback.ChannelPlayerStatus
import com.ferrex.android.core.playback.ChannelRecovery
import com.ferrex.android.core.playback.ChannelLineupAction
import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Production Compose recovery chrome, real D-pad/activation/Back events, no device/backend. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class ChannelRecoveryInputTest {
    @Test fun tvRecoveryOwnsInitialFocusAndDpadActionsAndBack() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        var retries = 0; var skips = 0; var exits = 0; var discards = 0
        val last = ChannelRecovery(ChannelLineupAction.Kind.SkipLast, 12, 3, 1, 7, 8, "episode", null)
        val status = mutableStateOf(ChannelPlayerStatus("Weeknight favorites", "This programme couldn’t start.",
            false, false, position = 2, total = 3, recovery = last.copy(skip = ChannelLineupAction.Kind.NextTurn)))
        activity.get().setContent { FerrexTheme { Surface(Modifier.fillMaxSize()) {
            ChannelStatusChrome(status.value, { retries++ }, { skips++ }, { exits++ }, { discards++ }, tv = true)
        } } }
        activity.visible()
        activity.get().window.decorView.dispatchWindowFocusChanged(true)
        fun frame() {
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            val view = activity.get().window.decorView
            view.measure(View.MeasureSpec.makeMeasureSpec(1280, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(720, View.MeasureSpec.EXACTLY))
            view.layout(0, 0, 1280, 720)
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
        }
        fun key(code: Int) {
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code)); frame()
        }
        try {
            frame(); frame()
            capture(activity.get().window.decorView, "channel-recovery-tv-before-input.png")
            key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, retries)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, skips)
            key(KeyEvent.KEYCODE_DPAD_DOWN); key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(1, exits)
            status.value = status.value.copy(position = 3, recovery = last)
            frame()
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, skips)
            capture(activity.get().window.decorView, "channel-recovery-last.png")
            activity.get().onBackPressedDispatcher.onBackPressed(); frame(); assertEquals(1, exits)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_CENTER))
            status.value = status.value.copy(recovery = last.copy(generation = 4))
            frame()
            activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_CENTER))
            frame()
            assertEquals(1, skips)
            assertEquals(1, retries)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(2, skips)
            status.value = status.value.copy(pending = true, recovery = last.copy(skip = null, pendingOperation = "pending"),
                problem = "The server result is unconfirmed.")
            frame()
            key(KeyEvent.KEYCODE_DPAD_LEFT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(0, discards)
            key(KeyEvent.KEYCODE_DPAD_RIGHT); key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, discards)
            key(KeyEvent.KEYCODE_DPAD_CENTER); assertEquals(2, retries)
            activity.get().onBackPressedDispatcher.onBackPressed(); frame(); assertEquals(2, exits)
            capture(activity.get().window.decorView, "channel-recovery-tv.png")
        } finally { activity.pause().stop().destroy() }
    }
    @Test fun phoneRecoveryRendersAtNarrowWidthWithLargeText() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        activity.get().setContent { CompositionLocalProvider(LocalDensity provides Density(1f, 2f)) {
            FerrexTheme { Surface(Modifier.fillMaxSize()) {
                ChannelStatusChrome(ChannelPlayerStatus("A deliberately long channel title that must wrap", "The server result is unconfirmed. Retry or discard and reload.", false, true,
                    position = 2, total = 3, upNext = "A deliberately long next episode title"), {}, {}, {}, {})
            } }
        } }
        activity.visible()
        try {
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(150))
            val view = activity.get().window.decorView
            view.measure(View.MeasureSpec.makeMeasureSpec(360, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY))
            view.layout(0, 0, 360, 960)
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(150))
            assertEquals(360, view.width); assertEquals(960, view.height)
            capture(view, "channel-recovery-phone-large-text.png")
        } finally { activity.pause().stop().destroy() }
    }
    private fun capture(view: View, name: String) {
        val directory = System.getenv("FERREX_CHANNEL_RECOVERY_CAPTURE_DIR")?.let(::File) ?: return
        directory.mkdirs()
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap)); File(directory, name).outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }; bitmap.recycle()
    }
}
