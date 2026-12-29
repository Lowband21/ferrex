package com.ferrex.android.ui.home

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Color
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.home.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.RenderedScreen.Companion.label
import com.ferrex.android.ui.components.LocalImageDelivery
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicInteger
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w411dp-h915dp-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneHomeArtworkRecoveryTest {
    @get:Rule val temp = TemporaryFolder()

    @Test fun sameUserUnderANewEpochCannotReuseTheOldBoundLoader() {
        val website = "https://art.test"
        val scope = verifiedTestScope(website, "viewer")
        val pipeline = FerrexImagePipeline(RuntimeEnvironment.getApplication(), OkHttpClient(), ImageDiskCache(temp.newFolder()))
        try {
            val first = pipeline.imageLoader(scope)
            val next = verifiedTestScope(website, "viewer")
            assertEquals(scope.directoryName, next.directoryName)
            org.junit.Assert.assertNotEquals(scope.authorizationEpoch, next.authorizationEpoch)
            org.junit.Assert.assertNotSame(first, pipeline.imageLoader(next))
        } finally {
            pipeline.clear(scope)
            ContentAccessAuthority.publish(null, null, null, 0)
        }
    }

    @Test fun oneFailedDownloadRecoversInPlaceWithoutReloadingTheOtherPosterOrManifest() =
        recoverShelf { MockResponse().setResponseCode(502) }

    @Test fun aSuccessfulStatusWithAnInterruptedBodyAlsoRecoversInPlace() =
        recoverShelf { it.setSocketPolicy(SocketPolicy.DISCONNECT_DURING_RESPONSE_BODY) }

    @Test fun cachedShelfPaintsBothPostersWithoutNetworkBadgesDuringAManifestOutage() =
        recoverShelf(manifestUnavailable = true)

    private fun recoverShelf(
        manifestUnavailable: Boolean = false,
        interrupt: (MockResponse) -> MockResponse = { it },
    ) {
        val first = AtomicInteger()
        val second = AtomicInteger()
        val manifests = AtomicInteger()
        fun poster(color: Int): ByteArray {
            val bytes = ByteArrayOutputStream()
            Bitmap.createBitmap(40, 60, Bitmap.Config.ARGB_8888).apply {
                eraseColor(color)
                compress(Bitmap.CompressFormat.PNG, 100, bytes)
                recycle()
            }
            return bytes.toByteArray()
        }
        val blue = poster(Color.BLUE)
        val green = poster(Color.GREEN)
        val server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                fun response(bytes: ByteArray) = MockResponse()
                    .setHeader("Content-Type", "image/png").setBody(Buffer().write(bytes))
                return when (request.path) {
                    "/api/v1/images/manifest" -> {
                        manifests.incrementAndGet()
                        MockResponse().setStatus("HTTP/1.1 502 Bad Gateway").setHeader("Retry-After", "60")
                    }
                    "/api/v1/images/blob/first" -> if (first.incrementAndGet() == 1) interrupt(response(blue)) else response(blue)
                    "/api/v1/images/blob/second" -> { second.incrementAndGet(); response(green) }
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        server.start()
        val scope = verifiedTestScope(server.url("/").toString(), "viewer")
        val cache = ImageDiskCache(temp.newFolder())
        fun record(key: ImageRequestKey): ImageManifestRecord {
            val token = if (key.iid.endsWith("1")) "first" else "second"
            return ImageManifestRecord(key, ManifestImageStatus.Ready(token))
        }
        val transport = if (manifestUnavailable) {
            OkHttpImageManifestTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
        } else object : ImageManifestTransport {
            override suspend fun fetchManifest(keys: Collection<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>> {
                manifests.incrementAndGet()
                return LibrarySyncResult.Success(keys.map(::record))
            }
        }
        val repo = ImageRepository(transport, cache)
        val pipeline = FerrexImagePipeline(RuntimeEnvironment.getApplication(), OkHttpClient(), cache)
        val loader = pipeline.imageLoader(scope)
        val items = (1..2).map { id ->
            val iid = "10000000-0000-4000-8000-00000000000$id"
            val key = ImageRequestKey(iid, BrowseImageCategory.Poster)
            val route = MediaRouteArgs(BrowseMediaType.Movie, iid, null, BrowseSourceSurface.HomeShelf)
            val media = LibraryMediaCard(iid, "Film $id", "", "", route, key, null, null)
            HomeFeatureCard(media, route, ContinueWatchingCard(iid, media.title, "", "", null,
                ContinueWatchingProgressState.Pending, key, route))
        }
        val row = HomeFeatureRow("shelf", "Shelf", "", HomeRowKind.Collection, HomeRowState.Ready, items)
        val keys = HomeImageDemand.keys(HomeFeatureState(HomeStatus.Ready, "Home", "", listOf(row)), true)
        try {
            if (manifestUnavailable) keys.forEach { cache.writeManifestEntry(scope, record(it)) }
            // Drive the frame clock explicitly. Robolectric resets its window
            // choreographer between cases, including after a successful decode.
            RenderedScreen(1080, 2400, television = false) {
                FerrexTheme {
                    val images = rememberVisibleImageResolutionState(scope, repo, keys)
                    CompositionLocalProvider(LocalImageDelivery provides images.delivery) {
                        HomeShelfSection(row, images.resolutions, true, loader, scope,
                            FerrexStageDensityFamily.Standard, 850.dp, {}, onConnections = {})
                    }
                }
            }.use { screen ->
                val timeout = System.nanoTime() + 12_000_000_000L
                while (loader.posterSeedDiagnostics()!!.loadSuccesses < 2L) {
                    screen.advanceFrames(4)
                    check(System.nanoTime() < timeout) {
                        "Shelf timed out after ${manifests.get()} manifest requests " + loader.posterSeedDiagnostics()
                    }
                    Thread.sleep(5)
                }
                // Let the real Coil crossfade finish. Both cards must actually
                // paint their own image, even when one responded much later.
                screen.settle()
                val nodes = screen.nodes()
                val labels = nodes.map { it.label() }
                assertTrue(labels.none { "Stale/offline" in it || "Bad Gateway" in it })
                val posters = nodes.filter {
                    it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("media-art.") == true
                }.sortedBy { it.boundsInRoot.left }
                assertEquals(2, posters.size)
                val colors = posters.map { node ->
                    val center = node.boundsInRoot.center
                    screen.pixel(center.x.toInt(), center.y.toInt())
                }
                assertTrue("recovered poster ${colors[0].toUInt().toString(16)}", Color.blue(colors[0]) > 200 && Color.green(colors[0]) < 50)
                assertTrue("sibling poster ${colors[1].toUInt().toString(16)}", Color.green(colors[1]) > 200 && Color.blue(colors[1]) < 50)
            }
            assertEquals(1, manifests.get())
            assertEquals(manifestUnavailable, cache.diagnosticSnapshot(scope).staleOfflineMarkerPresent)
            assertEquals(if (manifestUnavailable) 0L else 1L, loader.posterSeedDiagnostics()!!.loadErrors)
            assertEquals(if (manifestUnavailable) 1 else 2, first.get())
            assertEquals(1, second.get())
        } finally {
            pipeline.clear(scope)
            ContentAccessAuthority.publish(null, null, null, 0)
            server.shutdown()
        }
    }
}
