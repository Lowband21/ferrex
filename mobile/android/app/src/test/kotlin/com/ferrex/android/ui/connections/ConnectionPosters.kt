package com.ferrex.android.ui.connections

import android.graphics.drawable.BitmapDrawable
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import coil.ImageLoader
import coil.decode.DataSource
import coil.request.SuccessResult
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.collections.CollectionCaller
import com.ferrex.android.core.collections.CollectionIdentity
import com.ferrex.android.core.collections.CollectionInspection
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionMember
import com.ferrex.android.core.collections.CollectionOwner
import com.ferrex.android.core.collections.CollectionSaveState
import com.ferrex.android.core.collections.CollectionSnapshot
import com.ferrex.android.core.collections.CollectionSummary
import com.ferrex.android.core.collections.CollectionVersion
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.detail.DetailImageSet
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.MovieDetail
import com.ferrex.android.core.home.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.ui.Covers
import com.ferrex.android.ui.detail.PhoneDetailScreen
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.home.HomeDestinationContent
import com.ferrex.android.ui.theme.ModernBrowseTheme
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.robolectric.RuntimeEnvironment

/** Local films, in the same order for the real Home, Details and Connections views. */
internal class ConnectionPosters(
    private val library: String,
    covers: Covers = Covers.Real,
    episodeStills: Boolean = false,
) {
    private val films = listOf(
        Triple("arrival", "Arrival", "2016"),
        Triple("blade-runner-2049", "Blade Runner 2049", "2017"),
        Triple("annihilation", "Annihilation", "2018"),
        Triple("spirited-away", "Spirited Away", "2001"),
        Triple("grand-budapest-hotel", "The Grand Budapest Hotel", "2014"),
        Triple("fantastic-mr-fox", "Fantastic Mr. Fox", "2009"),
        Triple("stalker", "Stalker", "1979"),
        Triple("lighthouse", "The Lighthouse", "2019"),
        Triple("the-fall", "The Fall", "2006"),
    )
    val libraryCards = films.mapIndexed { index, (_, title, year) ->
        val id = "00000000-0000-4000-8000-00000000001$index"
        val route = MediaRouteArgs(BrowseMediaType.Movie, id, library, BrowseSourceSurface.HomeShelf)
        LibraryMediaCard(id, title, year, "Films", route,
            ImageRequestKey(id, BrowseImageCategory.Poster), null, null,
            backdropKey = ImageRequestKey(id, BrowseImageCategory.Backdrop))
    }
    val cards = libraryCards.take(3)
    val images = libraryCards.flatMapIndexed { index, item ->
        val folder = films[index].first
        val files = mutableListOf(item.imageKey to "poster", item.backdropKey to "backdrop")
        if (episodeStills) {
            val still = ImageRequestKey(requireNotNull(item.backdropKey).iid, BrowseImageCategory.Episode)
            files.add(still to "backdrop")
        }
        files.map { (art, name) ->
            val key = requireNotNull(art)
            val ext = if (folder == "the-fall" && name == "poster") "png" else "jpg"
            key to ImageResolution.Ready(key, "https://fixture.invalid/art/$folder/$name.$ext", "art")
        }
    }.toMap()
    val loader = ImageLoader.Builder(RuntimeEnvironment.getApplication())
        .dispatcher(Dispatchers.Unconfined).interceptorDispatcher(Dispatchers.Unconfined)
        .components { add(coil.intercept.Interceptor { chain ->
            val url = chain.request.data as String
            require(images.values.any { it.url == url })
            val file = File("../../../design/assets/curated-cinema-001", url.substringAfter("art/"))
            SuccessResult(BitmapDrawable(chain.request.context.resources, covers.read(file)), chain.request, DataSource.MEMORY)
        }) }.build()

    val health = AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null)
    val home = run {
        val rows = listOf(
            "Science fiction" to listOf(0, 1, 2, 6),
            "Award winners" to listOf(3, 4, 5, 0, 1),
            "Recently added" to listOf(6, 7, 8, 3, 1, 5, 4, 0, 2),
        ).mapIndexed { index, (name, films) ->
            val entries = films.map { number ->
                val card = libraryCards[number]
                HomeFeatureCard(card, card.route, ContinueWatchingCard(card.stableKey, card.title, card.subtitle,
                    "", null, ContinueWatchingProgressState.Pending, card.imageKey, card.route))
            }
            HomeFeatureRow("films-$index", name, "", HomeRowKind.Collection, HomeRowState.Ready, entries)
        }
        HomeFeatureState(HomeStatus.Ready, "Home", "", rows)
    }

    /** The same evening with three films under way. */
    val watching = home.copy(rows = listOf(HomeFeatureRow("continue", "Continue watching", "", HomeRowKind.ContinueWatching, HomeRowState.Ready,
        libraryCards.drop(3).take(3).mapIndexed { index, card ->
            HomeFeatureCard(card, card.route, ContinueWatchingCard(card.stableKey, card.title, card.subtitle, "${70 - index * 20} min left",
                .25f * (index + 1), ContinueWatchingProgressState.InProgress, card.imageKey, card.route),
                playRoute = card.route, playLabel = "Resume")
        })) + home.rows)

    /** A collection of the first three films. */
    fun shelf(id: String): CollectionSaveState {
        val members = cards.mapIndexed { index, card ->
            val media = CollectionMediaId("movie", card.route.mediaId)
            CollectionMember(media.itemKey, media, card.title, card.subtitle, index)
        }
        return CollectionSaveState(inspection = CollectionInspection("night", id, "After dark",
            CollectionCaller(null, "collections"), loading = false, snapshot = CollectionSnapshot(id, members, 1)))
    }

    /** Three collections to choose from. */
    val shelves = CollectionSaveState(destinations = listOf("After dark", "Slow and quiet", "For a Sunday").mapIndexed { index, title ->
        CollectionSummary(CollectionIdentity("00000000-0000-4000-8000-00000000003$index"), title, "manual",
            CollectionOwner("user", "00000000-0000-4000-8000-000000000001"), CollectionVersion(1))
    })

    /** For pages on which nobody looks for connections. */
    fun entry(scope: ServerCacheScope) = ConnectionEntry(scope, ConnectionReader(object : MediaSearchTransport {
        override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Search")
    }), 1uL, null, mutableStateMapOf()) { true }

    fun session(scope: ServerCacheScope) =
        testSession(scope.canonicalServerUrl, CurrentUser(requireNotNull(scope.userId), "Viewer"))

    fun actions(entry: ConnectionEntry, details: (String, String) -> Unit) =
        HomePresentationActions(onDetails = details, onConnections = { row, key, route ->
            val card = home.rows.single { it.key == row }.items.single { it.card.stableKey == key }.card
            check(card.route == route)
            entry.openPoster(route, card.imageKey, card.backdropKey)
        })

    fun suggestions(request: JsonObject, grant: ConnectionAuthority): ConnectionPage {
        val start = cards.indexOfFirst { connectionOrigin(it.route, null)?.get("source") == request["source"] }
        require(start in 0..1)
        fun result(index: Int): ConnectionCard {
            val film = cards[index]
            val id = SearchMediaId(SearchMediaType.Movie, film.route.mediaId)
            val details = ConnectionLink(id, library, poster = film.imageKey?.iid)
            val runtime = listOf(116, 164, 115)[index]
            val explore = ConnectionAction("Explore", requireNotNull(connectionOrigin(film.route, null)))
            return ConnectionCard(film.title, "Film · ${film.subtitle} · $runtime min", listOf("Science Fiction"), details, listOf(explore))
        }
        fun choices(topic: String): List<ConnectionAction> {
            val filters = JsonObject(mapOf("without" to JsonPrimitive(topic)))
            return listOf(
                ConnectionAction("See all matches", JsonObject(request + ("topic" to JsonPrimitive(topic)))),
                ConnectionAction("Skip this reason", JsonObject(request + ("filters" to filters))),
            )
        }
        val director = "person:9:Director"
        val subject = "keyword:first-contact"
        val groups = buildList {
            add(ConnectionGroup("credits", "Denis Villeneuve · Director", "Shared credit", listOf(result(1 - start)),
                choices(director), ConnectionInterest(director, true, grant)))
            if (start == 0) add(ConnectionGroup("similarity", "First contact", "Shared subject", listOf(result(2)),
                choices(subject), ConnectionInterest(subject, true, grant)))
        }
        fun view(label: String, name: String) =
            ConnectionAction(label, JsonObject(request + ("view" to JsonPrimitive(name))))
        val actions = listOf(view("Add a title or person", "choose"), view("Cast & crew", "credits"),
            view("Filters", "filters"), view("Following", "following"))
        return ConnectionPage(cards[start].title, RelatedTitleDetail, actions, groups,
            coverage = ConnectionCoverage(9, 8, 0, 0, 0, 0, 0), authority = grant)
    }

    /** The signed-in shell puts the picture behind the pages. */
    @Composable
    fun HomeBackground(content: @Composable () -> Unit) = SelectedBackgroundHost(enabled = true) { content() }

    @Composable
    fun Home(entry: ConnectionEntry, overrides: HomePresentationActions? = null, dialog: Boolean = false,
        feature: HomeFeatureState = home) {
        val session = remember(entry) { session(entry.scope) }
        val actions = overrides ?: actions(entry) { _, _ -> error("Unexpected front action") }.copy(
            onSave = { _, _, _, _ -> error("Unexpected Save") },
        )
        HomeBackground {
            AuthenticatedPhoneShell(PhoneShellDestination.Home, {}, connection = health, modalVisible = entry.visible || dialog,
                onManageHome = {}) { padding ->
                HomeDestinationContent(rememberLazyListState(), padding, session, health, null,
                    LibraryFreshness.Fresh(libraryCards.size, 1), feature, images, true, loader, entry.scope,
                    {}, actions.onDetails, {}, {}, {}, {}, {}, actions)
            }
        }
    }

    fun arrival(route: MediaRouteArgs): DetailLoadResult.Movie {
        val card = cards.first()
        check(route.mediaId == card.route.mediaId)
        return DetailLoadResult.Movie(route, MovieDetail(route.mediaId, library, card.title,
            "Linguist Louise Banks is asked to speak with the visitors aboard one of twelve ships that have appeared around the world.",
            "2016-11-11", 116, null, null, "PG-13", listOf("Science Fiction", "Drama"), null, "Released",
            null, "file", "arrival.mkv", DetailImageSet(poster = card.imageKey, backdrop = card.backdropKey)))
    }

    fun bladeRunner(route: MediaRouteArgs): DetailLoadResult.Movie {
        val card = cards[1]
        check(route.mediaId == card.route.mediaId)
        return DetailLoadResult.Movie(route, MovieDetail(route.mediaId, library, card.title,
            "Officer K uncovers a secret that sends him across the ruins of the West in search of a missing blade runner.",
            "2017-10-06", 164, null, null, "R", listOf("Science Fiction", "Drama"), null, "Released",
            null, "file", "blade-runner-2049.mkv", DetailImageSet(poster = card.imageKey, backdrop = card.backdropKey)))
    }

    @Composable
    fun Details(entry: ConnectionEntry, movie: DetailLoadResult.Movie, parentFrame: ULong, back: () -> Unit, caller: String? = null) {
        val id = movie.detail.id
        val watch = WatchRepositoryState(media = mapOf(id to WatchMediaProgress(id)))
        CompositionLocalProvider(LocalContentColor provides ModernBrowseTheme.Text) {
            PhoneDetailScreen(
                movie, watch, images, true, loader, entry.scope, null, health, null, back,
                onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {}, onClearAllCache = {},
                onChangeServer = {}, onResetConnection = {}, onRetryWatch = {}, onRetryEpisodes = {},
                onClearProgress = {}, onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> },
                onMarkSeriesWatched = { _, _ -> }, onPlaybackContract = { error("Unexpected Play") },
                // PhoneHomeScreen supplies one list state per visit.
                listState = androidx.compose.runtime.remember(movie.route) { androidx.compose.foundation.lazy.LazyListState() },
                onSave = { error("Unexpected Save") }, callerLabel = entry.callerLabel(parentFrame) ?: caller, onConnections = entry::open,
            )
            ConnectionDialog(entry, false, images, loader, movie) { error("Unexpected Details") }
        }
    }
}
