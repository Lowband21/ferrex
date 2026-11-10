package com.ferrex.android.navigation

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.presentation.core.ItemKey

/**
 * The host half of the navigation controller's ResolveRestore on the phone and TV: existing
 * authorized library reads only, with no operation replay or playback preparation. Null means a
 * read failed and nothing can be concluded; the controller then keeps the stored stack for Retry.
 */
internal suspend fun restoreLibraries(repository: LibraryRepository, binding: RouteRestoreBinding, selectedLibraryId: String?): List<LibraryInfo>? {
    val scope = ServerCacheScope.from(binding.identity.serverUrl, binding.identity.accountId)
    if (scope.authorizationKey != binding.grantKey || scope.authorizationEpoch != binding.epoch) return null
    val loaded = repository.refreshLibraries(scope, selectedLibraryId, syncSelected = false)
    val failed = loaded.freshness is LibraryFreshness.ErrorRetryable ||
        loaded.freshness is LibraryFreshness.CorruptRebuilding || loaded.freshness is LibraryFreshness.Syncing
    return if (failed) null else loaded.libraries.filter { it.id in binding.permittedLibraries }
}

/** Which of [routes]' items no longer exist in the [allowed] libraries, once [also] and theirs are read. */
internal suspend fun missingRestoreItems(repository: LibraryRepository, binding: RouteRestoreBinding, allowed: List<LibraryInfo>,
    routes: List<Pair<ItemKey, MediaRouteArgs>>, also: Set<String> = emptySet()): List<ItemKey>? {
    val scope = ServerCacheScope.from(binding.identity.serverUrl, binding.identity.accountId)
    val required = also + routes.mapNotNull { it.second.libraryId?.takeIf { id -> id in binding.permittedLibraries } }
    if (required.any { allowed.none { library -> library.id == it } }) return null
    for (library in allowed.filter { it.id in required }) {
        val synced = when (library.kind) {
            LibraryKind.Movies -> repository.syncMovieLibrary(scope, library, allowed)
            LibraryKind.Series -> continue // Restore the permitted route; its visible detail hydrates only that series bundle.
            LibraryKind.Unknown -> return null
        }
        // An empty/partial offline cache cannot prove deletion. Only complete fresh media can.
        if (synced.scope != scope || synced.selectedLibraryId != library.id ||
            synced.freshness !is LibraryFreshness.Fresh && synced.freshness !is LibraryFreshness.Empty) return null
    }
    return routes.filter { (_, route) ->
        route.libraryId !in binding.permittedLibraries || allowed.none { it.id == route.libraryId } ||
            route.mediaType == BrowseMediaType.Movie && DetailCache.resolve(repository.state.value, route) is DetailLoadResult.Missing
    }.map { it.first }
}
