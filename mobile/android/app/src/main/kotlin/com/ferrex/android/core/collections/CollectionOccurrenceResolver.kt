package com.ferrex.android.core.collections

import com.ferrex.android.core.api.fenceDirectRequests
import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.MediaType.Companion.toMediaType
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.util.UUID

/** One deliberate occurrence action. Rendering never calls this service. */
interface CollectionOccurrenceResolver {
    suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> =
        ApiResult.NetworkError("Card summaries are unavailable")
    suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult>
}

class OkHttpCollectionOccurrenceResolver(
    client: OkHttpClient,
    private val credentials: () -> CollectionCredentials?,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
) : CollectionOccurrenceResolver {
    private val client = client.newBuilder().authenticator(okhttp3.Authenticator.NONE)
        .retryOnConnectionFailure(false).followRedirects(false).followSslRedirects(false).build()

    private val cardReader = CollectionCardSummaryReader(client, credentials, dispatcher)
    override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>) = cardReader.resolve(authority, ids)

    override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> = withContext(dispatcher) {
        val captured = credentials()?.takeIf { it.authority == authority }
            ?: return@withContext ApiResult.HttpError(401, "Session changed")
        val client = this@OkHttpCollectionOccurrenceResolver.client.fenceDirectRequests(authority.serverUrl) { credentials()?.let { it.authority == authority && it.accessToken == captured.accessToken } == true }
        val grant = ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)
            ?.takeIf { it.cacheKey == authority.contentAccessKey && ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch }
            ?: return@withContext ApiResult.HttpError(403, "Content access changed")
        fun current() = credentials()?.authority == authority && ContentAccessAuthority.snapshot(authority.serverUrl, authority.userId)?.cacheKey == grant.cacheKey &&
            ContentAccessAuthority.state.value.epoch == authority.contentAccessEpoch
        val expected = buildJsonObject {
            put("account_id", grant.accountId); put("server_id", grant.serverId)
            put("policy_revision", grant.policyRevision); put("corpus_revision", grant.corpusRevision)
        }
        val requestId = UUID.randomUUID().toString()
        val body = buildJsonObject {
            put("schema_version", 1); put("request_id", requestId); put("expected", expected)
            putJsonArray("media_ids") { add(buildJsonObject { put(id.kind.replaceFirstChar(Char::uppercase), id.id) }) }
        }.toString()
        try {
            if (!current()) return@withContext ApiResult.HttpError(401, "Session changed")
            val request = Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + "/api/v1/media/references:resolve")
                .header("Authorization", "Bearer ${captured.accessToken}").header("Accept", "application/json")
                .post(body.toRequestBody("application/json".toMediaType())).build()
            val bytes = client.newCall(request).execute().use { response ->
                if (!response.isSuccessful) return@withContext ApiResult.HttpError(response.code, "HTTP ${response.code}")
                response.body?.byteStream()?.use { stream ->
                    val out = ByteArrayOutputStream(); val buffer = ByteArray(16 * 1024)
                    while (true) {
                        val count = stream.read(buffer); if (count < 0) break
                        if (out.size() + count > 32 * 1024 * 1024) return@withContext ApiResult.ParseError("Metadata response exceeded its bound")
                        out.write(buffer, 0, count)
                    }
                    out.toByteArray()
                } ?: return@withContext ApiResult.EmptyBody
            }
            if (!current()) return@withContext ApiResult.HttpError(401, "Session changed")
            val envelope = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
            val response = envelope["data"]?.jsonObject ?: return@withContext ApiResult.ParseError("Metadata response missing")
            if (response["schema_version"]?.jsonPrimitive?.intOrNull != 1 || response.text("request_id") != requestId || response["authority"] != expected)
                return@withContext ApiResult.ParseError("Metadata request or authority did not match")
            val items = response["items"]?.jsonArray ?: return@withContext ApiResult.ParseError("Metadata identities missing")
            if (items.size != 1) return@withContext ApiResult.ParseError("Metadata identity count did not match")
            val item = items.single().jsonObject
            val expectedId = buildJsonObject { put(id.kind.replaceFirstChar(Char::uppercase), id.id) }
            if (item["media_id"] != expectedId) return@withContext ApiResult.ParseError("Metadata identity did not match")
            val owner = item.text("library_id")
            val variant = item["reference"] as? JsonObject
            if (owner == null && (variant == null || variant.isEmpty())) return@withContext ApiResult.HttpError(404, "This media is unavailable")
            if (owner !in grant.permittedLibraryIds || variant?.size != 1) return@withContext ApiResult.ParseError("Metadata owner did not match")
            val media = variant[id.kind.replaceFirstChar(Char::uppercase)] as? JsonObject
                ?: return@withContext ApiResult.ParseError("Metadata type did not match")
            if (media.text("id") != id.id || media.text("library_id") != owner) return@withContext ApiResult.ParseError("Metadata reference did not match")
            val route = MediaRouteArgs(BrowseMediaType.fromApi(id.kind), id.id, owner, BrowseSourceSurface.LibraryGrid)
            val result = when (id.kind) {
                "movie" -> DetailLoadResult.Movie(route, media.movieDetail(requireNotNull(owner)))
                "series", "season", "episode" -> {
                    val seriesId = if(id.kind == "series") id.id else media.text("series_id")
                        ?: return@withContext ApiResult.ParseError("Media parent series is missing")
                    UUID.fromString(seriesId)
                    // The existing series bundle is the canonical episode/season source for Play.
                    if (!current()) return@withContext ApiResult.HttpError(401, "Session changed")
                    val bundleRequest = Request.Builder().url(ServerConfig.transportUrl(authority.serverUrl) + OkHttpLibrarySyncTransport.Routes.seriesBundlesFetch(requireNotNull(owner)))
                        .header("Authorization", "Bearer ${captured.accessToken}").header("Accept", "application/x-flatbuffers")
                        .post(LibraryFlatBuffers.buildSeriesBundleFetchRequest(listOf(seriesId)).toRequestBody("application/x-flatbuffers".toMediaType())).build()
                    val bundleBytes = client.newCall(bundleRequest).execute().use { reply ->
                        if (!reply.isSuccessful) return@withContext ApiResult.HttpError(reply.code, "Couldn't load series episodes")
                        val source = reply.body?.source() ?: return@withContext ApiResult.EmptyBody
                        source.request(32L * 1024 * 1024 + 1)
                        if (source.buffer.size > 32L * 1024 * 1024) return@withContext ApiResult.ParseError("Series bundle exceeded its bound")
                        source.readByteArray()
                    }
                    if (!current()) return@withContext ApiResult.HttpError(401, "Session changed")
                    val bundles = LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(bundleBytes), seriesId).getOrThrow()
                    val library = CachedSeriesLibrary(LibraryInfo(owner, "", LibraryKind.Series), SeriesLibraryAccessor(bundles))
                    val detail = DetailCache.resolve(LibraryRepositoryState(seriesLibraries = listOf(library)), route)
                    val actualOwner = when(detail) {
                        is DetailLoadResult.Series -> detail.detail.series.libraryId
                        is DetailLoadResult.Season -> detail.series?.libraryId
                        is DetailLoadResult.Episode -> detail.detail.libraryId
                        else -> null
                    }
                    if (detail !is DetailLoadResult.Missing && actualOwner != owner) return@withContext ApiResult.ParseError("Series bundle owner did not match")
                    detail
                }
                else -> return@withContext ApiResult.ParseError("This media type is not supported on this surface")
            }
            if (!current()) ApiResult.HttpError(401, "Session changed") else ApiResult.Success(result)
        } catch (e: IOException) {
            ApiResult.NetworkError("Couldn't load media. Check the connection and Retry.")
        } catch (e: IllegalArgumentException) {
            ApiResult.ParseError("Couldn't read media metadata")
        } catch (e: IllegalStateException) {
            ApiResult.ParseError("Couldn't read media metadata")
        }
    }
}

private fun JsonObject.text(key: String) = (get(key) as? JsonPrimitive)?.contentOrNull?.trim()?.takeIf(String::isNotEmpty)
private fun JsonObject.number(key: String) = (get(key) as? JsonPrimitive)?.longOrNull
private fun JsonObject.objects(key: String) = (get(key) as? JsonArray).orEmpty().mapNotNull { it as? JsonObject }
private fun JsonObject.profile() = DetailProfileImageSet(text("image_id")?.let { ImageRequestKey(it, BrowseImageCategory.Profile) }, text("profile_path"))
private fun JsonObject.related(key: String) = objects(key).map { DetailRelatedMediaRef(it.number("tmdb_id"), it.text("title")) }
private fun JsonObject.movieDetail(owner: String): MovieDetail {
    val details = getValue("details").jsonObject
    val file = getValue("file").jsonObject
    require(file.text("library_id") == owner)
    require(file["media_id"] == buildJsonObject { put("Movie", requireNotNull(text("id"))) })
    return MovieDetail(
        id = requireNotNull(text("id")), libraryId = owner, title = requireNotNull(text("title")),
        overview = details.text("overview"), releaseDate = details.text("release_date"), runtimeMinutes = details.number("runtime")?.toInt()?.takeIf { it > 0 },
        voteAverage = (details["vote_average"] as? JsonPrimitive)?.floatOrNull, voteCount = details.number("vote_count")?.coerceAtMost(Int.MAX_VALUE.toLong())?.toInt(),
        contentRating = details.text("content_rating"), genres = details.objects("genres").mapNotNull { it.text("name") },
        tagline = details.text("tagline"), status = details.text("status"), tmdbId = number("tmdb_id"), fileId = file.text("id"), fileName = file.text("filename"),
        images = DetailImageSet(details.text("primary_poster_iid")?.let { ImageRequestKey(it, BrowseImageCategory.Poster) },
            details.text("primary_backdrop_iid")?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop) },
            posterFallbackPath = details.text("poster_path"), backdropFallbackPath = details.text("backdrop_path")),
        cast = details.objects("cast").map { DetailCastCredit(it.number("id"), it.text("person_id"), it.text("credit_id"), it.number("cast_id"),
            it.text("name").orEmpty(), it.text("original_name"), it.text("character"), it.number("order")?.toInt() ?: 0, it.number("gender")?.toInt(), it.text("known_for_department"), it.profile()) },
        crew = details.objects("crew").map { DetailCrewCredit(it.number("id"), it.text("person_id"), it.text("credit_id"), it.text("name").orEmpty(), it.text("job").orEmpty(),
            it.text("department").orEmpty(), it.number("gender")?.toInt(), it.text("known_for_department"), it.text("original_name"), it.profile()) },
        recommendations = details.related("recommendations"), similar = details.related("similar"),
    )
}
