@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

class PhoneRouteStateTest {
    @Test fun lateBeginAfterBackAndEqualDetailReopenCannotInstallWithoutANewPlay() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val process = CoroutineScope(SupervisorJob() + dispatcher)
        val directory = Files.createTempDirectory("phone-late-begin-")
        var preparations = 0
        val changes = MutableStateFlow(0)
        val host = PlaybackSessionHost({ error("No legacy viewing writer") }, changes, {
            object : SessionPlayer {
                override val media3: androidx.media3.common.Player? = null
                override val positionMs = 0L
                override val durationMs = 100000L
                override val playing = false
                override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { preparations++ }
                override fun listen(events: SessionPlayer.Events) {}
                override fun release() {}
            }
        })
        try {
            val issuedBinding = (rxContext() as com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary).binding
            val detail = MediaRouteArgs(BrowseMediaType.Movie, issuedBinding.mediaId.id.value, "library", BrowseSourceSurface.LibraryGrid)
            val envelope = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("https://example.test", "user", "login", "server-id"),
                detail = MediaRoutePersistence.encode(detail)))
            var legacyLaunches = 0
            val routes = PhoneRouteState({ envelope.value }, { envelope.value = it(envelope.value) }, mutableStateOf(null),
                readPlayback = { host.activeRoute },
                changePlayback = { selected ->
                    if (selected != null) { legacyLaunches++; host.launch(selected) } else host.finish()
                }, playbackAlreadyInstalled = { host.activeRoute == it && host.context != null })
            val originalCaller = routes.captureDetailCaller()
            val visit = routes.selectedDetailVisit
            routes.selectDetail(detail) // Equal selection/recomposition preserves the current visit.
            assertSame(visit, routes.selectedDetailVisit)
            val response = CompletableDeferred<OrdinaryViewingBinding>()
            var begins = 0
            val owner = OrdinaryPlaybackOwner(host, rxEndpoint(), object : OrdinaryViewingTransport {
                override val scope = rxEndpoint()
                override fun current() = true
                override suspend fun begin(body: String): OrdinaryHttpResult<OrdinaryViewingBinding> {
                    begins++
                    return OrdinaryHttpResult.Success(response.await())
                }
                override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> = error("No viewing installed")
            }, OrdinaryViewingFileStore({ directory }, Dispatchers.Unconfined), process, changes,
                { true }, { _, _ -> true }, { issued, _ -> ApiResult.Success(com.ferrex.android.core.playback.PreparedPlayback(issued.route, "https://example.test/stream", 0, 60)) },
                { 60000 }, {}, {}, { rxId(20) })
            val route = PlaybackRouteContract("file", detail.mediaId, BrowseMediaType.Movie, 0.0, false, detail.toRouteString())
            val delayed = process.async {
                val issued = (owner.begin(route) as OrdinaryStartResult.Issued).playback
                if (originalCaller()) owner.launch(issued)
                issued
            }
            runCurrent()
            assertEquals(1, begins)
            routes.selectDetail(null)
            routes.selectDetail(detail)
            assertEquals(detail, routes.selectedDetailRoute)
            assertNotSame(visit, routes.selectedDetailVisit)
            response.complete(issuedBinding)
            runCurrent()
            val issued = delayed.await()
            assertFalse(originalCaller())
            assertEquals(0, preparations)
            assertNull(host.context)
            assertNull(host.activeRoute)
            // Only a new explicit Play may consume the retained issued response, without a second Begin.
            assertTrue(routes.captureDetailCaller()())
            assertTrue(owner.launch(issued))
            runCurrent()
            val installedContext = host.context
            val installedGeneration = host.nativeGeneration
            routes.selectPlayback(issued.route)
            runCurrent()
            assertSame(installedContext, host.context)
            assertEquals(installedGeneration, host.nativeGeneration)
            assertEquals(0, legacyLaunches)
            assertEquals(1, preparations)
            assertEquals(1, begins)
        } finally {
            host.close(); process.cancel(); runCurrent(); Dispatchers.resetMain(); directory.toFile().deleteRecursively()
        }
    }

    @Test
    fun callbacksReadTheCurrentRetainedValueWhilePlaybackHasOneIndependentHolder() {
        val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
        val current = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("http://server", "user", "login", "server-id"),
            detail = MediaRoutePersistence.encode(detail)))
        val player = mutableStateOf<PlaybackRouteContract?>(PlaybackRouteContract("movie", "movie", BrowseMediaType.Movie, 42.0, false, detail.toRouteString()))
        val routes = PhoneRouteState({ current.value }, { current.value = it(current.value) }, player)
        val selected by routes::selectedDetailRoute
        val callback = { selected }
        assertEquals(detail, callback())
        routes.selectPlayback(null)
        assertNull(player.value)
        assertEquals(detail, callback())
        routes.selectDetail(null)
        assertNull(current.value.detail)
        assertNull(callback())
    }
}
