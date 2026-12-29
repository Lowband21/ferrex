package com.ferrex.android.core.search

import com.ferrex.android.core.api.safeNetworkMessage
import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.decodeDiscoverySupport
import com.ferrex.connectivity.discoveryCapabilities
import com.ferrex.android.core.api.mapSuccess
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException

interface MediaSearchTransport {
    suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> =
        ApiResult.ServerError("Connections unavailable")
    suspend fun relatedConnections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> =
        connections(scope, request)
    suspend fun connectionInterest(scope: ServerCacheScope, change: ConnectionInterest): ApiResult<ConnectionInterest> =
        ApiResult.ServerError("Connections unavailable")
    suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = ApiResult.ServerError("Discovery is unavailable")
    suspend fun readDiscovery(id: String): ApiResult<DiscoveryRunRecord> = ApiResult.ServerError("Discovery is unavailable")
    suspend fun cancelDiscovery(id: String): ApiResult<kotlinx.serialization.json.JsonObject> = ApiResult.ServerError("Discovery is unavailable")
    /** Shared phone and TV collection builder lifecycle. */
    suspend fun checkBuilder(scope: ServerCacheScope): ApiResult<Boolean> = ApiResult.ServerError("Collection builder unavailable")
    suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand): ApiResult<DiscoverySubmission> = ApiResult.ServerError("Discovery review is unavailable")
    suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> = ApiResult.ServerError("Discovery review is unavailable")
    suspend fun cancelReviewedDiscovery(scope: ServerCacheScope, proposalId: String): ApiResult<JsonObject> = ApiResult.ServerError("Discovery review is unavailable")
    suspend fun readConsidered(scope: ServerCacheScope, proposalId: String, cursor: String?, sort: DiscoveryConsideredSort): ApiResult<DiscoveryConsideredPage> = ApiResult.ServerError("Stored candidates are unavailable")
    suspend fun lookupConsidered(scope: ServerCacheScope, proposalId: String, mediaIds: List<SearchMediaId>): ApiResult<DiscoveryConsideredPage> = ApiResult.ServerError("Stored candidates are unavailable")
    val supportsGlobalSearch: Boolean get() = false
    suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> = ApiResult.ServerError("Global search is unavailable")
    suspend fun queryMedia(searchText: String, limit: Int = SearchLimits.DEFAULT): ApiResult<List<SearchMediaWithStatus>>
}

/** Captured bearer stays in memory and can never enter the review journal. */
class DiscoveryReviewCredentials(val bearer: String, val stillCurrent: () -> Boolean)

class OkHttpMediaSearchTransport(
    private val httpClient: OkHttpClient,
    private val serverConfig: ServerConfig,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val json: Json = SearchJson,
    private val captureReview: (ServerCacheScope) -> DiscoveryReviewCredentials? = { null },
) : MediaSearchTransport {
    private val reviewClient = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .authenticator(okhttp3.Authenticator.NONE).retryOnConnectionFailure(false)
        .callTimeout(25, java.util.concurrent.TimeUnit.SECONDS).build()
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
            return@withContext ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server URL"))
        } catch (e: IllegalStateException) {
            return@withContext ApiResult.NetworkError(safeNetworkMessage(e, "Server URL is not configured"))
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
            ApiResult.NetworkError(safeNetworkMessage(e, "Network unavailable"))
        } catch (e: IllegalArgumentException) {
            ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server URL"))
        } catch (e: IllegalStateException) {
            ApiResult.NetworkError(safeNetworkMessage(e, "Server URL is not configured"))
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
            return@withContext ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server URL"))
        } catch (e: IllegalStateException) {
            return@withContext ApiResult.NetworkError(safeNetworkMessage(e, "Server URL is not configured"))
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
            ApiResult.NetworkError(safeNetworkMessage(e, "Network unavailable"))
        } catch (e: IllegalArgumentException) {
            ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server URL"))
        } catch (e: IllegalStateException) {
            ApiResult.NetworkError(safeNetworkMessage(e, "Server URL is not configured"))
        }
    }

    override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = discoveryApi("/api/v1/discovery/runs", json.encodeToString(request))
    override suspend fun readDiscovery(id: String): ApiResult<DiscoveryRunRecord> = discoveryApi("/api/v1/discovery/proposals/$id", null)
    override suspend fun cancelDiscovery(id: String): ApiResult<kotlinx.serialization.json.JsonObject> = discoveryApi("/api/v1/discovery/proposals/$id/cancel", "{}")

    override suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> =
        scopedDiscoveryApi(scope, "/api/v1/discovery/connections", json.encodeToString(request), byteLimit = 1_048_576)

    override suspend fun relatedConnections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> =
        scopedDiscoveryApi(scope, "/api/v1/discovery/connections", json.encodeToString(request),
            query = mapOf("related" to "true"), byteLimit = 1_048_576)

    override suspend fun connectionInterest(scope: ServerCacheScope, change: ConnectionInterest): ApiResult<ConnectionInterest> =
        scopedDiscoveryApi(scope, "/api/v1/discovery/interests", json.encodeToString(change), byteLimit = 16_384)

    override suspend fun checkBuilder(scope: ServerCacheScope): ApiResult<Boolean> {
        val probe = discoveryCapabilities()
        return scopedDiscoveryApi(scope, probe.path, null, byteLimit = probe.maximumBytes.toInt()) { status, bytes ->
            try {
                ApiResult.Success(decodeDiscoverySupport(status.toUShort(), null, bytes))
            } catch (_: ResponseException) {
                ApiResult.ParseError("The server could not confirm builder availability.")
            }
        }
    }

    override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand): ApiResult<DiscoverySubmission> {
        try { command.validate() } catch (_: IllegalArgumentException) { return ApiResult.ParseError("Saved Discovery request is not supported. Check its result before continuing.") }
        return when (command.kind) {
            DiscoveryCommandKind.Discover, DiscoveryCommandKind.Refine -> {
                val path = if (command.kind == DiscoveryCommandKind.Discover) "/api/v1/discovery/runs" else "/api/v1/discovery/refinements"
                scopedDiscoveryApi<DiscoveryStartResponse>(scope, path, command.body).mapSuccess { DiscoverySubmission.Started(it) }
            }
        }
    }

    override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> =
        if (discoveryUuid(requestId)) scopedDiscoveryApi(scope, "/api/v1/discovery/requests/$requestId", null)
        else ApiResult.ParseError("Invalid Discovery request identity")

    override suspend fun cancelReviewedDiscovery(scope: ServerCacheScope, proposalId: String): ApiResult<JsonObject> =
        if (discoveryUuid(proposalId)) scopedDiscoveryApi(scope, "/api/v1/discovery/proposals/$proposalId/cancel", "{}")
        else ApiResult.ParseError("Invalid Discovery proposal identity")

    override suspend fun readConsidered(scope: ServerCacheScope, proposalId: String, cursor: String?, sort: DiscoveryConsideredSort): ApiResult<DiscoveryConsideredPage> {
        if (!discoveryUuid(proposalId) || cursor?.length?.let { it !in 1..4096 } == true) return ApiResult.ParseError("Invalid candidate page")
        return scopedDiscoveryApi(scope, "/api/v1/discovery/proposals/$proposalId/considered", null,
            mapOf("page_size" to CONSIDERED_PAGE_SIZE.toString(), "sort" to sort.name.lowercase(), "cursor" to cursor))
    }
    override suspend fun lookupConsidered(scope: ServerCacheScope, proposalId: String, mediaIds: List<SearchMediaId>): ApiResult<DiscoveryConsideredPage> {
        if (!discoveryUuid(proposalId) || mediaIds.size !in 1..CONSIDERED_PAGE_SIZE || mediaIds.distinct().size != mediaIds.size || mediaIds.any { !it.isDiscoveryWork() })
            return ApiResult.ParseError("Invalid added title identities")
        return scopedDiscoveryApi(scope, "/api/v1/discovery/proposals/$proposalId/considered:lookup", json.encodeToString(DiscoveryConsideredIdentitiesRequest(mediaIds)))
    }

    private suspend inline fun <reified T> scopedDiscoveryApi(
        scope: ServerCacheScope, path: String, body: String?, query: Map<String, String?> = emptyMap(),
        byteLimit: Int = 16 * 1024 * 1024,
        noinline decode: ((Int, ByteArray) -> ApiResult<T>)? = null,
    ): ApiResult<T> {
        val credentials = captureReview(scope) ?: return ApiResult.NetworkError("Reconnect to check your draft.")
        if (!credentials.stillCurrent()) return ApiResult.NetworkError("Library access changed.")
        // The journal uses the permanent server identity. A direct link routes
        // through an ephemeral HTTP base with a private path. Resolve once and
        // fence the entire request, including that path and any cursor.
        val origin = scope.canonicalServerUrl
        val base = runCatching { ServerConfig.transportUrl(origin) }.getOrNull()
            ?: return ApiResult.NetworkError("Reconnect to check your draft.")
        val target = try {
            (base.trimEnd('/') + path).toHttpUrl().newBuilder().apply {
                query.forEach { (key, value) -> if (value != null) addQueryParameter(key, value) }
            }.build()
        } catch (_: IllegalArgumentException) {
            return ApiResult.NetworkError("The collection server address is unavailable.")
        }
        val current = {
            credentials.stillCurrent() && (!ServerConfig.isDirect(origin) ||
                runCatching { ServerConfig.transportUrl(origin) == base }.getOrDefault(false))
        }
        val client = reviewClient.newBuilder().addNetworkInterceptor { chain ->
            if (!current() || chain.request().url != target)
                throw com.ferrex.android.core.api.RequestFenced("Collection draft access changed")
            chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
        }.build()
        return discoveryApi(path, body, target, client, current, byteLimit, decode)
    }

    private suspend inline fun <reified T> discoveryApi(path: String, body: String?, target: HttpUrl? = null, client: OkHttpClient = httpClient,
        crossinline admitted: () -> Boolean = { true },
        byteLimit: Int = 16 * 1024 * 1024,
        noinline decode: ((Int, ByteArray) -> ApiResult<T>)? = null): ApiResult<T> = withContext(ioDispatcher) {
        try {
            if (!admitted()) return@withContext ApiResult.NetworkError("Discovery authority changed")
            val builder = Request.Builder().url(target ?: (serverConfig.requireUrl() + path).toHttpUrl()).header("Accept", JSON_MIME)
            if (body == null) builder.get() else builder.post(body.toRequestBody(JSON_MEDIA_TYPE))
            client.newCall(builder.build()).execute().use { response ->
                val raw = response.body?.byteStream()?.use { stream ->
                    val bytes = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
                    while (true) { val n = stream.read(buffer); if (n < 0) break
                        require(bytes.size() + n <= byteLimit); bytes.write(buffer, 0, n) }
                    if (response.isSuccessful && decode != null) {
                        if (!admitted()) return@withContext ApiResult.NetworkError("Collection draft access changed")
                        return@withContext decode(response.code, bytes.toByteArray())
                    }
                    bytes.toString("UTF-8")
                }.orEmpty()
                if (!admitted()) return@withContext ApiResult.NetworkError("Discovery authority changed")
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
        catch (e: IOException) { ApiResult.NetworkError(safeNetworkMessage(e, "Network unavailable")) }
        catch (e: IllegalArgumentException) { ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server URL")) }
        catch (e: IllegalStateException) { ApiResult.NetworkError(safeNetworkMessage(e, "Server URL is not configured")) }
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
