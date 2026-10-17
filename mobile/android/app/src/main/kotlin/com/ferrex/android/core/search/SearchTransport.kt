package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException

interface MediaSearchTransport {
    suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = ApiResult.ServerError("Discovery is unavailable")
    suspend fun readDiscovery(id: String): ApiResult<DiscoveryRunRecord> = ApiResult.ServerError("Discovery is unavailable")
    suspend fun cancelDiscovery(id: String): ApiResult<kotlinx.serialization.json.JsonObject> = ApiResult.ServerError("Discovery is unavailable")
    val supportsGlobalSearch: Boolean get() = false
    suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> = ApiResult.ServerError("Global search is unavailable")
    suspend fun queryMedia(searchText: String, limit: Int = SearchLimits.DEFAULT): ApiResult<List<SearchMediaWithStatus>>
}

class OkHttpMediaSearchTransport(
    private val httpClient: OkHttpClient,
    private val serverConfig: ServerConfig,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val json: Json = SearchJson,
) : MediaSearchTransport {
    override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = withContext(ioDispatcher) {
        val body = SearchMediaQuery(
            search = SearchQuery(text = searchText.trim()),
            pagination = SearchPagination(limit = SearchLimits.normalize(limit)),
        )
        val request = try {
            Request.Builder()
                .url("${serverConfig.requireUrl()}${Routes.MEDIA_QUERY}")
                .header("Accept", JSON_MIME)
                .post(json.encodeToString(body).toRequestBody(JSON_MEDIA_TYPE))
                .build()
        } catch (e: IllegalArgumentException) {
            return@withContext ApiResult.NetworkError(e.localizedMessage ?: "Invalid server URL")
        } catch (e: IllegalStateException) {
            return@withContext ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured")
        }

        try {
            httpClient.newCall(request).execute().use { response ->
                if (!response.isSuccessful) {
                    return@withContext ApiResult.HttpError(
                        response.code,
                        response.message.ifBlank { "HTTP ${response.code}" },
                    )
                }

                val responseBody = response.body?.string() ?: return@withContext ApiResult.EmptyBody
                if (responseBody.isBlank()) return@withContext ApiResult.EmptyBody

                val envelope = try {
                    json.decodeFromString<ApiEnvelope<List<SearchMediaWithStatus>>>(responseBody)
                } catch (e: SerializationException) {
                    return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                } catch (e: IllegalArgumentException) {
                    return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                }

                if (envelope.status != null && envelope.status != "success") {
                    return@withContext ApiResult.ServerError(
                        envelope.error ?: envelope.message ?: "Server reported an error",
                    )
                }
                val data = envelope.data ?: return@withContext ApiResult.ParseError("Response did not include data")
                ApiResult.Success(data)
            }
        } catch (e: IOException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Network unavailable")
        } catch (e: IllegalArgumentException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Invalid server URL")
        } catch (e: IllegalStateException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured")
        }
    }

    override val supportsGlobalSearch: Boolean = true
    override suspend fun globalSearch(search: GlobalSearchRequest): ApiResult<GlobalSearchResponse> = withContext(ioDispatcher) {
        val body = search.copy(text = search.text.trim(), pageSize = SearchLimits.normalize(search.pageSize))
        val request = try {
            Request.Builder()
                .url("${serverConfig.requireUrl()}${Routes.GLOBAL_SEARCH}")
                .header("Accept", JSON_MIME)
                .post(json.encodeToString(body).toRequestBody(JSON_MEDIA_TYPE))
                .build()
        } catch (e: IllegalArgumentException) {
            return@withContext ApiResult.NetworkError(e.localizedMessage ?: "Invalid server URL")
        } catch (e: IllegalStateException) {
            return@withContext ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured")
        }

        try {
            httpClient.newCall(request).execute().use { response ->
                if (!response.isSuccessful) {
                    return@withContext ApiResult.HttpError(
                        response.code,
                        response.message.ifBlank { "HTTP ${response.code}" },
                    )
                }

                val responseBody = response.body?.string() ?: return@withContext ApiResult.EmptyBody
                if (responseBody.isBlank()) return@withContext ApiResult.EmptyBody

                val envelope = try {
                    json.decodeFromString<ApiEnvelope<GlobalSearchResponse>>(responseBody)
                } catch (e: SerializationException) {
                    return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                } catch (e: IllegalArgumentException) {
                    return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                }

                if (envelope.status != null && envelope.status != "success") {
                    return@withContext ApiResult.ServerError(
                        envelope.error ?: envelope.message ?: "Server reported an error",
                    )
                }
                val data = envelope.data ?: return@withContext ApiResult.ParseError("Response did not include data")
                ApiResult.Success(data)
            }
        } catch (e: IOException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Network unavailable")
        } catch (e: IllegalArgumentException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Invalid server URL")
        } catch (e: IllegalStateException) {
            ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured")
        }
    }

    override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = discoveryApi("/api/v1/discovery/runs", json.encodeToString(request))
    override suspend fun readDiscovery(id: String): ApiResult<DiscoveryRunRecord> = discoveryApi("/api/v1/discovery/proposals/$id", null)
    override suspend fun cancelDiscovery(id: String): ApiResult<kotlinx.serialization.json.JsonObject> = discoveryApi("/api/v1/discovery/proposals/$id/cancel", "{}")

    private suspend inline fun <reified T> discoveryApi(path: String, body: String?): ApiResult<T> = withContext(ioDispatcher) {
        try {
            val builder = Request.Builder().url("${serverConfig.requireUrl()}$path").header("Accept", JSON_MIME)
            if (body == null) builder.get() else builder.post(body.toRequestBody(JSON_MEDIA_TYPE))
            httpClient.newCall(builder.build()).execute().use { response ->
                val raw = response.body?.string().orEmpty()
                if (!response.isSuccessful) {
                    // Preserve the server's actionable rejection without displaying proxy HTML.
                    val error = runCatching { json.parseToJsonElement(raw) as? JsonObject }.getOrNull()?.get("error")
                    val reason = when (error) {
                        is JsonObject -> (error["message"] as? JsonPrimitive)?.takeIf { it.isString }?.content
                        is JsonPrimitive -> error.takeIf { it.isString }?.content
                        else -> null
                    }?.trim()?.takeIf { it.isNotEmpty() }?.take(512)
                    return@withContext ApiResult.HttpError(response.code, reason ?: response.message.ifBlank { "HTTP ${response.code}" })
                }
                if (raw.isBlank()) return@withContext ApiResult.EmptyBody
                val envelope = json.decodeFromString<ApiEnvelope<T>>(raw)
                if (envelope.status != null && envelope.status != "success") return@withContext ApiResult.ServerError(envelope.error ?: envelope.message ?: "Discovery failed")
                envelope.data?.let { ApiResult.Success(it) } ?: ApiResult.ParseError("Discovery response did not include data")
            }
        } catch (e: SerializationException) { ApiResult.ParseError(e.message ?: "Invalid Discovery JSON") }
        catch (e: IOException) { ApiResult.NetworkError(e.localizedMessage ?: "Network unavailable") }
        catch (e: IllegalArgumentException) { ApiResult.NetworkError(e.localizedMessage ?: "Invalid server URL") }
        catch (e: IllegalStateException) { ApiResult.NetworkError(e.localizedMessage ?: "Server URL is not configured") }
    }

    object Routes {
        const val GLOBAL_SEARCH = "/api/v1/search"
        const val MEDIA_QUERY = "/api/v1/media/query"
    }

    companion object {
        const val JSON_MIME = "application/json"
        private val JSON_MEDIA_TYPE = "$JSON_MIME; charset=utf-8".toMediaType()

        val SearchJson: Json = Json {
            ignoreUnknownKeys = true
            explicitNulls = true
            encodeDefaults = true
        }
    }
}
