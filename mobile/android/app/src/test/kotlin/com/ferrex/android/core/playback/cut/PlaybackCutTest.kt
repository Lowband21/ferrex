package com.ferrex.android.core.playback.cut

import android.app.Application
import android.view.KeyEvent
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.PlaybackEndReason
import com.ferrex.android.core.playback.PlaybackFailure
import com.ferrex.android.core.playback.PlaybackFailureKind
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PreparedPlayback
import com.ferrex.android.core.playback.SessionPlayer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode

/** The pause between two episodes against the real host and queue, with their receipts and starts in the test's hands. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@LooperMode(LooperMode.Mode.PAUSED)
class PlaybackCutTest {
    // ---- With autoplay, and an episode after this one.

    @Test fun aQuickOpeningNeverShowsThatAnybodyWaits() = CutEvening().use { evening ->
        evening.watching()
        val visit = evening.host.presentationVisit
        evening.native.end()
        assertEquals(CutStage.Black, evening.cut.stage)
        assertTrue(evening.starts.isEmpty()) // Not before the end is confirmed.
        evening.confirmEnd()
        assertEquals(evening.route(2), evening.starts.single().route)
        evening.pass(300)
        evening.answerStart()
        evening.pass(500)
        assertEquals(CutStage.Black, evening.cut.stage)
        evening.native.show()
        evening.pass(60)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertSame(visit, evening.host.presentationVisit)
        assertTrue(evening.native.wants)

        // The way back offers itself, and stays with the controls afterwards.
        assertTrue(evening.cut.offered)
        evening.pass(4_600)
        assertFalse(evening.cut.offered)
        assertTrue(evening.cut.canGoBack)
    }

    @Test fun aSlowOpeningShowsTheCutAndWhoeverStaysIsNotCarriedOff() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(990)
        assertEquals(CutStage.Black, evening.cut.stage)
        evening.pass(20)
        assertEquals(CutStage.Opening, evening.cut.stage)
        val late = evening.starts.single()
        assertTrue(late.current())
        evening.cut.stay()
        assertEquals(CutStage.Between, evening.cut.stage)
        assertFalse(late.current())
        evening.answerStart(start = late)
        assertEquals(1, evening.natives.size)
        assertTrue(evening.native.released)
        assertNull(evening.host.activeRoute)
        assertTrue(evening.cut.resting)
        assertNotNull(evening.host.presentationVisit)
        // The refusal of a start that nobody waits for is no problem of theirs.
        assertNull(evening.cut.problem)
        evening.pass(60_000)
        assertEquals(CutStage.Between, evening.cut.stage)

        // Play is their own choice now, and an ordinary start.
        evening.cut.goOn()
        assertEquals(2, evening.starts.size)
        assertEquals(evening.route(2), evening.starts.last().route)
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertFalse(evening.cut.offered) // They asked for it, and know where they came from.
        assertTrue(evening.cut.canGoBack)
    }

    @Test fun staySaysNoToAnEpisodeThatIsAlreadyBeingPrepared() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.answerStart()
        evening.pass(1_100)
        assertEquals(CutStage.Opening, evening.cut.stage)
        val opening = evening.native
        evening.cut.stay()
        assertTrue(opening.released)
        assertNull(evening.host.activeRoute)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertNull(evening.cut.heldAtMs)
        opening.rendered = true
        evening.pass(5_000)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertNotNull(evening.host.presentationVisit)
    }

    @Test fun whoeverChangesTheirMindGoesOnWithTheVeryStartThatIsOnItsWay() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_100)
        evening.cut.stay()
        evening.cut.goOn()
        assertEquals(CutStage.Opening, evening.cut.stage)
        assertEquals(1, evening.starts.size)
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertEquals(evening.route(2), evening.host.activeRoute)
    }

    @Test fun lookingBackWhileAnEpisodeOpensHoldsItToo() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_100)
        assertTrue(evening.cut.step(later = false))
        assertEquals(CutStage.Between, evening.cut.stage)
        assertFalse(evening.starts.single().current())
        assertEquals(1, evening.cut.chosen)
        assertTrue(evening.cut.towardsPast)
        assertTrue(evening.cut.step(later = false))
        assertFalse(evening.cut.step(later = false)) // Where they joined.
        assertTrue(evening.cut.step(later = true))
    }

    // ---- A pause while the next episode is on its way: from a headset, a watch or the notification.

    private val pauses = listOf<CutEvening.() -> Unit>(
        { assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(false))) },
        { host.screenPlayer!!.pause() },
        { native.events.systemPaused() }, // The headphones came out.
    )

    @Test fun aPauseHoldsTheEpisodeThatIsOnItsWay() {
        for (pause in pauses) for (confirmed in listOf(false, true)) for (after in listOf(0L, 1_100L)) CutEvening().use { evening ->
            evening.watching()
            evening.native.end()
            evening.host.awaitServer(true)
            if (confirmed) evening.confirmEnd()
            evening.pass(after)
            assertTrue(evening.host.notificationPauseCurrent)
            evening.pause()
            assertEquals(CutStage.Between, evening.cut.stage)
            assertTrue(evening.native.released)
            assertFalse(evening.host.awaitsServer.value)
            assertNotNull(evening.host.presentationVisit)
            assertNull(evening.host.queueReturnRequest.value) // Nobody is taken anywhere.
            // Whatever still arrives of it begins nothing.
            evening.confirmEnd()
            assertTrue(evening.starts.none { it.current() })
            evening.pass(60_000)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals(1, evening.natives.size)
            // Play is their own choice then.
            evening.cut.goOn()
            evening.answerStart()
            assertEquals(evening.route(2), evening.host.activeRoute)
        }
    }

    @Test fun withoutAScreenAPauseLeadsToTheSeries() {
        for (pause in pauses) for (hide in listOf<CutEvening.() -> Unit>({ visible = false }, { host.visibilityChanged(false) })) CutEvening().use { evening ->
            evening.watching()
            evening.queue.refresh()
            evening.hide()
            evening.native.end()
            assertTrue(evening.host.notificationPauseCurrent)
            evening.pause()
            assertNull(evening.host.activeRoute)
            assertNull(evening.host.presentationVisit)
            assertEquals(evening.id(1), evening.host.queueReturnRequest.value?.target?.episodeId)
            evening.confirmEnd()
            assertTrue(evening.starts.isEmpty())
        }
    }

    /** One button on a headset stands for both. On an ended player it says Play, and that is the episode on its way. */
    @Test fun playBetweenTwoEpisodesBeginsNothingOnceMore() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.host.screenPlayer!!.play()
        assertTrue(evening.host.dispatchControl(PlaybackControl.SetPlaying(true)))
        assertEquals(0, evening.replays)
        evening.confirmEnd()
        assertEquals(evening.route(2), evening.starts.single().route)
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertTrue(evening.native.wants)
    }

    /** Next was pressed in the credits, and the server takes so long that they end first. Nothing follows by itself here. */
    @Test fun aNextFromBeforeTheEndCountsUntilSomebodyStays() {
        for (stays in listOf(false, true)) for (confirmed in listOf(false, true)) CutEvening(stopAfter = listOf(1)).use { evening ->
            evening.watching()
            evening.queue.refresh()
            assertTrue(evening.host.dispatchControl(PlaybackControl.Next))
            evening.native.end()
            if (confirmed) evening.confirmEnd()
            evening.pass(1_100)
            assertEquals(CutStage.Opening, evening.cut.stage)
            assertEquals(evening.route(1), evening.host.activeRoute) // The end stays until the next one is there.
            val next = evening.starts.single()
            assertEquals(evening.route(2), next.route)
            assertTrue(next.current())
            if (stays) {
                evening.cut.stay()
                assertEquals(CutStage.Between, evening.cut.stage)
                assertFalse(next.current())
            }
            evening.answerStart()
            if (stays) {
                evening.confirmEnd()
                evening.pass(5_000)
                assertEquals(CutStage.Between, evening.cut.stage)
                assertNull(evening.cut.problem)
                assertEquals(1, evening.natives.size)
                assertTrue(evening.native.released)
            } else {
                evening.native.show()
                evening.pass(60)
                assertEquals(CutStage.Film, evening.cut.stage)
                assertEquals(evening.route(2), evening.host.activeRoute)
                assertTrue(evening.native.wants)
                assertFalse(evening.cut.offered) // They asked for it.
            }
            assertEquals(1, evening.starts.size)
        }
    }

    /** The pause could only tell of the next episode, and another one is on its way. The end stays until that is there. */
    @Test fun anEpisodeChosenFromTheListComesWithoutAPause() {
        for (confirmed in listOf(false, true)) CutEvening().use { evening ->
            evening.watching()
            evening.queue.refresh()
            assertTrue(evening.host.dispatchControl(PlaybackControl.QueueJump(evening.id(3))))
            evening.native.end()
            if (confirmed) evening.confirmEnd()
            evening.pass(5_000)
            assertEquals(CutStage.Film, evening.cut.stage)
            assertEquals(evening.route(1), evening.host.activeRoute)
            val chosen = evening.starts.single()
            assertEquals(evening.route(3), chosen.route)
            assertTrue(chosen.current())
            evening.answerStart()
            evening.native.show()
            evening.pass(5_000)
            assertEquals(CutStage.Film, evening.cut.stage)
            assertEquals(evening.route(3), evening.host.activeRoute)
            assertTrue(evening.native.wants)
            assertEquals(1, evening.starts.size)
        }
    }

    @Test fun whereNothingFollowsByItselfThereIsNothingToPause() {
        for (begin in listOf({ CutEvening(episodes = 1) }, { CutEvening(episodes = 0) }, { CutEvening(stopAfter = listOf(1)) })) begin().use { evening ->
            evening.watching()
            evening.native.end()
            assertFalse(evening.host.notificationPauseCurrent)
            assertFalse(evening.host.dispatchControl(PlaybackControl.SetPlaying(false)))
            evening.native.events.systemPaused()
            assertNotNull(evening.host.activeRoute)
            // Play means what is over, as it always did.
            evening.host.screenPlayer!!.play()
            assertEquals(1, evening.replays)
        }
    }

    // ---- The next episode has begun.

    @Test fun goingBackHoldsTheEpisodeAndResumeGoesOnFromTheSameFrame() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        val next = evening.native
        val launch = evening.host.launchId
        next.position = 3_250
        assertTrue(evening.cut.goBack())
        assertEquals(CutStage.Between, evening.cut.stage)
        assertFalse(next.wants)
        assertFalse(evening.cut.offered)
        assertEquals(3_250L, evening.cut.heldAtMs)
        assertEquals(1_434_000L, evening.cut.moment?.atMs)
        evening.pass(20_000)
        evening.cut.goOn()
        assertEquals(CutStage.Film, evening.cut.stage)
        assertTrue(next.wants)
        assertEquals(3_250L, next.position)
        assertSame(next, evening.native)
        assertFalse(next.released)
        assertEquals(launch, evening.host.launchId)
        assertEquals(1, evening.starts.size)
        // As often as they like.
        assertTrue(evening.cut.canGoBack)
        next.position = 9_000
        assertTrue(evening.cut.goBack())
        assertEquals(9_000L, evening.cut.heldAtMs)
    }

    @Test fun playFromTheNotificationMeansTheHeldEpisode() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        assertTrue(evening.host.dispatchControl(PlaybackControl.SetPlaying(true)))
        assertEquals(CutStage.Film, evening.cut.stage)
        assertTrue(evening.native.wants)
    }

    @Test fun aBlackFrameIsToldFromAPicture() = CutEvening().use { evening ->
        var level = 0
        evening.host.cut.watch({ true }) { into -> into.eraseColor(android.graphics.Color.rgb(level, level, level)); true }
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        evening.until("the frame is read") { evening.cut.heldDark }
        evening.cut.goOn()
        assertFalse(evening.cut.heldDark)
        level = 120
        evening.cut.goBack()
        repeat(20) { Thread.sleep(5); evening.pass(10) }
        assertFalse(evening.cut.heldDark)
        // Wound to a black place from another remote. The old frame stays until the new one is there.
        level = 0
        evening.native.position = 40_000
        evening.native.state = Player.STATE_BUFFERING
        evening.native.events.changed()
        repeat(20) { Thread.sleep(5); evening.pass(10) }
        assertFalse(evening.cut.heldDark)
        assertEquals(40_000L, evening.cut.heldAtMs)
        evening.native.state = Player.STATE_READY
        evening.native.events.changed()
        evening.until("the new frame is read") { evening.cut.heldDark }
        // And on to a bright one: what was true of the last place is not true here.
        level = 120
        evening.native.position = 60_000
        evening.native.events.changed()
        assertFalse(evening.cut.heldDark)
        repeat(20) { Thread.sleep(5); evening.pass(10) }
        assertFalse(evening.cut.heldDark)
    }

    /** The answer about a frame can come after the pause it belongs to. */
    @Test fun aLateAnswerAboutAFrameBelongsToNoOtherPause() {
        for (then in listOf<CutEvening.() -> Unit>(
            { cut.goOn(); native.position = 9_000; cut.goBack() },
            { native.position = 20_000; native.events.changed() },
            { host.finish(); watching(); carryOn(); cut.goBack() },
        )) CutEvening().use { evening ->
            val asked = java.util.concurrent.CopyOnWriteArrayList<CompletableDeferred<Unit>>()
            evening.host.cut.watch({ true }) { into ->
                val first = asked.isEmpty()
                val answer = CompletableDeferred<Unit>().also(asked::add)
                into.eraseColor(if (first) android.graphics.Color.BLACK else android.graphics.Color.GRAY)
                answer.await()
                true
            }
            evening.watching()
            evening.carryOn()
            evening.cut.goBack()
            evening.until("the first frame is asked for") { asked.size == 1 }
            evening.then()
            asked[0].complete(Unit)
            repeat(20) { Thread.sleep(5); evening.pass(10) }
            assertNotNull(evening.cut.heldAtMs)
            assertFalse(evening.cut.heldDark)
            asked.forEach { it.complete(Unit) }
        }
    }

    // ---- The list changes between the end and its receipt.

    @Test fun beforeAnythingWasSaidTheNewListCounts() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.gone = setOf(2)
        evening.confirmEnd()
        assertEquals(evening.route(3), evening.starts.single().route)
        assertEquals(EpisodePlace(1, 3), evening.cut.ending?.next?.place)
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertTrue(evening.cut.canGoBack)
    }

    @Test fun nobodyIsTakenToAnotherEpisodeThanTheOneTheScreenNamed() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.pass(1_010)
        assertEquals(CutStage.Opening, evening.cut.stage)
        assertEquals(EpisodePlace(1, 2), evening.cut.ending?.next?.place)
        evening.gone = setOf(2)
        evening.confirmEnd()
        assertTrue(evening.starts.isEmpty())
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals(EpisodePlace(1, 3), evening.cut.ending?.next?.place)
        evening.cut.goOn()
        assertEquals(evening.route(3), evening.starts.single().route)
    }

    @Test fun whoeverAskedForAnEpisodeGetsThatOne() {
        for ((gone, replaced) in listOf(setOf(2) to emptySet<Int>(), emptySet<Int>() to setOf(2))) CutEvening(stopAfter = listOf(1)).use { evening ->
            evening.watching()
            evening.native.end()
            evening.pass(1_010)
            evening.cut.goOn()
            evening.gone = gone
            evening.replaced = replaced
            evening.confirmEnd()
            val start = evening.starts.single()
            assertEquals(evening.id(2), start.route.logicalMediaId)
            // Its new file, where there is one.
            assertEquals(evening.id(if (replaced.isEmpty()) 102 else 202), start.route.targetMediaId)
            assertTrue(start.current())
        }
    }

    @Test fun anEpisodeThatCannotPlaySaysSoInTheOrdinaryWay() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.answerStart()
        evening.pass(1_100)
        evening.native.events.error(PlaybackFailure(PlaybackFailureKind.UnsupportedVideo, "No picture", userRetryable = false))
        evening.pass(60)
        assertTrue(evening.host.state.value is PlaybackPlayerState.Error)
        assertEquals(CutStage.Film, evening.cut.stage)
    }

    // ---- Nobody goes on by themselves.

    @Test fun aStopInTheOrderWaitsWithTheNumberAndTheReason() = CutEvening(number = { if (it > 1) it + 2 else it }, stopAfter = listOf(1)).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        assertEquals(CutStage.Black, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())
        assertTrue(evening.native.released) // The decoder is free as soon as the end is confirmed.
        evening.pass(1_010)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals(Following.Episode(evening.route(2), EpisodePlace(1, 4), waits = true, gap = 2..3), evening.cut.ending?.about?.following)
        assertNull(evening.host.queueReturnRequest.value) // Nobody is taken anywhere yet.
        evening.cut.goOn()
        evening.answerStart()
        assertEquals(evening.route(2), evening.host.activeRoute)
    }

    /** For most series the server sends no order, and so no stops either. */
    @Test fun withoutAnOrderAMissingEpisodeStillWaits() {
        fun evening(ordered: Boolean) = CutEvening(ordered = ordered, number = { if (it > 1) it + 1 else it })
        evening(ordered = false).use { evening ->
            evening.watching()
            evening.queue.refresh()
            assertFalse(evening.cut.canStopHere) // It stops here anyway.
            evening.native.end()
            evening.confirmEnd()
            evening.pass(1_010)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertEquals(Following.Episode(evening.route(2), EpisodePlace(1, 3), waits = true, gap = 2..2), evening.cut.ending?.about?.following)
            assertTrue(evening.starts.isEmpty())
        }
        // Nor does anything run on where nobody looks.
        evening(ordered = false).use { evening ->
            evening.watching()
            evening.visible = false
            evening.native.end()
            evening.confirmEnd()
            assertTrue(evening.starts.isEmpty())
            assertNull(evening.host.activeRoute)
        }
        // An order of the viewer's own knows what it does.
        evening(ordered = true).use { evening ->
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            assertEquals(evening.route(2), evening.starts.single().route)
        }
        // A new season is no gap.
        CutEvening(ordered = false, season = { if (it > 1) 2 else 1 }, number = { if (it > 1) it - 1 else 8 }).use { evening ->
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            assertEquals(evening.route(2), evening.starts.single().route)
        }
    }

    /** The first file holds the first two episodes. */
    @Test fun aFileWithTwoEpisodesLeadsToTheThird() {
        val shared: (Int) -> Int = { if (it == 2) 1 else it }
        for (looks in listOf(true, false)) CutEvening(ordered = false, file = shared).use { evening ->
            evening.watching()
            evening.queue.refresh()
            assertTrue(evening.cut.canStopHere)
            evening.visible = looks
            evening.native.end()
            evening.confirmEnd()
            assertEquals(evening.route(3), evening.starts.single().route)
            evening.answerStart()
            evening.native.show()
            evening.pass(60)
            assertEquals(evening.route(3), evening.host.activeRoute)
            assertEquals(looks, evening.cut.canGoBack)
        }
        // A stop at either of the two holds.
        for (stop in listOf(1, 2)) CutEvening(stopAfter = listOf(stop), file = shared).use { evening ->
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(1_010)
            assertTrue(evening.starts.isEmpty())
            assertEquals(Following.Episode(evening.route(3), EpisodePlace(1, 3), waits = true, shared = 2..2), evening.cut.ending?.about?.following)
            evening.cut.goOn()
            assertEquals(evening.route(3), evening.starts.single().route)
        }
        // Nothing else is left.
        for (looks in listOf(true, false)) CutEvening(episodes = 2, file = shared).use { evening ->
            evening.watching()
            evening.visible = looks
            evening.native.end()
            evening.confirmEnd()
            evening.pass(2_610)
            assertTrue(evening.starts.isEmpty())
            assertNull(evening.host.activeRoute)
            assertEquals(if (looks) CutStage.Rest else CutStage.Film, evening.cut.stage)
            assertEquals(if (looks) Following.Last() else null, evening.cut.ending?.about?.following)
        }
        // Whoever presses Next still gets the second one.
        CutEvening(ordered = false, file = shared).use { evening ->
            evening.watching()
            evening.queue.refresh()
            assertTrue(evening.host.dispatchControl(PlaybackControl.Next))
            assertEquals(evening.route(2), evening.starts.single().route)
        }
    }

    @Test fun stopAfterThisEpisodeHoldsOnceAndOnlyOnce() = CutEvening().use { evening ->
        evening.watching()
        evening.queue.refresh()
        assertTrue(evening.cut.canStopHere)
        evening.cut.stopHere(true)
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())
        evening.cut.goOn()
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertFalse(evening.cut.stopsHere)
        evening.remember(listOf(100_000, 900_000))
        evening.native.end()
        evening.confirmEnd()
        assertEquals(evening.route(3), evening.starts.last().route)
    }

    @Test fun whoeverPressesPlayBeforeTheReceiptIsThereWaitsForIt() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.watching()
        evening.native.end()
        evening.pass(1_010)
        evening.cut.goOn()
        assertEquals(CutStage.Opening, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())
        evening.confirmEnd()
        assertEquals(evening.route(2), evening.starts.single().route)
        evening.answerStart()
        assertEquals(evening.route(2), evening.host.activeRoute)
    }

    @Test fun anEndThatCannotBeConfirmedKeepsThePicturesAndStartsNothing() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.pass(1_010)
        assertEquals(CutStage.Opening, evening.cut.stage)
        evening.confirmEnd(confirmed = false)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())
        assertTrue(evening.cut.problem.orEmpty().startsWith("Playback progress could not be confirmed"))
        assertTrue(evening.cut.resting)
        evening.cut.goOn()
        assertNull(evening.cut.problem)
        assertEquals(1, evening.starts.size)
    }

    @Test fun aStartThatIsRefusedLeavesTheChoice() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.answerStart(problem = "The episode could not start.")
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals("The episode could not start.", evening.cut.problem)
        evening.cut.goOn()
        evening.answerStart(problem = "This title is no longer available to play.")
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals("This title is no longer available to play.", evening.cut.problem)
        assertEquals(1, evening.natives.size)
    }

    // ---- Nothing follows.

    @Test fun aFilmKeepsItsBlackUntilSomebodyLooksBack() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_580)
        assertEquals(CutStage.Black, evening.cut.stage)
        evening.pass(30)
        assertEquals(CutStage.Rest, evening.cut.stage)
        assertEquals("The Far Shore", evening.cut.ending?.about?.title)
        assertEquals(Following.Nothing, evening.cut.ending?.about?.following)
        evening.cut.lookBack()
        assertEquals(CutStage.LookBack, evening.cut.stage)
        evening.cut.playAgain()
        assertTrue(evening.starts.single().route.startOver)
        evening.answerStart()
        evening.native.show()
        evening.pass(60)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertFalse(evening.cut.canGoBack) // It is the same film, from its beginning.
    }

    @Test fun onlyACertainEndIsCalledOne() {
        for ((last, hydrated) in listOf(Following.Last(finale = true) to true, Following.Last() to true, Following.Last(certain = false) to true,
            null to true, Following.Last() to false)) {
            CutEvening(episodes = 1, last = last, hydrated = hydrated).use { evening ->
                evening.watching()
                evening.native.end()
                evening.confirmEnd()
                evening.pass(2_610)
                assertEquals(CutStage.Rest, evening.cut.stage)
                val said = if (hydrated) last ?: Following.Unknown else Following.Unknown
                assertEquals(said, evening.cut.ending?.about?.following)
                // Whoever has an answer does not ask again, even if it proves nothing.
                assertEquals(if (said == Following.Unknown) 1 else 0, evening.lookups)
            }
        }
    }

    /** The end was settled without knowing what follows. An answer that comes later is an offer, and no reason to start. */
    @Test fun anAnswerToALookupWaitsForPlay() = CutEvening(hydrated = false).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010) // An episode may follow, so nobody waits as long as after a film.
        assertEquals(1, evening.lookups)
        assertFalse(evening.cut.looking)
        assertEquals(CutStage.Rest, evening.cut.stage)
        assertEquals(Following.Unknown, evening.cut.ending?.about?.following)
        // Neither is offered here.
        evening.cut.playAgain()
        evening.cut.lookBack()
        assertEquals(CutStage.Rest, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())

        val answer = CompletableDeferred<Boolean>()
        evening.lookup = { answer.await() }
        evening.cut.lookUp()
        evening.cut.lookUp()
        assertTrue(evening.cut.looking)
        assertEquals(2, evening.lookups)
        assertEquals(CutStage.Rest, evening.cut.stage)
        answer.complete(true)
        evening.pass(10)
        assertFalse(evening.cut.looking)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals(EpisodePlace(1, 2), evening.cut.ending?.next?.place)
        assertEquals(3, evening.cut.ending?.moments?.size)
        // One Retry too many would now be a press on what took its place.
        assertTrue(evening.cut.unseen)
        evening.pass(400)
        assertFalse(evening.cut.unseen)
        evening.pass(60_000)
        assertTrue(evening.starts.isEmpty())
        assertEquals(CutStage.Between, evening.cut.stage)
        evening.cut.goOn()
        evening.answerStart()
        assertEquals(evening.route(2), evening.host.activeRoute)
    }

    @Test fun alsoAQuickAnswerStartsNothingAndNoAnswerIsNoEnd() {
        CutEvening(hydrated = false).use { evening ->
            evening.lookup = { true }
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(500)
            assertEquals(CutStage.Black, evening.cut.stage)
            evening.pass(510)
            assertEquals(CutStage.Between, evening.cut.stage)
            evening.pass(30_000)
            assertTrue(evening.starts.isEmpty())
        }
        // It joined a reading of the ended player's own queue, which went with that player. The next one is its own.
        CutEvening(hydrated = false).use { evening ->
            evening.lookup = { if (evening.lookups == 1) throw CancellationException("The other reader is gone") else true }
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(1_010)
            assertEquals(2, evening.lookups)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertTrue(evening.starts.isEmpty())
        }
        CutEvening(hydrated = false).use { evening ->
            evening.lookup = { awaitCancellation() }
            evening.watching()
            evening.native.end()
            evening.confirmEnd()
            evening.pass(10_000)
            assertTrue(evening.cut.looking)
            evening.pass(5_100)
            assertFalse(evening.cut.looking)
            assertEquals(CutStage.Rest, evening.cut.stage)
            assertEquals(Following.Unknown, evening.cut.ending?.about?.following)
        }
    }

    @Test fun leavingGoesWhereTheQueueWouldHaveGone() = CutEvening(episodes = 1).use { evening ->
        evening.watching()
        val launch = evening.host.launchId
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        assertNull(evening.host.queueReturnRequest.value)
        assertTrue(evening.host.leaveCut())
        val request = requireNotNull(evening.host.queueReturnRequest.value)
        assertEquals(launch, request.launchId)
        assertEquals(evening.id(1), request.target.episodeId)
        assertNull(evening.host.presentationVisit)
        assertNull(evening.cut.ending)
        assertFalse(evening.host.leaveCut())
    }

    /** Whoever presses Play and puts the phone away finds the same choice again, and nothing that began without them. */
    @Test fun aStartThatNobodyWaitsForAnyMoreLeavesTheChoice() = CutEvening(stopAfter = listOf(1)).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(1_010)
        evening.cut.goOn()
        val start = evening.starts.single()
        assertTrue(start.current())
        evening.host.visibilityChanged(false)
        assertFalse(start.current())
        evening.answerStart(start = start)
        assertNull(evening.host.activeRoute)
        evening.host.visibilityChanged(true)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertNull(evening.cut.problem)
        assertNotNull(evening.host.presentationVisit)
        evening.cut.goOn()
        evening.answerStart()
        assertEquals(evening.route(2), evening.host.activeRoute)
    }

    @Test fun oneStartIsEnoughForAFilmThatIsHeldUpAndWantedAfterAll() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.cut.playAgain()
        evening.cut.stay()
        assertEquals(CutStage.Rest, evening.cut.stage)
        evening.cut.playAgain()
        assertEquals(1, evening.starts.size)
        assertTrue(evening.starts.single().current())
        assertNull(evening.cut.problem)
    }

    /** From the notification, or by a hand on another remote, before the server has confirmed the end. */
    @Test fun aTitleThatIsWoundBackAtItsEndGetsItsScreenBack() = CutEvening().use { evening ->
        evening.watching()
        evening.native.end()
        evening.host.awaitServer(true)
        assertEquals(CutStage.Black, evening.cut.stage)
        evening.native.position = 1_200_000
        evening.native.state = Player.STATE_READY
        evening.native.events.activity()
        assertEquals(CutStage.Film, evening.cut.stage)
        assertNull(evening.cut.ending)
        assertFalse("what plays waits for nothing", evening.host.awaitsServer.value)
        assertEquals(evening.route(1), evening.host.activeRoute)
        // A viewing has one end, and that was it. The last frame stays with the ordinary controls.
        evening.native.end()
        evening.pass(3_000)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertEquals(1, evening.ends.size)
    }

    // ---- Where nobody looks, or somebody else has a say, everything is as it always was.

    @Test fun aTitleFromAnotherDeviceEndsAsItAlwaysDid() = CutEvening(episodes = 1).use { evening ->
        evening.launch(evening.route(1), received = true)
        evening.native.show()
        evening.remember(listOf(60_000, 1_434_000))
        evening.native.end()
        assertEquals(CutStage.Film, evening.cut.stage)
        assertNull(evening.cut.ending)
    }

    @Test fun withoutAScreenTheNextEpisodeJustFollowsAndTheLastOneJustEnds() {
        for (hide in listOf<CutEvening.() -> Unit>({ visible = false }, { host.visibilityChanged(false) }, { host.sharedPlayback = { true } },
            { host.partyEndedLaunch = host.launchId })) {
            CutEvening(episodes = 1).use { evening ->
                evening.watching()
                evening.hide()
                evening.native.end()
                assertEquals(CutStage.Film, evening.cut.stage)
                evening.confirmEnd()
                assertNull(evening.cut.ending)
                assertNull(evening.host.presentationVisit)
                assertNotNull(evening.host.queueReturnRequest.value)
            }
        }
        CutEvening().use { evening ->
            evening.watching()
            evening.visible = false
            evening.native.end()
            evening.confirmEnd()
            evening.answerStart()
            evening.native.show()
            evening.pass(60)
            assertEquals(evening.route(2), evening.host.activeRoute)
            assertFalse(evening.cut.canGoBack)
        }
    }

    @Test fun stoppingAfterThisEpisodeAlsoHoldsWithoutAScreen() = CutEvening().use { evening ->
        evening.watching()
        evening.queue.refresh()
        evening.cut.stopHere(true)
        evening.visible = false
        evening.native.end()
        evening.confirmEnd()
        assertTrue(evening.starts.isEmpty())
        assertNull(evening.host.presentationVisit)
        assertFalse(evening.cut.stopsHere)
    }

    /** The system took the player of a paused episode back, and the viewer goes on with it later. That is the same evening. */
    @Test fun stoppingAfterThisEpisodeOutlastsALongPauseAndNothingElse() = CutEvening().use { evening ->
        fun wish() {
            evening.queue.refresh()
            evening.cut.stopHere(true)
            assertTrue(evening.cut.stopsHere)
        }
        evening.watching()
        wish()
        evening.host.finish(keepPlace = true)
        evening.watching()
        assertTrue(evening.cut.stopsHere)
        evening.native.end()
        evening.confirmEnd()
        assertTrue(evening.starts.isEmpty())
        evening.host.finish()
        // Whoever left and comes back starts afresh, and so does another episode.
        evening.watching()
        assertFalse(evening.cut.stopsHere)
        wish()
        evening.host.finish(keepPlace = true)
        evening.watching(2)
        assertFalse(evening.cut.stopsHere)
        evening.host.finish()
        evening.watching(1)
        assertFalse(evening.cut.stopsHere)
    }

    @Test fun picturesGoWithThePlayerTheyCameFrom() = CutEvening().use { evening ->
        evening.watching()
        val launch = evening.host.launchId
        val sitting = evening.cut.sitting(launch)
        assertEquals(3, sitting.reel.size)
        evening.host.finish()
        assertEquals(0, evening.cut.sitting(launch).reel.size)
    }

    @Test fun aFollowerKeepsTheEndForTheirLeader() = CutEvening().use { evening ->
        evening.watching()
        evening.follower = true
        evening.native.end()
        evening.confirmEnd()
        assertEquals(CutStage.Film, evening.cut.stage)
        assertTrue(evening.starts.isEmpty())
        assertEquals(evening.route(1), evening.host.activeRoute)
    }

    @Test fun thePairIsForgottenWhenTheViewerLeavesOrPlaysSomethingElseOrTheLoginChanges() {
        fun after(change: CutEvening.() -> Unit, expected: String?) = CutEvening().use { evening ->
            evening.watching()
            evening.carryOn()
            assertTrue(evening.cut.canGoBack)
            evening.change()
            assertNull(evening.cut.ending)
            assertFalse(evening.cut.canGoBack)
            assertEquals(expected, evening.host.activeRoute?.logicalMediaId)
        }
        CutEvening().use { ids ->
            after({ host.finish() }, null)
            after({ launch(4) }, ids.id(4))
            after({ login = false; host.authorityChanged() }, ids.id(2))
            after({ host.finish(authorized = false, reason = PlaybackEndReason.AuthorityLost) }, null)
        }
    }

    @Test fun aChangedLoginEndsARestingVisitToo() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.login = false
        evening.host.authorityChanged()
        assertNull(evening.host.presentationVisit)
        assertNull(evening.cut.ending)
    }

    @Test fun aRestingVisitOutlivesAGlanceElsewhereButNotAnEvening() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.host.visibilityChanged(false)
        evening.pass(60_000)
        evening.host.visibilityChanged(true)
        evening.pass(700_000)
        assertEquals(CutStage.Rest, evening.cut.stage)
        evening.host.visibilityChanged(false)
        evening.pass(601_000)
        assertNull(evening.host.presentationVisit)
        assertNull(evening.cut.ending)
    }

    /** No timer runs while a device sleeps. The next morning nobody wants to see last night's black screen. */
    @Test fun aRestingVisitDoesNotOutliveANightOfSleep() = CutEvening(episodes = 1).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.host.visibilityChanged(false)
        org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofHours(8))
        evening.host.visibilityChanged(true)
        assertNull(evening.cut.ending)
        assertNull(evening.host.presentationVisit)
        assertEquals(evening.id(1), evening.host.queueReturnRequest.value?.target?.episodeId)
    }

    @Test fun theServiceHearsThatNothingNeedsItAnyMore() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        val heard = mutableListOf<Boolean>()
        evening.host.onPlaybackChanged = { heard += evening.cut.resting }
        evening.native.end()
        evening.confirmEnd()
        assertTrue(evening.cut.resting)
        assertEquals(true, heard.last())
    }

    // ---- Once more.

    @Test fun aReplayRunsBesideBothEpisodesAndLeavesNoTraceInEither() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        val next = evening.native
        next.position = 3_000
        evening.cut.goBack()
        val told = evening.progress.toList()
        val generation = evening.host.nativeGeneration
        val launch = evening.host.launchId
        evening.cut.replayMoment()
        evening.pass(10)
        assertEquals(listOf(1_434_000L), evening.opened)
        val again = evening.excerpts.single()
        assertNotSame(next, again)
        assertEquals(1_434_000L, again.prepared?.startPositionMs)
        assertNull(again.prepared?.episodeSequence)
        assertTrue(again.wants)
        again.show()
        evening.pass(50)
        assertTrue(requireNotNull(evening.cut.replay).shown)
        again.position = 1_437_000
        evening.pass(50)
        assertEquals(.5f, requireNotNull(evening.cut.replay).progress, .01f)
        again.position = 1_440_000
        evening.pass(50)

        // Back on the same shot, with everything else as it was.
        assertNull(evening.cut.replay)
        assertTrue(again.released)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertTrue(evening.cut.towardsPast)
        assertEquals(1_434_000L, evening.cut.moment?.atMs)
        assertNull(evening.cut.problem)
        assertEquals(3_000L, next.position)
        assertFalse(next.wants)
        assertEquals(told, evening.progress)
        assertEquals(listOf(evening.id(1)), evening.ends)
        assertTrue(evening.stops.isEmpty())
        assertEquals(1, evening.starts.size)
        assertEquals(generation, evening.host.nativeGeneration)
        assertEquals(launch, evening.host.launchId)
        evening.cut.goOn()
        assertTrue(next.wants)
    }

    /** The server gave the same login another grant in the meantime. */
    @Test fun aReplayAsksWithTheGrantOfToday() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.grant++
        evening.cut.goBack()
        evening.cut.replayMoment()
        evening.pass(10)
        assertNotNull(evening.cut.replay)
        assertNull(evening.cut.problem)
        // One that changes while it plays ends it, and the next one can begin again.
        evening.grant++
        evening.pass(50)
        assertNull(evening.cut.replay)
        assertNotNull(evening.cut.problem)
        evening.cut.replayMoment()
        assertNotNull(evening.cut.replay)
    }

    @Test fun headsetKeysReachThePictureThatMoves() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        assertNull(evening.cut.mediaControl(PlaybackControl.SetPlaying(true)))
        evening.cut.replayMoment()
        evening.pass(10)
        val again = evening.excerpts.single()
        again.show()
        evening.pass(50)
        assertEquals(true, evening.cut.mediaControl(PlaybackControl.SetPlaying(false)))
        assertFalse(again.wants)
        assertTrue(evening.cut.mediaKey(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)))
        assertTrue(again.wants)
        // Next belongs to nobody here.
        assertTrue(evening.cut.mediaKey(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_NEXT)))
        assertFalse(evening.native.wants)
        assertEquals(1, evening.starts.size)
    }

    @Test fun aReplayThatFailsOrNeverComesKeepsThePictures() = CutEvening(episodes = 0).use { evening ->
        evening.watching()
        evening.native.end()
        evening.confirmEnd()
        evening.pass(2_610)
        evening.cut.lookBack()
        evening.excerptAnswer = { _, _ -> ApiResult.HttpError(404, "Gone") }
        evening.cut.replayMoment()
        evening.pass(10)
        assertNull(evening.cut.replay)
        assertEquals(CutStage.LookBack, evening.cut.stage)
        assertNotNull(evening.cut.problem)
        assertTrue(evening.excerpts.isEmpty())

        evening.excerptAnswer = { _, _ -> awaitCancellation() }
        evening.cut.replayMoment()
        assertNull(evening.cut.problem)
        evening.pass(12_100)
        assertNull(evening.cut.replay)
        assertNotNull(evening.cut.problem)

        // A second decoder is more than some devices have.
        evening.excerptAnswer = { route, at -> ApiResult.Success(PreparedPlayback(route, "https://example.test/again", at, 60)) }
        evening.cut.replayMoment()
        evening.pass(10)
        evening.excerpts.single().events.error(PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder stopped"))
        assertNull(evening.cut.replay)
        assertTrue(evening.excerpts.single().released)
        assertNotNull(evening.cut.problem)
        assertNotNull(evening.host.presentationVisit)
    }

    /** Its own source ends it. Neither a busy screen nor a decoder without pictures can make it longer. */
    @Test fun aReplayIsNeverLongerThanItsMoment() = CutEvening().use { evening ->
        fun again(): CutEvening.Native {
            evening.cut.replayMoment()
            evening.pass(10)
            return evening.excerpts.last()
        }
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        evening.cut.step(later = false)
        assertEquals(606_000L, again().prepared?.endPositionMs)
        evening.cut.endReplay()
        evening.cut.step(later = true)

        // Sound without a picture runs to the end by itself. That was no replay.
        val deaf = again()
        assertEquals(1_434_000L to 1_440_000L, deaf.prepared?.let { it.startPositionMs to it.endPositionMs })
        deaf.state = Player.STATE_READY
        for (at in 1_434_000L..1_439_000L step 1_000) { deaf.position = at; evening.pass(1_000) }
        assertNotNull(evening.cut.replay)
        deaf.state = Player.STATE_ENDED
        deaf.events.ended()
        assertNull(evening.cut.replay)
        assertNotNull(evening.cut.problem)
        assertTrue(deaf.released)

        // The screen was busy for a while, and finds it at its end.
        val quick = again()
        quick.show()
        evening.pass(50)
        quick.position = 1_440_000
        evening.pass(50)
        assertNull(evening.cut.replay)
        assertNull(evening.cut.problem)
    }

    @Test fun onlyARealStretchOfAFilmIsOpened() = CutEvening().use { evening ->
        val most = Long.MAX_VALUE / 1_000 - EXCERPT_MS
        for ((at, length) in listOf(-1L to 6_000L, Long.MIN_VALUE to 6_000L, 1_000L to 0L, 1_000L to -6_000L, 1_000L to Long.MIN_VALUE,
            most + 1 to 6_000L, Long.MAX_VALUE to Long.MAX_VALUE)) {
            val ends = mutableListOf<Boolean>()
            val replay = CutReplay(at, length, requireNotNull(evening.host.excerpts(evening.route())), null, ChosenTracks(null, null), 1f,
                evening.host.makeExcerptPlayer, kotlinx.coroutines.MainScope(), { 0L }) { failed -> ends += failed }
            replay.start()
            evening.pass(100)
            assertEquals("$at for $length", listOf(true), ends)
        }
        assertTrue(evening.opened.isEmpty())
        assertTrue(evening.excerpts.isEmpty())
        // And one that asks for more gets no more than it may.
        CutReplay(most, Long.MAX_VALUE, requireNotNull(evening.host.excerpts(evening.route())), null, ChosenTracks(null, null), 1f,
            evening.host.makeExcerptPlayer, kotlinx.coroutines.MainScope(), { 0L }) { }.let { replay ->
            replay.start()
            evening.pass(10)
            assertEquals(most + EXCERPT_MS, evening.excerpts.single().prepared?.endPositionMs)
            replay.close()
        }
    }

    /** A player can fail, or be over, while it is still being set up. */
    @Test fun aPlayerThatIsOverBeforeItBeganIsLetGoOfAndNotTouchedAgain() {
        val failure = PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder could not start")
        for (early in listOf<(SessionPlayer.Events) -> Unit>({ it.error(failure) }, { it.ended() }, { it.systemPaused() }))
            for (whileListening in listOf(true, false)) CutEvening().use { evening ->
                evening.watching()
                evening.carryOn()
                evening.cut.goBack()
                val native = CutEvening.Native()
                var within = false
                var released = 0
                val late = mutableListOf<String>()
                fun touched(what: String) { if (released > 0) late += what }
                evening.host.makeExcerptPlayer = {
                    object : SessionPlayer by native.session {
                        lateinit var events: SessionPlayer.Events
                        override val media3 get() = touched("player").let { native.player }
                        override val positionMs get() = touched("position").let { 0L }
                        override val renderingObserved get() = false
                        override fun listen(events: SessionPlayer.Events) {
                            touched("listen")
                            this.events = events
                            native.session.listen(events)
                            if (whileListening) early(events)
                        }
                        override fun prepare(playback: PreparedPlayback) {
                            touched("prepare")
                            within = true
                            if (!whileListening) early(events)
                            assertEquals(0, released) // Not in the middle of its own call.
                            within = false
                        }
                        override fun release() {
                            assertFalse(within)
                            released++
                        }
                    }
                }
                evening.cut.replayMoment()
                evening.pass(200)
                assertNull(evening.cut.replay)
                assertEquals(1, released)
                assertEquals(emptyList<String>(), late)
                assertEquals(CutStage.Between, evening.cut.stage)
                assertFalse(evening.native.released)
            }
    }

    @Test fun aReplayThatStopsMovingGivesThePairBack() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.native.position = 3_000
        evening.cut.goBack()
        evening.cut.replayMoment()
        evening.pass(10)
        val again = evening.excerpts.single()
        again.show()
        again.position = 1_435_000
        evening.pass(7_000)
        assertNotNull(evening.cut.replay)
        // Whoever pauses it has all the time they want.
        evening.cut.replay?.toggle()
        evening.pass(60_000)
        assertNotNull(evening.cut.replay)
        evening.cut.replay?.toggle()
        evening.pass(8_100)
        assertNull(evening.cut.replay)
        assertTrue(again.released)
        assertNotNull(evening.cut.problem)
        assertEquals(CutStage.Between, evening.cut.stage)
        assertEquals(3_000L, evening.cut.heldAtMs)

        // Now and then a frame is no replay either.
        evening.cut.replayMoment()
        evening.pass(10)
        val slow = evening.excerpts.last()
        slow.show()
        repeat(5) { slow.position += 40; evening.pass(7_000) }
        assertNull(evening.cut.replay)
        assertTrue(slow.released)
        assertFalse(evening.native.released)
    }

    @Test fun aSecondPlayerThatCannotBeginLeavesEverythingAsItIs() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        val ordinary = evening.host.makeExcerptPlayer
        var released = 0
        for (broken in listOf<() -> SessionPlayer>({ error("No room for another one") }, {
            object : SessionPlayer by CutEvening.Native().session {
                override fun prepare(playback: PreparedPlayback): Unit = error("It does not take this")
                override fun release() { released++ }
            }
        })) {
            evening.host.makeExcerptPlayer = broken
            evening.cut.replayMoment()
            evening.pass(50)
            assertNull(evening.cut.replay)
            assertNotNull(evening.cut.problem)
            assertEquals(CutStage.Between, evening.cut.stage)
            assertFalse(evening.native.released)
        }
        assertEquals(1, released)
        evening.host.makeExcerptPlayer = ordinary
        evening.cut.replayMoment()
        evening.pass(10)
        assertNotNull(evening.cut.replay)
        assertNull(evening.cut.problem)
    }

    @Test fun aReplayEndsWithItsScreenAndWithItsLogin() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        evening.cut.replayMoment()
        evening.pass(10)
        evening.excerpts.last().show()
        evening.pass(50)
        evening.host.visibilityChanged(false)
        assertNull(evening.cut.replay)
        assertTrue(evening.excerpts.last().released)
        assertEquals(CutStage.Between, evening.cut.stage)
        evening.host.visibilityChanged(true)
        evening.cut.replayMoment()
        evening.pass(10)
        evening.excerpts.last().show()
        evening.pass(50)
        evening.login = false
        evening.pass(50)
        assertNull(evening.cut.replay)
        assertTrue(evening.excerpts.last().released)
    }

    @Test fun somebodyWhoGoesOnFromAnotherDeviceEndsTheReplay() = CutEvening().use { evening ->
        evening.watching()
        evening.carryOn()
        evening.cut.goBack()
        evening.cut.replayMoment()
        evening.pass(10)
        val again = evening.excerpts.single()
        evening.host.dispatchControl(PlaybackControl.SetPlaying(true), origin = com.ferrex.android.core.playback.PlaybackInputOrigin.Receiver)
        assertEquals(CutStage.Film, evening.cut.stage)
        assertNull(evening.cut.replay)
        assertTrue(again.released)
    }

    @Test fun theOldPlayerIsGoneWhileItsPicturesStay() = CutEvening().use { evening ->
        evening.watching()
        val first = evening.native
        assertEquals(Player.STATE_READY, first.state)
        evening.carryOn()
        assertTrue(first.released)
        assertEquals(3, evening.cut.ending?.moments?.size)
        assertEquals(listOf(60_000L, 600_000L, 1_434_000L), evening.cut.ending?.moments?.map { it.atMs })
        assertEquals(listOf(6_000L, 6_000L, 6_000L), evening.cut.ending?.moments?.map { it.lengthMs })
    }
}
