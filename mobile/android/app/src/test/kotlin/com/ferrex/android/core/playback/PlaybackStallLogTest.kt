package com.ferrex.android.core.playback

import androidx.media3.common.Player
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackStallLogTest {
    private val lines = mutableListOf<String>()
    private val log = PlaybackStallLog { lines += it }

    private fun probe(buffered: Long, ahead: Long, bytes: Long = 0) =
        PlaybackStallLog.Probe(0, buffered, ahead, 1_024, 4_096, true, bytes, 8_000)

    private fun causes() = lines.filter { it.startsWith("stall_start ") }.map { it.substringAfter("cause=").substringBefore(' ') }

    @Test fun startSeekAndUnderrunAreToldApartAndFillComparesDeliveryWithWallTime() {
        // Resume start: prepare reports BUFFERING before its seek; fill counts from the resume target.
        log.stateChanged(0, Player.STATE_BUFFERING, probe(0, 0))
        log.seek(0, 0, 60_000, 60_000)
        log.stateChanged(2_000, Player.STATE_READY, probe(62_500, 2_500, bytes = 1_000_000))
        assertEquals("stall_start cause=start positionMs=0 bufferedAheadMs=0 allocatedBytes=1024 targetBytes=4096 loading=true downloadBytesPerSecond=1000", lines[0])
        assertEquals("seek_applied targetMs=60000 deltaMs=60000", lines[1])
        assertEquals("stall_end cause=start to=READY stallMs=2000 bufferedAheadMs=2500 allocatedBytes=1024 targetBytes=4096 loading=true avgDownloadBytesPerSecond=500000 fill=1.25", lines[2])

        // Underrun: the loader filled 7.5 s of media in 10 s of wall time.
        log.stateChanged(10_000, Player.STATE_BUFFERING, probe(70_000, 300, bytes = 1_000_000))
        log.stateChanged(20_000, Player.STATE_READY, probe(77_500, 8_000, bytes = 2_000_000))
        assertTrue(lines.last().endsWith("avgDownloadBytesPerSecond=100000 fill=0.75"))

        // Media3 masks a backward seek's buffer front to its target: nothing is ahead, yet it is a seek.
        log.seek(30_000, 80_000, 40_000, 40_000)
        assertEquals("seek_applied targetMs=40000 deltaMs=-40000", lines.last())
        log.stateChanged(30_000, Player.STATE_BUFFERING, probe(40_000, 0))
        log.stateChanged(30_500, Player.STATE_READY, probe(42_000, 2_000, bytes = 2_000_000))
        assertTrue(lines.last().endsWith("fill=4.00"))

        // A forward skip inside the buffer keeps the old front, so fill shows delivery, not the skip.
        log.seek(50_000, 60_000, 70_000, 90_000)
        log.stateChanged(50_000, Player.STATE_BUFFERING, probe(90_000, 20_000))
        log.stateChanged(50_400, Player.STATE_READY, probe(90_400, 20_400, bytes = 2_000_000))
        assertTrue(lines.last().endsWith("fill=1.00"))

        // Long after the seek, buffered media but not ready is neither; IDLE re-arms start-up.
        log.stateChanged(60_000, Player.STATE_BUFFERING, probe(95_000, 3_000))
        log.stateChanged(61_000, Player.STATE_IDLE, probe(95_000, 3_000))
        assertTrue(lines.last().startsWith("stall_end cause=other to=IDLE stallMs=1000 "))
        log.stateChanged(62_000, Player.STATE_BUFFERING, probe(0, 0))
        assertEquals(listOf("start", "underrun", "seek", "seek", "other", "start"), causes())
    }

    @Test fun soundThatStartsLateOrBreaksOffIsNamedWithoutALineForEachTime() {
        log.playing(1_000, true)
        log.soundMoves(3_600)
        log.soundMoves(3_610) // Media3 says so once for each start. Another one is not a wait.
        log.playing(9_000, false)
        log.soundMoves(9_500)
        assertEquals(listOf("sound_start waitMs=2600"), lines)

        lines.clear()
        for (at in 20_000L..22_000L step 100) log.soundGap(at)
        log.soundGap(30_000, jumpMs = -250)
        assertEquals(listOf("sound_gap cause=dry count=1", "sound_gap cause=dry count=10", "sound_gap cause=dry count=10",
            "sound_gap cause=jump jumpMs=-250 count=1"), lines)
    }

    @Test fun soundThatTheOutputLosesOrTheFileLacksIsToldByTheClock() {
        var position = 0L
        fun played(ms: Long) = ms * 999_960 / 1_000_000 // No two clocks run alike.
        fun play(from: Long, to: Long, lost: Long = 0) {
            for (at in from until to step 250) log.soundClock(at, position + played(at - from), plays = true)
            position += played(to - from) - lost
        }
        log.playing(0, true)
        log.soundMoves(100)
        lines.clear()
        // Media3 closes in on the right position within a second.
        position = -80; play(0, 1_000); position = 1_000
        // Some outputs take a few milliseconds off and put them back.
        play(1_000, 60_000, lost = 11)
        play(60_000, 63_000, lost = -12)
        play(63_000, 90_000, lost = 10)
        play(90_000, 91_000, lost = -10)
        play(91_000, 180_000, lost = 40)
        assertEquals(emptyList<String>(), lines)
        play(180_000, 181_000, lost = -150)
        play(181_000, 182_000)
        assertEquals(2, lines.size)
        assertTrue(lines[0], lines[0].startsWith("sound_shift ms=-"))
        assertTrue(lines[1], lines[1].startsWith("sound_shift ms=15") || lines[1].startsWith("sound_shift ms=14"))
        // A pause, a jump and another speed move the position in ways of their own.
        lines.clear()
        log.playing(182_000, false)
        log.soundClock(182_000, position, plays = false)
        log.playing(200_000, true)
        log.soundMoves(200_500)
        play(200_500, 210_000)
        assertEquals(listOf("sound_start waitMs=500"), lines)
    }

    @Test fun reconnectWhileBufferingClosesTheStallAndReleaseClosesAnOpenOne() {
        log.stateChanged(0, Player.STATE_BUFFERING, probe(0, 0))
        log.stateChanged(1_000, Player.STATE_READY, probe(5_000, 5_000, bytes = 500_000))

        // Delivery stops and the player underruns; 30 s later the host re-prepares the same player.
        log.stateChanged(10_000, Player.STATE_BUFFERING, probe(14_000, 200, bytes = 3_000_000))
        log.prepared(40_000, probe(14_000, 200, bytes = 3_000_000))
        assertTrue(lines.last().startsWith("stall_end cause=underrun to=RESTART stallMs=30000 "))
        assertTrue(lines.last().endsWith("avgDownloadBytesPerSecond=0 fill=0.00"))

        // Still BUFFERING, so no state event follows: the byte counter restarts at 0, the retry seeks
        // back, and prepare reports the state itself (a state event may report it too).
        log.seek(40_000, 0, 13_800, 13_800)
        log.stateChanged(40_000, Player.STATE_BUFFERING, probe(13_800, 0))
        log.stateChanged(40_000, Player.STATE_BUFFERING, probe(13_800, 0))
        log.stateChanged(42_000, Player.STATE_READY, probe(16_800, 3_000, bytes = 2_000_000))
        assertEquals("stall_end cause=start to=READY stallMs=2000 bufferedAheadMs=3000 allocatedBytes=1024 targetBytes=4096 loading=true avgDownloadBytesPerSecond=1000000 fill=1.50", lines.last())

        // Media3 sends no state once released, so an open stall ends there.
        log.stateChanged(50_000, Player.STATE_BUFFERING, probe(20_000, 100, bytes = 2_000_000))
        log.released(55_000, probe(20_000, 100, bytes = 2_000_000))
        assertTrue(lines.last().startsWith("stall_end cause=underrun to=RELEASED stallMs=5000 "))

        // With nothing open, prepare and release write nothing.
        val written = lines.size
        log.prepared(56_000, probe(0, 0))
        log.released(57_000, probe(0, 0))
        assertEquals(written, lines.size)
        assertEquals(listOf("start", "underrun", "start", "underrun"), causes())
    }
}
