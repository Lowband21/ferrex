package com.ferrex.android.core.collections

import com.ferrex.android.core.api.fenceDirectRequests
import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.home.HomeJsonBounds
import com.ferrex.android.core.image.*
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Presentation only: never a canonical reference, executable detail, or membership change. */
@Serializable
data class CollectionCardSummary(
    val media_id: CollectionMediaId,
    val library_id: String? = null,
    val summary: CardSummaryFacts? = null,
) {
    fun card(backdropSize: BackdropImageSize?): LibraryMediaCard? {
        val facts = summary ?: return null
        val owner = library_id ?: return null
        return LibraryMediaCard(media_id.itemKey, facts.title, facts.year?.toString().orEmpty(), "",
            MediaRouteArgs(BrowseMediaType.fromApi(media_id.kind), media_id.id, owner, BrowseSourceSurface.LibraryGrid),
            facts.poster_iid?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }, null, null,
            backdropKey = facts.backdrop_iid?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop, backdropSize) })
    }
    fun presentation() = summary?.let {
        BrowseMediaPresentation(
            year = it.year?.toString(), synopsis = it.synopsis?.boundedSynopsis(),
            availableSeasons = it.available_seasons, numberOfSeasons = it.number_of_seasons,
            video = it.facts,
        )
    }
}

@Serializable
data class CardSummaryFacts(
    val title: String, val year: Int? = null, val synopsis: String? = null,
    val poster_iid: String? = null, val backdrop_iid: String? = null,
    val available_seasons: Int? = null, val number_of_seasons: Int? = null,
    val facts: BrowseVideoFacts? = null,
)
@Serializable private data class CardSummaryRequest(val schema_version: Int = 1, val request_id: String,
    val media_ids: List<CollectionMediaId>, val expected: LibraryIndexStamp? = null)
@Serializable private data class CardSummaryResponse(val schema_version: Int, val request_id: String,
    val stamp: LibraryIndexStamp, val items: List<CollectionCardSummary>)

internal class CollectionCardSummaryReader(
    client: OkHttpClient,
    private val credentials: () -> CollectionCredentials?,
    private val dispatcher: CoroutineDispatcher,
) {
    private val client = client.newBuilder().authenticator(Authenticator.NONE).retryOnConnectionFailure(false)
        .followRedirects(false).followSslRedirects(false).callTimeout(5, TimeUnit.SECONDS).build()
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private var supportedAuthority: CollectionAuthority? = null

    suspend fun resolve(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> = withContext(dispatcher) {
        if (ids.isEmpty() || ids.size > 50 || ids.distinct().size != ids.size || ids.any { it.kind !in setOf("movie", "series") })
            return@withContext ApiResult.ParseError("Invalid card summary request")
        val captured = credentials()?.takeIf { it.authority == authority }
            ?: return@withContext ApiResult.HttpError(401, "Session changed")
        val client = this@CollectionCardSummaryReader.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        val grant = ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)
            ?.takeIf { it.cacheKey == authority.contentAccessKey && ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch }
            ?: return@withContext ApiResult.HttpError(403, "Content access changed")
        fun current() = credentials()?.authority == authority && ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)?.cacheKey == grant.cacheKey &&
            ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch
        suspend fun read(path: String, body: String?, maximum: Int): String {
            check(current())
            currentCoroutineContext().ensureActive()
            val builder = Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + path)
                .header("Authorization", "Bearer ${captured.accessToken}").header("Accept", "application/json")
            if (body == null) builder.get() else builder.post(body.toRequestBody("application/json".toMediaType()))
            return suspendCancellableCoroutine { continuation ->
                val call = client.newCall(builder.build())
                continuation.invokeOnCancellation { call.cancel() }
                call.enqueue(object : Callback {
                    override fun onFailure(call: Call, e: java.io.IOException) {
                        if (continuation.isActive) continuation.resumeWithException(e)
                    }
                    override fun onResponse(call: Call, response: Response) {
                        try {
                            val text = response.use {
                                if (!it.isSuccessful) throw CardReadFailure(it.code)
                                val source = requireNotNull(it.body).source()
                                source.request(maximum.toLong() + 1)
                                require(source.buffer.size <= maximum)
                                val value = source.readUtf8()
                                HomeJsonBounds.check(value, maxArray = 50)
                                check(current())
                                value
                            }
                            if (continuation.isActive) continuation.resume(text)
                        } catch (e: Exception) {
                            if (continuation.isActive) continuation.resumeWithException(e)
                        }
                    }
                })
            }
        }
        try {
            if (supportedAuthority != authority) {
                val capability = json.parseToJsonElement(read("/api/v1/libraries/indices/capabilities", null, 65536)).jsonObject
                    .getValue("data").jsonObject
                require(capability.getValue("schema_version").jsonPrimitive.int == 1)
                if (capability["card_summaries_v1"]?.jsonPrimitive?.booleanOrNull != true)
                    return@withContext ApiResult.HttpError(501, "Card summaries are unavailable on this server")
                supportedAuthority = authority
            }
            val request = CardSummaryRequest(request_id = UUID.randomUUID().toString(), media_ids = ids)
            val envelope = json.parseToJsonElement(read("/api/v1/media/cards:resolve", json.encodeToString(request), 256 * 1024)).jsonObject
            val response = json.decodeFromJsonElement<CardSummaryResponse>(envelope.getValue("data"))
            val stamp = response.stamp
            require(response.schema_version == 1 && response.request_id == request.request_id && response.items.map { it.media_id } == ids)
            require(stamp.account_id == grant.accountId && stamp.server_id == grant.serverId && stamp.policy_revision == grant.policyRevision &&
                stamp.corpus_revision == grant.corpusRevision && stamp.catalog_sequence >= 0 && stamp.watch_sequence >= 0)
            response.items.forEach { item ->
                require((item.library_id == null) == (item.summary == null))
                if (item.library_id != null) require(item.library_id in grant.permittedLibraryIds)
                item.summary?.let { summary ->
                    require(summary.title.length <= 8192 && summary.synopsis?.let { it.codePointCount(0, it.length) <= 200 } != false)
                    listOfNotNull(summary.poster_iid, summary.backdrop_iid).forEach { require(UUID.fromString(it).toString() == it && UUID.fromString(it) != UUID(0, 0)) }
                }
            }
            if (current()) ApiResult.Success(response.items) else ApiResult.HttpError(401, "Session changed")
        } catch (e: CancellationException) { throw e }
        catch (e: CardReadFailure) { ApiResult.HttpError(e.status, "Card summary request failed") }
        catch (e: java.io.IOException) { ApiResult.NetworkError("Card summaries could not be loaded. Retry the collection.") }
        catch (e: IllegalArgumentException) { ApiResult.ParseError("Card summary response did not match the current request") }
        catch (e: IllegalStateException) { ApiResult.ParseError("Card summary authority changed") }
    }
    private class CardReadFailure(val status: Int) : RuntimeException()
}
