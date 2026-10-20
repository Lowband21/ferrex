package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.library.toUuidString
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.image.ImageManifestEntry
import ferrex.image.ImageManifestRequest
import ferrex.image.ImageManifestResponse
import ferrex.image.ImageStatus
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class)
class ArtworkImageSourceTest {
    private val posterId = "00000000-0000-4000-8000-000000000001"
    private val crop = ArtworkCrop(3334, 3334, 3333, 3333)
    private val poster = ArtworkVariant(posterId, "selected", crop)

    @Test fun inheritedPosterUsesWorkingManifestKeyForBackdropAndThumbnailWithOneVisibleDemand() = runBlocking {
        val presentation = ArtworkPresentation(3, poster = poster)
        val sources = ArtworkSlot.entries.map { presentation.imageSource(it)!! }
        sources.forEach { assertEquals(poster, it.variant); assertEquals(crop, it.variant.crop) }
        val keys = sources.map { requireNotNull(it.key) }.distinct()
        MockWebServer().use { server ->
            server.start()
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    assertEquals("/api/v1/images/manifest", request.path)
                    val input = ImageManifestRequest.getRootAsImageManifestRequest(ByteBuffer.wrap(request.body.readByteArray()).order(ByteOrder.LITTLE_ENDIAN))
                    val builder = FlatBufferBuilder(256)
                    val entries = (0 until input.queriesLength).map { index ->
                        val query = input.queries(index)!!
                        assertEquals(posterId, query.iid!!.toUuidString())
                        val ready = query.category == BrowseImageCategory.Poster.flatBufferValue
                        val token = if (ready) builder.createString("authorized-poster") else 0
                        ImageManifestEntry.startImageManifestEntry(builder)
                        ImageManifestEntry.addStatus(builder, if (ready) ImageStatus.Ready else ImageStatus.Pending)
                        ImageManifestEntry.addCategory(builder, query.category)
                        if (ready) ImageManifestEntry.addToken(builder, token) else ImageManifestEntry.addRetryAfterMillis(builder, 1000uL)
                        ImageManifestEntry.addIid(builder, UUID.fromString(posterId).toFlatBufferUuid(builder))
                        ImageManifestEntry.endImageManifestEntry(builder)
                    }.toIntArray()
                    val vector = ImageManifestResponse.createEntriesVector(builder, entries)
                    builder.finish(ImageManifestResponse.createImageManifestResponse(builder, vector))
                    return MockResponse().setHeader("Content-Type", "application/x-flatbuffers").setBody(Buffer().write(builder.sizedByteArray()))
                }
            }
            val transport = OkHttpImageManifestTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
            val result = transport.fetchManifest(keys) as LibrarySyncResult.Success
            assertEquals(1, result.value.size)
            assertEquals(BrowseImageCategory.Poster, result.value.single().key.category)
            assertEquals(ManifestImageStatus.Ready("authorized-poster"), result.value.single().status)
            assertEquals(1, server.requestCount)
        }
    }

    @Test fun explicitVariantsKeepTheirOwnSourceAndCropAndEmptyPresentationCreatesNoDemand() {
        val backdrop = ArtworkVariant(UUID.randomUUID().toString(), "selected", ArtworkCrop(100, 200, 6000, 5000), ArtworkImageSource("catalog", "backdrop"))
        val thumbnail = ArtworkVariant(UUID.randomUUID().toString(), "selected", ArtworkCrop(20, 40, 9000, 8000), ArtworkImageSource("catalog", "thumbnail"))
        val presentation = ArtworkPresentation(3, poster, backdrop, thumbnail)
        assertEquals(backdrop, presentation.imageSource(ArtworkSlot.Backdrop)!!.variant)
        assertEquals(BrowseImageCategory.Backdrop, presentation.imageSource(ArtworkSlot.Backdrop)!!.key!!.category)
        assertEquals(thumbnail, presentation.imageSource(ArtworkSlot.Thumbnail)!!.variant)
        assertEquals(BrowseImageCategory.Episode, presentation.imageSource(ArtworkSlot.Thumbnail)!!.key!!.category)
        ArtworkSlot.entries.forEach { assertNull(ArtworkPresentation(3).imageSource(it)) }
    }

    @Test fun knownThumbnailChooserSourcesKeepTheirCategoriesAndCannotReplaceTheSelectedIid() {
        val keys = listOf(
            ImageRequestKey(posterId, BrowseImageCategory.Poster),
            ImageRequestKey(posterId, BrowseImageCategory.Backdrop, BackdropImageSize.W780),
            ImageRequestKey(posterId, BrowseImageCategory.Episode),
        )
        keys.forEach { source ->
            assertEquals(source, poster.imageKey(ArtworkSlot.Thumbnail, source))
            assertEquals(crop, poster.crop)
        }
        val other = ImageRequestKey(UUID.randomUUID().toString(), BrowseImageCategory.Backdrop)
        assertNull(poster.imageKey(ArtworkSlot.Thumbnail, other))
    }
}
