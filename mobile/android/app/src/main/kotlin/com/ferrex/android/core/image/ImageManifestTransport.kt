package com.ferrex.android.core.image

import com.ferrex.android.core.api.safeNetworkMessage
import com.ferrex.android.core.api.NoReachabilityEvidence
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.library.LibrarySyncFailure
import com.ferrex.android.core.library.LibrarySyncResult
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import kotlinx.serialization.json.*

internal fun imageRetryAfterMillis(value: String?): Long {
    if (value == null) return 0L
    value.toLongOrNull()?.let { return it.coerceIn(0, Int.MAX_VALUE.toLong()) * 1000 }
    return runCatching {
        val time = ZonedDateTime.parse(value, DateTimeFormatter.RFC_1123_DATE_TIME).toInstant()
        (time.toEpochMilli() - System.currentTimeMillis()).coerceAtLeast(0)
    }.getOrDefault(0L)
}

interface ImageManifestTransport {
    suspend fun fetchManifest(keys: Collection<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>>
}

class OkHttpImageManifestTransport(
    private val httpClient: OkHttpClient,
    private val serverConfig: ServerConfig,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : ImageManifestTransport {
    /**
     * Mixed batches send the FlatBuffers (unsized) leg first and the JSON (sized
     * backdrop) leg only after the legacy leg succeeded, so a legacy failure returns
     * without issuing the sized request. Records are merged legacy-first; the first
     * failure wins, and uncaught exceptions from either leg propagate.
     *
     * The legs stay sequential on purpose: each leg is a blocking `execute()` that
     * keeps running after its resolution is cancelled and restarted, so overlapping
     * the legs adds in-flight round trips that compete with other API calls on the
     * shared OkHttp dispatcher. (Concurrent legs were tried and reverted after a
     * series-collection regression on device.)
     */
    override suspend fun fetchManifest(keys: Collection<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>> {
        val valid = ImageFlatBuffers.validKeys(keys)
        val legacy = valid.filter { it.backdropSize == null }
        val sized = valid.filter { it.backdropSize != null }
        val records = mutableListOf<ImageManifestRecord>()
        if (legacy.isNotEmpty()) when(val result = fetchLegacyManifest(legacy)) {
            is LibrarySyncResult.Success -> records += result.value
            is LibrarySyncResult.Failure -> return result
        }
        if (sized.isNotEmpty()) when(val result = fetchSizedManifest(sized)) {
            is LibrarySyncResult.Success -> records += result.value
            is LibrarySyncResult.Failure -> return result
        }
        return LibrarySyncResult.Success(records)
    }

    private suspend fun fetchLegacyManifest(keys: Collection<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>> =
        withContext(ioDispatcher) {
            val validKeys = ImageFlatBuffers.validKeys(keys)
            if (validKeys.isEmpty()) return@withContext LibrarySyncResult.Success(emptyList())
            try {
                val request = NoReachabilityEvidence.tag(Request.Builder())
                    .url("${serverConfig.requireUrl()}${Routes.MANIFEST}")
                    .post(ImageFlatBuffers.buildManifestRequest(validKeys).toRequestBody(FLATBUFFERS_MEDIA_TYPE))
                    .header("Accept", FLATBUFFERS_MIME)
                    .header("Content-Type", FLATBUFFERS_MIME)
                    .build()

                httpClient.newCall(request).execute().use { response ->
                    if (!response.isSuccessful) {
                        return@withContext LibrarySyncResult.Failure(
                            LibrarySyncFailure.Http(
                                code = response.code,
                                message = response.message.ifBlank { "HTTP ${response.code}" },
                                retryAfterMillis = imageRetryAfterMillis(response.header("Retry-After")),
                            ),
                        )
                    }
                    val bytes = response.body?.bytes() ?: return@withContext LibrarySyncResult.Failure(LibrarySyncFailure.EmptyBody)
                    if (bytes.isEmpty()) return@withContext LibrarySyncResult.Failure(LibrarySyncFailure.EmptyBody)
                    runCatching { ImageFlatBuffers.parseManifestResponse(bytes) }
                        .fold(
                            onSuccess = { LibrarySyncResult.Success(it) },
                            onFailure = { LibrarySyncResult.Failure(LibrarySyncFailure.Parse(it.message ?: "Invalid image manifest")) },
                        )
                }
            } catch (e: IOException) {
                LibrarySyncResult.Failure(LibrarySyncFailure.Network(safeNetworkMessage(e, "Network unavailable")))
            } catch (e: IllegalArgumentException) {
                LibrarySyncResult.Failure(LibrarySyncFailure.Network(safeNetworkMessage(e, "Invalid server URL")))
            } catch (e: IllegalStateException) {
                LibrarySyncResult.Failure(LibrarySyncFailure.Network(safeNetworkMessage(e, "Server URL is not configured")))
            }
        }

    private suspend fun fetchSizedManifest(keys: List<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>> = withContext(ioDispatcher) {
        try {
            val body = buildJsonObject { putJsonArray("requests") { keys.forEach { key -> add(buildJsonObject {
                put("iid", key.iid); putJsonObject("imz") { put("Backdrop", requireNotNull(key.backdropSize).name) }
            }) } } }
            val request = NoReachabilityEvidence.tag(Request.Builder()).url("${serverConfig.requireUrl()}${Routes.MANIFEST}")
                .header("Accept", "application/json").post(body.toString().toRequestBody("application/json".toMediaType())).build()
            httpClient.newCall(request).execute().use { response ->
                if (!response.isSuccessful) return@withContext LibrarySyncResult.Failure(LibrarySyncFailure.Http(
                    response.code, "HTTP ${response.code}", imageRetryAfterMillis(response.header("Retry-After")),
                ))
                val source = response.body?.source() ?: return@withContext LibrarySyncResult.Failure(LibrarySyncFailure.EmptyBody)
                source.request(1024L * 1024 + 1)
                if (source.buffer.size > 1024L * 1024) return@withContext LibrarySyncResult.Failure(LibrarySyncFailure.Parse("Image manifest exceeded its bound"))
                val results = Json.parseToJsonElement(source.readUtf8()).jsonObject.getValue("results").jsonArray
                val expected = keys.associateBy { it.iid.lowercase() to requireNotNull(it.backdropSize).name }
                val seen = mutableSetOf<ImageRequestKey>()
                val records = results.map { element ->
                    val entry = element.jsonObject
                    val iid = entry.getValue("iid").jsonPrimitive.content.lowercase()
                    val size = entry.getValue("imz").jsonObject.getValue("Backdrop").jsonPrimitive.content
                    val key = requireNotNull(expected[iid to size]) { "Image manifest returned an unexpected tier" }
                    require(seen.add(key)) { "Image manifest returned duplicate keys" }
                    val status = entry.getValue("status").jsonObject
                    require(status.size == 1)
                    val parsed = when {
                        status["Ready"] != null -> ManifestImageStatus.Ready(status.getValue("Ready").jsonObject.getValue("token").jsonPrimitive.content.also { require(it.isNotBlank()) })
                        status["Pending"] != null -> ManifestImageStatus.Pending(status.getValue("Pending").jsonObject.getValue("retry_after_ms").jsonPrimitive.long.also { require(it >= 0) })
                        status["Missing"] != null -> ManifestImageStatus.Failed(status.getValue("Missing").jsonObject.getValue("reason").jsonPrimitive.content)
                        else -> error("Unknown image manifest status")
                    }
                    ImageManifestRecord(key, parsed)
                }
                require(seen == keys.toSet()) { "Image manifest omitted keys" }
                LibrarySyncResult.Success(records)
            }
        } catch (e: IOException) {
            LibrarySyncResult.Failure(LibrarySyncFailure.Network("Image manifest unavailable"))
        } catch (e: IllegalArgumentException) {
            LibrarySyncResult.Failure(LibrarySyncFailure.Parse("Image manifest returned invalid sized keys"))
        } catch (e: IllegalStateException) {
            LibrarySyncResult.Failure(LibrarySyncFailure.Parse("Image manifest returned invalid sized keys"))
        }
    }

    object Routes {
        const val MANIFEST = "/api/v1/images/manifest"
        fun blob(token: String): String = "/api/v1/images/blob/$token"
    }

    companion object {
        const val FLATBUFFERS_MIME = "application/x-flatbuffers"
        private val FLATBUFFERS_MEDIA_TYPE = FLATBUFFERS_MIME.toMediaType()
    }
}
