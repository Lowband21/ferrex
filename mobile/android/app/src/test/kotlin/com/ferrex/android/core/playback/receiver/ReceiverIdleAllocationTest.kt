@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.common.MediaItem
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class ReceiverIdleAllocationTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain() }
    private inner class Fixture {
        var players = 0; var preparations = 0; var serviceRequests = 0
        var authorized = true
        var gate: CompletableDeferred<Unit>? = null
        val changes = MutableStateFlow(0)
        val route = PlaybackRouteContract("file", rxId(10).value, BrowseMediaType.Movie, 12.0, false, "source")
        val context = ServiceIssuedPlaybackContext(rxContext(), 7)
        val host = PlaybackSessionHost({ error("No legacy issuer") }, changes, {
            players++
            object : SessionPlayer {
                override val media3 = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
                override val positionMs get() = media3.currentPosition
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) {
                    preparations++; media3.setMediaItem(MediaItem.Builder().setMediaId(route.logicalMediaId).setUri(playback.streamUrl).build())
                }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() { media3.release() }
            }
        }, requestService = { serviceRequests++; true })
        fun execution() = PlaybackExecution(context, route, BoundPlaybackSession(null, null, null, null,
            { true }, {}, {}, { _, _ -> }, preparationSource = PlaybackPreparationSource {
                gate?.await()
                ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(route, "https://example.test/unused", 12000, 60))
            }), changes)
    }
    @Test fun actualEmptyPlayerAllocationLoadsTheSameGenerationOnceAndRetryCreatesTheNextPreparation() = runTest(dispatcher) {
        val f = Fixture()
        try {
            val old = f.host.nativeGeneration
            val allocated = f.host.allocateIdleReceiverRuntime(old) { true }!!
            assertTrue(allocated > old)
            assertEquals(1, f.players)
            assertEquals(0, f.preparations)
            assertNull(f.host.context)
            val actual = f.host.player!!
            assertNull(actual.currentMediaItem)
            assertTrue(f.host.launchAllocatedExecution(f.execution(), allocated) { f.authorized }); runCurrent()
            assertSame(actual, f.host.player)
            assertEquals(allocated, f.host.nativeGeneration)
            assertEquals(1, f.preparations)
            assertEquals(1, f.players)
            assertEquals(1, f.serviceRequests)
            f.host.retry(f.host.launchId); runCurrent()
            assertTrue(f.host.nativeGeneration > allocated)
            assertEquals(2, f.preparations)
            assertEquals(1, f.players)
        } finally { f.host.close() }
    }
    @Test fun retiredAuthorizationDuringStreamPreparationCannotLoadTheReservedPlayer() = runTest(dispatcher) {
        val f = Fixture()
        try {
            val allocated = f.host.allocateIdleReceiverRuntime(f.host.nativeGeneration) { true }!!
            val gate = CompletableDeferred<Unit>(); f.gate = gate
            assertTrue(f.host.launchAllocatedExecution(f.execution(), allocated) { f.authorized }); runCurrent()
            assertEquals(0, f.preparations)
            f.authorized = false
            gate.complete(Unit); runCurrent()
            assertEquals(0, f.preparations)
            assertNull(f.host.context)
            assertTrue(f.host.nativeGeneration > allocated)
        } finally { f.host.close() }
    }
}
