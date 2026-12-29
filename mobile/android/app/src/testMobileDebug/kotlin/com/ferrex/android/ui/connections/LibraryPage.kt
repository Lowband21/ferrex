package com.ferrex.android.ui.connections

import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.library.*
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.home.LibraryDestinationContent
import com.ferrex.android.ui.home.PhoneBrowseHeaderPresentation
import com.ferrex.android.ui.home.PhoneLibraryViewMode
import com.ferrex.android.ui.library.PhoneBrowseQueryPresentation

/** The films of [art] as a library page. Films that are [grouped] get the cursor for their groups. */
@Composable
internal fun LibraryPage(art: ConnectionPosters, scope: ServerCacheScope, library: String, layout: PhoneLibraryViewMode,
    header: PhoneBrowseHeaderPresentation, grouped: BrowseSortField? = null) {
    val cards = remember(art) {
        art.libraryCards.map { it.copy(route = it.route.copy(sourceSurface = BrowseSourceSurface.LibraryGrid)) }
            .let { rows ->
                when (grouped) {
                    BrowseSortField.Title -> rows.sortedBy { it.title }
                    BrowseSortField.ReleaseDate -> rows.sortedByDescending { it.subtitle }
                    else -> rows
                }
            }
    }
    val movies = remember(library) { LibraryInfo(library, "Films", LibraryKind.Movies) }
    val query = remember(art, scope) {
        val session = art.session(scope)
        val server = "00000000-0000-4000-8000-000000000003"
        val binding = LibraryIndexBinding(RouteRestoreBinding(
            RouteRestoreIdentity(session.serverUrl, session.user.id, "grid", server),
            session.sessionKey, "local-order", 1, setOf(library)), 1, 1)
        val applied = LibraryBrowseQuery().withSelectedSort(grouped ?: BrowseSortField.Title)
        val capabilities = LibraryIndexCapabilities(true, true, listOf(applied.sort), listOf(BrowseFilterField.MediaType), 1000)
        val order = ResolvedLibraryQueryIndex(binding, movies, applied, capabilities,
            LibraryIndexStamp(session.user.id, server, 1, 1, 1, 1),
            cards.map { LibraryCatalogEntry(CollectionMediaId("movie", it.route.mediaId), library) },
            LibraryPartitionCount(cards.size, cards.size), 1,
            if (grouped == null) emptyList() else cards.mapIndexed { i, card ->
                BrowseSortGroup(i, if (grouped == BrowseSortField.ReleaseDate) card.subtitle else card.title.take(1))
            }.distinctBy { it.label })
        PhoneBrowseQueryPresentation(LibraryBrowseControlsState(library = movies,
            selection = LibraryBrowseSelection(applied), capabilities = capabilities, order = order), order) {}
    }
    val gridState = rememberLazyGridState()
    art.HomeBackground {
        AuthenticatedPhoneShell(PhoneShellDestination.Libraries, {}, browseHeader = header, connection = art.health) { padding ->
            LibraryDestinationContent(padding, art.health, HomeLibraryTab.Movies,
                emptyList(), emptyList(), listOf(movies), emptyList(), library, null, {}, {},
                movies, null, IndexedMovieCards(cards, 0, 0), emptyList(), query, art.images,
                true, art.loader, scope, gridState, LibraryFreshness.Fresh(cards.size, 1), library,
                onSelect = {}, onSyncSelected = {}, onClearSelected = {}, onChangeServer = {}, onResetConnection = {},
                onOpenDiagnostics = {}, layout = layout, onLayout = {}, onPlay = {}, onSave = {},
                shellPanels = header.panels, onConnections = {})
        }
    }
}
