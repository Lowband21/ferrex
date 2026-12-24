package com.ferrex.android.core.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** When a decoder counts as too slow for a film, from the pictures that reach the screen and those that do not. */
class PicturePacePolicyTest {
    private var state = PicturePace()
    private var nowMs = 5_000L
    private var shown = 0
    private var missed = 0

    /** Plays for [seconds], each with so many pictures. What the last of them says. */
    private fun play(seconds: Int, shown: Int, missed: Int, playing: Boolean = true): Double? {
        var tooFast: Double? = null
        repeat(seconds) {
            nowMs += 1_000
            this.shown += shown
            this.missed += missed
            val step = PicturePacePolicy.reduce(state, nowMs, playing, this.shown, this.missed)
            state = step.state
            tooFast = step.tooFast
        }
        return tooFast
    }

    @Test fun mostPicturesMissingForTenSecondsAreTooMany() {
        assertNull(play(1, 0, 0))
        assertNull(play(30, shown = 24, missed = 0))
        assertNull(play(7, shown = 8, missed = 16))
        assertEquals("As fast as the film is", 24.0, play(1, shown = 8, missed = 16)!!, 0.1)
    }

    @Test fun aFilmThatOnlyStuttersNowAndThenIsLeftAlone() {
        play(1, 0, 0)
        repeat(20) {
            assertNull(play(3, shown = 4, missed = 20))
            assertNull(play(2, shown = 24, missed = 0))
        }
        assertNull("Half of them is still a film", play(30, shown = 12, missed = 12))
    }

    @Test fun aPauseAndAnotherDecoderBeginAnew() {
        play(1, 0, 0)
        assertNull(play(7, shown = 0, missed = 24))
        assertNull(play(1, shown = 0, missed = 0, playing = false))
        assertNull(play(7, shown = 0, missed = 24))
        shown = 0
        missed = 0
        assertNull("Counted from zero", play(8, shown = 0, missed = 24))
    }
}
