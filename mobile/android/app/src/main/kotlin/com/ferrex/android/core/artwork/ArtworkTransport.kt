package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.fenceDirectRequests
import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import com.ferrex.android.core.collections.CollectionCardSummaryReader
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.search.GlobalSearchRequest
import com.ferrex.android.core.search.GlobalSearchResponse
import com.ferrex.android.core.search.OkHttpMediaSearchTransport
import com.ferrex.android.core.search.SearchMediaId
import com.ferrex.android.core.search.SearchMediaType
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.util.UUID
import kotlin.coroutines.resume

interface ArtworkTransport {
    suspend fun candidates(authority: CollectionAuthority, slot: ArtworkSlot, query: String): ApiResult<ArtworkCandidatePage> = ApiResult.ServerError("Artwork search is unavailable")
    suspend fun capabilities(authority: CollectionAuthority): ApiResult<ArtworkCapabilities> = when(val result = supported(authority)) {
        is ApiResult.Success -> ApiResult.Success(ArtworkCapabilities(result.data))
        else -> result.failure()
    }
    suspend fun supported(authority: CollectionAuthority): ApiResult<Boolean>
    suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity): ApiResult<ArtworkPresentation>
    suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation>
    suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload>
    suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit>
}
/** Uses the same ephemeral account/grant capture as collection writes, with response fencing too. */
class OkHttpArtworkTransport(client: OkHttpClient, private val credentials: () -> CollectionCredentials?) : ArtworkTransport {
    private val client = client.newBuilder().cache(null).authenticator(Authenticator.NONE).proxyAuthenticator(Authenticator.NONE)
        .followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false).build()
    private val candidateReads = Mutex()
    private val summaries = CollectionCardSummaryReader(this.client, credentials, Dispatchers.IO)
    override suspend fun candidates(authority: CollectionAuthority, slot: ArtworkSlot, query: String): ApiResult<ArtworkCandidatePage> = candidateReads.withLock {
        if (query.isBlank() || query.codePointCount(0, query.length) > ArtworkSearchLimits.QUERY)
            return@withLock ApiResult.ParseError("Invalid artwork query")
        val captured = credentials()?.takeIf { it.authority == authority } ?: return@withLock ApiResult.HttpError(401, "Session changed")
        val client = this@OkHttpArtworkTransport.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        val grant = ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)?.takeIf {
            it.cacheKey == authority.contentAccessKey && ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch
        } ?: return@withLock ApiResult.HttpError(403, "Content access changed")
        val scope = ServerCacheScope.from(authority.serverUrl, authority.userId)
        fun current() = credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true &&
            ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)?.cacheKey == grant.cacheKey &&
            ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch
        val route = runCatching { ServerConfig.transportUrl(authority.serverUrl) }.getOrNull()
            ?: return@withLock ApiResult.NetworkError("Connection is unavailable")
        val request = Request.Builder().url(route + OkHttpMediaSearchTransport.Routes.GLOBAL_SEARCH)
            .header("Authorization", "Bearer ${captured.accessToken}").header("Accept", "application/json").header("Cache-Control", "no-store")
            .post(artworkJson.encodeToString(GlobalSearchRequest(query.trim(), fields = listOf("title"), pageSize = ArtworkSearchLimits.GROUPS)).toRequestBody("application/json".toMediaType())).build()
        val origin = request.url
        val bound = client.newBuilder().callTimeout(25, java.util.concurrent.TimeUnit.SECONDS).addNetworkInterceptor { chain ->
            val target = chain.request().url
            if (!current() || target.scheme != origin.scheme || target.host != origin.host || target.port != origin.port) throw com.ferrex.android.core.api.RequestFenced("Artwork authority changed")
            chain.proceed(chain.request())
        }.build()
        val page = readCandidatePage(bound, request, ::current)
        if (page is ApiResult.HttpError && page.code == 403) ContentAccessAuthority.stale(scope)
        if (page !is ApiResult.Success) return@withLock page.failure()
        if (!current()) return@withLock ApiResult.HttpError(401, "Session changed")
        if (page.data.policyRevision != grant.policyRevision) {
            if (page.data.policyRevision > grant.policyRevision) ContentAccessAuthority.stale(scope)
            return@withLock ApiResult.HttpError(403, "Content access changed")
        }
        try {
            fun uuid(value: String) { require(UUID.fromString(value).toString() == value && UUID.fromString(value) != UUID(0, 0)) }
            fun card(card: com.ferrex.android.core.search.GlobalSearchCard) {
                uuid(card.mediaId.id); uuid(card.libraryId)
                require(card.libraryId in grant.permittedLibraryIds && card.title.length <= 8192)
                card.posterIid?.let(::uuid)
            }
            require(page.data.groups.size <= ArtworkSearchLimits.GROUPS)
            page.data.groups.forEach { group ->
                card(group.card)
                require(group.card.mediaId.type in setOf(SearchMediaType.Movie, SearchMediaType.Series))
                require(group.episodes.size <= 8 && (group.card.mediaId.type == SearchMediaType.Series || group.episodes.isEmpty()))
                group.episodes.forEach { episode -> card(episode.card); require(episode.card.mediaId.type == SearchMediaType.Episode && episode.card.libraryId == group.card.libraryId) }
            }
            val ids = page.data.groups.map { CollectionMediaId(it.card.mediaId.type.routeSegment, it.card.mediaId.id) }.distinct()
            val parents = if (ids.isEmpty()) ApiResult.Success(emptyList()) else summaries.resolve(authority, ids)
            currentCoroutineContext().ensureActive()
            if (parents is ApiResult.HttpError && parents.code == 403) ContentAccessAuthority.stale(scope)
            if (parents !is ApiResult.Success) return@withLock parents.failure()
            if (!current()) return@withLock ApiResult.HttpError(401, "Session changed")
            val choices = buildList {
                parents.data.forEach { item ->
                    val facts = item.summary ?: return@forEach
                    val library = item.library_id ?: return@forEach
                    val media = SearchMediaId(if (item.media_id.kind == "movie") SearchMediaType.Movie else SearchMediaType.Series, item.media_id.id)
                    if (slot != ArtworkSlot.Backdrop) facts.poster_iid?.let { add(ArtworkChoice(facts.title, ImageRequestKey(it, BrowseImageCategory.Poster), media, library)) }
                    if (slot != ArtworkSlot.Poster) facts.backdrop_iid?.let { add(ArtworkChoice(facts.title, ImageRequestKey(it, BrowseImageCategory.Backdrop), media, library)) }
                }
                if (slot == ArtworkSlot.Thumbnail) page.data.groups.forEach { group -> group.episodes.forEach { episode ->
                    episode.card.posterIid?.let { add(ArtworkChoice("${group.card.title} — ${episode.card.title}", ImageRequestKey(it, BrowseImageCategory.Episode), episode.card.mediaId, episode.card.libraryId)) }
                } }
            }.distinctBy { it.key.iid }
            ApiResult.Success(ArtworkCandidatePage(choices.take(ArtworkSearchLimits.CHOICES), page.data.nextCursor != null || choices.size > ArtworkSearchLimits.CHOICES))
        } catch (_: IllegalArgumentException) { ApiResult.ParseError("Artwork search did not match the current request") }
    }
    /** Unlike a canceled blocking execute(), canceling the query closes its actual HTTP call. */
    private suspend fun readCandidatePage(client: OkHttpClient, request: Request, current: () -> Boolean): ApiResult<GlobalSearchResponse> = suspendCancellableCoroutine { continuation ->
        val call = client.newCall(request)
        continuation.invokeOnCancellation { call.cancel() }
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) { if (continuation.isActive) continuation.resume(ApiResult.NetworkError("Artwork search interrupted")) }
            override fun onResponse(call: Call, response: Response) {
                val result = response.use {
                    try {
                        if (!current()) ApiResult.HttpError(401, "Session changed")
                        else if (!it.isSuccessful) ApiResult.HttpError(it.code, "HTTP ${it.code}")
                        else {
                            val source = requireNotNull(it.body).source()
                            source.request(8L * 1024 * 1024 + 1)
                            require(source.buffer.size <= 8L * 1024 * 1024)
                            val envelope = artworkJson.decodeFromString<ApiEnvelope<GlobalSearchResponse>>(source.readUtf8())
                            require(envelope.status == null || envelope.status == "success")
                            if (!current()) ApiResult.HttpError(401, "Session changed") else envelope.data?.let { data -> ApiResult.Success(data) } ?: ApiResult.ParseError("Artwork search incomplete")
                        }
                    } catch (_: IOException) { ApiResult.NetworkError("Artwork search interrupted") }
                    catch (_: IllegalArgumentException) { ApiResult.ParseError("Artwork search response not understood") }
                }
                if (continuation.isActive) continuation.resume(result)
            }
        })
    }
    override suspend fun supported(authority: CollectionAuthority): ApiResult<Boolean> = when(val r = capabilities(authority)) {
        is ApiResult.Success -> ApiResult.Success(r.data.supported)
        else -> r.failure()
    }
    override suspend fun capabilities(authority: CollectionAuthority): ApiResult<ArtworkCapabilities> = when(val r = execute<JsonObject>(authority, "/api/v1/native-capabilities")) {
        is ApiResult.Success -> {
            val artwork = r.data["artwork"] as? JsonObject
            ApiResult.Success(ArtworkCapabilities(artwork?.get("version")?.jsonPrimitive?.intOrNull == 1,
                artwork?.get("source_metadata_version")?.jsonPrimitive?.intOrNull))
        }
        is ApiResult.HttpError -> if (r.code == 404) ApiResult.Success(ArtworkCapabilities(false)) else r.failure()
        else -> r.failure()
    }
    override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity) = execute<ArtworkPresentation>(authority, path(entity))
    override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand) =
        execute<ArtworkPresentation>(authority, path(entity), "PUT", artworkJson.encodeToString(command).toRequestBody("application/json".toMediaType()))
    override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload> {
        require(bytes.size in 1..8 * 1024 * 1024); require(java.util.UUID.fromString(id).toString() == id)
        require(mime in setOf("image/jpeg", "image/png", "image/webp"))
        return execute(authority, "/api/v1/artwork/uploads/$id", "POST", bytes.toRequestBody(mime.toMediaType()))
    }
    override suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit> = withContext(Dispatchers.IO) {
        val captured = credentials()?.takeIf { it.authority == authority } ?: return@withContext ApiResult.HttpError(401, "Session changed")
        val client = this@OkHttpArtworkTransport.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        try {
            client.newCall(Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + "/api/v1/artwork/uploads/$id")
                .header("Authorization", "Bearer ${captured.accessToken}").delete().build()).execute().use {
                if (credentials()?.authority != authority) ApiResult.HttpError(401, "Session changed")
                else if (it.isSuccessful || it.code == 404) ApiResult.Success(Unit) else ApiResult.HttpError(it.code, "HTTP ${it.code}")
            }
        } catch (_: IOException) { ApiResult.NetworkError("Connection interrupted") }
    }
    private fun path(entity: ArtworkEntity) = "/api/v1/artwork/${entity.kind}/${entity.id}"
    private suspend inline fun <reified T> execute(authority: CollectionAuthority, path: String, method: String = "GET", body: RequestBody? = null): ApiResult<T> = withContext(Dispatchers.IO) {
        val captured = credentials()?.takeIf { it.authority == authority } ?: return@withContext ApiResult.HttpError(401, "Session changed")
        val client = this@OkHttpArtworkTransport.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        try {
            client.newCall(Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + path).method(method, body)
                .header("Accept", "application/json").header("Cache-Control", "no-store").header("Authorization", "Bearer ${captured.accessToken}").build()).execute().use {
                if (credentials()?.authority != authority) return@withContext ApiResult.HttpError(401, "Session changed")
                if (!it.isSuccessful) return@withContext ApiResult.HttpError(it.code, "HTTP ${it.code}")
                val envelope = artworkJson.decodeFromString<ApiEnvelope<T>>(it.body?.string().orEmpty())
                envelope.data?.let { data -> ApiResult.Success(data) } ?: ApiResult.ParseError("Artwork response incomplete")
            }
        } catch (_: IOException) { ApiResult.NetworkError("Connection interrupted") }
        catch (_: IllegalArgumentException) { ApiResult.ParseError("Artwork response not understood") }
    }
}
private fun ApiResult<*>.failure(): ApiResult<Nothing> = when(this) {
    is ApiResult.Success -> error("Expected failure"); is ApiResult.HttpError -> this; is ApiResult.NetworkError -> this
    is ApiResult.ParseError -> this; is ApiResult.ServerError -> this; ApiResult.EmptyBody -> ApiResult.EmptyBody
}
