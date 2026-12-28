package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

class StoryIntervalsTest {
    @Test fun anExchangeKeepsTheLastThirtySecondsAcrossARealPauseAndNeverAcrossAJump() {
        val run = ExchangeRun()
        assertNull(run.start(0))
        for (i in 0L..38L) run.sample(20_000 + i * 1_000, i * 1_000, 1f)
        assertEquals(28_000L, run.start(58_000))
        run.sample(58_000, 500_000, 1f)
        assertEquals(28_000L, run.start(58_000))
        run.sample(76_000, 500_001, 1f)
        assertNull(run.start(76_000))
        run.sample(77_000, 500_501, 2f)
        assertEquals(76_000L, run.start(77_000))
        run.sample(74_000, 500_502, 2f)
        assertNull(run.start(74_000))
        run.sample(74_500, 503_500, 1f)
        assertNull(run.start(74_500))
        run.sample(74_700, 503_700, 1f)
        assertEquals(74_500L, run.start(74_700))
        run.clear()
        assertNull(run.start(74_700))
    }

    @Test fun onlyContinuousRenderedTimeCounts() {
        val log = StoryIntervals()
        // Resume in the middle. A listener interrupts on a small seek
        // that would otherwise look like ordinary clock movement.
        log.observe(41_000, 0, 1f)
        log.observe(41_500, 500, 1f)
        log.interrupt()
        log.observe(41_600, 600, 1f)
        log.observe(42_000, 1_000, 1f)
        log.observe(90_000, 1_100, 1f)
        log.observe(90_500, 1_350, 2f)
        log.observe(91_000, 1_600, 2f)
        log.observe(94_000, 4_600, 2f)
        log.observe(94_050, 4_625, 2f)
        log.observe(94_600, 4_900, Float.NaN)
        assertEquals(listOf(
            StoryInterval(41_000, 41_500), StoryInterval(41_600, 42_000), StoryInterval(90_500, 91_000),
        ), log.take())
        assertTrue(log.take().isEmpty())
    }

    @Test fun reportsAreBoundedWithoutBridgingMissedSamples() {
        val log = StoryIntervals()
        for (i in 0L..125L) log.observe(2_000 + i * 1_000, i * 1_000, 1f)
        assertEquals(listOf(StoryInterval(2_000, 122_000), StoryInterval(122_000, 127_000)), log.take())
        for (i in 0L until 35L) {
            log.interrupt()
            log.observe(i * 1_000, i * 1_000, 1f)
            log.observe(i * 1_000 + 500, i * 1_000 + 500, 1f)
        }
        val kept = log.take()
        assertEquals(32, kept.size)
        assertEquals(StoryInterval(3_000, 3_500), kept.first())
        assertEquals(StoryInterval(34_000, 34_500), kept.last())
        log.clear()
        log.observe(35_000, 35_000, 1f)
        assertTrue(log.take().isEmpty())
    }
}
