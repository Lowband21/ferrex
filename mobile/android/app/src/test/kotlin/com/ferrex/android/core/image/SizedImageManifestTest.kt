package com.ferrex.android.core.image

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.LibrarySyncFailure
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.library.toUuidString
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.image.ImageManifestEntry
import ferrex.image.ImageManifestRequest
import ferrex.image.ImageManifestResponse
import ferrex.image.ImageStatus
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import okio.Buffer
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Collections
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

class SizedImageManifestTest {
    @get:Rule val temporary = TemporaryFolder()
    private val iid = "10000000-0000-4000-8000-000000000001"

    @Test fun sizedBackdropUsesExistingJsonTierAndRejectsWrongTierEcho() = runBlocking {
        MockWebServer().use { server ->
            server.start()
            val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
            var wrongTier = false
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                assertEquals("application/json", request.getHeader("Accept"))
                val query = Json.parseToJsonElement(request.body.readUtf8()).jsonObject.getValue("requests").jsonArray.single().jsonObject
                assertEquals(iid, query.getValue("iid").jsonPrimitive.content)
                assertEquals("W780", query.getValue("imz").jsonObject.getValue("Backdrop").jsonPrimitive.content)
                return MockResponse().setBody(buildJsonObject { putJsonArray("results") { add(buildJsonObject {
                    put("iid", iid); putJsonObject("imz") { put("Backdrop", if(wrongTier) "W1280" else "W780") }
                    putJsonObject("status") { putJsonObject("Ready") { put("token", "actual-sized-blob"); put("byte_len", 1234) } }
                }) } }.toString())
            } }
            val transport = OkHttpImageManifestTransport(OkHttpClient(), config)
            val key = ImageRequestKey(iid, BrowseImageCategory.Backdrop, BackdropImageSize.W780)
            val result = transport.fetchManifest(listOf(key)) as LibrarySyncResult.Success
            assertEquals(ImageManifestRecord(key, ManifestImageStatus.Ready("actual-sized-blob")), result.value.single())
            wrongTier = true
            assertTrue(transport.fetchManifest(listOf(key)) is LibrarySyncResult.Failure)
        }
    }

    @Test fun originalAndSizedManifestEntriesCoexistWithoutChangingPosterCacheKeys() {
        val scope = verifiedTestScope("https://isolated.invalid", "sized-image-user")
        val cache = ImageDiskCache(temporary.newFolder())
        val poster = ImageRequestKey(iid, BrowseImageCategory.Poster)
        val original = ImageRequestKey(iid, BrowseImageCategory.Backdrop)
        val sized = ImageRequestKey(iid, BrowseImageCategory.Backdrop, BackdropImageSize.W780)
        listOf(poster to "poster", original to "original", sized to "sized").forEach { (key, token) -> cache.writeManifestEntry(scope, ImageManifestRecord(key, ManifestImageStatus.Ready(token))) }
        assertEquals("$iid-poster", poster.cacheKey)
        assertNotEquals(original.cacheKey, sized.cacheKey)
        assertEquals("original", ((cache.readManifestEntry(scope, original) as ManifestCacheRead.Valid).record.status as ManifestImageStatus.Ready).token)
        assertEquals("sized", ((cache.readManifestEntry(scope, sized) as ManifestCacheRead.Valid).record.status as ManifestImageStatus.Ready).token)
        assertEquals("poster", ((cache.readManifestEntry(scope, poster) as ManifestCacheRead.Valid).record.status as ManifestImageStatus.Ready).token)
        cache.clearManifestEntries(scope, listOf(original))
        assertEquals(ManifestCacheRead.Missing, cache.readManifestEntry(scope, original))
        assertEquals(ManifestCacheRead.Missing, cache.readManifestEntry(scope, sized))
        assertTrue(cache.readManifestEntry(scope, poster) is ManifestCacheRead.Valid)
    }

    private val otherIid = "10000000-0000-4000-8000-000000000002"
    private val mixedBatch = listOf(
        ImageRequestKey(iid, BrowseImageCategory.Poster),
        ImageRequestKey(iid, BrowseImageCategory.Backdrop, BackdropImageSize.W780),
        ImageRequestKey(otherIid, BrowseImageCategory.Episode),
        ImageRequestKey(otherIid, BrowseImageCategory.Backdrop, BackdropImageSize.W300),
    )

    @Test fun mixedBatchSendsTheSizedLegOnlyAfterTheLegacyLegCompletedAndMapsLegacyFirst() = runBlocking {
        MockWebServer().use { server ->
            val events = Collections.synchronizedList(mutableListOf<String>())
            val sizedArrived = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                if (!request.isLegacy()) {
                    events += "sized-start"
                    sizedArrived.countDown()
                    return sizedReady(request).also { events += "sized-end" }
                }
                events += "legacy-start"
                // Concurrent legs would deliver the sized request while legacy is held here;
                // sequential legs always run into this (short) timeout.
                if (sizedArrived.await(500, TimeUnit.MILLISECONDS)) events += "sized-overlapped-legacy"
                return legacyReady(request).also { events += "legacy-end" }
            } }
            server.start()

            val result = transport(server).fetchManifest(mixedBatch) as LibrarySyncResult.Success

            assertEquals(listOf("legacy-start", "legacy-end", "sized-start", "sized-end"), events.toList())
            assertEquals(2, server.requestCount)
            assertTrue(server.takeRequest().isLegacy())
            assertFalse(server.takeRequest().isLegacy())
            assertEquals(mixedBatch.size, result.value.size)
            assertEquals(mixedBatch.toSet(), result.value.map { it.key }.toSet())
            result.value.forEach { assertEquals(ManifestImageStatus.Ready(it.key.cacheKey), it.status) }
            assertTrue(result.value.take(2).all { it.key.backdropSize == null })
            assertTrue(result.value.drop(2).all { it.key.backdropSize != null })
        }
    }

    @Test fun legacyFailureIsReturnedWithoutSendingTheSizedLegAndSizedFailuresKeepTheirKinds() = runBlocking {
        MockWebServer().use { server ->
            val legacy = AtomicReference<(RecordedRequest) -> MockResponse> { MockResponse().setResponseCode(500) }
            val sized = AtomicReference<(RecordedRequest) -> MockResponse> { sizedReady(it) }
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse =
                if (request.isLegacy()) legacy.get()(request) else sized.get()(request)
            }
            server.start()
            val transport = transport(server)

            // Legacy failures: one request each, the sized POST is never sent.
            val legacyHttp = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertEquals(500, (legacyHttp.error as LibrarySyncFailure.Http).code)
            assertEquals(1, server.requestCount)

            sized.set { MockResponse().setBody("not json") }
            val bothBroken = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertEquals(500, (bothBroken.error as LibrarySyncFailure.Http).code)
            assertEquals(2, server.requestCount)

            legacy.set { MockResponse().setBody("not flatbuffers") }
            val legacyParse = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertTrue("${legacyParse.error}", legacyParse.error is LibrarySyncFailure.Parse)
            assertEquals(3, server.requestCount)
            repeat(3) { assertTrue(server.takeRequest().isLegacy()) }

            // Legacy succeeds: both legs are sent and the sized failure is reported.
            legacy.set { legacyReady(it) }
            val sizedParse = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertTrue("${sizedParse.error}", sizedParse.error is LibrarySyncFailure.Parse)
            assertEquals(5, server.requestCount)

            sized.set { MockResponse().setResponseCode(503) }
            val sizedHttp = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertEquals(503, (sizedHttp.error as LibrarySyncFailure.Http).code)
            assertEquals(7, server.requestCount)

            // A transport-level failure on the sized leg alone is still Network.
            sized.set { sizedReady(it) }
            val sizedOffline = OkHttpClient.Builder().addInterceptor { chain ->
                if (chain.request().header("Accept") == "application/json") throw IOException("sized leg offline")
                chain.proceed(chain.request())
            }.build()
            val sizedNetwork = transport(server, sizedOffline).fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertTrue("${sizedNetwork.error}", sizedNetwork.error is LibrarySyncFailure.Network)
            assertEquals(8, server.requestCount)
        }
    }

    @Test fun uncaughtSizedExceptionPropagatesOnlyWhenTheLegacyLegSucceeded() = runBlocking {
        MockWebServer().use { server ->
            val legacyStatus = AtomicReference(403)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
                // A 200 without "results" makes JsonObject.getValue throw NoSuchElementException,
                // which fetchSizedManifest does not catch.
                !request.isLegacy() -> MockResponse().setBody("{}")
                legacyStatus.get() == 200 -> legacyReady(request)
                else -> MockResponse().setResponseCode(legacyStatus.get())
            } }
            server.start()
            val transport = transport(server)

            // A 401/403/404 must reach staleOrFailure's manifest clear; the sized leg never runs.
            val forbidden = transport.fetchManifest(mixedBatch) as LibrarySyncResult.Failure
            assertEquals(403, (forbidden.error as LibrarySyncFailure.Http).code)
            assertEquals(1, server.requestCount)

            legacyStatus.set(200)
            val thrown = try {
                transport.fetchManifest(mixedBatch)
                null
            } catch (e: NoSuchElementException) {
                e
            }
            assertNotNull("sized exception must still propagate when the legacy leg succeeds", thrown)
            assertEquals(3, server.requestCount)
        }
    }

    @Test fun singleLegBatchesIssueExactlyOneRequest() = runBlocking {
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse =
                if (request.isLegacy()) legacyReady(request) else sizedReady(request)
            }
            server.start()
            val transport = transport(server)
            val legacyOnly = mixedBatch.filter { it.backdropSize == null }
            val sizedOnly = mixedBatch.filter { it.backdropSize != null }

            val legacy = transport.fetchManifest(legacyOnly) as LibrarySyncResult.Success
            assertEquals(1, server.requestCount)
            assertEquals(legacyOnly.toSet(), legacy.value.map { it.key }.toSet())
            assertTrue(server.takeRequest().isLegacy())

            val sized = transport.fetchManifest(sizedOnly) as LibrarySyncResult.Success
            assertEquals(2, server.requestCount)
            assertEquals(sizedOnly.toSet(), sized.value.map { it.key }.toSet())
            assertFalse(server.takeRequest().isLegacy())
        }
    }

    @Test fun bothManifestFormatsCarryAServersRetryDelay() = runBlocking {
        MockWebServer().use { server ->
            repeat(2) { server.enqueue(MockResponse().setResponseCode(429).setHeader("Retry-After", "12")) }
            server.start()
            val scope = verifiedTestScope(server.url("/").toString(), "throttled")
            val repo = ImageRepository(transport(server), ImageDiskCache(temporary.newFolder()), clockMillis = { 2000 })
            for (key in mixedBatch.take(2)) {
                val failed = repo.resolveImages(scope, listOf(key))[key] as ImageResolution.Failed
                assertTrue(failed.retryable)
                assertEquals(14_000L, failed.retryNotBeforeMillis)
            }
        }
    }

    @Test fun failedBackdropKeepsFreshPostersButAccessRefusalStillClearsTheBatch() = runBlocking {
        MockWebServer().use { server ->
            val status = AtomicReference(502)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest) = when {
                    request.isLegacy() -> legacyReady(request)
                    status.get() == 200 -> sizedReady(request)
                    else -> MockResponse().setResponseCode(status.get())
                }
            }
            server.start()
            val scope = verifiedTestScope(server.url("/").toString(), "poster-user")
            val cache = ImageDiskCache(temporary.newFolder())
            val repository = ImageRepository(transport(server), cache)
            val poster = mixedBatch.first()
            cache.writeManifestEntry(scope, ImageManifestRecord(poster, ManifestImageStatus.Ready("old")))
            val lookup = repository.resolveImages(scope, mixedBatch)
            assertEquals(poster.cacheKey, (lookup[poster] as ImageResolution.Ready).token)
            assertTrue((lookup[mixedBatch[1]] as ImageResolution.Failed).retryable)
            status.set(200)
            assertTrue(repository.retryPendingOrFailed(scope, mixedBatch).values.all { it is ImageResolution.Ready })
            assertEquals(3, server.requestCount)
            status.set(403)
            val refused = repository.resolveImages(scope, mixedBatch)
            assertTrue(refused.values.all { it is ImageResolution.Failed && !it.retryable })
            assertEquals(ManifestCacheRead.Missing, cache.readManifestEntry(scope, poster))
            assertNull(PosterOnlyIidFallback.url("ferrex://server/pinned", poster))
        }
    }

    private fun transport(server: MockWebServer, client: OkHttpClient = OkHttpClient()) =
        OkHttpImageManifestTransport(client, ServerConfig().apply { setUrl(server.url("/").toString()) })

    private fun RecordedRequest.isLegacy() = getHeader("Accept") == OkHttpImageManifestTransport.FLATBUFFERS_MIME

    /** Ready for every query, with the key's cache key as token so mapping is checkable. */
    private fun legacyReady(request: RecordedRequest): MockResponse {
        val input = ImageManifestRequest.getRootAsImageManifestRequest(
            ByteBuffer.wrap(request.body.readByteArray()).order(ByteOrder.LITTLE_ENDIAN),
        )
        val builder = FlatBufferBuilder(256)
        val entries = (0 until input.queriesLength).map { index ->
            val query = input.queries(index)!!
            val queryIid = query.iid!!.toUuidString()
            val key = ImageRequestKey(queryIid, requireNotNull(BrowseImageCategory.fromFlatBuffer(query.category)))
            val token = builder.createString(key.cacheKey)
            ImageManifestEntry.startImageManifestEntry(builder)
            ImageManifestEntry.addStatus(builder, ImageStatus.Ready)
            ImageManifestEntry.addCategory(builder, query.category)
            ImageManifestEntry.addToken(builder, token)
            ImageManifestEntry.addIid(builder, UUID.fromString(queryIid).toFlatBufferUuid(builder))
            ImageManifestEntry.endImageManifestEntry(builder)
        }.toIntArray()
        val vector = ImageManifestResponse.createEntriesVector(builder, entries)
        builder.finish(ImageManifestResponse.createImageManifestResponse(builder, vector))
        return MockResponse().setHeader("Content-Type", OkHttpImageManifestTransport.FLATBUFFERS_MIME)
            .setBody(Buffer().write(builder.sizedByteArray()))
    }

    private fun sizedReady(request: RecordedRequest): MockResponse {
        val queries = Json.parseToJsonElement(request.body.readUtf8()).jsonObject.getValue("requests").jsonArray
        return MockResponse().setBody(buildJsonObject { putJsonArray("results") { queries.forEach { element ->
            val query = element.jsonObject
            val queryIid = query.getValue("iid").jsonPrimitive.content
            val size = query.getValue("imz").jsonObject.getValue("Backdrop").jsonPrimitive.content
            val key = ImageRequestKey(queryIid, BrowseImageCategory.Backdrop, BackdropImageSize.valueOf(size))
            add(buildJsonObject {
                put("iid", queryIid); putJsonObject("imz") { put("Backdrop", size) }
                putJsonObject("status") { putJsonObject("Ready") { put("token", key.cacheKey); put("byte_len", 1) } }
            })
        } } }.toString())
    }
}
