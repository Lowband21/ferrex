package com.ferrex.android.core.home

import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.watch.*
import java.util.Locale

internal data class HomeFeatureCard(
    val card: LibraryMediaCard, val openRoute: MediaRouteArgs?, val continueCard: ContinueWatchingCard,
    val playRoute: MediaRouteArgs? = null,
    val playLabel: String? = null,
    val resumeLabel: String? = null,
    val continueCaption: HomeContinueCaption = HomeContinueCaption(
        if (openRoute != null) ContinueDetailsAvailability.Available else ContinueDetailsAvailability.Unavailable,
        card.subtitle,
    ),
)
internal data class HomeFeatureRow(val key: String, val title: String, val subtitle: String, val kind: HomeRowKind,
    val state: HomeRowState, val items: List<HomeFeatureCard>, val destination: HomeRowDestination? = null,
    val catalog: List<com.ferrex.connectivity.HomeCatalogSlot> = emptyList()) {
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
        fun project(controller: HomeController?, session: SignedInSession, repository: LibraryRepositoryState?, backdropSize: BackdropImageSize? = null,
            allowColdDetails: Boolean = false, includeChannels: Boolean = false): HomeFeatureState {
            val state = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey)
                ?: HomeState(status = HomeStatus.Unsupported)
            val home = state.home
            // Refreshing a retained Home must not insert a loading band and shift its rows.
            // Controller status remains Loading so action admission still waits for settlement.
            val status = if (state.status == HomeStatus.Loading && home != null) HomeStatus.Ready else state.status
            val rows = home?.rows.orEmpty().filterNot { it.hidden || it.state == HomeRowState.Hidden ||
                it.kind == HomeRowKind.Channels && !includeChannels }
                .sortedWith(compareByDescending<HomeRow> { it.pinned }.thenBy { it.position }.thenBy { it.row_key })
                .map { row ->
                    val source = if (row.kind == HomeRowKind.ContinueWatching) BrowseSourceSurface.HomeContinueWatching else BrowseSourceSurface.HomeShelf
                    val cards = if (row.state != HomeRowState.Ready) emptyList() else row.items.map { item ->
                        // Continue retains its existing action-target detail entry; other cards open their logical identity.
                        val action = item.playback.takeIf { row.kind == HomeRowKind.ContinueWatching }
                        val route = MediaRouteArgs(BrowseMediaType.fromApi(action?.target_media_type?.name?.lowercase() ?: item.media_id.kind),
                            action?.target_media_id ?: item.media_id.id, null, source)
                        val resolved = resolve(session, requireNotNull(home), repository, route)
                        val open = resolved ?: route.takeIf { allowColdDetails }
                        val unavailable = if (open == null) "Details unavailable until the authorized library cache is ready" else null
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
                        val playRoute = playRoute(item, source)?.let { resolve(session, requireNotNull(home), repository, it) }
                        HomeFeatureCard(card, open, ContinueWatchingCard(item.id, item.title, subtitle,
                            progress?.let { "${(it * 100).toInt()}% watched" }.orEmpty(), progress, progressState, poster, resolved ?: route),
                            playRoute = playRoute,
                            playLabel = item.playback?.hint?.let { when (it) {
                                HomePlaybackHint.Play -> "Play"
                                HomePlaybackHint.Resume -> "Resume"
                                HomePlaybackHint.NextEpisode -> "Play next episode"
                            } },
                            resumeLabel = item.watch?.position_seconds?.takeIf { it.isFinite() && it >= 0 && it < Long.MAX_VALUE.toDouble() }?.toLong()?.let { seconds ->
                                val clock = if (seconds >= 3600) String.format(Locale.ROOT, "%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
                                    else String.format(Locale.ROOT, "%d:%02d", seconds / 60, seconds % 60)
                                "Resume · $clock"
                            }?.takeIf { item.playback?.hint == HomePlaybackHint.Resume },
                            continueCaption = HomeContinueCaption(
                                if (open != null) ContinueDetailsAvailability.Available else ContinueDetailsAvailability.Unavailable,
                                item.subtitle,
                            ))
                    }
                    val explanation = when (row.state) {
                        HomeRowState.Unavailable -> row.unavailable_reason ?: "This Home row is unavailable"
                        HomeRowState.Empty -> "No items in this row"
                        else -> listOfNotNull(row.reason, if (row.kind == HomeRowKind.Collection) "Preview · ${cards.size} items" else null).joinToString(" · ")
                    }
                    HomeFeatureRow(row.row_key, row.title, explanation, row.kind, row.state, cards, row.destination(),
                        row.catalog.takeIf { row.state == HomeRowState.Ready }.orEmpty())
                }
            val title = when (status) {
                HomeStatus.Unbound, HomeStatus.Idle, HomeStatus.Loading -> "Loading Home"
                HomeStatus.Unsupported -> "Home service unavailable"
                HomeStatus.Error -> "Home could not be loaded"
                HomeStatus.Ready -> if (rows.isEmpty()) "No visible Home rows" else "Home"
            }
            val message = when {
                state.storageBlocked -> "Home changes need storage recovery. Browsing remains available."
                state.recovery != null -> "A previous Home change needs explicit recovery. No change has been retried."
                state.message != null -> state.message
                status == HomeStatus.Unsupported -> "This server does not provide a supported Home service."
                status == HomeStatus.Ready && rows.isEmpty() -> "Your saved Home preferences have no visible rows."
                status in listOf(HomeStatus.Unbound, HomeStatus.Idle, HomeStatus.Loading) -> "Loading your server Home rows."
                else -> "Retry Home or check the server connection."
            }
            return HomeFeatureState(status, title, message, rows)
        }
        /** Re-project at activation: a stale frame cannot navigate using a replacement account/cache. */
        fun open(controller: HomeController?, session: SignedInSession, repository: LibraryRepositoryState?, row: String, item: String, allowColdDetails: Boolean = false): MediaRouteArgs? =
            project(controller, session, repository, allowColdDetails = allowColdDetails).rows.firstOrNull { it.key == row }?.items?.firstOrNull { it.card.stableKey == item }?.openRoute

        /** Cache hydration may supply an owner during the read; only the admitted logical occurrence must stay the same. */
        fun isCurrentDetails(controller: HomeController?, session: SignedInSession, repository: LibraryRepositoryState?,
            row: String, item: String, captured: MediaRouteArgs): Boolean =
            open(controller, session, repository, row, item, allowColdDetails = true)?.copy(libraryId = null) == captured.copy(libraryId = null)

        /** A Home read can use the authorized work before a reference supplies its library.
         * Retained rows from a refresh or a different session cannot start that read. */
        fun isCurrentConnection(
            controller: HomeController?, session: SignedInSession, scope: ServerCacheScope,
            row: String, key: String, route: MediaRouteArgs,
        ): Boolean {
            val grant = ContentAccessAuthority.snapshot(scope) ?: return false
            val snapshot = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey) ?: return false
            val home = snapshot.home ?: return false
            return snapshot.status == HomeStatus.Ready && session.user.id == grant.accountId &&
                ServerCacheScope.canonicalizeServerUrl(session.serverUrl) == scope.canonicalServerUrl &&
                home.server_id == grant.serverId && home.authority.policy_revision == grant.policyRevision &&
                home.authority.corpus_revision == grant.corpusRevision &&
                route.libraryId?.let { ContentAccessAuthority.permits(scope, it) } != false &&
                isCurrentDetails(controller, session, null, row, key, route)
        }

        fun openRow(controller: HomeController?, session: SignedInSession, rowKey: String): HomeRowDestination? {
            val state = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey) ?: return null
            if (state.status != HomeStatus.Ready) return null
            return state.home?.rows?.firstOrNull { it.row_key == rowKey }?.destination()
        }

        /** Capture only the clicked current occurrence; re-run after asynchronous watch refresh. */
        fun capturePlay(controller: HomeController?, session: SignedInSession, repository: LibraryRepositoryState?, rowKey: String, itemKey: String): HomePlayCapture? {
            val state = controller?.admittedState(session.serverUrl, session.user.id, session.sessionKey) ?: return null
            if (state.status != HomeStatus.Ready) return null
            val home = state.home ?: return null
            val row = home.rows.firstOrNull { it.row_key == rowKey && !it.hidden && it.state == HomeRowState.Ready } ?: return null
            val item = row.items.firstOrNull { it.id == itemKey } ?: return null
            val source = if (row.kind == HomeRowKind.ContinueWatching) BrowseSourceSurface.HomeContinueWatching else BrowseSourceSurface.HomeShelf
            val route = playRoute(item, source)?.let { resolve(session, home, repository, it) } ?: return null
            val start = if (row.kind != HomeRowKind.ContinueWatching) null else when (item.playback?.hint) {
                HomePlaybackHint.Resume -> item.watch?.position_seconds?.takeIf { it.isFinite() && it >= 0.0 }
                HomePlaybackHint.NextEpisode, HomePlaybackHint.Play -> 0.0
                null -> null
            }
            return HomePlayCapture(ServerCacheScope.canonicalizeServerUrl(session.serverUrl), session.user.id, session.sessionKey,
                ContentAccessAuthority.state.value.epoch, home.server_id, home.authority, home.layout_revision, home.catalog_revision,
                rowKey, itemKey, row.collection_id, row.definition_revision, route, item.playback, start)
        }

        fun isCurrentPlay(capture: HomePlayCapture, controller: HomeController?, session: SignedInSession, repository: LibraryRepositoryState?): Boolean =
            capturePlay(controller, session, repository, capture.rowKey, capture.itemKey) == capture

        private fun playRoute(item: HomeItem, source: BrowseSourceSurface): MediaRouteArgs? {
            val action = item.playback ?: return null
            return MediaRouteArgs(BrowseMediaType.fromApi(action.target_media_type.name.lowercase()), action.target_media_id, null, source)
        }

        private fun resolve(session: SignedInSession, home: HomeResponse, repository: LibraryRepositoryState?, route: MediaRouteArgs): MediaRouteArgs? {
            val scope = repository?.scope ?: return null
            val grant = ContentAccessAuthority.snapshot(scope) ?: return null
            if (scope.canonicalServerUrl != ServerCacheScope.canonicalizeServerUrl(session.serverUrl) || scope.userId != session.user.id ||
                grant.serverId != home.server_id || grant.policyRevision != home.authority.policy_revision || grant.corpusRevision != home.authority.corpus_revision) return null
            val library = DetailCache.libraryId(repository, route) ?: return null
            return route.copy(libraryId = library).takeIf { ContentAccessAuthority.permits(scope, library) }
        }
    }
}
