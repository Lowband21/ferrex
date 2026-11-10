package com.ferrex.android.navigation

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.search.PhoneSearchResultTab
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.ShellCollectionFrame
import com.ferrex.presentation.core.ShellEnvelope
import com.ferrex.presentation.core.ShellIdentity
import com.ferrex.presentation.core.ShellLayout
import com.ferrex.presentation.core.ShellLayoutVisit
import com.ferrex.presentation.core.ShellLibraryView
import com.ferrex.presentation.core.ShellTab
import com.ferrex.presentation.core.ShellViewport
import com.ferrex.presentation.ffi.shellEnvelopeBounded
import com.ferrex.presentation.ffi.shellEnvelopeDecode
import com.ferrex.presentation.ffi.shellEnvelopeEncode
import java.util.Base64
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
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

    /** Within every bound (I3), by the shared envelope rules; host routes that no longer decode drop. */
    fun bounded(): PhoneShellRestoreEnvelope =
        runCatching { shellEnvelopeBounded(toShell()).toPhone(strict = false) }.getOrNull() ?: this

    companion object {
        const val KEY = "ferrex.phone.shell.v2"
        const val MAX_BYTES = 64 * 1024
        // Keep invalid overlong drafts reviewable too; the server enforces its own query limit.
        const val MAX_SEARCH_QUERY_LENGTH = 4096
        private val browseJson = Json { ignoreUnknownKeys = false }

        /**
         * The envelope as the bytes Rust encodes and validates (I5), stored as Base64 text in the
         * saved state. `null` when even the smallest form exceeds 64 KiB.
         */
        fun encode(value: PhoneShellRestoreEnvelope): String? = runCatching { shellEnvelopeEncode(value.toShell()) }
            .getOrNull()?.let { Base64.getEncoder().encodeToString(it) }

        /** Stored text back to an envelope: Rust validates the bytes, the host its own routes and enums. */
        fun decode(encoded: String?): PhoneShellRestoreEnvelope? = runCatching {
            if (encoded == null || encoded.length > (MAX_BYTES / 3 + 1) * 4) return null
            shellEnvelopeDecode(Base64.getDecoder().decode(encoded))?.toPhone(strict = true)
        }.getOrNull()

        private fun PhoneShellRestoreEnvelope.toShell() = ShellEnvelope(
            identity = ShellIdentity(identity.serverUrl, identity.accountId, identity.loginGeneration, identity.serverId),
            destination = PhoneShellDestination.valueOf(destination).nav,
            tab = HomeLibraryTab.valueOf(tab).shell,
            movieLibraryId = movieLibraryId,
            seriesLibraryId = seriesLibraryId,
            detail = detail,
            detailCallers = detailCallers,
            browseLayout = layout(browseLayout),
            collectionLayout = layout(collectionLayout),
            libraries = libraries.map { view ->
                ShellLibraryView(view.libraryId, HomeLibraryTab.valueOf(view.tab).shell, view.sort, view.filter,
                    view.layout?.let(::layout), view.browse?.let { browseJson.encodeToString(it) })
            },
            viewports = viewports.map { ShellViewport(it.key, it.itemId, it.index.coerceAtLeast(0).toUInt(), it.offset.coerceAtLeast(0).toUInt()) },
            collections = collections.map {
                ShellCollectionFrame(it.collectionId, it.navigationId, it.callerDetail, PhoneShellDestination.valueOf(it.callerDestination).nav)
            },
            browseVisit = browseVisit,
            collectionDirectoryVisit = collectionDirectoryVisit,
            layoutVisits = layoutVisits.map { ShellLayoutVisit(it.key, it.view.name, it.mode.name) },
            searchQuery = searchQuery,
            searchResultTab = searchResultTab,
        )

        /** The host half of validation: routes, sort/filter/browse names and layout enums it owns. */
        private fun ShellEnvelope.toPhone(strict: Boolean): PhoneShellRestoreEnvelope? {
            val identity = RouteRestoreIdentity(identity.serverUrl, identity.accountId, identity.loginGeneration, identity.serverId)
            if (strict && (!identity.valid() || PhoneSearchResultTab.entries.none { it.name == searchResultTab })) return null
            fun route(value: String?) = value?.takeIf { MediaRoutePersistence.decode(it) != null }
            return PhoneShellRestoreEnvelope(
                identity = identity,
                destination = destination.phone.name,
                tab = tab.phone.name,
                movieLibraryId = movieLibraryId,
                seriesLibraryId = seriesLibraryId,
                detail = route(detail),
                detailCallers = if (route(detail) == null) emptyList() else detailCallers.mapNotNull(::route),
                browseLayout = browseLayout.phone,
                collectionLayout = collectionLayout.phone,
                libraries = libraries.mapNotNull { entry ->
                    val tab = entry.tab.phone
                    val known = if (tab == HomeLibraryTab.Movies)
                        MovieSortMode.entries.any { it.name == entry.sort } && MovieFilterMode.entries.any { it.name == entry.filter }
                    else SeriesSortMode.entries.any { it.name == entry.sort } && SeriesFilterMode.entries.any { it.name == entry.filter }
                    val browse = entry.browse?.let { runCatching { browseJson.decodeFromString<LibraryBrowseSelection>(it).canonical() }.getOrNull() ?: return@mapNotNull null }
                    if (!known) null else PhoneLibraryView(entry.libraryId, tab.name, entry.sort, entry.filter, entry.layout?.phone, browse)
                },
                viewports = viewports.map { PhoneViewport(it.key, it.itemId, it.index.toInt(), it.offset.toInt()) },
                collections = collections.filter { it.callerDetail == null || route(it.callerDetail) != null }.map {
                    PhoneCollectionFrame(it.collectionId, it.navigationId, it.callerDetail, it.callerDestination.phone.name)
                },
                browseVisit = browseVisit,
                collectionDirectoryVisit = collectionDirectoryVisit,
                layoutVisits = layoutVisits.mapNotNull {
                    runCatching { PhoneLayoutVisit(it.key, LayoutView.valueOf(it.view), LayoutChoice.valueOf(it.mode)) }.getOrNull()
                },
                searchQuery = searchQuery,
                searchResultTab = searchResultTab,
            )
        }

        private val PhoneShellDestination.nav: NavDestination get() = when (this) {
            PhoneShellDestination.Home -> NavDestination.HOME
            PhoneShellDestination.Libraries -> NavDestination.LIBRARIES
            PhoneShellDestination.Search -> NavDestination.SEARCH
            PhoneShellDestination.Collections -> NavDestination.COLLECTIONS
            PhoneShellDestination.Channels -> NavDestination.CHANNELS
            PhoneShellDestination.AccountServer -> NavDestination.ACCOUNT
        }

        private val NavDestination.phone: PhoneShellDestination get() = when (this) {
            NavDestination.HOME -> PhoneShellDestination.Home
            NavDestination.LIBRARIES -> PhoneShellDestination.Libraries
            NavDestination.SEARCH -> PhoneShellDestination.Search
            NavDestination.COLLECTIONS -> PhoneShellDestination.Collections
            NavDestination.CHANNELS -> PhoneShellDestination.Channels
            NavDestination.ACCOUNT -> PhoneShellDestination.AccountServer
        }

        private val HomeLibraryTab.shell: ShellTab get() = if (this == HomeLibraryTab.Movies) ShellTab.MOVIES else ShellTab.SERIES
        private val ShellTab.phone: HomeLibraryTab get() = if (this == ShellTab.MOVIES) HomeLibraryTab.Movies else HomeLibraryTab.Series
        private fun layout(value: String): ShellLayout = when (value) {
            "Wide" -> ShellLayout.WIDE
            "Posters" -> ShellLayout.POSTERS
            else -> error("unknown layout $value")
        }
        private val ShellLayout.phone: String get() = if (this == ShellLayout.WIDE) "Wide" else "Posters"
    }
}
