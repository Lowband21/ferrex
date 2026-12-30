package com.ferrex.android.core.playback.cut

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WatchedMomentsTest {
    private fun WatchedRuns.play(from: Long, to: Long, wall: Long, speed: Float = 1f): Long {
        var at = from
        var now = wall
        while (at <= to) {
            observe(at, now, speed)
            at += (500 * speed).toLong()
            now += 500
        }
        return now
    }

    @Test fun onlyWhatRanWithoutABreakCounts() {
        val runs = WatchedRuns()
        var now = runs.play(10_000, 20_000, 0)
        assertTrue(runs.covers(10_000, 20_000))
        assertFalse(runs.covers(9_000, 12_000))
        // Ahead by a minute, and nothing of that minute was seen.
        now = runs.play(80_000, 90_000, now)
        assertEquals(listOf(WatchedRun(10_000, 20_000), WatchedRun(80_000, 90_000)), runs.all())
        assertFalse(runs.covers(19_000, 81_000))
        // Back over the edge of it: one stretch in the end.
        now = runs.play(18_000, 82_000, now)
        assertEquals(listOf(WatchedRun(10_000, 90_000)), runs.all())
        assertEquals(10_000L, runs.joinedAt)
        // Nothing ran while the app was away, whatever the clock of the player says.
        runs.observe(100_000, now, 1f)
        runs.observe(160_000, now + 60_000, 1f)
        assertFalse(runs.covers(100_000, 160_000))
    }

    @Test fun aStallBreaksNothingAndAnotherSpeedIsStillWatching() {
        val runs = WatchedRuns()
        runs.observe(1_000, 0, 1f)
        runs.observe(1_500, 500, 1f)
        runs.observe(1_500, 1_000, 1f)
        runs.observe(2_000, 1_500, 1f)
        assertTrue(runs.covers(1_000, 2_000))
        // A pause of a minute, seen all along.
        for (second in 1..60) runs.observe(2_000, 1_500 + second * 1_000L, 1f)
        runs.observe(2_500, 62_000, 1f)
        assertTrue(runs.covers(1_000, 2_500))
        val fast = WatchedRuns()
        fast.play(0, 30_000, 0, speed = 2f)
        assertTrue(fast.covers(0, 30_000))
        // Twice as fast as it was said to run is a jump.
        val jumps = WatchedRuns()
        jumps.observe(0, 0, 1f)
        jumps.observe(1_000, 500, 1f)
        assertFalse(jumps.covers(0, 1_000))
    }

    @Test fun thousandsOfJumpsStayAFewStretches() {
        val runs = WatchedRuns()
        var now = 0L
        for (n in 0 until 1_000) now = runs.play(n * 10_000L, n * 10_000L + if (n == 500) 6_000 else 1_000, now + 5_000)
        runs.interrupt()
        assertEquals(128, runs.all().size)
        assertTrue(runs.covers(5_000_000, 5_006_000))
        assertEquals(runs.all().sortedBy { it.start }, runs.all())
    }

    private fun flat(value: Int, center: Int = value) = FrameLook.of(IntArray(96 * 54) { at ->
        val inside = at % 96 in 30..66 && at / 96 in 18..36
        val it = if (inside) center else value
        0xff shl 24 or (it shl 16) or (it shl 8) or it
    }, 96, 54)

    @Test fun aCardOnBlackIsNoPictureAndBlackIsDark() {
        assertTrue(CutEvening.look(3).clear)
        assertFalse(flat(0).clear)
        assertTrue(flat(0).dark)
        // White letters in the middle of a black screen can be read, but nobody wants to come back to them.
        val letters = flat(0, center = 240)
        assertFalse(letters.clear)
        assertFalse(letters.dark)
        // Nothing in it.
        assertFalse(flat(160).clear)
        // A room at night is still a room, and a grain of light in the dark is not.
        assertFalse(flat(48).dark)
        assertTrue(flat(30).dark)
        fun drawn(value: (x: Int, y: Int) -> Int) = FrameLook.of(IntArray(96 * 54) { at ->
            value(at % 96, at / 96).let { 0xff shl 24 or (it shl 16) or (it shl 8) or it }
        }, 96, 54)
        // A face in the dark, far from every edge.
        assertTrue(drawn { x, y ->
            val inside = (x - 48) * (x - 48) / 289f + (y - 27) * (y - 27) / 400f < 1
            if (inside) 70 + (x * 13 + y * 29) % 90 else 4
        }.clear)
        // A title between two columns, as old films have it. All of that is thin.
        assertFalse(drawn { x, y ->
            val frame = x in listOf(2, 5, 90, 93) || y in listOf(2, 5, 48, 51)
            val columns = y in 8..46 && (x in 8..20 || x in 76..88) && x % 2 == 0
            val title = y in listOf(20, 24, 28) && x in 34..62 && x % 3 != 0
            if (frame || columns || title) 200 else 6
        }.clear)
        assertEquals(0f, CutEvening.look(3).difference(CutEvening.look(3)), 0f)
        assertTrue(CutEvening.look(3).difference(CutEvening.look(4)) > 8f)
    }

    private fun reel(vararg shots: Pair<Long, Int>, credits: Long? = null, room: Int = 12) = ShotReel<Int>(room).apply {
        creditsAtMs = credits
        shots.forEach { (at, look) -> add(Shot(at, CutEvening.look(look), look)) }
    }
    private fun seen(vararg runs: LongRange) = WatchedRuns().apply {
        var now = 0L
        for (run in runs) now = play(run.first, run.last, now + 10_000)
    }

    @Test fun theFirstAndTheLastShotFrameTheOnesThatDiffer() {
        val whole = seen(0L..600_000L)
        // Six at most, each from another part of it, and never two that look the same.
        val shots = (0..11).map { it * 50_000L + 1_000 to it }.toTypedArray()
        val moments = reel(*shots).moments(whole, 600_000)
        assertEquals(6, moments.size)
        assertEquals(1_000L, moments.first().atMs)
        assertEquals(551_000L, moments.last().atMs)
        assertEquals(moments.sortedBy { it.atMs }, moments)
        val same = reel(1_000L to 1, 100_000L to 1, 200_000L to 1, 400_000L to 2, 590_000L to 1).moments(whole, 600_000)
        assertEquals(listOf(1_000L, 400_000L, 590_000L), same.map { it.atMs })
    }

    @Test fun everyMomentCanBeSeenAgainInFull() {
        val gaps = seen(112_000L..171_000L, 282_000L..375_000L, 754_000L..788_000L)
        val shots = reel(114_000L to 1, 167_000L to 2, 200_000L to 3, 290_000L to 4, 372_000L to 5, 760_000L to 6, 783_000L to 7)
        val moments = shots.moments(gaps, 788_000)
        // 167 and 372 were cut short, and 200 was never here. 760 is too close to the last one, which runs to the end.
        assertEquals(listOf(114_000L, 290_000L, 783_000L), moments.map { it.atMs })
        assertEquals(5_000L, excerptMs(783_000, 788_000))
        // The last second of a film is no replay.
        assertTrue(reel(787_000L to 1).moments(gaps, 788_000).isEmpty())
        assertTrue(reel().moments(gaps, 788_000).isEmpty())
        assertEquals(1, reel(783_000L to 1).moments(gaps, 788_000).size)
    }

    @Test fun theLastShotComesBeforeTheCreditsWhereTheyAreKnown() {
        val whole = seen(0L..1_440_000L)
        val shots = arrayOf(5_000L to 1, 700_000L to 2, 1_290_000L to 3, 1_350_000L to 4, 1_432_000L to 5)
        assertEquals(1_432_000L, reel(*shots).moments(whole, 1_440_000).last().atMs)
        // What comes after them can already be the next episode.
        val known = reel(*shots, credits = 1_300_000).moments(whole, 1_440_000)
        assertEquals(listOf(5_000L, 700_000L, 1_290_000L), known.map { it.atMs })
        // Whoever joined during the credits has nothing else.
        assertEquals(listOf(1_350_000L, 1_432_000L), reel(1_350_000L to 4, 1_432_000L to 5, credits = 1_300_000).moments(whole, 1_440_000).map { it.atMs })
    }

    @Test fun aLongFilmKeepsAFewPicturesAndTheRightOnes() {
        val reel = ShotReel<Int>(room = 6)
        reel.creditsAtMs = 7_000_000
        val gone = mutableListOf<Int>()
        for (n in 0..200) reel.add(Shot(n * 36_000L, CutEvening.look(n), n))?.let(gone::add)
        assertEquals(6, reel.size)
        assertEquals(195, gone.toSet().size)
        val whole = seen(0L..7_200_000L)
        val moments = reel.moments(whole, 7_210_000)
        assertEquals(0L, moments.first().atMs)
        assertEquals(194 * 36_000L, moments.last().atMs) // The last one before the credits was never pushed out.
        // A second look at the same moment does not take another place.
        assertEquals(-1, reel.add(Shot(200, CutEvening.look(0), -1)))
        assertEquals(6, reel.size)
        assertNull(ShotReel<Int>().add(Shot(0, CutEvening.look(0), 0)))
    }
}
