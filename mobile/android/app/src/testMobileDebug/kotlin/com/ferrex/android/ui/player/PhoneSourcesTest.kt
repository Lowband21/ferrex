@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.app.Application
import android.view.MotionEvent.ACTION_DOWN
import android.view.MotionEvent.ACTION_UP
import android.view.View
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.TitleFile
import com.ferrex.android.core.playback.TitleWithSources
import com.ferrex.android.core.playback.played
import com.ferrex.android.core.playback.refused
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.RenderedScreen.Companion.label
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The files of a title on a phone, under a finger. The player, the host and the shared rules are the real ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w780dp-h360dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class PhoneSourcesTest {
    private fun player(title: TitleWithSources, width: Int = 1560, height: Int = 720, letters: Float = 1f): RenderedScreen {
        val session = PlaybackSessionViewModel(title.host)
        return RenderedScreen(width, height, television = false) {
            CompositionLocalProvider(LocalDensity provides Density(2f, letters)) {
                FerrexTheme { PlayerScreen(session, onBack = {}, onChangeServer = {}, onSignOut = {}) }
            }
        }
    }

    /** A button in the row that Media3 shows below the time. Null while it is not there. */
    private fun RenderedScreen.control(name: String): View? {
        val player = views().filterIsInstance<PhonePlayerView>().single()
        player.showController()
        repeat(2) { settle() }
        return views().firstOrNull { it.contentDescription == name && it.visibility == View.VISIBLE }
    }

    /** Whether Media3 shows its buttons in the middle of the picture. */
    private fun RenderedScreen.showsTransport() =
        views().single { it.id == androidx.media3.ui.R.id.exo_center_controls }.visibility == View.VISIBLE

    private fun RenderedScreen.sources(): List<SemanticsNode> =
        nodes().filter { node -> TitleFile.entries.any { node.label().startsWith(it.title) } }

    /** A real finger, for what lies between it and the entry. */
    private fun RenderedScreen.finger(node: SemanticsNode) {
        val at = node.boundsInRoot.center
        touch(ACTION_DOWN, at.x, at.y)
        advanceFrames(2)
        touch(ACTION_UP, at.x, at.y)
        settle()
    }

    private fun JsonObject.said(name: String) = get(name)?.jsonPrimitive?.content

    @Test(timeout = 180_000) fun theSourcesAreWithTheQualitiesAndATapPicksOne() =
        TitleWithSources(200, played("original", TitleFile.Here, fails = TitleFile.Bob)).use { title ->
            player(title).use { screen ->
                assertEquals(emptyList<String>(), screen.sources().map { it.label() })
                screen.control("Quality and source")!!.performClick()
                screen.settle()
                assertEquals(listOf("This server | 1 h 56 min · 1080p · H.264 · 12 Mb/s",
                    "Aunt Olive | Director's cut, 2 h 11 min · 4K HDR · HEVC · 62 Mb/s", "Uncle Bob | Does not answer"),
                    screen.sources().map { it.label() })
                assertEquals(listOf(true, false, false), screen.sources().map { it.config[SemanticsProperties.Selected] })
                assertTrue(screen.sources().all { it.config[SemanticsProperties.Role] == Role.RadioButton })
                assertTrue(screen.visible("Source") && screen.nodes().any { it.label() == "Automatic quality" })
                assertTrue("Large enough for a finger", screen.sources().all { it.size.height >= 96 })
                assertFalse("Half of them would show below the list", screen.showsTransport())
                screen.picture("phone-sources")

                // The one that plays only closes the list.
                screen.finger(screen.sources()[0])
                assertEquals(emptyList<String>(), screen.sources().map { it.label() })
                assertEquals(1, title.asked.size)
                assertTrue(screen.showsTransport())

                title.native.position = 95_000
                title.answer = 200 to played("original", TitleFile.Olive, startsAt = 0.0)
                screen.control("Quality and source")!!.performClick()
                screen.settle()
                screen.finger(screen.sources()[1])
                assertEquals(TitleFile.Olive.id to "95.0", title.asked.last().let { it.said("pick") to it.said("position") })
                assertEquals("Another cut has its own beginning", 0L, title.native.prepared!!.startPositionMs)
                assertEquals(emptyList<String>(), screen.sources().map { it.label() })
            }
        }

    @Test(timeout = 180_000) fun theControlIsThereForSourcesAlone() =
        TitleWithSources(200, played("original", TitleFile.Olive, qualities = false)).use { title ->
            player(title).use { screen ->
                assertNull(screen.control("Quality and source"))
                screen.control("Source")!!.performClick()
                screen.settle()
                assertEquals(3, screen.sources().size)
                assertTrue(screen.nodes().none { it.label() == "Automatic quality" })

                // Another cut would put people out of step.
                title.host.sharedPlayback = { true }
                repeat(2) { screen.settle() }
                assertEquals(emptyList<String>(), screen.sources().map { it.label() })
                assertNull(screen.control("Source"))
            }
        }

    @Test(timeout = 180_000) fun oneFileIsNoChoice() =
        TitleWithSources(200, ClientCoreCorpus.fixture("playback", "original").bytes.decodeToString()).use { title ->
            player(title).use { screen ->
                screen.control("Quality")!!.performClick()
                screen.settle()
                assertTrue(screen.nodes().any { it.label() == "Automatic quality" })
                assertFalse(screen.visible("Source"))
                assertTrue("The line alone leaves them room", screen.showsTransport())
            }
        }

    /** Nobody loses an entry to larger letters, on the smallest screen there is, and everybody sees that there are more. */
    @Test(timeout = 180_000) @Config(qualifiers = "w640dp-h320dp-land-xhdpi")
    fun largeLettersLeaveEverySourceInReach() =
        TitleWithSources(200, played("original", TitleFile.Here)).use { title ->
            player(title, 1280, 640, letters = 2f).use { screen ->
                screen.control("Quality and source")!!.performClick()
                screen.settle()
                screen.picture("phone-sources-large-letters")
                val list = screen.nodes().single { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null }
                assertTrue("${list.boundsInRoot}", list.boundsInRoot.top >= 0f && list.boundsInRoot.height >= 300f)
                assertTrue(screen.visible("3 sources") && !screen.visible("Source"))
                assertTrue("The next one begins there as well", screen.sources()[1].boundsInRoot.height > 0f)
                val original = screen.nodes().single { it.label().startsWith("Original") }
                assertTrue("The line ends beside it", original.boundsInRoot.right <= list.boundsInRoot.left)
                val scroll = list.config[androidx.compose.ui.semantics.SemanticsActions.ScrollBy].action!!
                scroll(0f, 2_000f)
                repeat(3) { screen.settle() }
                val last = screen.sources().last()
                assertTrue("${last.boundsInRoot} in ${list.boundsInRoot}", last.boundsInRoot.bottom <= list.boundsInRoot.bottom + 1f && last.boundsInRoot.height > 0f)
            }
        }

    /** What plays is in sight from the beginning. */
    @Test(timeout = 180_000) @Config(qualifiers = "w640dp-h320dp-land-xhdpi")
    fun aLongerListBeginsAtTheOneThatPlays() =
        TitleWithSources(200, played("original", TitleFile.Bob)).use { title ->
            player(title, 1280, 640, letters = 2f).use { screen ->
                screen.control("Quality and source")!!.performClick()
                screen.settle()
                screen.picture("phone-sources-last-plays")
                val list = screen.nodes().single { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null }
                val bob = screen.sources().last()
                assertTrue("${bob.boundsInRoot} in ${list.boundsInRoot}", bob.boundsInRoot.height >= bob.size.height - 1f)
            }
        }

    @Test(timeout = 180_000) @Config(qualifiers = "w360dp-h760dp-port-xhdpi")
    fun aPhoneHeldUprightShowsAllOfThem() =
        TitleWithSources(200, played("original", TitleFile.Olive)).use { title ->
            player(title, 720, 1520).use { screen ->
                screen.control("Quality and source")!!.performClick()
                screen.settle()
                screen.picture("phone-sources-upright")
                assertTrue(screen.sources().all { it.boundsInRoot.height >= it.size.height && it.boundsInRoot.right <= 720f })
            }
        }

    @Test(timeout = 180_000) fun whatIsOfferedPlaysFromTheMessage() {
        val sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it in 720p."
        TitleWithSources(422, refused(sentence, TitleFile.Bob)).use { title ->
            player(title).use { screen ->
                fun button(name: String) = screen.nodes().singleOrNull { it.config.getOrNull(SemanticsProperties.Role) == Role.Button && it.label().contains(name) }
                assertTrue(screen.nodes().any { it.label().contains(sentence) })
                screen.picture("phone-source-offer")
                title.host.sharedPlayback = { true }
                repeat(2) { screen.settle() }
                assertNull("Not for people who watch together", button("Play from Uncle Bob"))
                title.host.sharedPlayback = { false }
                repeat(2) { screen.settle() }
                title.answer = 200 to played("original", TitleFile.Bob)
                screen.finger(button("Play from Uncle Bob")!!)
                assertEquals(TitleFile.Bob.id to "0.0", title.asked.last().let { it.said("pick") to it.said("position") })
                assertTrue(title.host.state.value is PlaybackPlayerState.Ready)
            }
        }
        TitleWithSources(422, refused(sentence, offer = null)).use { title ->
            player(title).use { screen -> assertTrue(screen.nodes().none { it.label().contains("Play from") }) }
        }
    }
}
