package com.ferrex.android.core.collections

import com.ferrex.android.core.api.fenceDirectRequests
import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException

interface CollectionTransport : SharingTransport {
    suspend fun destinations(authority: CollectionAuthority): ApiResult<List<CollectionSummary>>
    suspend fun directory(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> = destinations(authority)
    suspend fun browseSnapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> = snapshot(authority, collectionId)
    suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot>
    suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse>
    suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse>
    suspend fun create(authority: CollectionAuthority, request: CollectionCreateRequest): ApiResult<CollectionCreateResponse> =
        ApiResult.HttpError(404, "Collection creation unavailable")
}

class OkHttpCollectionTransport(
    private val client: OkHttpClient,
    private val credentials: () -> CollectionCredentials?,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
) : CollectionTransport {
    override suspend fun destinations(authority: CollectionAuthority) = readDirectory(authority, manualOnly = true)
    override suspend fun directory(authority: CollectionAuthority) = readDirectory(authority, manualOnly = false)
    private suspend fun readDirectory(authority: CollectionAuthority, manualOnly: Boolean): ApiResult<List<CollectionSummary>> {
        val all = mutableListOf<CollectionSummary>()
        val cursors = mutableSetOf<String?>()
        var cursor: String? = null
        do {
            if (!cursors.add(cursor) || cursors.size > 100) return ApiResult.ParseError("Incomplete collection list")
            val suffix = cursor?.let { "&cursor=${encode(it)}" }.orEmpty()
            when (val result = execute<CollectionsPage>(authority, "/api/v1/collections?${if(manualOnly) "kind=manual&" else ""}limit=250$suffix")) {
                is ApiResult.Success -> {
                    all += result.data.collections
                    cursor = result.data.page.nextCursor
                    if (cursor == null && all.size != result.data.page.total) return ApiResult.ParseError("Incomplete collection list")
                }
                else -> return result.failure()
            }
        } while (cursor != null)
        if (all.map { it.identity.id }.distinct().size != all.size) return ApiResult.ParseError("Collection list changed; reload")
        // Save eligibility (owner, source, scope, archival) is decided by the shared controller.
        return ApiResult.Success(all)
    }

    /** mode=edit is essential: normal reads hide unavailable members and cannot establish absence. */
    override suspend fun snapshot(authority: CollectionAuthority, collectionId: String) = readSnapshot(authority, collectionId, "edit")
    override suspend fun browseSnapshot(authority: CollectionAuthority, collectionId: String) = readSnapshot(authority, collectionId, "normal")
    private suspend fun readSnapshot(authority: CollectionAuthority, collectionId: String, mode: String): ApiResult<CollectionSnapshot> {
        val all = mutableListOf<CollectionMember>()
        val cursors = mutableSetOf<String?>()
        var cursor: String? = null
        var revision: Long? = null
        var total: Int? = null
        do {
            if (!cursors.add(cursor) || cursors.size > 100) return ApiResult.ParseError("Incomplete membership read")
            val suffix = cursor?.let { "&cursor=${encode(it)}" }.orEmpty()
            when (val result = execute<CollectionItemsPage>(authority, "/api/v1/collections/${encode(collectionId)}/items?mode=$mode&limit=250$suffix")) {
                is ApiResult.Success -> {
                    val page = result.data
                    if (page.collectionId != collectionId || revision?.let { it != page.version.revision } == true || total?.let { it != page.page.total } == true) {
                        return ApiResult.ParseError("Membership changed during read; reload")
                    }
                    revision = page.version.revision
                    total = page.page.total
                    all += page.items
                    cursor = page.page.nextCursor
                }
                else -> return result.failure()
            }
        } while (cursor != null)
        if (all.size != total || all.map { it.itemKey }.distinct().size != all.size || all.any { it.itemKey != it.mediaId.itemKey }) {
            return ApiResult.ParseError("Incomplete or invalid membership read")
        }
        return ApiResult.Success(CollectionSnapshot(collectionId, all, requireNotNull(revision)))
    }
    override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest) =
        execute<CollectionAddResponse>(authority, "/api/v1/collections/${encode(collectionId)}/items:manual-add", json.encodeToString(request))
    override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest) =
        execute<CollectionRemoveResponse>(authority, "/api/v1/collections/${encode(collectionId)}/items:manual-remove", json.encodeToString(request))
    override suspend fun create(authority: CollectionAuthority, request: CollectionCreateRequest) =
        execute<CollectionCreateResponse>(authority, "/api/v1/collections/manual:create-once", json.encodeToString(request))

    override suspend fun visibility(authority: CollectionAuthority, target: SharingTarget) =
        execute<SharingSettings>(authority, target.path())

    override suspend fun people(authority: CollectionAuthority) =
        execute<List<SharingPerson>>(authority, "/api/v1/sharing/users")

    override suspend fun saveVisibility(authority: CollectionAuthority, target: SharingTarget, change: SharingChange) =
        execute<SharingSettings>(authority, target.path(), json.encodeToString(change), replace = true)

    private suspend inline fun <reified T> execute(authority: CollectionAuthority, path: String, body: String? = null,
                                                  replace: Boolean = false): ApiResult<T> = withContext(dispatcher) {
        val captured = credentials()?.takeIf { it.authority == authority }
            ?: return@withContext ApiResult.HttpError(401, "Session changed")
        val client = this@OkHttpCollectionTransport.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        try {
            val builder = Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + path)
                .header("Accept", "application/json").header("Authorization", "Bearer ${captured.accessToken}")
            builder.header("Cache-Control", "no-store")
            if (body == null) builder.get()
            else builder.method(if (replace) "PUT" else "POST", body.toRequestBody("application/json; charset=utf-8".toMediaType()))
            client.newCall(builder.build()).execute().use { response ->
                if (!response.isSuccessful) return@withContext ApiResult.HttpError(response.code, "HTTP ${response.code}")
                if (credentials()?.authority != authority) return@withContext ApiResult.HttpError(401, "Session changed")
                val text = response.body?.string().orEmpty()
                if (text.isBlank()) return@withContext ApiResult.EmptyBody
                val envelope = json.decodeFromString<ApiEnvelope<T>>(text)
                if (envelope.status != null && envelope.status != "success") return@withContext ApiResult.ServerError("Server rejected response")
                val data = envelope.data ?: return@withContext ApiResult.ParseError("Response did not include data")
                ApiResult.Success(data)
            }
        } catch (e: IOException) { ApiResult.NetworkError("Connection interrupted") }
        catch (e: IllegalArgumentException) { ApiResult.ParseError("Response or URL was not understood") }
    }
    private fun encode(value: String) = java.net.URLEncoder.encode(value, "UTF-8")
    companion object { private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false } }
}

internal fun ApiResult<*>.failure(): ApiResult<Nothing> = when (this) {
    is ApiResult.Success -> error("Expected failure")
    is ApiResult.HttpError -> this
    is ApiResult.ServerError -> this
    ApiResult.EmptyBody -> ApiResult.EmptyBody
    is ApiResult.ParseError -> this
    is ApiResult.NetworkError -> this
}
