@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Timeline
import androidx.media3.exoplayer.ExoPlayer
import org.robolectric.RuntimeEnvironment
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.MediaSource.MediaPeriodId
import androidx.media3.exoplayer.upstream.DefaultAllocator
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class PlaybackBufferReadinessTest {
    private val targetBytes = 1024 * 1024
    private val allocator = DefaultAllocator(true, C.DEFAULT_BUFFER_SEGMENT_SIZE)
    private val progress = PlaybackBufferReadiness()
    private var clockMs = 0L
    private val control = PlaybackReadinessLoadControl(targetBytes, progress,
        nowMs = { clockMs }, allocator = allocator).also { it.onPrepared(PlayerId.UNSET) }

    @Test fun productionLoadControlSupportsRealPlayerConstructionAndLifecycle() {
        val player = ExoPlayer.Builder(RuntimeEnvironment.getApplication())
            .setLoadControl(PlaybackReadinessLoadControl(targetBytes, PlaybackBufferReadiness()))
            .build()
        try {
            assertEquals(0L, control.getBackBufferDurationUs(PlayerId.UNSET))
            assertFalse(control.retainBackBufferFromKeyframe(PlayerId.UNSET))
            val params = LoadControl.Parameters(PlayerId.UNSET, Timeline.EMPTY, MediaPeriodId(Any()),
                0, 0, 1f, true, false, C.TIME_UNSET)
            assertTrue(control.shouldContinueLoading(params))
            control.onStopped(PlayerId.UNSET)
            control.onReleased(PlayerId.UNSET)
        } finally {
            player.release()
        }
    }

    @Test fun tvMinimumBufferPassesMedia3AssertionsAndKeepsLoadingPastThirtySeconds() {
        val tv = PlaybackReadinessLoadControl(targetBytes, PlaybackBufferReadiness(), minBufferMs = 50_000)
            .also { it.onPrepared(PlayerId.UNSET) }
        val params = LoadControl.Parameters(PlayerId.UNSET, Timeline.EMPTY, MediaPeriodId(Any()),
            0, 40_000_000, 1f, true, false, C.TIME_UNSET)
        assertTrue(tv.shouldContinueLoading(params))
    }

    @Test fun aFilmWithEnoughInStoreLoadsHalfAsFastAgainAsItPlays() {
        fun pace(bufferUs: Long, speed: Float = 1f): Long? {
            control.shouldContinueLoading(LoadControl.Parameters(PlayerId.UNSET, Timeline.EMPTY, MediaPeriodId(Any()),
                0, bufferUs, speed, true, false, C.TIME_UNSET))
            return control.pace
        }
        val film = List(1_600) { allocator.allocate() } // 100 MB
        assertNull("After a jump it loads as fast as it can", pace(11_000_000))
        assertEquals(allocator.totalBytesAllocated * 3L / 2 / 12, pace(12_000_000))
        assertNull("At twice the speed it lasts half as long", pace(20_000_000, speed = 2f))
        film.forEach(allocator::release)
        assertEquals("A small film may as well be there soon", 8_000_000L, pace(30_000_000))
    }

    private fun record(bufferUs: Long, rebuffer: Boolean = false, speed: Float = 1f,
        liveOffsetUs: Long = C.TIME_UNSET, now: Long = 0): Boolean {
        val params = LoadControl.Parameters(PlayerId.UNSET, Timeline.EMPTY, MediaPeriodId(Any()),
            0, bufferUs, speed, true, rebuffer, liveOffsetUs)
        clockMs = now
        return control.shouldStartPlayback(params)
    }

    @Test fun actualStartRebufferSpeedAndLiveThresholdsDriveMeasuredProgress() {
        assertFalse(record(1_250_000)); assertEquals(50, progress.percent(0))
        assertFalse(record(1_250_000, rebuffer = true)); assertEquals(16, progress.percent(0))
        assertFalse(record(2_500_000, speed = 2f)); assertEquals(50, progress.percent(0))
        assertFalse(record(500_000, liveOffsetUs = 2_000_000)); assertEquals(50, progress.percent(0))
        assertTrue(record(1_000_000, liveOffsetUs = 2_000_000)); assertNull(progress.percent(0))
    }

    @Test fun aFilmThatLoadsMuchFasterThanItPlaysNeedsNoFullReserve() {
        // A jump, 200 ms until the first of it comes, and then twice as much film as time.
        assertFalse(record(0, now = 0)); assertFalse(record(200_000, now = 300))
        assertFalse(record(1_400_000, now = 900)); assertTrue(record(1_500_000, now = 950))
        // The buffer ran dry. One dip has just shown that there can be another.
        assertFalse(record(100_000, rebuffer = true, now = 10_000)); assertFalse(record(2_900_000, rebuffer = true, now = 11_400))
        assertTrue(record(3_000_000, rebuffer = true, now = 11_450))
        // It hardly keeps up.
        assertFalse(record(0, now = 20_000)); assertFalse(record(2_400_000, now = 22_000)); assertTrue(record(2_500_000, now = 22_100))
        assertFalse(record(0, rebuffer = true, now = 30_000)); assertFalse(record(7_900_000, rebuffer = true, now = 36_000))
        assertTrue(record(8_000_000, rebuffer = true, now = 36_100))
        // Twice the speed takes twice the film.
        assertFalse(record(0, speed = 2f, now = 40_000)); assertFalse(record(2_000_000, speed = 2f, now = 40_900))
    }

    @Test fun byteThresholdIsAnAlternateActualReadinessGateRatherThanFakeTimeProgress() {
        val allocations = mutableListOf<androidx.media3.exoplayer.upstream.Allocation>()
        while (allocator.totalBytesAllocated < targetBytes / 2) allocations += allocator.allocate()
        assertFalse(record(0)); assertEquals(50, progress.percent(0))
        while (allocator.totalBytesAllocated < targetBytes) allocations += allocator.allocate()
        assertTrue(record(0)); assertNull(progress.percent(0))
        allocations.forEach(allocator::release)
    }

    @Test fun endpointRoundingUnknownStagesAndOldDecisionsNeverInventVisibleProgress() {
        assertFalse(record(0)); assertNull(progress.percent(0))
        assertFalse(record(1_000)); assertNull(progress.percent(0)) // formats as 0%
        assertFalse(record(2_499_000)); assertNull(progress.percent(0)) // formats as 100%
        assertTrue(record(2_500_000)); assertNull(progress.percent(0))
        assertFalse(record(1_250_000)); assertEquals(50, progress.percent(500))
        assertNull(progress.percent(501)) // no recent native buffer-blocking decision
        progress.clear(); assertNull(progress.percent(0))
    }
}
