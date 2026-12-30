package com.ferrex.android.ui.connections

import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.CompletableDeferred
import kotlinx.serialization.json.*

/** Three titles with two distinct ways out of the hotel. Navigation replaces
 * the visit, including its reader. Only the signed-in frame memory survives. */
internal class CreditLibrary : MediaSearchTransport {
    private val library = "00000000-0000-4000-8000-000000000002"
    private val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
    private val grant = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
    private val art = ConnectionPosters(library, episodeStills = true)
    private val trails = mutableStateMapOf<ULong, ConnectionTrail>()
    private val choices = mutableStateMapOf<ULong, DetailChoice>()
    private val hotel = art.libraryCards[4]
    private val fox = art.libraryCards[5]
    private val light = art.libraryCards[7]
    var at by mutableStateOf(hotel.route)
    val caller get() = if (at == hotel.route) "Home" else hotel.title
    val currentTitle get() = art.libraryCards.single { it.route.mediaId == at.mediaId }.title
    var duplicate = false
    var allowed by mutableStateOf(true)
    var pending: CompletableDeferred<Unit>? = null
    var linked by mutableStateOf(true)
    var many = false
    var paged = false
    var failMore = false
    var suggestions = 0
    var titleReads = 0
    var titleWait: CompletableDeferred<Unit>? = null
    var missingCover = false
    var failed = false
    var empty = false
    val requests = mutableListOf<JsonObject>()
    lateinit var active: ConnectionEntry
    val saves = mutableListOf<String>()

    private fun cast(id: Long?, name: String, role: String) = DetailCastCredit(id, null, null, null,
        name, null, role, 1, null, null)

    private fun movie(route: MediaRouteArgs): DetailLoadResult.Movie {
        val card = art.libraryCards.single { it.route.mediaId == route.mediaId }
        val first = card == hotel
        return DetailLoadResult.Movie(route, MovieDetail(route.mediaId, library, card.title,
            if (first) "A hotel concierge inherits a painting. When the family comes to collect it, he and his lobby boy take off across the mountains."
            else "Mr. Fox has one last raid in mind. The farmers have other plans.",
            if (first) "2014-03-07" else "2009-11-13", if (first) 100 else 87,
            null, null, null, listOf("Comedy", if (first) "Drama" else "Animation"), null, "Released",
            null, "file", "title.mkv", DetailImageSet(poster = card.imageKey, backdrop = card.backdropKey),
            cast = if (first) listOf(cast(11, "Ralph Fiennes", "M. Gustave"), cast(null, "Tony Revolori", "Zero"),
                cast(if (linked) 13L else null, "Willem Dafoe", "Jopling"), cast(14, "Saoirse Ronan", "Agatha"))
            else listOf(cast(22, "George Clooney", "Mr. Fox"), cast(13, "Willem Dafoe", "Rat")),
            recommendations = listOf(DetailRelatedMediaRef(2001, "Unverified from TMDB")),
            similar = listOf(DetailRelatedMediaRef(2002, null)),
            crew = buildList {
                add(DetailCrewCredit(15, null, null, "Wes Anderson", "Director", "Directing", null, null, null))
                if (duplicate) add(DetailCrewCredit(13, null, null, "Willem Dafoe", "Producer", "Production", null, null, null))
            }))
    }

    override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("No search")
    override suspend fun relatedConnections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> {
        titleReads++
        val page = connections(scope, request)
        if (page !is ApiResult.Success) return page
        titleWait?.await()
        if (suggestions == 0 || request["source"] != connectionOrigin(hotel.route, null)?.get("source")) return page
        val cards = listOf(light, art.libraryCards[8], art.libraryCards[3], art.libraryCards[2], art.libraryCards[1])
        fun reason(label: String, topic: String) = ConnectionAction(label, buildJsonObject {
            put("source", request.getValue("source"))
            put("topic", topic)
            put("view", "explore")
        })
        val titles = (listOf(hotel, fox) + cards.take(suggestions) + light).map { card ->
            val action = when (card) {
                light -> reason("Cast in both · Willem Dafoe", "cast:13")
                art.libraryCards[8] -> reason("Story within a story", "keyword:story within a story")
                else -> null
            }
            val id = SearchMediaId(SearchMediaType.Movie, card.route.mediaId)
            val minutes = when (card) {
                light -> 109
                art.libraryCards[8] -> 117
                art.libraryCards[3] -> 125
                else -> null
            }
            val timing = listOfNotNull(card.subtitle, minutes?.let { "$it min" }).joinToString(" · ")
            RelatedTitle(card.title, "Film · $timing",
                ConnectionLink(id, library, poster = card.imageKey?.iid.takeUnless { missingCover }), action)
        }
        return ApiResult.Success(page.data.copy(related = titles))
    }

    override suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> {
        requests.add(request)
        pending?.await()
        if (failed) return ApiResult.HttpError(502, "Unavailable")
        val source = request.getValue("source").jsonObject
        val person = source["person"]?.jsonPrimitive?.long
        val second = source == connectionOrigin(fox.route, null)?.get("source")
        val lead = when (person) {
            null -> if (second) fox.title else hotel.title
            11L -> "Ralph Fiennes"
            15L -> "Wes Anderson"
            else -> "Willem Dafoe"
        }
        val catalog = paged && person == 13L && "topic" !in request
        val later = catalog && request["page"] == JsonPrimitive(1)
        if (later && failMore) return ApiResult.HttpError(502, "Unavailable")
        val posters = when {
            later -> listOf(hotel, fox, art.libraryCards.last())
            catalog -> art.libraryCards.dropLast(1)
            request["topic"] == JsonPrimitive("cast:13") -> listOf(light, fox)
            person == 11L -> listOf(hotel)
            person == 15L -> listOf(hotel, fox)
            person != null -> listOf(hotel, fox, light, fox)
            second -> listOf(hotel)
            many -> art.libraryCards
            else -> listOf(fox)
        }
        val films = posters.map { card ->
            val minutes = when (card) { hotel -> 100; fox -> 87; else -> 109 }
            val id = SearchMediaId(SearchMediaType.Movie, card.route.mediaId)
            val evidence = when {
                request["topic"] == JsonPrimitive("cast:13") -> "Cast"
                person == 15L -> "Director"
                person != null -> "Cast"
                many -> "Journey"
                else -> "Comedy"
            }
            val explore = ConnectionAction("Explore", requireNotNull(connectionOrigin(card.route, null)))
            ConnectionCard(card.title, "Film · ${card.subtitle} · $minutes min", listOf(evidence),
                ConnectionLink(id, library, poster = card.imageKey?.iid), listOf(explore))
        }
        val credit = if (catalog && !later) {
            val episodes = List(8) { index ->
                val id = SearchMediaId(SearchMediaType.Episode, "00000000-0000-4000-8000-00000000010$index")
                ConnectionCard("Chapter ${index + 1}", "S1 E${index + 1} · 45 min", listOf("Guest star"),
                    ConnectionLink(id, library, "00000000-0000-4000-8000-000000000210",
                        "00000000-0000-4000-8000-000000000211",
                        poster = art.libraryCards[index].backdropKey?.iid.takeUnless { index == 2 }), emptyList())
            }
            val more = ConnectionAction("Next", buildJsonObject {
                put("source", source)
                put("page", 1)
                put("view", "explore")
                put("filters", buildJsonObject { put("hide_watched", false); put("first_role", JsonNull) })
            })
            ConnectionGroup("credits", "In your library", "", films + episodes, listOf(more))
        } else if (many) ConnectionGroup("similarity", "Journey", "A theme suggested by keywords or the synopsis", films, emptyList())
        else if (request["topic"] == JsonPrimitive("cast:13"))
            ConnectionGroup("credits", "Willem Dafoe · Cast", "Other titles with this connection", films, emptyList())
        else if (person == null)
            ConnectionGroup("credits", "Wes Anderson · Director", "Shared credit", films, emptyList())
        else ConnectionGroup("credits", "In your library", "Series and episode credits are listed separately.", films, emptyList())
        val full = request["view"] == JsonPrimitive("profile")
        val profile = person?.let { id ->
            val about = if (full) null else buildJsonObject {
                put("source", source)
                put("view", "profile")
            }
            if (id == 13L) ConnectionProfile(id, 3, department = "Acting", birthplace = "Appleton, Wisconsin",
                born = "July 22, 1955", age = 71, about = about, biography =
                    if (full) "Dafoe plays Jopling in The Grand Budapest Hotel and voices Rat in Fantastic Mr. Fox." else null)
            else ConnectionProfile(id, posters.size, about = about)
        }
        return ApiResult.Success(ConnectionPage(lead, RelatedTitleDetail, emptyList(), if (empty) emptyList() else listOf(credit),
            coverage = ConnectionCoverage(3, 3, 0, 0, 0, 0, 0), authority = grant, profile = profile))
    }

    fun screen(narrow: Boolean = false, landscape: Boolean = false, motionScale: Float = 1f,
        television: (@Composable (ConnectionPosters, ConnectionEntry, DetailLoadResult.Movie, () -> Unit) -> Unit)? = null): RenderedScreen {
        val tv = television != null
        val width = if (tv) 1920 else if (landscape) 2160 else if (narrow) 960 else 1080
        val height = if (tv || landscape) 1080 else if (narrow) 1920 else 2280
        return RenderedScreen(width, height, television = tv, motionScale = motionScale) {
            FerrexTheme(tv = tv) {
                val route = at
                val entry = remember(route) {
                    ConnectionEntry(scope, ConnectionReader(this@CreditLibrary), if (route == hotel.route) 1uL else 2uL,
                        connectionOrigin(route, null), trails, choices) { at == route && allowed }
                }
                DisposableEffect(entry) {
                    active = entry
                    onDispose(entry::retire)
                }
                val host = DetailCreditHost(entry, { at = it; true }, { _, name -> saves.add(name) })
                val profile = if (narrow) Density(3f, 1.6f) else LocalDensity.current
                CompositionLocalProvider(LocalDetailCreditHost provides host, LocalDensity provides profile) {
                    val back = { at = hotel.route }
                    val page = remember(route, linked) { movie(route) }
                    if (television != null) key(route) { television(art, entry, page, back) }
                    else {
                        val visits = androidx.compose.runtime.saveable.rememberSaveableStateHolder()
                        visits.SaveableStateProvider("detail:frame:" + entry.frame) {
                            art.Details(entry, page, 0u, back, caller)
                        }
                    }
                }
            }
        }
    }
}
