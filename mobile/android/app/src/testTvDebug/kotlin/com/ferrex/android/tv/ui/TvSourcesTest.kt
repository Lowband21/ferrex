package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent.KEYCODE_BACK
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import android.view.KeyEvent.KEYCODE_DPAD_UP
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalInputModeManager
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicket
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.playback.TitleFile
import com.ferrex.android.core.playback.TitleWithSources
import com.ferrex.android.core.playback.played
import com.ferrex.android.core.playback.refused
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The files of a title on a television, under a remote. The player, the host and the shared rules are the real ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class TvSourcesTest {
    /** The whole player, as the television's shell shows it. */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun player(title: TitleWithSources): RenderedScreen {
        val session = PlaybackSessionViewModel(title.host)
        return RenderedScreen {
            // Tests begin in touch mode, where buttons take no focus. A television is never in it.
            val input = LocalInputModeManager.current
            LaunchedEffect(input) { input.requestInputMode(InputMode.Keyboard) }
            FerrexTheme(tv = true) {
                TvHomePlaybackHost(playbackContract = session.activeRoute, playbackSession = session,
                    playbackTicketTransport = object : PlaybackTicketTransport {
                        override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> = error("The session has its own")
                    }, playbackStreamUrlFactory = PlaybackStreamUrlFactory(ServerConfig()), playbackProgressReporter = null,
                    playbackResumeProgressProvider = null, streamingHttpClient = OkHttpClient(),
                    onBack = {}, onChangeServer = {}, onSignOut = {}, onOpenDiagnostics = {})
            }
        }.apply { repeat(2) { settle() } }
    }

    private fun JsonObject.said(name: String) = get(name)?.jsonPrimitive?.content

    private fun RenderedScreen.open(control: String) {
        repeat(4) { press(KEYCODE_DPAD_RIGHT) }
        assertTrue("$control, not ${focused()}", requireNotNull(focused()).startsWith(control))
        press(KEYCODE_DPAD_CENTER)
    }

    @Test(timeout = 180_000) fun theRemoteGoesUpFromTheQualitiesToTheSources() =
        TitleWithSources(200, played("original", TitleFile.Here, fails = TitleFile.Bob)).use { title ->
            player(title).use { screen ->
                screen.open("Quality and source")
                screen.press(KEYCODE_DPAD_UP)
                assertEquals("Uncle Bob | Does not answer", screen.focused())
                screen.press(KEYCODE_DPAD_UP)
                assertEquals("Aunt Olive | Director's cut, 2 h 11 min · 4K HDR · HEVC · 62 Mb/s", screen.focused())
                screen.picture("tv-sources")
                screen.press(KEYCODE_BACK)
                assertTrue("Back only closes it", requireNotNull(screen.focused()).startsWith("Pause playback"))
                assertEquals(1, title.asked.size)

                title.answer = 200 to played("original", TitleFile.Olive)
                screen.open("Quality and source")
                screen.press(KEYCODE_DPAD_UP, KEYCODE_DPAD_UP, KEYCODE_DPAD_CENTER)
                assertEquals(TitleFile.Olive.id, title.asked.last().said("pick"))
                assertTrue(requireNotNull(screen.focused()).startsWith("Pause playback"))
            }
        }

    @Test(timeout = 180_000) fun withoutQualitiesTheRemoteBeginsAtTheSourceThatPlays() =
        TitleWithSources(200, played("original", TitleFile.Olive, qualities = false)).use { title ->
            player(title).use { screen ->
                screen.open("Source")
                assertTrue(requireNotNull(screen.focused()).startsWith("Aunt Olive"))
                screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN)
                assertTrue(requireNotNull(screen.focused()).startsWith("Uncle Bob"))
                // Another cut would put people out of step.
                title.host.sharedPlayback = { true }
                repeat(2) { screen.settle() }
                assertNull(screen.says("tv-player:quality"))
                assertTrue(requireNotNull(screen.focused()).startsWith("Pause playback"))
            }
        }

    @Test(timeout = 180_000) fun okTakesWhatIsOffered() {
        val sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it in 720p."
        TitleWithSources(422, refused(sentence, TitleFile.Bob)).use { title ->
            player(title).use { screen ->
                assertTrue(screen.visible("$sentence\nHTTP 422") && screen.visible("Media unavailable"))
                assertTrue(requireNotNull(screen.focused()).startsWith("Play from Uncle Bob"))
                screen.picture("tv-source-offer")
                title.answer = 200 to played("original", TitleFile.Bob)
                screen.press(KEYCODE_DPAD_CENTER)
                assertEquals(TitleFile.Bob.id, title.asked.last().said("pick"))
                assertTrue(title.host.state.value is PlaybackPlayerState.Ready)
            }
        }
    }
}
