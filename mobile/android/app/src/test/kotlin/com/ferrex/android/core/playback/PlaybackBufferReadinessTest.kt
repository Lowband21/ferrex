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
