package com.ferrex.android.navigation

import android.app.Application
import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.SavedStateHandle
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.connection.ConnectionTestHost
import com.ferrex.android.core.connection.FakeServer
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.keep
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.SampleLook
import com.ferrex.presentation.core.ConnectionState
import kotlin.math.abs
import kotlinx.coroutines.flow.emptyFlow
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The phone's app from its first frame until somebody can sign in, in the look that the device has kept. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h760dp-port-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class StartInLookTest {
    private val server = FakeServer()
    private val host = ConnectionTestHost(server, signedIn = false)
    private val player = PlaybackSessionHost({ null }, emptyFlow<Unit>(), { error("nothing plays") })

    @Before
    fun keptLook() {
        Look.colors = SampleLook.Violet.colors
        Look.picture = SampleLook.Violet.picture
    }

    @After
    fun close() {
        Look.colors = LookColors.Shipped
        Look.picture = null
        player.close()
        host.close()
        server.server.shutdown()
        ContentAccessAuthority.publish(null, null, null, 0)
        ContentAccessAuthority.onStale = null
    }

    private fun phone(content: @Composable () -> Unit) = RenderedScreen(1080, 2280, television = false) { FerrexTheme { content() } }

    /** The left and the right edge. These pages have nothing there. */
    private fun RenderedScreen.edges() = (0 until height step 40).flatMap { y -> listOf(pixel(0, y), pixel(width - 1, y)) }

    private fun RenderedScreen.shows(words: String) =
        nodes().any { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == words } }

    /** While a page fades, rounding may take a color one or two steps away. */
    private fun same(one: Int, other: Int) = listOf(16, 8, 0).all { abs((one shr it and 0xFF) - (other shr it and 0xFF)) <= 2 }

    @Test(timeout = 300_000)
    fun thePictureStandsStillWhileTheFirstPagesFadeIntoEachOther() {
        val picture = phone { SelectedBackgroundHost(enabled = true) {} }.use { it.edges() }
        val playback = PlaybackSessionViewModel(player)
        val shell = PhoneShellViewModel(SavedStateHandle(), host.connection.session, ContentAccessAuthority.state, { _, _ -> null })
        phone { FerrexNavGraph(host.auth, host.connection, playback, shell) }.use { screen ->
            fun waiting() = screen.shows("Checking your Ferrex connection…")
            fun signIn() = screen.shows("Sign in")
            fun assertStill(moment: String) = assertTrue(moment, screen.edges().zip(picture).all { (seen, sent) -> same(seen, sent) })
            assertTrue(waiting())
            assertStill("before the server has answered")
            val shots = mutableListOf(screen.shot())
            host.connection.start()
            host.settle("signed out") { host.state is ConnectionState.SignedOut }
            var both = 0
            for (frame in 1..70) {
                screen.advanceFrames(1)
                assertStill("frame $frame")
                if (waiting() && signIn() && ++both == 20) shots += screen.shot()
            }
            assertTrue("$both frames with both pages", both > 20)
            assertTrue(signIn())
            assertFalse(waiting())
            keep("phone-start", shots + screen.shot())
        }
    }
}
