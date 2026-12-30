@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.ui.player

import android.app.Application
import android.view.MotionEvent.ACTION_DOWN
import android.view.MotionEvent.ACTION_UP
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.playback.cut.CutEvening
import com.ferrex.android.core.playback.cut.CutStage
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.player.cut.CutLayer
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The cut on a phone, under a finger. The host, the queue and the cut are the real ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w390dp-h820dp-port-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class PhoneCutTest {
    private var left = 0

    /** Only the screen of the cut. */
    private fun phone(evening: CutEvening, width: Int = 780, height: Int = 1640) =
        RenderedScreen(width, height, television = false) { FerrexTheme { CutLayer(evening.cut, tv = false, leave = { left++ }, surfaceHeld = true) } }

    /** The whole player. */
    private fun player(evening: CutEvening, width: Int = 780, height: Int = 1640): RenderedScreen {
        val session = PlaybackSessionViewModel(evening.host)
        return RenderedScreen(width, height, television = false) {
            FerrexTheme { PlayerScreen(session, onBack = { left++; evening.host.finish() }, onChangeServer = {}, onSignOut = {}) }
        }
    }

    private fun RenderedScreen.shows(tag: String) = nodes().any { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

    private fun RenderedScreen.place(tag: String) = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }.boundsInRoot

    /** A real finger, for what lies between it and the button. */
    private fun RenderedScreen.finger(x: Float, y: Float) {
        touch(ACTION_DOWN, x, y)
        advanceFrames(2)
        touch(ACTION_UP, x, y)
        advanceFrames(2)
    }

    private fun CutEvening.manual() {
        watching()
        native.end()
        confirmEnd()
        pass(1_010)
    }

    @Test(timeout = 180_000) fun oneEpisodeRunsIntoTheNextAndTheWayBackIsOneTapAway() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 600_000, 1_434_000))
            evening.native.end()
            screen.advanceFrames(3)
            assertEquals(CutStage.Black, evening.cut.stage)
            evening.confirmEnd()
            evening.answerStart()
            screen.advanceFrames(8)
            evening.native.show()
            screen.settle()
            assertEquals("Back to episode 1’s ending. Pause episode 2 here", screen.says("cut:back"))
            screen.picture("phone-player-offer")
            evening.native.position = 3_250
            screen.tap("cut:back")
            assertEquals(CutStage.Between, evening.cut.stage)
            assertFalse(evening.native.wants)
            screen.picture("phone-player-held")
            screen.tap("cut:next")
            assertEquals(CutStage.Film, evening.cut.stage)
            assertTrue(evening.native.wants)
            assertEquals(3_250L, evening.native.position)
            assertEquals(2, evening.natives.size)
            assertEquals(0, left)

            // Held once more, on a frame that is black.
            evening.host.cut.watch({ true }) { into -> into.eraseColor(android.graphics.Color.BLACK); true }
            evening.cut.goBack()
            evening.until("the frame is read") { evening.cut.heldDark }
            screen.settle()
            assertEquals("Resume episode 2. Episode 2. Paused at 0:03", screen.says("cut:next"))
            screen.picture("phone-player-held-dark")
        }
    }

    /** The player speaks at the top of the screen too, and whatever it says goes first. */
    @Test(timeout = 180_000) fun theWayBackStepsAsideForWhatThePlayerSays() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 1_434_000))
            evening.carryOn()
            screen.settle()
            assertTrue(screen.shows("cut:back"))
            evening.host.queueProblem("Playback progress could not be confirmed. Try Next or return to the series.")
            screen.settle()
            assertFalse(screen.shows("cut:back"))
            assertTrue(screen.visible("Playback progress could not be confirmed. Try Next or return to the series."))
        }
    }

    @Test(timeout = 180_000) fun aLastEpisodeEndsInTheDarkAndDoneLeadsToItsSeries() = CutEvening(episodes = 1).use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 1_434_000))
            evening.native.end()
            evening.confirmEnd()
            repeat(12) { screen.settle() }
            assertTrue(screen.visible("Signal Grove · S1 E1 · Caught up"))
            assertNull(evening.host.queueReturnRequest.value)
            screen.tap("cut:done")
            assertEquals(evening.id(1), evening.host.queueReturnRequest.value?.target?.episodeId)
            assertNull(evening.host.presentationVisit)
            assertEquals(0, left) // The queue's own way back, and only that one.
        }
    }

    // ---- The screen of the cut.


    @Test fun bothPicturesAreButtonsOnAPhone() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.native.position = 3_250
        evening.cut.goBack()
        phone(evening).use { screen ->
            screen.picture("phone-cut-held")
            screen.tap("cut:earlier")
            assertEquals(600_000L, evening.cut.moment?.atMs)
            screen.tap("cut:later")
            assertEquals(1_434_000L, evening.cut.moment?.atMs)
            assertFalse(screen.shows("cut:later"))
            screen.tap("cut:past")
            assertNotNull(evening.cut.replay)
            screen.picture("phone-cut-replay")
            screen.tap("cut:return")
            assertNull(evening.cut.replay)
            screen.tap("cut:next")
            assertEquals(CutStage.Film, evening.cut.stage)
            assertTrue(evening.native.wants)
        }
    }

    @Test fun anEpisodeHeldOnABlackFrameShowsItsNumber() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.native.position = 3_250
        evening.host.cut.watch({ true }) { into -> into.eraseColor(android.graphics.Color.BLACK); true }
        evening.cut.goBack()
        phone(evening).use { screen ->
            evening.until("the frame is read") { evening.cut.heldDark }
            screen.settle()
            assertEquals("Resume episode 2. Episode 2. Paused at 0:03", screen.says("cut:next"))
            screen.picture("phone-cut-held-dark")
            screen.tap("cut:next")
            assertEquals(CutStage.Film, evening.cut.stage)
        }
    }

    @Test @Config(qualifiers = "w780dp-h360dp-land-xhdpi")
    fun aPhoneOnItsSideShowsTheSamePair() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        phone(evening, 1560, 720).use { screen ->
            screen.picture("phone-cut-wide")
            assertTrue(screen.shows("cut:past") && screen.shows("cut:next") && screen.shows("cut:earlier") && screen.shows("cut:done"))
            screen.tap("cut:next")
            assertEquals(1, evening.starts.size)
            screen.tap("cut:stay")
            screen.tap("cut:done")
            assertEquals(1, left)
        }
    }

    @Test fun aTapInTheDarkOnlyTurnsTheLightOn() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        phone(evening).use { screen ->
            screen.tap("cut:black")
            assertEquals(CutStage.Rest, evening.cut.stage)
            repeat(4) { screen.settle() }
            screen.picture("phone-cut-film")
            repeat(26) { screen.settle() }
            // On top of Done, wherever that is.
            val done = screen.place("cut:done").center
            screen.finger(done.x, done.y)
            assertEquals(0, left)
            screen.finger(done.x, done.y)
            assertEquals(1, left)
        }
    }

    /** Somebody who winds forward taps twice, and again. The end comes in between, and with it other buttons. */
    @Test fun aDoubleTapAtTheVeryEndStartsNothing() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        val next = phone(evening).use { it.place("cut:next").center }
        evening.host.finish()
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        phone(evening).use { screen ->
            screen.finger(next.x, next.y)
            assertEquals(CutStage.Between, evening.cut.stage)
            screen.finger(next.x, next.y)
            assertTrue(evening.starts.isEmpty())
            screen.settle()
            screen.finger(next.x, next.y)
            assertEquals(evening.route(2), evening.starts.single().route)
        }
    }

    /** The picture is as large as the words leave it, and never the other way round. */
    @Test @Config(qualifiers = "w780dp-h360dp-land-xhdpi")
    fun lookingBackOnAPhoneOnItsSideKeepsEveryButton() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.cut.lookBack()
        for (letters in listOf(1f, 1.8f)) RenderedScreen(1560, 720, television = false) {
            CompositionLocalProvider(LocalDensity provides Density(2f, letters)) {
                FerrexTheme { CutLayer(evening.cut, tv = false, leave = { left++ }, surfaceHeld = false) }
            }
        }.use { screen ->
            screen.picture("phone-cut-look-back-wide-$letters")
            evening.excerptAnswer = { _, _ -> ApiResult.HttpError(404, "Gone") }
            screen.tap("cut:past")
            assertNotNull(evening.cut.problem)
            for (tag in listOf("cut:past", "cut:earlier", "cut:done", "cut:problem")) screen.place(tag).let {
                assertTrue("$tag $it with letters $letters", it.bottom <= 720 && it.right <= 1560 && it.left >= 0 && it.height >= 40)
            }
        }
    }

    @Test fun lookingBackAtAFilmOnAPhone() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        phone(evening).use { screen ->
            screen.tap("cut:look")
            screen.picture("phone-cut-look-back")
            screen.tap("cut:earlier")
            assertEquals(600_000L, evening.cut.moment?.atMs)
            screen.tap("cut:past")
            assertNotNull(evening.cut.replay)
        }
    }

    @Test fun retryFindsTheNextEpisodeAndStartsNothing() = CutEvening(hydrated = false).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        phone(evening).use { screen ->
            repeat(4) { screen.settle() }
            assertEquals("Couldn’t load the next episode", screen.says("cut:unknown"))
            screen.picture("phone-cut-lost")
            evening.lookup = { true }
            screen.tap("cut:retry")
            assertEquals(CutStage.Between, evening.cut.stage)
            assertTrue(evening.starts.isEmpty())
            // The room got dark over it. The first finger only turns the light on, here as well.
            val next = screen.place("cut:next").center
            repeat(42) { screen.settle() }
            screen.finger(next.x, next.y)
            assertTrue(evening.starts.isEmpty())
            screen.finger(next.x, next.y)
            assertEquals(evening.route(2), evening.starts.single().route)
        }
    }

    /** Nobody loses a word or a button to larger letters. */
    @Test @Config(qualifiers = "w360dp-h760dp-port-xhdpi")
    fun largeLettersStayOnTheScreen() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        RenderedScreen(720, 1520, television = false) {
            CompositionLocalProvider(LocalDensity provides Density(2f, 1.8f)) {
                FerrexTheme { CutLayer(evening.cut, tv = false, leave = { left++ }, surfaceHeld = true) }
            }
        }.use { screen ->
            screen.picture("phone-cut-large-letters")
            for (tag in listOf("cut:past", "cut:next", "cut:done")) {
                val box = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                assertTrue("$tag ${box.boundsInRoot}", box.boundsInRoot.bottom <= 1520 && box.boundsInRoot.right <= 720 && box.boundsInRoot.height >= 90)
            }
        }
    }
}
