package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.put

/** Choices can lead only to another read or to the existing, authorized detail route. */
@Serializable
data class ConnectionPage(
    val title: String,
    val detail: String,
    val actions: List<ConnectionAction>,
    val groups: List<ConnectionGroup>,
    @SerialName("search_hint") val searchHint: String? = null,
    val notice: String? = null,
    val coverage: ConnectionCoverage,
    val authority: ConnectionAuthority,
)

@Serializable
data class ConnectionCoverage(
    val movies: Int,
    @SerialName("movies_with_credits") val filmsWithCredits: Int,
    val episodes: Int,
    @SerialName("episodes_with_credits") val episodesWithCredits: Int,
    @SerialName("episodes_with_guests") val guests: Int,
    val series: Int,
    @SerialName("series_with_credits") val seriesWithCredits: Int,
)

@Serializable
data class ConnectionAction(val label: String, val request: JsonObject)

@Serializable
data class ConnectionAuthority(
    @SerialName("account_id") val account: String,
    @SerialName("server_id") val server: String,
    @SerialName("policy_revision") val policy: Long,
    @SerialName("corpus_revision") val corpus: Long,
)

internal fun ContentAccessSnapshot.connectionAuthority() =
    ConnectionAuthority(accountId, serverId, policyRevision, corpusRevision)

@Serializable
data class ConnectionInterest(val topic: String, val follow: Boolean, val expected: ConnectionAuthority)

@Serializable
data class ConnectionGroup(
    val kind: String,
    val title: String,
    val detail: String,
    val items: List<ConnectionCard>,
    val actions: List<ConnectionAction>,
    val interest: ConnectionInterest? = null,
)

@Serializable
data class ConnectionCard(
    val title: String,
    val subtitle: String,
    val reasons: List<String>,
    val open: ConnectionLink? = null,
    val actions: List<ConnectionAction>,
)

@Serializable
data class ConnectionLink(
    @SerialName("media_id") val id: SearchMediaId,
    @SerialName("library_id") val library: String,
    @SerialName("series_id") val series: String? = null,
    @SerialName("season_id") val season: String? = null,
    @SerialName("poster_iid") val poster: String? = null,
) {
    fun route(): MediaRouteArgs? {
        if (!discoveryUuid(id.id) || !discoveryUuid(library)) return null
        if (id.type == SearchMediaType.Season) return null
        if (id.type == SearchMediaType.Episode &&
            (series == null || season == null || !discoveryUuid(series) || !discoveryUuid(season))) return null
        return MediaRouteArgs(
            BrowseMediaType.fromApi(id.type.routeSegment), id.id, library, BrowseSourceSurface.LibraryGrid,
            seriesId = when (id.type) {
                SearchMediaType.Series -> id.id
                SearchMediaType.Episode -> series
                else -> null
            },
            selectedSeasonId = season.takeIf { id.type == SearchMediaType.Episode },
        )
    }

    fun art(): ImageRequestKey? = poster?.takeIf(::discoveryUuid)?.let {
        ImageRequestKey(it, if (id.type == SearchMediaType.Episode) BrowseImageCategory.Episode else BrowseImageCategory.Poster)
    }
}

internal fun connectionOrigin(route: MediaRouteArgs?, collection: String?): JsonObject? {
    val source = if (route == null) {
        val id = collection?.takeIf(::discoveryUuid) ?: return null
        buildJsonObject { put("collection", id) }
    } else {
        val (kind, id) = when (route.mediaType) {
            BrowseMediaType.Unknown -> return null
            BrowseMediaType.Season -> "Series" to (route.seriesId ?: return null)
            else -> route.mediaType.name to route.mediaId
        }
        if (!discoveryUuid(id)) return null
        buildJsonObject { put("work", buildJsonObject { put(kind, id) }) }
    }
    return buildJsonObject { put("source", source) }
}

/** Keep the server's roles, omissions, topic and bounds when typing a name. */
internal fun connectionSearch(request: JsonObject, query: String) = JsonObject(
    request + mapOf("text" to JsonPrimitive(query.trim()), "page" to JsonPrimitive(0)),
)

internal data class ConnectionStep(val request: JsonObject, val scroll: Int = 0, val selection: SearchMediaId? = null)

internal data class ConnectionTrail(
    val root: JsonObject,
    val steps: List<ConnectionStep> = listOf(ConnectionStep(root)),
) {
    val current get() = steps.last()
    fun advance(next: JsonObject, scroll: Int): ConnectionTrail {
        if (current.request == next) return this
        val prior = current.copy(scroll = scroll, selection = null)
        return copy(steps = (steps.dropLast(1) + prior + ConnectionStep(next)).takeLast(48))
    }
    fun back(): ConnectionTrail? = if (steps.size > 1) copy(steps = steps.dropLast(1)) else null
    fun select(scroll: Int, id: SearchMediaId) = copy(
        steps = steps.dropLast(1) + current.copy(scroll = scroll, selection = id),
    )
}

internal class ConnectionReader(private val transport: MediaSearchTransport) {
    suspend fun page(scope: ServerCacheScope, request: JsonObject): ConnectionPage? {
        val expected = ContentAccessAuthority.snapshot(scope)?.connectionAuthority() ?: return null
        val wire = JsonObject(request + ("expected" to Json.encodeToJsonElement(expected)))
        val result = transport.connections(scope, wire)
        currentCoroutineContext().ensureActive()
        if (!ContentAccessAuthority.isCurrent(scope)) return null
        if (result is ApiResult.HttpError && (result.code == 403 || result.code == 409)) ContentAccessAuthority.stale(scope)
        val page = (result as? ApiResult.Success)?.data ?: return null
        if (page.authority != expected ||
            page.groups.any { it.interest?.expected?.let { grant -> grant != expected } == true } ||
            page.groups.any { group -> group.items.any { card ->
                card.open?.let { it.route() == null || !ContentAccessAuthority.permits(scope, it.library) } == true
            } }) {
            ContentAccessAuthority.stale(scope)
            return null
        }
        return page
    }

    suspend fun change(scope: ServerCacheScope, update: ConnectionInterest): Boolean {
        if (ContentAccessAuthority.snapshot(scope)?.connectionAuthority() != update.expected) return false
        val result = transport.connectionInterest(scope, update)
        currentCoroutineContext().ensureActive()
        if (result is ApiResult.HttpError && (result.code == 403 || result.code == 409)) ContentAccessAuthority.stale(scope)
        return result is ApiResult.Success && result.data == update && ContentAccessAuthority.isCurrent(scope)
    }
}
