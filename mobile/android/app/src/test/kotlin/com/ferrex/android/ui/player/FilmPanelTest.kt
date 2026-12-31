package com.ferrex.android.ui.player

import android.app.Application
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.playback.FilmView
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.connectivity.FilmDetail
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmScale
import com.ferrex.connectivity.FilmSource
import com.ferrex.connectivity.FilmSpeed
import com.ferrex.connectivity.FilmStep
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class FilmPanelTest {
    private val line = FilmScale(listOf(
        FilmStep(FilmQuality.P480, "480p", null, "1.5", 110u, false),
        FilmStep(FilmQuality.P1080, "1080p", null, "10", 520u, true),
        FilmStep(FilmQuality.ORIGINAL, "Original", "4K HDR", "62", 920u, false)), FilmSpeed("18 Mb/s", 640u, 640u), FilmQuality.AUTO)

    private fun show(content: @Composable () -> Unit, use: (press: (Int) -> Unit) -> Unit) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val window = activity.get().window.decorView
        // The test drives its own Compose frames: Robolectric resets the Choreographer after every test.
        val frames = BroadcastFrameClock()
        val scope = CoroutineScope(Dispatchers.Main.immediate)
        val recomposer = Recomposer(scope.coroutineContext)
        var frame = 0L
        fun settle() = repeat(4) {
            Snapshot.sendApplyNotifications()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            frames.sendFrame(++frame * 32_000_000L)
            window.measure(View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(540, View.MeasureSpec.EXACTLY))
            window.layout(0, 0, 960, 540)
        }
        try {
            scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
            activity.get().setContent(parent = recomposer) { FerrexTheme { content() } }
            activity.visible()
            window.dispatchWindowFocusChanged(true)
            settle()
            use { code ->
                activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
                activity.get().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
                settle()
            }
        } finally {
            activity.pause().stop().destroy()
            recomposer.cancel()
            scope.cancel()
        }
    }

    @Test fun aRemoteControlMovesAlongTheQualitiesAndOkChoosesOne() {
        val chosen = mutableListOf<FilmQuality>()
        var film by mutableStateOf(line)
        show({ RemoteQualityScale(film, chosen::add) }) { press ->
            press(KeyEvent.KEYCODE_DPAD_LEFT); press(KeyEvent.KEYCODE_DPAD_CENTER)
            press(KeyEvent.KEYCODE_DPAD_RIGHT); press(KeyEvent.KEYCODE_DPAD_RIGHT)
            press(KeyEvent.KEYCODE_DPAD_DOWN); press(KeyEvent.KEYCODE_DPAD_UP); press(KeyEvent.KEYCODE_DPAD_CENTER)
            repeat(3) { press(KeyEvent.KEYCODE_DPAD_RIGHT) }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(listOf(FilmQuality.AUTO, FilmQuality.P1080, FilmQuality.ORIGINAL), chosen)
            // Another form of the film can have fewer.
            film = line.copy(steps = line.steps.drop(1))
            press(KeyEvent.KEYCODE_DPAD_UP); press(KeyEvent.KEYCODE_DPAD_LEFT); press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(FilmQuality.P1080, chosen.last())
        }
    }

    private fun source(name: String, plays: Boolean = false, trouble: String? = null) =
        FilmSource(file = name, name = name, about = "1080p · HEVC", plays = plays, trouble = trouble)

    @Test fun aRemoteControlGoesUpFromTheLineToTheSourcesAndComesBack() {
        val chosen = mutableListOf<Any>()
        val here = source("This server", plays = true)
        var film by mutableStateOf(FilmView(emptyList(), line, listOf(here, source("Aunt Olive", trouble = "Does not answer"), source("Uncle Bob"))))
        show({ RemoteFilmChoices(film, { chosen += it }, { chosen += it }) }) { press ->
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            press(KeyEvent.KEYCODE_DPAD_UP); press(KeyEvent.KEYCODE_DPAD_CENTER)
            press(KeyEvent.KEYCODE_DPAD_LEFT); press(KeyEvent.KEYCODE_DPAD_RIGHT)
            press(KeyEvent.KEYCODE_DPAD_UP); press(KeyEvent.KEYCODE_DPAD_CENTER)
            repeat(3) { press(KeyEvent.KEYCODE_DPAD_UP) }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            repeat(5) { press(KeyEvent.KEYCODE_DPAD_DOWN) }
            press(KeyEvent.KEYCODE_DPAD_RIGHT); press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(listOf<Any>(FilmQuality.AUTO, "Uncle Bob", "Aunt Olive", "This server", FilmQuality.P480), chosen)

            // Somebody has joined, and the sources are gone from under the remote.
            press(KeyEvent.KEYCODE_DPAD_UP)
            film = FilmView(emptyList(), line)
            press(KeyEvent.KEYCODE_DPAD_UP)
            press(KeyEvent.KEYCODE_DPAD_LEFT); press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(FilmQuality.AUTO, chosen.last())
        }
        // Without another quality it begins at the one that plays.
        chosen.clear()
        film = FilmView(emptyList(), null, listOf(source("Aunt Olive"), here, source("Uncle Bob")))
        show({ RemoteFilmChoices(film, { chosen += it }, { chosen += it }) }) { press ->
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            repeat(3) { press(KeyEvent.KEYCODE_DPAD_DOWN) }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(listOf<Any>("This server", "Uncle Bob"), chosen)
        }
    }

    @Test fun okClosesTheDetails() {
        var closed = 0
        show({ RemoteFilmDetails(listOf(FilmDetail("Picture", "1080p H.264")), { closed++ }) }) { press ->
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            assertEquals(0, closed)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, closed)
        }
    }
}
