@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.TrackGroup
import androidx.media3.datasource.DataSpec
import androidx.media3.exoplayer.trackselection.AdaptiveTrackSelection
import com.google.common.collect.ImmutableList
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetworkCapabilities
import java.util.concurrent.TimeUnit

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class FilmBandwidthTest {
    private var nowMs = 0L
    private val bandwidth = FilmBandwidth { nowMs }
    private val spec = DataSpec(Uri.EMPTY)
    private val source = PlaybackStreamDataSource.Factory(OkHttpClient()).createDataSource()

    private fun start() = bandwidth.onTransferStart(source, spec, true)
    private fun bytes(count: Int) = bandwidth.onBytesTransferred(source, spec, true, count)
    private fun end() = bandwidth.onTransferEnd(source, spec, true)
    private fun piece(count: Int, ms: Long) { start(); bytes(count); nowMs += ms; end() }

    @Test fun aStreamBeginsWithTheSpeedThatLedToIt() {
        bandwidth.begin(3_000_000)
        assertEquals(3_000_000L, bandwidth.bitrateEstimate)
        piece(20_000, 10)
        assertEquals("Too little to judge by", 3_000_000L, bandwidth.bitrateEstimate)
        piece(1_250_000, 2_000)
        assertEquals(5_000_000.0, bandwidth.bitrateEstimate.toDouble(), 100_000.0)
        // Ten seconds of loading later nothing is left of that.
        repeat(8) { piece(250_000, 2_000) }
        assertEquals(1_000_000L, bandwidth.bitrateEstimate)
        bandwidth.begin(3_000_000)
        assertEquals(3_000_000L, bandwidth.bitrateEstimate)
    }

    @Test fun aTransferThatBelongsToAnotherStreamChangesNothing() {
        start(); bytes(50_000_000); nowMs += 1_000
        bandwidth.begin(3_000_000)
        end()
        assertEquals(3_000_000L, bandwidth.bitrateEstimate)
        // Picture and sound load at the same time.
        start(); start(); bytes(500_000); nowMs += 1_000; bytes(500_000); end(); nowMs += 1_000; end()
        assertEquals(4_000_000L, bandwidth.bitrateEstimate)
    }

    @Test fun aQualityHasToFitOnAverage() {
        fun quality(lines: Int, average: Int) = Format.Builder().setHeight(lines).setAverageBitrate(average).setPeakBitrate(average / 2 * 3).build()
        val group = TrackGroup(quality(1080, 6_000_000), quality(720, 2_500_000), quality(480, 1_500_000))
        fun chosen(bitsPerSecond: Long): Int {
            bandwidth.begin(bitsPerSecond)
            val selection = object : AdaptiveTrackSelection.Factory() {
                fun selection() = FilmQualities.createTrackSelections(arrayOf(
                    androidx.media3.exoplayer.trackselection.ExoTrackSelection.Definition(group, 0, 1, 2)), bandwidth,
                    androidx.media3.exoplayer.source.MediaSource.MediaPeriodId(Any()), androidx.media3.common.Timeline.EMPTY)[0]!!
            }.selection()
            selection.updateSelectedTrack(0, 0, C.TIME_UNSET, ImmutableList.of(), arrayOf())
            return selection.selectedFormat.height
        }
        assertEquals(720, chosen(3_000_000))
        assertEquals(480, chosen(2_800_000))
        assertEquals("The least there is", 480, chosen(100_000))
        assertEquals(1080, chosen(8_000_000))
    }

    @Test fun aLittleOfTheOriginalTellsWhatTheConnectionCarries() {
        MockWebServer().use { server ->
            fun measure(reply: MockResponse, withinMs: Long): Pair<Long, Long> {
                server.enqueue(reply)
                return OkHttpClient().newCall(Request.Builder().url(server.url("/film")).build()).measure(withinMs) { System.nanoTime() / 1_000_000 }
            }
            fun film(bytes: Int) = MockResponse().setResponseCode(206).setBody(Buffer().write(ByteArray(bytes)))
            val (bytes, ms) = measure(film(3 shl 20), 5_000)
            assertTrue("$bytes bytes", bytes in (2L shl 20) - (1 shl 16)..(2L shl 20))
            assertTrue("$ms ms", ms < 5_000)
            // Four megabytes a second for half a second, the first one aside.
            val (some, half) = measure(film(8 shl 20).throttleBody(1 shl 18, 62, TimeUnit.MILLISECONDS), 500)
            assertTrue("$some bytes in $half ms", some * 8_000 / half.coerceAtLeast(1) in 20_000_000L..60_000_000L)
            // Half a megabyte a second, of which the first one never comes.
            val (few, second) = measure(film(1 shl 20).throttleBody(1 shl 15, 62, TimeUnit.MILLISECONDS), 1_000)
            assertTrue("$few bytes in $second ms", few * 8_000 / second.coerceAtLeast(1) in 2_000_000L..6_000_000L)
            assertEquals("Neither does a refusal", 0L to 0L, measure(MockResponse().setResponseCode(410).setBody("ended"), 300))
            // A disk that has to start says nothing about the connection.
            val late = film(3 shl 20).setBodyDelay(600, TimeUnit.MILLISECONDS)
            val (_, taken) = measure(late, 5_000)
            assertTrue("$taken ms", taken < 600)
            assertEquals("Nor does it for ever", 0L to 0L, measure(late, 400))
        }
    }

    @Test fun aLimitCountsOnMobileDataOnly() = runTest {
        val context = RuntimeEnvironment.getApplication()
        val limit = MobileDataLimit(context)
        val seen = mutableListOf<Long?>()
        backgroundScope.launch { limit.allowed.collect(seen::add) }
        runCurrent()
        val callback = shadowOf(context.getSystemService(ConnectivityManager::class.java)).networkCallbacks.single()
        fun connected(transport: Int, metered: Boolean) {
            val capabilities = ShadowNetworkCapabilities.newInstance()
            shadowOf(capabilities).addTransportType(transport)
            if (metered) shadowOf(capabilities).removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            else shadowOf(capabilities).addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
            callback.onCapabilitiesChanged(network, capabilities)
            runCurrent()
        }
        connected(NetworkCapabilities.TRANSPORT_CELLULAR, true)
        assertEquals("Off until the viewer sets it", listOf(null), seen)
        limit.write(4_000_000); runCurrent()
        connected(NetworkCapabilities.TRANSPORT_WIFI, false)
        connected(NetworkCapabilities.TRANSPORT_WIFI, true)
        limit.write(null); runCurrent()
        assertEquals(listOf(null, 4_000_000L, null, 4_000_000L, null), seen)
    }

    private val network: Network get() = org.robolectric.shadows.ShadowNetwork.newInstance(1)
}
