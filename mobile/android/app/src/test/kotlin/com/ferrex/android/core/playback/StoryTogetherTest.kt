package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

class StoryTogetherTest {
    private val boot = "10000000-0000-4000-8000-000000000001"
    private val id = "20000000-0000-4000-8000-000000000002"
    private val other = "30000000-0000-4000-8000-000000000003"
    private val reel = StoryReel(id, 600, 12_000, 1)
    private fun loaded() = StorySchedule(boot).also { schedule ->
        schedule.update(StoryShared(id, boot, "waiting"), 0)
        schedule.update(StoryShared(id, boot, "preparing"), 400)
        schedule.update(StoryShared(id, boot, "loading", reel), 800)
    }

    @Test fun neverStartsBeforeTheServerBarrierAndLimitsDriftCorrections() {
        val sync = loaded()
        assertFalse(sync.ready(paused = false, prepared = true, at = 0))
        assertFalse(sync.ready(paused = true, prepared = false, at = 0))
        assertFalse(sync.ready(paused = true, prepared = true, at = 200))
        assertTrue(sync.ready(paused = true, prepared = true, at = 0))
        assertEquals(StorySchedule.Step(), sync.advance(900, 80_000_000, false, 0))
        val schedule = StoryShared(id, boot, "playing", reel, 82_000_000)
        sync.update(schedule, 1_000)
        assertFalse(sync.ready(paused = true, prepared = true, at = 0))
        assertEquals(StorySchedule.Step(), sync.advance(2_999, 81_999_999, false, 0))
        assertEquals(StorySchedule.Step(play = true), sync.advance(3_000, 82_000_000, false, 0))
        assertEquals(StorySchedule.Step(), sync.advance(3_350, 82_350_000, true, 0))
        assertEquals(StorySchedule.Step(seek = 351), sync.advance(3_351, 82_351_000, true, 0))
        assertEquals(StorySchedule.Step(), sync.advance(3_900, 82_900_000, true, 0))
        sync.update(schedule, 4_000)
        assertEquals(StorySchedule.Step(seek = 2_351), sync.advance(5_351, 84_351_000, true, 9_000))
        assertNull(sync.advance(5_500, 94_000_000, true, 11_980))
    }

    @Test fun staleChangedAndMalformedMeetingsCannotStartOrContinue() {
        val sync = loaded()
        assertTrue(runCatching { sync.advance(901, 42_000_000, true, 0) }.isFailure)
        assertTrue(runCatching { sync.advance(5_801, 42_000_000, false, 0) }.isFailure)
        val start = 44_000_000L
        sync.update(StoryShared(id, boot, "playing", reel, start), 1_200)
        for (bad in listOf(
            StoryShared(id, other, "playing", reel, start),
            StoryShared(other, boot, "playing", reel, start),
            StoryShared(id, boot, "playing", StoryReel(id, 601, 12_000, 1), start),
            StoryShared(id, boot, "playing", StoryReel(id, 600, 12_000, 1, 1), start),
            StoryShared(id, boot, "playing", StoryReel(id, 600, 12_000, 1,
                moments = listOf(StoryMoment(12_000, 250))), start),
            StoryShared(id, boot, "playing", reel, start + 1),
            StoryShared(id, boot, "playing", reel),
            StoryShared(id, boot, "loading", reel),
            StoryShared(id, boot, "waiting"),
        )) assertTrue(runCatching { sync.update(bad, 1_600) }.isFailure)
        sync.update(StoryShared(id, boot, "ended"), 1_700)
        assertNull(sync.advance(1_705, start, false, 0))
        assertTrue(runCatching { sync.update(StoryShared(id, boot, "loading", reel), 2_000) }.isFailure)
    }

    @Test fun aDifferentBootMappingOrOccurrenceAlwaysInvalidatesTheRoom() {
        val clock = StoryClock(boot) { 12_000 }
        val room = StoryRoom(id, 3, other, boot, 10_000, setOf(id, other), clock)
        assertTrue(room.matches(other, 8_000))
        assertFalse(room.matches(other, 12_001))
        assertFalse(room.matches(id, 10_000))
        assertFalse(room.copy(members = setOf(id)).matches(other, 10_000))
        assertNotEquals(room, room.copy(occurrence = other))
        assertNotEquals(room, room.copy(clock = StoryClock(boot) { 12_000 }))
    }
}
