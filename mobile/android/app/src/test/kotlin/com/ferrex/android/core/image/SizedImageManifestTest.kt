package com.ferrex.android.core.image

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.LibrarySyncResult
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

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
}
