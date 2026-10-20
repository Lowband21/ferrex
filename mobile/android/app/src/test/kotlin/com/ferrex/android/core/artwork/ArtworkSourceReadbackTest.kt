package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.library.toUuidString
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.image.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import okio.Buffer
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class)
class ArtworkSourceReadbackTest {
    private val iid = "00000000-0000-4000-8000-000000000041"
    private val entity = ArtworkEntity("collection", "636f6c6c-7361-7000-8000-000000000001")
    private val crop = ArtworkCrop(3334,3334,3333,3333)
    private val noJournal = object : ArtworkJournal {
        override fun load(): ArtworkDraft? = null
        override fun save(draft: ArtworkDraft?) { error("Read-only owner must not write a journal") }
    }

    @Test fun savedCrossSlotSourceIsReadyAfterFreshOwnerWithoutChooserOrBrowseState() = runBlocking {
        for ((category, expected) in listOf(
            "poster" to ImageRequestKey(iid, BrowseImageCategory.Poster),
            "backdrop" to ImageRequestKey(iid, BrowseImageCategory.Backdrop, BackdropImageSize.W780),
            "thumbnail" to ImageRequestKey(iid, BrowseImageCategory.Episode),
        )) MockWebServer().use { server ->
            server.start()
            val authority = CollectionAuthority(server.url("/").toString().trimEnd('/'), "qa", "session")
            var saved: ArtworkPresentation? = null
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    assertEquals("Bearer fixture", request.getHeader("Authorization"))
                    return when {
                        request.path == "/api/v1/native-capabilities" -> json("""{"status":"success","data":{"artwork":{"version":1,"source_metadata_version":1}}}""")
                        request.method == "PUT" -> {
                            val command = artworkJson.decodeFromString<ArtworkCommand>(request.body.readUtf8())
                            assertNull(command.poster); assertNull(command.backdrop)
                            assertEquals(iid, command.thumbnail!!.source.iid)
                            assertEquals(crop, command.thumbnail.crop)
                            saved = ArtworkPresentation(command.expected_revision + 1, thumbnail = ArtworkVariant(iid,"selected",crop,ArtworkImageSource("catalog",category)))
                            json("""{"data":${artworkJson.encodeToString(saved!!)}}""")
                        }
                        request.path == "/api/v1/artwork/collection/${entity.id}" -> json("""{"data":${artworkJson.encodeToString(requireNotNull(saved))}}""")
                        request.path == "/api/v1/images/manifest" -> manifest(request, expected)
                        else -> error("Unexpected request ${request.path}")
                    }
                }
            }
            val http = OkHttpClient.Builder().addInterceptor { chain -> chain.proceed(chain.request().newBuilder().header("Authorization","Bearer fixture").build()) }.build()
            val transport = OkHttpArtworkTransport(http) { CollectionCredentials(authority,"fixture") }
            val command = ArtworkCommand(command_id = "00000000-0000-4000-8000-000000000099", expected_revision = 3,
                thumbnail = ArtworkOverride(ArtworkSource("existing",iid=iid),crop))
            assertTrue(transport.save(authority,entity,command) is ApiResult.Success)
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
            val owner = ArtworkController(authority,transport,scope,noJournal,{true})
            try {
                withTimeout(5000) { owner.state.first { it.supported } }
                owner.refresh(entity)
                val state = withTimeout(5000) { owner.state.first { entity in it.presentations } }
                assertEquals(1, state.sourceMetadataVersion)
                val cold = state.presentations.getValue(entity)
                assertNull(cold.poster); assertNull(cold.backdrop)
                val variant = cold.thumbnail!!
                assertEquals(crop,variant.crop)
                val key = requireNotNull(variant.imageKey(ArtworkSlot.Thumbnail,sourceMetadataVersion=state.sourceMetadataVersion))
                assertEquals(expected,key)
                val images = OkHttpImageManifestTransport(http,ServerConfig().apply { setUrl(authority.serverUrl) })
                val result = images.fetchManifest(listOf(key)) as LibrarySyncResult.Success
                assertEquals(ManifestImageStatus.Ready("source-token"),result.value.single().status)
                assertEquals(expected,result.value.single().key)
                assertEquals(4,server.requestCount)
            } finally { owner.close(); scope.cancel() }
        }
    }

    @Test fun oldCapabilitiesRetainKnownV1ImagesButUnknownCrossSlotSourceCreatesNoKey() = runBlocking {
        MockWebServer().use { server ->
            server.start();server.enqueue(json("""{"data":{"artwork":{"version":1}}}"""))
            val authority = CollectionAuthority(server.url("/").toString(),"qa","session")
            val caps = (OkHttpArtworkTransport(OkHttpClient()) { CollectionCredentials(authority,"fixture") }.capabilities(authority) as ApiResult.Success).data
            assertTrue(caps.supported);assertNull(caps.sourceMetadataVersion)
            val selected = ArtworkVariant(iid,"selected",crop)
            assertNotNull(selected.imageKey(ArtworkSlot.Poster))
            assertNotNull(selected.imageKey(ArtworkSlot.Backdrop))
            assertNull(selected.imageKey(ArtworkSlot.Thumbnail))
            assertEquals(ImageRequestKey(iid,BrowseImageCategory.Poster),selected.imageKey(ArtworkSlot.Thumbnail,ImageRequestKey(iid,BrowseImageCategory.Poster)))
            for (origin in listOf("automatic","uploaded")) assertNotNull(selected.copy(origin=origin).imageKey(ArtworkSlot.Thumbnail))
            assertNull(selected.copy(image_source=ArtworkImageSource("catalog","unknown")).imageKey(ArtworkSlot.Poster))
            assertNull(selected.imageKey(ArtworkSlot.Poster,sourceMetadataVersion=1))
        }
    }

    @Test fun journalIsByteCompatibleAndRetainsExactPendingCommandWithoutResponseMetadata() {
        val legacy = """{"entity":{"kind":"collection","id":"${entity.id}"},"title":"QA","base":{"revision":3,"poster":null,"backdrop":null,"thumbnail":{"iid":"$iid","origin":"selected","crop":{"x":3334,"y":3334,"width":3333,"height":3333}}},"command":{"command_id":"00000000-0000-4000-8000-000000000099","expected_revision":3,"poster":null,"backdrop":null,"thumbnail":{"source":{"kind":"existing","iid":"$iid"},"crop":{"x":3334,"y":3334,"width":3333,"height":3333}}},"stages":[],"pending":true,"conflict":false}"""
        val old = artworkJson.decodeFromString<ArtworkDraft>(legacy)
        val rich = old.copy(base=old.base.copy(thumbnail=old.base.thumbnail!!.copy(image_source=ArtworkImageSource("catalog","poster"))))
        assertEquals(legacy,artworkJson.encodeToString(rich.forJournal()))
        assertEquals(artworkJson.encodeToString(old.command),artworkJson.encodeToString(rich.forJournal().command))
        assertNotNull(rich.base.thumbnail!!.image_source)
        assertTrue(artworkJson.decodeFromString<ArtworkDraft>(artworkJson.encodeToString(rich.forJournal())).pending)
    }

    @Test fun sourceReadAfterSessionChangeIsRejectedBeforeItCanCreateDemand() = runBlocking {
        MockWebServer().use { server ->
            server.start();val authority = CollectionAuthority(server.url("/").toString(),"qa","session")
            var credentials: CollectionCredentials? = CollectionCredentials(authority,"fixture")
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    credentials = null
                    return json("""{"data":{"revision":4,"thumbnail":{"iid":"$iid","origin":"selected","image_source":{"kind":"catalog","category":"poster"}}}}""")
                }
            }
            val result = OkHttpArtworkTransport(OkHttpClient()) { credentials }.read(authority,entity)
            assertEquals(401,(result as ApiResult.HttpError).code)
            assertEquals(1,server.requestCount)
        }
    }

    private fun json(body: String) = MockResponse().setHeader("Content-Type","application/json").setBody(body)
    private fun manifest(request: RecordedRequest, key: ImageRequestKey): MockResponse {
        if (key.backdropSize != null) {
            val body = artworkJson.parseToJsonElement(request.body.readUtf8()).jsonObject.getValue("requests").jsonArray.single().jsonObject
            assertEquals(iid,body.getValue("iid").jsonPrimitive.content)
            assertEquals("W780",body.getValue("imz").jsonObject.getValue("Backdrop").jsonPrimitive.content)
            return json("""{"results":[{"iid":"$iid","imz":{"Backdrop":"W780"},"status":{"Ready":{"token":"source-token","byte_len":10}}}]}""")
        }
        val input = ImageManifestRequest.getRootAsImageManifestRequest(ByteBuffer.wrap(request.body.readByteArray()).order(ByteOrder.LITTLE_ENDIAN))
        assertEquals(1,input.queriesLength)
        val query = input.queries(0)!!
        assertEquals(iid,query.iid!!.toUuidString());assertEquals(key.category.flatBufferValue,query.category)
        val builder = FlatBufferBuilder(256);val token = builder.createString("source-token")
        ImageManifestEntry.startImageManifestEntry(builder)
        ImageManifestEntry.addStatus(builder,ImageStatus.Ready)
        ImageManifestEntry.addCategory(builder,query.category)
        ImageManifestEntry.addToken(builder,token)
        ImageManifestEntry.addIid(builder,UUID.fromString(iid).toFlatBufferUuid(builder))
        val entry = ImageManifestEntry.endImageManifestEntry(builder)
        val entries = ImageManifestResponse.createEntriesVector(builder,intArrayOf(entry))
        builder.finish(ImageManifestResponse.createImageManifestResponse(builder,entries))
        return MockResponse().setHeader("Content-Type","application/x-flatbuffers").setBody(Buffer().write(builder.sizedByteArray()))
    }
}
