@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent.ACTION_DOWN
import android.view.KeyEvent.ACTION_UP
import android.view.KeyEvent.KEYCODE_BACK
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_LEFT
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import android.view.KeyEvent.KEYCODE_DPAD_UP
import android.view.KeyEvent.KEYCODE_MEDIA_PAUSE
import android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.LayoutDirection
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicket
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.playback.cut.CutEvening
import com.ferrex.android.core.playback.cut.CutStage
import com.ferrex.android.core.playback.cut.Following
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import com.ferrex.android.ui.player.cut.CutLayer
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.CompletableDeferred
import okhttp3.OkHttpClient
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

/** The cut on a television, under a remote. The host, the queue and the cut are the real ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class TvCutTest {
    private var left = 0

    /** Only the screen of the cut. */
    private fun television(evening: CutEvening) = RenderedScreen { FerrexTheme(tv = true) { CutLayer(evening.cut, tv = true, leave = { left++ }, surfaceHeld = true) } }

    /** The whole player, as the television's shell shows it. */
    private fun player(evening: CutEvening): RenderedScreen {
        val session = PlaybackSessionViewModel(evening.host)
        return RenderedScreen {
            FerrexTheme(tv = true) {
                TvHomePlaybackHost(playbackContract = session.activeRoute, playbackSession = session,
                    playbackTicketTransport = object : PlaybackTicketTransport {
                        override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> = error("Everything is prepared")
                    }, playbackStreamUrlFactory = PlaybackStreamUrlFactory(ServerConfig()), playbackProgressReporter = null,
                    playbackResumeProgressProvider = null, streamingHttpClient = OkHttpClient(),
                    onBack = { left++; evening.host.finish() }, onChangeServer = {}, onSignOut = {}, onOpenDiagnostics = {})
            }
        }
    }

    private fun RenderedScreen.shows(tag: String) = nodes().any { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

    private fun CutEvening.manual() {
        watching()
        native.end()
        confirmEnd()
        pass(1_010)
    }

    // ---- The whole player.

    @Test(timeout = 180_000) fun oneEpisodeRunsIntoTheNextAndTheWayBackIsOnePressAway() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 600_000, 1_434_000))
            evening.native.end()
            screen.advanceFrames(3)
            assertEquals(CutStage.Black, evening.cut.stage)
            assertEquals(0xff000000.toInt(), screen.pixel(960, 540))
            assertFalse(screen.shows("tv-player:pause"))
            evening.confirmEnd()
            evening.answerStart()
            screen.advanceFrames(12)
            assertFalse("no waiting before a second is over", screen.shows("cut:opening"))
            evening.native.show()
            screen.settle()
            assertEquals(CutStage.Film, evening.cut.stage)
            // The picture is clear but for one small offer.
            assertFalse(screen.shows("tv-player:pause"))
            assertEquals("Back to episode 1’s ending. Pause episode 2 here", screen.says("cut:back"))
            screen.picture("tv-player-offer")
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("Back to episode 1’s ending. Pause episode 2 here", screen.focused())
            evening.native.position = 3_250
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals("Resume episode 2. Paused at 0:03", screen.focused())
            assertFalse(evening.native.wants)
            screen.picture("tv-player-held")
            // Left is the picture, OK plays it, Back returns to it, and Right is the held episode again.
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertNotNull(evening.cut.replay)
            assertTrue(screen.shows("cut:replay"))
            assertFalse(evening.native.wants)
            screen.press(KEYCODE_BACK)
            assertNull(evening.cut.replay)
            assertEquals(0, left)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            assertEquals("Resume episode 2. Paused at 0:03", screen.focused())
            assertEquals(3_250L, evening.native.position)
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Film, evening.cut.stage)
            assertTrue(evening.native.wants)
            assertEquals(2, evening.natives.size)
            assertFalse(screen.shows("tv-player:pause"))
            assertFalse(screen.shows("cut:back"))
            // It comes back with the controls, right above them.
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(screen.shows("tv-player:pause") && screen.shows("cut:back"))
            assertTrue(requireNotNull(screen.focused()).startsWith("Pause playback"))
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("Back to episode 1’s ending. Pause episode 2 here", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN)
            assertTrue(requireNotNull(screen.focused()).startsWith("Pause playback"))

            // Held once more, on a frame that is black.
            evening.host.cut.watch({ true }) { into -> into.eraseColor(android.graphics.Color.BLACK); true }
            evening.cut.goBack()
            evening.until("the frame is read") { evening.cut.heldDark }
            screen.settle()
            assertEquals("Resume episode 2. Episode 2. Paused at 0:03", screen.focused())
            screen.picture("tv-player-held-dark")
            screen.press(KEYCODE_BACK)
            assertEquals(1, left)
            assertNull(evening.cut.ending)
        }
    }

    @Test(timeout = 180_000) fun theOfferLeavesByItselfAndLeftOnlyLeadsBackFromTheVeryBeginning() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 1_434_000))
            evening.carryOn()
            screen.settle()
            assertTrue(screen.shows("cut:back"))
            repeat(12) { screen.settle() }
            assertFalse(screen.shows("cut:back"))
            evening.native.position = 12_000
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals(CutStage.Film, evening.cut.stage)
            screen.settle()
            assertEquals(2_000L, evening.native.position) // Ten seconds back, as ever.
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals(2_000L, evening.cut.heldAtMs)
        }
    }

    @Test(timeout = 180_000) fun stopAfterThisEpisodeIsThereNearItsEnd() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            evening.queue.refresh()
            repeat(14) { screen.settle() }
            evening.remember(listOf(60_000, 1_434_000))
            evening.native.position = 700_000
            screen.press(KEYCODE_DPAD_CENTER)
            screen.settle(); screen.settle()
            assertFalse(screen.shows("cut:stop"))
            evening.native.position = 1_300_000
            screen.settle(); screen.settle()
            assertTrue(screen.shows("cut:stop"))
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("Stop after this episode", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(evening.cut.stopsHere)
            screen.picture("tv-player-stop")
            // Nobody has to step down from it before the film has the screen again.
            repeat(13) { screen.settle() }
            assertFalse(screen.shows("cut:stop") || screen.shows("tv-player:pause"))
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(requireNotNull(screen.focused()).startsWith("Pause playback"))
            assertTrue(evening.cut.stopsHere && evening.native.wants)
            evening.native.end()
            evening.confirmEnd()
            repeat(3) { screen.settle() }
            assertEquals(CutStage.Between, evening.cut.stage)
            assertTrue(evening.starts.isEmpty())
            assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
        }
    }

    @Test(timeout = 180_000) fun nearTheEndOfAnEpisodeTheNextOneCountsMoreThanTheLast() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 1_434_000))
            evening.carryOn()
            repeat(13) { screen.settle() }
            evening.queue.refresh()
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(screen.shows("cut:back"))
            evening.native.position = 1_300_000
            repeat(3) { screen.settle() }
            assertFalse(screen.shows("cut:back"))
            assertTrue(screen.shows("cut:stop"))
        }
    }

    /** Left goes back, and a thumb that stays on it for a moment longer goes nowhere else. */
    @Test(timeout = 180_000) fun holdingLeftOnlyGoesBackOnce() = CutEvening().use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 600_000, 1_434_000))
            evening.carryOn()
            repeat(13) { screen.settle() }
            evening.native.position = 1_000
            screen.key(ACTION_DOWN, KEYCODE_DPAD_LEFT)
            screen.settle()
            assertEquals(CutStage.Between, evening.cut.stage)
            for (again in 1..4) screen.key(ACTION_DOWN, KEYCODE_DPAD_LEFT, again)
            screen.key(ACTION_UP, KEYCODE_DPAD_LEFT)
            screen.settle()
            assertEquals("Resume episode 2. Paused at 0:01", screen.focused())
            assertEquals(1_434_000L, evening.cut.moment?.atMs)
        }
    }

    @Test(timeout = 180_000) fun aFilmThatIsOverStaysInTheShellUntilSomebodyIsDone() = CutEvening(episodes = 0).use { evening ->
        evening.launch(1)
        player(evening).use { screen ->
            evening.native.show()
            screen.settle()
            evening.remember(listOf(60_000, 1_434_000))
            evening.native.end()
            evening.confirmEnd()
            repeat(12) { screen.settle() }
            assertNull(evening.host.activeRoute)
            assertTrue(evening.native.released)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertNull(evening.host.presentationVisit)
            assertFalse(screen.shows("cut:done"))
            assertEquals(1, left)
        }
    }

    // ---- The screen of the cut.

    @Test fun theFirstOkGoesOnWithTheHeldEpisode() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.native.position = 3_250
        evening.cut.goBack()
        television(evening).use { screen ->
            assertEquals("Resume episode 2. Paused at 0:03", screen.focused())
            screen.picture("tv-cut-held")
            screen.press(KEYCODE_DPAD_CENTER)
        }
        assertEquals(CutStage.Film, evening.cut.stage)
        assertTrue(evening.native.wants)
    }

    /** Many episodes begin in the dark. Half a screen of nothing would look broken, so the number stands in for the frame. */
    @Test fun anEpisodeHeldOnABlackFrameShowsItsNumber() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.native.position = 3_250
        evening.host.cut.watch({ true }) { into -> into.eraseColor(android.graphics.Color.BLACK); true }
        evening.cut.goBack()
        television(evening).use { screen ->
            fun written() = (980 until 1900 step 2).any { x -> (300 until 700 step 4).any { y -> screen.pixel(x, y) and 0xff > 120 } }
            evening.until("the frame is read") { evening.cut.heldDark }
            screen.settle()
            assertTrue(written())
            assertEquals("Resume episode 2. Episode 2. Paused at 0:03", screen.focused())
            screen.picture("tv-cut-held-dark")
            // It still goes on from that very frame.
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Film, evening.cut.stage)
            assertEquals(3_250L, evening.native.position)
        }
    }

    @Test fun leftLeadsToWhatWasAndRightToWhatComes() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        television(evening).use { screen ->
            assertEquals("Play next episode. Episode 2. This order pauses here", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Replay 6 seconds from 10:00. Episode 1, Title 1", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            screen.press(KEYCODE_DPAD_LEFT) // There is nothing before the first one.
            assertEquals("Replay 6 seconds from 1:00. Episode 1, Title 1", screen.focused())
            screen.picture("tv-cut-earlier")
            screen.press(KEYCODE_DPAD_RIGHT, KEYCODE_DPAD_RIGHT)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            assertEquals("Play next episode. Episode 2. This order pauses here", screen.focused())
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN)
            assertEquals("Play next episode. Episode 2. This order pauses here", screen.focused())
            assertTrue(evening.starts.isEmpty())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(evening.route(2), evening.starts.single().route)
            assertEquals(CutStage.Opening, evening.cut.stage)
        }
    }

    /** The episodes run from left to right on every television, also where the words do not. */
    @Test fun wordsFromRightToLeftMoveNoPicture() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        RenderedScreen {
            CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Rtl) {
                FerrexTheme(tv = true) { CutLayer(evening.cut, tv = true, leave = { left++ }, surfaceHeld = true) }
            }
        }.use { screen ->
            fun place(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }.boundsInRoot
            assertEquals(960f, place("cut:past").right, 2f)
            assertEquals(960f, place("cut:next").left, 2f)
            assertTrue(place("cut:next").right <= 1920f && place("cut:done").right <= 1920f && place("cut:done").left > 960f)
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
        }
    }

    @Test fun nothingOfTheNextEpisodeGetsThroughButItsNumber() = CutEvening(stopAfter = listOf(1), season = { if (it > 1) 2 else 1 }).use { evening ->
        evening.manual()
        television(evening).use { screen ->
            val said = screen.nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { text -> text.text } +
                it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertTrue(said.toString(), said.any { "Season 2 · Episode 2" in it })
            assertTrue(said.toString(), said.none { "Title 2" in it })
            screen.picture("tv-cut-season")
        }
    }

    @Test fun okOnThePictureReplaysItAndBackReturnsToTheSameShot() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        television(evening).use { screen ->
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_LEFT)
            screen.press(KEYCODE_DPAD_CENTER)
            assertNotNull(evening.cut.replay)
            assertTrue(screen.shows("cut:replay"))
            screen.picture("tv-cut-replay")
            assertEquals(listOf(600_000L), evening.opened)
            screen.press(KEYCODE_BACK)
            assertNull(evening.cut.replay)
            assertEquals(0, left)
            assertEquals("Replay 6 seconds from 10:00. Episode 1, Title 1", screen.focused())
            // OK ends one just as well.
            screen.press(KEYCODE_DPAD_CENTER)
            assertNotNull(evening.cut.replay)
            screen.press(KEYCODE_DPAD_CENTER)
            assertNull(evening.cut.replay)
            assertFalse(evening.native.wants)
            screen.press(KEYCODE_BACK)
            assertEquals(1, left)
        }
    }

    @Test fun aSlowOpeningCanBeHeldButNotPressedByAccident() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        television(evening).use { screen ->
            assertTrue(screen.shows("cut:opening"))
            screen.picture("tv-cut-opening")
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Opening, evening.cut.stage)
            assertTrue(evening.starts.single().current())
            screen.press(KEYCODE_DPAD_UP)
            assertEquals("Stay here", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_UP)
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertFalse(evening.starts.single().current())
            assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
        }
    }

    @Test fun pauseHoldsTheEpisodeThatIsOnItsWay() {
        for (waited in listOf(0L, 1_010L)) CutEvening().use { evening ->
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(waited)
            television(evening).use { screen ->
                screen.pressOnce(KEYCODE_MEDIA_PAUSE)
                screen.settle()
                assertEquals(CutStage.Between, evening.cut.stage)
                assertFalse(evening.starts.single().current())
                assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
            }
        }
    }

    @Test fun leftInTheDarkBeforeAnEpisodeLooksBackAndOtherKeysDoNothing() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        television(evening).use { screen ->
            assertEquals(CutStage.Black, evening.cut.stage)
            screen.pressOnce(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Black, evening.cut.stage)
            screen.pressOnce(KEYCODE_DPAD_LEFT)
            screen.settle()
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals("Replay 6 seconds from 23:54. Episode 1, Title 1", screen.focused())
            evening.confirmEnd()
            assertTrue(evening.starts.isEmpty())
        }
    }

    @Test fun aFilmStaysDarkAndOneKeyOnlyTurnsTheLightOn() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        television(evening).use { screen ->
            repeat(4) { screen.settle() }
            assertEquals("Done", screen.focused())
            screen.picture("tv-cut-film")
            assertTrue(screen.shows("cut:look"))
            repeat(26) { screen.settle() } // Nobody does anything for more than eight and a half seconds.
            assertEquals(0xff000000.toInt(), screen.pixel(960, 850))
            // The press that wakes the screen cannot leave it, or play anything.
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(0, left)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            assertEquals("Play again", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals(CutStage.LookBack, evening.cut.stage)
            assertEquals("Replay 6 seconds from 23:54. The Far Shore", screen.focused())
            screen.picture("tv-cut-look-back")
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Replay 6 seconds from 10:00. The Far Shore", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(1, left)
        }
    }

    @Test fun anUntouchedPairGetsDarkAndAPictureSomebodyLooksAtDoesNot() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.manual()
        television(evening).use { screen ->
            fun lit() = (0 until 1920 step 40).any { screen.pixel(it, 400) and 0xffffff != 0 }
            repeat(42) { screen.settle() }
            assertFalse(lit())
            screen.press(KEYCODE_MEDIA_PLAY_PAUSE)
            assertTrue(evening.starts.isEmpty()) // Also Play only turns the light on.
            assertTrue(lit())
            screen.press(KEYCODE_DPAD_LEFT)
            repeat(42) { screen.settle() }
            assertTrue(lit())
        }
    }

    @Test fun onlyWhatIsCertainIsSaidAboutTheEnd() {
        for ((last, said) in listOf(Following.Last(finale = true) to "Signal Grove · S1 E1 · Series finale",
            Following.Last() to "Signal Grove · S1 E1 · Caught up", Following.Last(certain = false) to "Signal Grove · S1 E1")) CutEvening(episodes = 1, last = last).use { evening ->
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(2_610)
            television(evening).use { screen ->
                repeat(4) { screen.settle() }
                assertTrue(said, screen.visible(said))
                assertFalse(screen.shows("cut:retry"))
            }
        }
    }

    @Test fun aLostNextEpisodeCanBeLookedForAgain() = CutEvening(hydrated = false).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        television(evening).use { screen ->
            repeat(4) { screen.settle() }
            assertEquals("Couldn’t load the next episode", screen.says("cut:unknown"))
            assertFalse(screen.shows("cut:again") || screen.shows("cut:look"))
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT) // There is nothing more to the right.
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT)
            assertEquals("Retry", screen.focused())
            screen.picture("tv-cut-lost")
            evening.lookup = { true }
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
            assertTrue(evening.starts.isEmpty())
        }
    }

    /** The answer can come while the thumb is still down on Retry. */
    @Test fun aPressThatBeganOnRetryIsNoPressOnPlay() = CutEvening(hydrated = false).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        television(evening).use { screen ->
            val answer = CompletableDeferred<Boolean>()
            evening.lookup = { answer.await() }
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            assertEquals("Checking for the next episode…", screen.says("cut:unknown"))
            assertEquals("Retry", screen.focused())
            screen.key(ACTION_DOWN, KEYCODE_DPAD_CENTER)
            answer.complete(true)
            screen.settle(); screen.settle()
            assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
            screen.key(ACTION_UP, KEYCODE_DPAD_CENTER)
            screen.settle()
            assertEquals(CutStage.Between, evening.cut.stage)
            assertTrue(evening.starts.isEmpty())
            screen.press(KEYCODE_DPAD_CENTER)
            assertEquals(evening.route(2), evening.starts.single().route)
        }
    }

    @Test fun withoutPicturesTheNamesAndTheChoicesAreEnough() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.watching(shots = emptyList())
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        television(evening).use { screen ->
            assertEquals("Play episode 2", screen.focused())
            assertTrue(screen.visible("Title 1"))
            assertFalse(screen.shows("cut:past"))
            screen.picture("tv-cut-without-pictures")
            screen.press(KEYCODE_DPAD_LEFT) // There is nothing to look back at.
            assertEquals("Play episode 2", screen.focused())
            screen.press(KEYCODE_DPAD_RIGHT)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_LEFT, KEYCODE_DPAD_CENTER)
            assertEquals(1, evening.starts.size)
        }
    }

    @Test fun aProblemIsSaidAndTheChoiceStays() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.answerStart(problem = "This title is no longer available to play. Reopen it and try again.")
        television(evening).use { screen ->
            assertEquals("This title is no longer available to play. Reopen it and try again.", screen.says("cut:problem"))
            assertEquals("Play next episode. Episode 2. Signal Grove", screen.focused())
            screen.picture("tv-cut-problem")
        }
    }
}
