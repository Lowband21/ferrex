package com.ferrex.android.core.home

import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.watch.*

internal data class HomeFeatureCard(val card: LibraryMediaCard, val openRoute: MediaRouteArgs?, val continueCard: ContinueWatchingCard)
internal data class HomeFeatureRow(val key: String, val title: String, val subtitle: String, val kind: HomeRowKind,
    val state: HomeRowState, val items: List<HomeFeatureCard>) {
    val surfaceKey get() = if (kind == HomeRowKind.ContinueWatching) "continue-watching" else "home-row:$key"
    val continueState get() = ContinueWatchingState(
        status = when (state) {
            HomeRowState.Unavailable -> ContinueWatchingStatus.ErrorRetryable(subtitle)
            HomeRowState.Empty, HomeRowState.Hidden -> ContinueWatchingStatus.Empty
            HomeRowState.Ready -> if (items.isEmpty()) ContinueWatchingStatus.Empty else ContinueWatchingStatus.Fresh(items.size)
        }, cards = items.map { it.continueCard })
}
/** Shared read-only projection consumed by both native Homes. No locally generated membership. */
internal data class HomeFeatureState(val status: HomeStatus, val title: String, val message: String, val rows: List<HomeFeatureRow>) {
    val cards get() = rows.flatMap { it.items }.map { it.card }
    companion object {
        fun project(controller: HomeController?, session: SessionState.Authenticated, repository: LibraryRepositoryState?, backdropSize: BackdropImageSize? = null): HomeFeatureState {
            val state = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey)
                ?: HomeState(status = HomeStatus.Unsupported)
            val home = state.home
            val rows = home?.rows.orEmpty().filterNot { it.hidden || it.state == HomeRowState.Hidden }
                .sortedWith(compareByDescending<HomeRow> { it.pinned }.thenBy { it.position }.thenBy { it.row_key })
                .map { row ->
                    val source = if (row.kind == HomeRowKind.ContinueWatching) BrowseSourceSurface.HomeContinueWatching else BrowseSourceSurface.HomeShelf
                    val cards = if (row.state != HomeRowState.Ready) emptyList() else row.items.map { item ->
                        // Continue retains its existing action-target detail entry; other cards open their logical identity.
                        val action = item.playback.takeIf { row.kind == HomeRowKind.ContinueWatching }
                        val route = MediaRouteArgs(BrowseMediaType.fromApi(action?.target_media_type?.name?.lowercase() ?: item.media_id.kind),
                            action?.target_media_id ?: item.media_id.id, null, source)
                        val resolved = resolve(session, requireNotNull(home), repository, route)
                        val unavailable = if (resolved == null) "Details unavailable until the authorized library cache is ready" else null
                        val subtitle = listOfNotNull(item.subtitle, unavailable).joinToString(" · ")
                        val poster = item.poster_iid?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
                        val backdrop = item.backdrop_iid?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop, backdropSize) }
                        val card = LibraryMediaCard(item.id, item.title, subtitle, "", resolved ?: route, poster, null, item.release_date,
                            backdropKey = backdrop)
                        val progress = item.watch?.progress?.takeIf { it.isFinite() && it in 0f..1f }
                        val progressState = when (item.watch?.state) {
                            HomeWatchState.Completed -> ContinueWatchingProgressState.Watched
                            HomeWatchState.InProgress -> ContinueWatchingProgressState.InProgress
                            else -> ContinueWatchingProgressState.Pending
                        }
                        HomeFeatureCard(card, resolved, ContinueWatchingCard(item.id, item.title, subtitle,
                            progress?.let { "${(it * 100).toInt()}% watched" }.orEmpty(), progress, progressState, poster, resolved ?: route))
                    }
                    val explanation = when (row.state) {
                        HomeRowState.Unavailable -> row.unavailable_reason ?: "This Home row is unavailable"
                        HomeRowState.Empty -> "No items in this row"
                        else -> listOfNotNull(row.reason, if (row.kind == HomeRowKind.Collection) "Preview · ${cards.size} items" else null).joinToString(" · ")
                    }
                    HomeFeatureRow(row.row_key, row.title, explanation, row.kind, row.state, cards)
                }
            val title = when (state.status) {
                HomeStatus.Unbound, HomeStatus.Idle, HomeStatus.Loading -> "Loading Home"
                HomeStatus.Unsupported -> "Home service unavailable"
                HomeStatus.Error -> "Home could not be loaded"
                HomeStatus.Ready -> if (rows.isEmpty()) "No visible Home rows" else "Home"
            }
            val message = when {
                state.storageBlocked -> "Home changes need storage recovery. Browsing remains available."
                state.recovery != null -> "A previous Home change needs explicit recovery. No change has been retried."
                state.message != null -> state.message
                state.status == HomeStatus.Unsupported -> "This server does not provide a supported Home service."
                state.status == HomeStatus.Ready && rows.isEmpty() -> "Your saved Home preferences have no visible rows."
                state.status in listOf(HomeStatus.Unbound, HomeStatus.Idle, HomeStatus.Loading) -> "Loading your server Home rows."
                else -> "Retry Home or check the server connection."
            }
            return HomeFeatureState(state.status, title, message, rows)
        }
        /** Re-project at activation: a stale frame cannot navigate using a replacement account/cache. */
        fun open(controller: HomeController?, session: SessionState.Authenticated, repository: LibraryRepositoryState?, row: String, item: String): MediaRouteArgs? =
            project(controller, session, repository).rows.firstOrNull { it.key == row }?.items?.firstOrNull { it.card.stableKey == item }?.openRoute

        private fun resolve(session: SessionState.Authenticated, home: HomeResponse, repository: LibraryRepositoryState?, route: MediaRouteArgs): MediaRouteArgs? {
            val scope = repository?.scope ?: return null
            val grant = ContentAccessAuthority.snapshot(scope) ?: return null
            if (scope.canonicalServerUrl != ServerCacheScope.canonicalizeServerUrl(session.serverUrl) || scope.userId != session.user.id ||
                grant.serverId != home.server_id || grant.policyRevision != home.authority.policy_revision || grant.corpusRevision != home.authority.corpus_revision) return null
            val library = when (val detail = DetailCache.resolve(repository, route)) {
                is DetailLoadResult.Movie -> detail.detail.libraryId
                is DetailLoadResult.Series -> detail.detail.series.libraryId
                is DetailLoadResult.Episode -> detail.detail.libraryId
                is DetailLoadResult.Season -> detail.series?.libraryId
                is DetailLoadResult.Missing -> null
            } ?: return null
            return route.copy(libraryId = library).takeIf { ContentAccessAuthority.permits(scope, library) }
        }
    }
}
