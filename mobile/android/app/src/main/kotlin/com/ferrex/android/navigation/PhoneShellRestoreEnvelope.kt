package com.ferrex.android.navigation

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.search.PhoneSearchResultTab
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/** Primary navigation keeps each library/query/mode viewport, independently of a layout-choice visit. */
internal fun browseViewportKey(movieLibrary: String?, seriesLibrary: String?, mode: BrowseViewMode,
    filter: MovieFilterMode, sort: MovieSortMode) = "library:$movieLibrary:$seriesLibrary:${mode.name}:${filter.name}:${sort.name}"

internal fun concreteBrowseViewportKey(tab: HomeLibraryTab, libraryId: String?, mode: BrowseViewMode,
    filter: String, sort: String) = "library:${tab.name}:$libraryId:${mode.name}:$filter:$sort"

internal fun concreteBrowseViewportKey(tab: HomeLibraryTab, libraryId: String?, mode: BrowseViewMode,
    query: LibraryBrowseQuery) = "library:${tab.name}:$libraryId:${mode.name}:query:${query.identityKey}"

@Serializable
internal data class PhoneLibraryView(
    val libraryId: String,
    val tab: String,
    val sort: String = MovieSortMode.TitleAsc.name,
    val filter: String = MovieFilterMode.All.name,
    val layout: String? = null,
    val browse: LibraryBrowseSelection? = null,
)

@Serializable
internal data class PhoneViewport(
    val key: String,
    val itemId: String? = null,
    val index: Int = 0,
    val offset: Int = 0,
)

@Serializable
internal data class PhoneCollectionFrame(val collectionId: String, val navigationId: String, val callerDetail: String?, val callerDestination: String)

@Serializable
internal data class PhoneLayoutVisit(val key: String, val view: LayoutView, val mode: LayoutChoice)

/** Non-executable primitives only. Playback contracts and operation/draft payloads are not fields. */
@Serializable
internal data class PhoneShellRestoreEnvelope(
    val identity: RouteRestoreIdentity,
    val version: Int = 1,
    val destination: String = PhoneShellDestination.Home.name,
    val tab: String = HomeLibraryTab.Movies.name,
    val movieLibraryId: String? = null,
    val seriesLibraryId: String? = null,
    val detail: String? = null,
    val detailCallers: List<String> = emptyList(),
    val browseLayout: String = "Posters",
    val collectionLayout: String = "Wide",
    val libraries: List<PhoneLibraryView> = emptyList(),
    val viewports: List<PhoneViewport> = emptyList(),
    val collections: List<PhoneCollectionFrame> = emptyList(),
    val browseVisit: String = java.util.UUID.randomUUID().toString(),
    val collectionDirectoryVisit: String = java.util.UUID.randomUUID().toString(),
    val layoutVisits: List<PhoneLayoutVisit> = emptyList(),
    val searchQuery: String = "",
    val searchResultTab: String = PhoneSearchResultTab.Movies.name,
) {
    val detailRoute: MediaRouteArgs? get() = detail?.let(MediaRoutePersistence::decode)
    val selectedTab: HomeLibraryTab get() = HomeLibraryTab.entries.first { it.name == tab }
    val selectedDestination: PhoneShellDestination get() = PhoneShellDestination.entries.first { it.name == destination }
    val selectedSearchResultTab: PhoneSearchResultTab get() = PhoneSearchResultTab.valueOf(searchResultTab)
    val selectedLibraryId: String? get() = if (selectedTab == HomeLibraryTab.Movies) movieLibraryId else seriesLibraryId
    val movieView: PhoneLibraryView? get() = libraries.lastOrNull { it.libraryId == movieLibraryId && it.tab == HomeLibraryTab.Movies.name }
    val seriesView: PhoneLibraryView? get() = libraries.lastOrNull { it.libraryId == seriesLibraryId && it.tab == HomeLibraryTab.Series.name }
    val selectedView: PhoneLibraryView? get() = if (selectedTab == HomeLibraryTab.Movies) movieView else seriesView

    fun updateLibraryView(tab: HomeLibraryTab, update: (PhoneLibraryView) -> PhoneLibraryView): PhoneShellRestoreEnvelope {
        val id = if (tab == HomeLibraryTab.Movies) movieLibraryId else seriesLibraryId
        if (id == null) return this
        val view = update(libraries.lastOrNull { it.libraryId == id && it.tab == tab.name } ?: PhoneLibraryView(id, tab.name))
        return copy(libraries = libraries.filterNot { it.libraryId == id && it.tab == tab.name } + view)
    }

    /** Invalid legacy combined/All IDs fall back to a permitted concrete library without resetting other state. */
    fun withConcreteLibraries(available: List<LibraryInfo>): PhoneShellRestoreEnvelope {
        val libraries = available.filter { it.kind != LibraryKind.Unknown }.distinctBy { it.id }
        val movie = movieLibraryId?.takeIf { id -> libraries.any { it.id == id && it.kind == LibraryKind.Movies } }
            ?: libraries.firstOrNull { it.kind == LibraryKind.Movies }?.id
        val series = seriesLibraryId?.takeIf { id -> libraries.any { it.id == id && it.kind == LibraryKind.Series } }
            ?: libraries.firstOrNull { it.kind == LibraryKind.Series }?.id
        val active = when {
            selectedTab == HomeLibraryTab.Movies && movie != null -> HomeLibraryTab.Movies
            selectedTab == HomeLibraryTab.Series && series != null -> HomeLibraryTab.Series
            movie != null -> HomeLibraryTab.Movies
            series != null -> HomeLibraryTab.Series
            else -> selectedTab
        }
        return copy(tab = active.name, movieLibraryId = movie, seriesLibraryId = series)
    }

    fun bounded(): PhoneShellRestoreEnvelope = copy(
        detailCallers = if (detailRoute == null) emptyList() else detailCallers.filter { it.length <= 8192 && MediaRoutePersistence.decode(it) != null }.takeLast(8),
        libraries = libraries.distinctBy { it.tab to it.libraryId }.takeLast(16),
        viewports = viewports.distinctBy { it.key }.takeLast((32 - collections.size.coerceAtMost(32)).coerceAtLeast(0)),
        collections = collections.takeLast(32),
        layoutVisits = layoutVisits.distinctBy { it.key to it.view }.takeLast(32),
        searchQuery = searchQuery.take(MAX_SEARCH_QUERY_LENGTH),
    )

    companion object {
        const val KEY = "ferrex.phone.shell.v1"
        const val MAX_BYTES = 64 * 1024
        // Keep invalid overlong drafts reviewable too; the server enforces its own query limit.
        const val MAX_SEARCH_QUERY_LENGTH = 4096
        private val json = Json { ignoreUnknownKeys = false }

        fun encode(value: PhoneShellRestoreEnvelope): String? {
            var bounded = value.bounded()
            while (true) {
                val encoded = json.encodeToString(bounded)
                if (encoded.toByteArray(Charsets.UTF_8).size <= MAX_BYTES) return encoded
                bounded = when {
                    bounded.detailCallers.isNotEmpty() -> bounded.copy(detailCallers = bounded.detailCallers.drop(1))
                    bounded.viewports.isNotEmpty() -> bounded.copy(viewports = bounded.viewports.drop(1))
                    bounded.libraries.isNotEmpty() -> bounded.copy(libraries = bounded.libraries.drop(1))
                    bounded.collections.isNotEmpty() -> bounded.copy(collections = bounded.collections.drop(1))
                    bounded.layoutVisits.isNotEmpty() -> bounded.copy(layoutVisits = bounded.layoutVisits.drop(1))
                    else -> return null
                }
            }
        }

        fun decode(encoded: String?): PhoneShellRestoreEnvelope? = runCatching {
            if (encoded == null || encoded.toByteArray(Charsets.UTF_8).size > MAX_BYTES) return null
            val value = json.decodeFromString<PhoneShellRestoreEnvelope>(encoded)
            if (value.version != 1 || !value.identity.valid() ||
                PhoneShellDestination.entries.none { it.name == value.destination } ||
                HomeLibraryTab.entries.none { it.name == value.tab } ||
                PhoneSearchResultTab.entries.none { it.name == value.searchResultTab } ||
                value.browseLayout !in setOf("Wide", "Posters") || value.collectionLayout !in setOf("Wide", "Posters") ||
                listOf(value.browseVisit, value.collectionDirectoryVisit).any { it.length !in 1..128 } ||
                listOfNotNull(value.movieLibraryId, value.seriesLibraryId).any { it.isBlank() || it.length > 2048 }) return null
            value.copy(
                detail = value.detail?.takeIf { it.length <= 8192 && MediaRoutePersistence.decode(it) != null },
                collections = value.collections.takeLast(32).filter { frame ->
                    frame.collectionId.length in 1..2048 && frame.navigationId.length in 1..2048 &&
                        (frame.callerDetail == null || frame.callerDetail.length <= 8192 && MediaRoutePersistence.decode(frame.callerDetail) != null) &&
                        PhoneShellDestination.entries.any { it.name == frame.callerDestination }
                },
                libraries = value.libraries.filter { entry ->
                    entry.libraryId.isNotBlank() && entry.libraryId.length <= 2048 &&
                        HomeLibraryTab.entries.any { it.name == entry.tab } &&
                        (if (entry.tab == HomeLibraryTab.Movies.name)
                            MovieSortMode.entries.any { it.name == entry.sort } && MovieFilterMode.entries.any { it.name == entry.filter }
                        else SeriesSortMode.entries.any { it.name == entry.sort } && SeriesFilterMode.entries.any { it.name == entry.filter }) &&
                        (entry.browse == null || runCatching { entry.browse.canonical() }.isSuccess) &&
                        (entry.layout == null || entry.layout in setOf("Wide", "Posters"))
                }.map { it.copy(browse = it.browse?.canonical()) },
                viewports = value.viewports.filter { it.key.length in 1..8192 &&
                    (it.itemId == null || it.itemId.length in 1..2048) && it.index >= 0 && it.offset >= 0 },
                layoutVisits = value.layoutVisits.filter { it.key.length in 1..8192 && it.view != LayoutView.Channels },
            ).bounded()
        }.getOrNull()
    }
}
