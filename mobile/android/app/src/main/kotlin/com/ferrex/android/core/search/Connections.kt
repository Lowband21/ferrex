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
    val profile: ConnectionProfile? = null,
    val related: List<RelatedTitle> = emptyList(),
)

@Serializable
data class RelatedTitle(
    val title: String,
    val subtitle: String,
    val open: ConnectionLink,
    val reason: ConnectionAction? = null,
)

@Serializable
data class ConnectionProfile(
    val id: Long,
    @SerialName("title_count") val titleCount: Int,
    val department: String? = null,
    val birthplace: String? = null,
    val born: String? = null,
    val died: String? = null,
    val age: Int? = null,
    val biography: String? = null,
    val about: JsonObject? = null,
) {
    // Names and portraits are not unique. Both the answer and its expansion
    // must refer to the exact person the viewer selected.
    internal fun belongsTo(request: JsonObject): Boolean {
        val source = buildJsonObject { put("person", id) }
        if (id <= 0 || titleCount < 0 || request["source"] != source || "other" in request) return false
        if (request["view"] == JsonPrimitive("profile")) return about == null
        return about != null && about["source"] == source && about["view"] == JsonPrimitive("profile") && "other" !in about
    }
}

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
data class ConnectionFact(val label: String, val value: String)

@Serializable
data class ConnectionEvidence(val scope: String, val facts: List<ConnectionFact>)

@Serializable
data class ConnectionGroup(
    val kind: String,
    val title: String,
    val detail: String,
    val items: List<ConnectionCard>,
    val actions: List<ConnectionAction>,
    val interest: ConnectionInterest? = null,
    val shared: List<ConnectionEvidence> = emptyList(),
)

@Serializable
data class ConnectionCard(
    val title: String,
    val subtitle: String,
    val reasons: List<String>,
    val open: ConnectionLink? = null,
    val actions: List<ConnectionAction>,
    val evidence: List<ConnectionEvidence> = emptyList(),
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

internal data class ConnectionStep(val request: JsonObject, val scroll: Int = 0, val selection: SearchMediaId? = null,
    val section: Int = 0, val navigationScroll: Int = 0, val turn: Boolean = false,
    val cover: ImageRequestKey? = null,
    val backdrop: ImageRequestKey? = null,
)

internal data class ConnectionTrail(
    val root: JsonObject,
    val steps: List<ConnectionStep> = listOf(ConnectionStep(root)),
    val returning: Boolean = false,
    /** When a suggestion on a detail page starts a new trail, its frame still belongs to the original work. */
    val owner: JsonObject = root,
) {
    val current get() = steps.last()
    fun advance(next: JsonObject, scroll: Int, section: Int = 0, navigationScroll: Int = 0,
                turnedTitle: SearchMediaId? = null, from: ConnectionLink? = null): ConnectionTrail {
        if (current.request == next) return this
        val prior = current.copy(scroll = scroll, selection = turnedTitle, section = section,
            navigationScroll = navigationScroll, turn = turnedTitle != null)
        val source = next["source"]
        // An action can keep the old starting point, start with this film or
        // jump to someone else. Never infer its artwork from the label.
        val cover = when {
            source == null -> null
            source == current.request["source"] -> current.cover
            from != null && source == connectionOrigin(from.route(), null)?.get("source") -> from.art()
            else -> null
        }
        val backdrop = current.backdrop.takeIf { source != null && source == current.request["source"] }
        return copy(steps = (steps.dropLast(1) + prior + ConnectionStep(next, cover = cover, backdrop = backdrop))
            .takeLast(48), returning = false)
    }
    fun back(): ConnectionTrail? = if (steps.size > 1) copy(steps = steps.dropLast(1), returning = true) else null
    fun select(scroll: Int, id: SearchMediaId, section: Int = 0, navigationScroll: Int = 0) = copy(
        returning = true, steps = steps.dropLast(1) + current.copy(scroll = scroll, selection = id, section = section,
            navigationScroll = navigationScroll, turn = false),
    )
}

internal class ConnectionReader(private val transport: MediaSearchTransport) {
    suspend fun page(scope: ServerCacheScope, request: JsonObject, related: Boolean = false): ConnectionPage? {
        val expected = ContentAccessAuthority.snapshot(scope)?.connectionAuthority() ?: return null
        val wire = JsonObject(request + ("expected" to Json.encodeToJsonElement(expected)))
        val result = if (related) transport.relatedConnections(scope, wire) else transport.connections(scope, wire)
        currentCoroutineContext().ensureActive()
        if (!ContentAccessAuthority.isCurrent(scope)) return null
        if (result is ApiResult.HttpError && (result.code == 403 || result.code == 409)) ContentAccessAuthority.stale(scope)
        val page = (result as? ApiResult.Success)?.data ?: return null
        if (page.authority != expected ||
            page.related.any { card ->
                (card.open.id.type != SearchMediaType.Movie && card.open.id.type != SearchMediaType.Series) ||
                    card.open.route() == null || !ContentAccessAuthority.permits(scope, card.open.library)
            } ||
            page.groups.any { it.interest?.expected?.let { grant -> grant != expected } == true } ||
            page.groups.any { group -> group.items.any { card ->
                card.open?.let { it.route() == null || !ContentAccessAuthority.permits(scope, it.library) } == true
            } }) {
            ContentAccessAuthority.stale(scope)
            return null
        }
        if (page.profile?.belongsTo(request) == false ||
            (request["view"] == JsonPrimitive("profile") && page.profile == null)) return null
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
