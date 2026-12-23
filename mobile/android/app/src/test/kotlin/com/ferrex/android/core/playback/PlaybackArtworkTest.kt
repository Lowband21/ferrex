@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Color
import android.media.MediaMetadata as PlatformMetadata
import android.media.session.PlaybackState as PlatformState
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import coil.ImageLoader
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.ImageResolver
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.service.ArtworkSessionPlayer
import com.ferrex.android.core.playback.service.ArtworkSessionBitmapLoader
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowLooper
import org.robolectric.shadows.ShadowMediaSession
import kotlin.coroutines.Continuation
import kotlin.coroutines.resume
import kotlin.coroutines.suspendCoroutine

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 35], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PlaybackArtworkTest {
    private fun art(color: Int): PlaybackArtwork {
        val source = Bitmap.createBitmap(64, 36, Bitmap.Config.ARGB_8888).apply { eraseColor(color) }
        return requireNotNull(blurredPlaybackArtwork(source)).also { source.recycle() }
    }

    @Test fun lateArtworkCannotReplaceTheNewTitleAndMissingArtworkClearsImmediately() = runTest {
        lateinit var late: Continuation<PlaybackArtwork?>
        var publications = 0
        val controller = PlaybackArtworkController(backgroundScope) { publications++ }
        val old = art(Color.RED)
        val current = art(Color.BLUE)
        controller.select(PlaybackArtworkSource("old", { true }) { suspendCoroutine { late = it } })
        runCurrent()
        controller.select(PlaybackArtworkSource("current", { true }) { current })
        runCurrent()
        assertSame(current, controller.value)
        late.resume(old) // Model an image decoder that finishes despite cancellation.
        runCurrent()
        assertSame(current, controller.value)
        assertEquals(1, publications)
        controller.select(null)
        assertNull(controller.value)
        controller.close()
    }

    @Test fun revokedArtworkDisappearsBeforeTheNextCallbackAndCannotPublishLate() = runTest {
        var authorized = true
        val pending = CompletableDeferred<PlaybackArtwork?>()
        val controller = PlaybackArtworkController(backgroundScope) {}
        controller.select(PlaybackArtworkSource("account", { authorized }) { pending.await() })
        runCurrent()
        authorized = false
        pending.complete(art(Color.GREEN))
        runCurrent()
        assertNull(controller.value)
        authorized = true
        controller.select(null)
        controller.select(PlaybackArtworkSource("new-account", { authorized }) { art(Color.BLUE) })
        runCurrent()
        assertNotNull(controller.value)
        authorized = false
        assertNull(controller.value)
        controller.close()
    }

    @Test fun pendingImagesRespectTheServersRetryDelay() = runTest {
        val app = RuntimeEnvironment.getApplication()
        val loader = ImageLoader.Builder(app).build()
        val cache = ServerCacheScope.from("https://example.test", "account")
        val key = ImageRequestKey("9c4b12a9-0e62-42de-9437-496e5c971721", BrowseImageCategory.Poster)
        val retries = mutableListOf<Long>()
        val images = object : ImageResolver {
            override suspend fun resolveImages(scope: ServerCacheScope, requestedKeys: Collection<ImageRequestKey>) =
                mapOf(key to ImageResolution.Pending(key, 5_000, 5_000))
            override suspend fun retryPendingOrFailed(scope: ServerCacheScope, visibleKeys: Collection<ImageRequestKey>): Map<ImageRequestKey, ImageResolution> {
                retries += testScheduler.currentTime
                return mapOf(key to ImageResolution.Placeholder(key, "No artwork"))
            }
        }
        try {
            val result = async { loadPlaybackArtwork(app, cache, PlaybackArtworkMedia("movie", listOf(key)), images, loader) { true } }
            runCurrent()
            advanceTimeBy(4_999)
            runCurrent()
            assertTrue(retries.isEmpty())
            advanceTimeBy(1)
            runCurrent()
            assertEquals(listOf(5_000L), retries)
            assertNull(result.await())
        } finally { loader.shutdown() }
    }

    @Test
    @Config(shadows = [RecordingMediaSession::class])
    fun artworkReachesThePlatformSessionAndClearsWithoutReloadingOrChangingControls() {
        val app = RuntimeEnvironment.getApplication()
        RecordingMediaSession.metadata = null
        val source = ExoPlayer.Builder(app).build()
        source.setMediaItem(MediaItem.Builder().setMediaId("movie").setUri("https://example.test/unused")
            .setMediaMetadata(MediaMetadata.Builder().setTitle("The film").build()).build(), 12_000)
        var artwork: PlaybackArtwork? = null
        var display: com.ferrex.android.core.companion.CompanionDisplay? = null
        val player = ArtworkSessionPlayer(source, { artwork?.encoded }, { display })
        val loader = ArtworkSessionBitmapLoader { artwork }
        val session = MediaSession.Builder(app, player).setBitmapLoader(loader).build()
        try {
            ShadowLooper.idleMainLooper()
            assertEquals("The film", RecordingMediaSession.metadata?.getString(PlatformMetadata.METADATA_KEY_TITLE))
            assertNull(RecordingMediaSession.metadata?.getBitmap(PlatformMetadata.METADATA_KEY_ALBUM_ART))
            val timeline = source.currentTimeline
            val commands = player.availableCommands
            artwork = art(Color.BLUE)
            display = com.ferrex.android.core.companion.CompanionDisplay("Episode title", "The show • S01 E02")
            player.refreshMetadata()
            ShadowLooper.idleMainLooper()
            val published = requireNotNull(RecordingMediaSession.metadata?.getBitmap(PlatformMetadata.METADATA_KEY_ALBUM_ART))
            assertEquals(Color.BLUE, published.getPixel(published.width / 2, published.height / 2))
            assertEquals("Episode title", RecordingMediaSession.metadata?.getString(PlatformMetadata.METADATA_KEY_TITLE))
            assertEquals("The show • S01 E02", RecordingMediaSession.metadata?.getString(PlatformMetadata.METADATA_KEY_ARTIST))
            assertTrue(artwork!!.encoded.size < 256 * 1024)
            assertSame(timeline, source.currentTimeline)
            assertEquals(12_000, source.currentPosition)
            assertEquals(Player.STATE_IDLE, source.playbackState)
            assertEquals(commands, player.availableCommands)
            val oldBytes = artwork!!.encoded
            artwork = null
            display = null
            player.refreshMetadata()
            ShadowLooper.idleMainLooper()
            assertNull(RecordingMediaSession.metadata?.getBitmap(PlatformMetadata.METADATA_KEY_ALBUM_ART))
            assertEquals("The film", RecordingMediaSession.metadata?.getString(PlatformMetadata.METADATA_KEY_TITLE))
            assertTrue(loader.decodeBitmap(oldBytes).isDone)
            assertThrows(java.util.concurrent.ExecutionException::class.java) { loader.decodeBitmap(oldBytes).get() }
            assertEquals(12_000, source.currentPosition)
        } finally {
            session.release()
            player.close()
            source.release()
        }
    }

    @Test
    @Config(shadows = [RecordingMediaSession::class])
    fun thePlatformSessionFollowsWhatPlays() {
        val app = RuntimeEnvironment.getApplication()
        RecordingMediaSession.playback = null
        val source = ExoPlayer.Builder(app).build()
        source.setMediaItem(MediaItem.fromUri("https://example.test/unused"))
        val player = ArtworkSessionPlayer(source, { null }, {
            com.ferrex.android.core.companion.CompanionDisplay("Episode title", null)
        })
        val session = MediaSession.Builder(app, player).build()
        fun played() = ShadowLooper.idleMainLooper().let { RecordingMediaSession.playback?.state }
        try {
            assertEquals(PlatformState.STATE_NONE, played())
            source.playWhenReady = true
            source.prepare()
            assertEquals(PlatformState.STATE_BUFFERING, played())
            source.pause()
            assertEquals(PlatformState.STATE_PAUSED, played())
            source.seekTo(34_000)
            assertEquals(PlatformState.STATE_PAUSED, played())
            assertEquals(34_000L, RecordingMediaSession.playback?.position)
            source.setMediaItem(MediaItem.Builder().setUri("https://example.test/next")
                .setMediaMetadata(MediaMetadata.Builder().setTitle("File name").build()).build())
            ShadowLooper.idleMainLooper()
            assertEquals("Episode title", RecordingMediaSession.metadata?.getString(PlatformMetadata.METADATA_KEY_TITLE))
        } finally {
            session.release()
            player.close()
            source.release()
        }
    }
}

/** Robolectric's MediaController does not read its session; observe the real framework boundary. */
@Implements(android.media.session.MediaSession::class)
class RecordingMediaSession : ShadowMediaSession() {
    companion object {
        var metadata: PlatformMetadata? = null
        var playback: PlatformState? = null
    }

    @Implementation
    protected fun setMetadata(value: PlatformMetadata?) { metadata = value }

    @Implementation
    protected fun setPlaybackState(value: PlatformState?) { playback = value }
}
