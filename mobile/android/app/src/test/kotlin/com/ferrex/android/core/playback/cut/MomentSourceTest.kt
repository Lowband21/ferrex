@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.cut

import android.app.Application
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Timeline
import androidx.media3.decoder.DecoderInputBuffer
import androidx.media3.exoplayer.FormatHolder
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.MediaPeriod
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.SampleStream
import androidx.media3.exoplayer.source.SilenceMediaSource
import androidx.media3.exoplayer.trackselection.ExoTrackSelection
import androidx.media3.exoplayer.trackselection.FixedTrackSelection
import androidx.media3.exoplayer.upstream.DefaultAllocator
import com.ferrex.android.core.playback.until
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config

/** The end of a replay lies in what the player reads, and not in the hands of a screen that may be late. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class MomentSourceTest {
    private fun idle() = Shadows.shadowOf(Looper.getMainLooper()).idle()

    @Test fun noDecoderGetsAnythingAfterTheMoment() {
        val film = SilenceMediaSource.Factory().setDurationUs(3_600_000_000).createMediaSource()
        assertSame(film, film.until(null))
        for (wrong in listOf(0L, -1L, Long.MIN_VALUE, Long.MAX_VALUE, Long.MAX_VALUE / 1_000 + 1)) assertThrows(RuntimeException::class.java) { film.until(wrong) }
        val moment = film.until(606_000)
        var timeline: Timeline? = null
        moment.prepareSource({ _, seen -> timeline = seen }, null, PlayerId.UNSET)
        idle()
        val seen = requireNotNull(timeline)
        val window = seen.getWindow(0, Timeline.Window())
        // It has the times of the film, so the same place is still the same place.
        assertEquals(0L, window.positionInFirstPeriodMs)
        assertEquals(606_000L, window.durationMs)

        val start = 600_000_000L
        val period = moment.createPeriod(MediaSource.MediaPeriodId(seen.getUidOfPeriod(0)), DefaultAllocator(true, C.DEFAULT_BUFFER_SEGMENT_SIZE), start)
        var ready = false
        period.prepare(object : MediaPeriod.Callback {
            override fun onPrepared(mediaPeriod: MediaPeriod) { ready = true }
            override fun onContinueLoadingRequested(source: MediaPeriod) = Unit
        }, start)
        idle()
        assertTrue(ready)
        val streams = arrayOfNulls<SampleStream>(1)
        period.selectTracks(arrayOf<ExoTrackSelection?>(FixedTrackSelection(period.trackGroups[0], 0)), BooleanArray(1), streams, BooleanArray(1), start)
        period.readDiscontinuity()
        val stream = requireNotNull(streams[0])
        val buffer = DecoderInputBuffer(DecoderInputBuffer.BUFFER_REPLACEMENT_MODE_NORMAL)
        val format = FormatHolder()
        var first = Long.MAX_VALUE
        var last = 0L
        var over = false
        for (read in 0 until 5_000) {
            buffer.clear()
            if (stream.readData(format, buffer, 0) != C.RESULT_BUFFER_READ) continue
            if (buffer.isEndOfStream) { over = true; break }
            first = minOf(first, buffer.timeUs)
            last = maxOf(last, buffer.timeUs)
        }
        assertTrue("from $first to $last", over && first >= start - 100_000 && last in 605_000_000L until 606_000_000L)
    }
}
