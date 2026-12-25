@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.app.Application
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackGroup
import androidx.media3.common.Tracks
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLog
import org.robolectric.shadows.ShadowSystemClock

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PlaybackMediaFailuresTest {
    private fun group(mime: String, support: Int, selected: Boolean) = Tracks.Group(
        TrackGroup(Format.Builder().setSampleMimeType(mime).build()), false, intArrayOf(support), booleanArrayOf(selected))

    @Test fun unsupportedVideoCannotBeHiddenBySupportedSelectedAudio() {
        val tracks = Tracks(listOf(group("video/dolby-vision", C.FORMAT_UNSUPPORTED_SUBTYPE, false),
            group("audio/ac3", C.FORMAT_HANDLED, true)))
        val failure = requireNotNull(tracks.unplayableTrackFailure())
        assertEquals(PlaybackFailureKind.UnsupportedVideo, failure.kind)
        assertTrue(failure.message.contains("Dolby Vision"))
        assertFalse(failure.userRetryable)
        assertNull(Tracks(listOf(group("audio/ac3", C.FORMAT_HANDLED, true))).unplayableTrackFailure())
    }

    @Test fun fileInaccessibleHeaderIsNotAnExpiredSignInAndHttpPolicyFailsFast() {
        val error = HttpDataSource.InvalidResponseCodeException(403, "Forbidden", null,
            mapOf("x-media-error" to listOf("file-inaccessible")), DataSpec.Builder().setUri("https://example.test/media").build(), byteArrayOf())
        val failure = error.streamFailure()
        assertEquals(PlaybackFailureKind.InaccessibleFile, failure.kind)
        assertFalse(failure.isAuthFailure)
        assertTrue(PlaybackFailureMapper.fromHttpStatus(403).isAuthFailure)
        assertEquals(PlaybackFailureKind.MissingFile, PlaybackFailureMapper.fromHttpStatus(404).kind)
    }

    @Test fun loadPolicyStopsAuthAndMissingRequestsImmediatelyButRetriesNetworkAndServerErrors() {
        val telemetry = PlaybackStreamTelemetry { 0L }
        val policy = PlaybackLoadErrorPolicy(telemetry)
        val spec = DataSpec.Builder().setUri("https://example.test/media").build()
        fun info(error: java.io.IOException, count: Int = 1) = androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy.LoadErrorInfo(
            androidx.media3.exoplayer.source.LoadEventInfo(1, spec, 0),
            androidx.media3.exoplayer.source.MediaLoadData(C.DATA_TYPE_MEDIA), error, count)
        fun http(status: Int, mediaError: String? = null) = HttpDataSource.InvalidResponseCodeException(status, "fixture", null,
            mediaError?.let { mapOf("x-media-error" to listOf(it)) }.orEmpty(), spec, byteArrayOf())
        for (status in listOf(401, 403, 404, 410)) assertEquals(C.TIME_UNSET, policy.getRetryDelayMsFor(info(http(status))))
        assertTrue(policy.getRetryDelayMsFor(info(http(503), 2)) > 0)
        // A stream that the server gave up on. Another one is the controller's business.
        assertEquals(C.TIME_UNSET, policy.getRetryDelayMsFor(info(http(503, "conversion-failed"))))
        assertEquals("conversion-failed", telemetry.sample(0).failure?.mediaError)
        val direct = DataSpec.Builder().setUri("http://127.0.0.1:8000/__ferrex_connect/fixture/api/v1/stream/item").build()
        fun bridge(headers: Map<String, List<String>> = emptyMap()) =
            HttpDataSource.InvalidResponseCodeException(502, "unreachable", null, headers, direct, byteArrayOf())
        assertEquals(0L, policy.getRetryDelayMsFor(info(java.net.SocketException())))
        assertEquals(250L, policy.getRetryDelayMsFor(info(java.net.SocketTimeoutException(), 2)))
        assertEquals(750L, policy.getRetryDelayMsFor(info(java.io.IOException(java.io.EOFException()), 3)))
        assertEquals(250L, policy.getRetryDelayMsFor(info(bridge(), 2)))
        val ordinary = policy.getRetryDelayMsFor(info(http(502), 2))
        assertTrue(ordinary > 250L)
        assertEquals(ordinary, policy.getRetryDelayMsFor(info(bridge(mapOf("Retry-After" to listOf("2"))), 2)))
        assertTrue(policy.getRetryDelayMsFor(info(java.net.SocketException(), 4)) > 750L)
        assertEquals(C.TIME_UNSET, policy.getRetryDelayMsFor(info(java.net.SocketTimeoutException(), 7)))
        assertEquals(7, telemetry.sample(0).retryCount)
        assertEquals(PlaybackFailureKind.Timeout, telemetry.sample(0).failure?.kind)
    }

    @Test fun aFileThatCannotBeReadIsNotAServerThatIsAway() {
        val spec = DataSpec.Builder().setUri("https://example.test/media").build()
        fun failure(cause: java.io.IOException) =
            androidx.media3.common.PlaybackException("Source error", cause, androidx.media3.common.PlaybackException.ERROR_CODE_IO_UNSPECIFIED).mediaFailure()
        assertTrue(failure(HttpDataSource.HttpDataSourceException(java.net.SocketException("reset"), spec,
            androidx.media3.common.PlaybackException.ERROR_CODE_IO_UNSPECIFIED, HttpDataSource.HttpDataSourceException.TYPE_READ)).isAbsence)
        val broken = failure(java.io.EOFException())
        assertEquals(PlaybackFailureKind.Unknown, broken.kind)
        assertFalse(broken.isAbsence)
    }

    @Test fun transferSamplesMeasureRealNetworkBytesAndClearRecoveredLoadErrors() {
        var now = 0L
        var clockReads = 0
        val telemetry = PlaybackStreamTelemetry { clockReads++; now }
        val source = object : androidx.media3.datasource.DataSource {
            override fun addTransferListener(listener: androidx.media3.datasource.TransferListener) {}
            override fun open(spec: DataSpec) = 0L
            override fun read(buffer: ByteArray, offset: Int, length: Int) = -1
            override fun getUri(): android.net.Uri? = null
            override fun close() {}
        }
        val spec = DataSpec.Builder().setUri("https://example.test/media").build()
        // Matroska extraction reports a transfer per tiny read; a clock read here dominated the loader thread.
        fun transfer(isNetwork: Boolean, bytes: Int) {
            val before = clockReads
            telemetry.onBytesTransferred(source, spec, isNetwork, bytes)
            assertEquals("a transfer callback must not read the clock", before, clockReads)
        }
        transfer(false, 5000)
        assertEquals(0L, telemetry.sample(0).bytes)
        telemetry.loadFailure(java.net.SocketTimeoutException(), 2)
        now = 1000
        transfer(true, 125_000)
        val sample = telemetry.sample(now)
        assertEquals(125_000L, sample.bytes)
        assertEquals(1_000_000L, sample.rateBps)
        assertEquals(1000L, sample.lastByteAtMs)
        assertNull(sample.failure); assertEquals(0, sample.retryCount)
        now = 2000
        val idle = telemetry.sample(now)
        assertEquals(0L, idle.rateBps)
        // A sample without new bytes must not refresh the last-byte time, or stall recovery never fires.
        assertEquals(1000L, idle.lastByteAtMs)
        now = 2500
        transfer(true, 1)
        // Bytes are stamped between their arrival and the sample that first sees them.
        assertTrue(telemetry.sample(3000).lastByteAtMs!! in 2500L..3000L)
    }

    @Test fun firstFrameDeadlineRequiresReadyAndAttachedOutputEvenForPausedPrepare() {
        val waiting = VideoReadinessPolicy.reduce(VideoReadiness(), 0, true, true, true, true, false)
        assertNull(VideoReadinessPolicy.reduce(waiting.state, 7999, true, true, true, true, false).failure)
        assertEquals(PlaybackFailureKind.VideoDecoder,
            VideoReadinessPolicy.reduce(waiting.state, 8000, true, true, true, true, false).failure?.kind)
        assertNull(VideoReadinessPolicy.reduce(waiting.state, 8000, true, true, true, true, true).failure)
        assertNull(VideoReadinessPolicy.reduce(waiting.state, 8000, false, false, true, true, false).failure)
        val noSurface = VideoReadinessPolicy.reduce(VideoReadiness(), 0, true, true, true, false, false)
        assertEquals(PlaybackFailureKind.Output,
            VideoReadinessPolicy.reduce(noSurface.state, 20_000, true, true, true, false, false).failure?.kind)
    }

    @Test fun aFilmThatShouldPlayAndStandsStillHasFailed() {
        val lost = PlaybackFailureMapper.fromHttpStatus(416, mediaError = "conversion-changed")
        val still = StandstillPolicy.reduce(Standstill(), 0, true, 20_000, null).state
        assertNull(StandstillPolicy.reduce(still, 2_999, true, 20_000, lost).failure)
        assertEquals(lost, StandstillPolicy.reduce(still, 3_000, true, 20_000, lost).failure)
        assertNull("The output may only be slow", StandstillPolicy.reduce(still, 14_999, true, 20_000, null).failure)
        assertEquals(PlaybackFailureKind.Unknown, StandstillPolicy.reduce(still, 15_000, true, 20_000, null).failure?.kind)
        assertNull("Paused or loading", StandstillPolicy.reduce(still, 60_000, false, 20_000, lost).failure)
        val moved = StandstillPolicy.reduce(still, 60_000, true, 20_040, lost)
        assertNull(moved.failure)
        assertNull("Counted from the last movement", StandstillPolicy.reduce(moved.state, 62_000, true, 20_040, lost).failure)
    }

    /** A film that is not there. It says which one it was. */
    private class Missing : BaseDataSource(true) {
        override fun open(dataSpec: DataSpec): Long = throw java.io.FileNotFoundException(dataSpec.uri.host)
        override fun read(buffer: ByteArray, offset: Int, length: Int) = C.RESULT_END_OF_INPUT
        override fun getUri(): android.net.Uri? = null
        override fun close() {}
    }

    @Test fun whatEndsAFilmIsNotBlamedOnTheOneThatTakesItsPlace() {
        val player = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val failures = mutableListOf<String?>()
        player.addListener(object : Player.Listener {
            override fun onPlayerError(error: PlaybackException) { if (!player.goOnAfter(error)) failures += error.cause?.message }
        })
        val films = ProgressiveMediaSource.Factory(DataSource.Factory { Missing() })
        fun play(name: String) { player.setMediaSource(films.createMediaSource(MediaItem.fromUri("film://$name"))); player.prepare() }
        // The player works on threads of its own. The app hears of it once this one is free.
        fun until(free: Boolean, done: () -> Boolean) = assertTrue((1..2_000).any {
            ShadowSystemClock.advanceBy(Duration.ofMillis(10))
            shadowOf(player.playbackLooper).idle()
            if (free) shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(1)
            done()
        })
        try {
            play("old")
            until(free = false) { ShadowLog.getLogsForTag("ExoPlayerImplInternal").any { it.msg.startsWith("Playback error") } }
            play("new")
            until(free = true) { failures.isNotEmpty() }
            assertEquals(listOf("new"), failures)
        } finally { player.release() }
    }

    @Test fun memoryClassCapsLeaveHeapHeadroomWithoutTimeOverSizePriority() {
        val twoGb = 1_900L * 1024 * 1024
        val threeGb = 3_016_424L * 1024 // MemTotal measured on 3 GB SHIELDs (2.88 GiB)
        assertEquals(160 * 1024 * 1024, playbackBufferBytes(true, 512, twoGb))
        assertEquals(128 * 1024 * 1024, playbackBufferBytes(true, 384, twoGb))
        assertEquals(96 * 1024 * 1024, playbackBufferBytes(false, 512, threeGb))
        assertEquals(64 * 1024 * 1024, playbackBufferBytes(false, 256, twoGb))
        assertEquals(32 * 1024 * 1024, playbackBufferBytes(true, 64, twoGb))
        // 3 GB TVs get the deeper cushion, still within half the heap.
        assertEquals(256 * 1024 * 1024, playbackBufferBytes(true, 512, threeGb))
        assertEquals(192 * 1024 * 1024, playbackBufferBytes(true, 384, threeGb))
    }
}
