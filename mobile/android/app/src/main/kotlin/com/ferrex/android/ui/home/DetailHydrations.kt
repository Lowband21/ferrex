package com.ferrex.android.ui.home

import androidx.compose.runtime.mutableStateMapOf
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.hydrationFor

/**
 * Detail pages hydrated during one browse visit, bounded to [limit] routes.
 * Compose's state map iterates in hash order, so the write order is kept beside it: a full
 * cache evicts its oldest route, never one the caller keeps (the page on screen and its caller).
 */
internal class DetailHydrations(private val limit: Int = 24) {
    private val entries = mutableStateMapOf<MediaRouteArgs, DetailLoadResult>()
    private val order = LinkedHashSet<MediaRouteArgs>()

    val values: Collection<DetailLoadResult> get() = entries.values

    operator fun get(route: MediaRouteArgs): DetailLoadResult? = entries[route]

    /**
     * The newest page loaded this visit for [route]'s media, rebound to [route]. A season chip or a
     * sibling step changes a series frame's selection, and so its route, but not its details.
     */
    fun adopt(route: MediaRouteArgs): DetailLoadResult? =
        order.toList().asReversed().firstNotNullOfOrNull { entries[it]?.hydrationFor(route) }

    fun put(route: MediaRouteArgs, result: DetailLoadResult, vararg keep: MediaRouteArgs?) {
        if (route !in entries && entries.size >= limit) order.firstOrNull { it != route && it !in keep }?.let(this::remove)
        order.remove(route)
        order.add(route)
        entries[route] = result
    }

    fun remove(route: MediaRouteArgs) {
        entries.remove(route)
        order.remove(route)
    }
}

/**
 * What a targeted resolve for [target] shows: its details rebound to [target] when they name the
 * same media in a library [permits] still allows, otherwise the retryable unavailable page.
 */
internal fun admitHydratedDetail(target: MediaRouteArgs, result: ApiResult<DetailLoadResult>?, permits: (String) -> Boolean): DetailLoadResult =
    (result as? ApiResult.Success)?.data?.hydrationFor(target)?.takeIf { it.route.libraryId?.let(permits) == true }
        ?: DetailLoadResult.Missing(target, "Details unavailable", "Couldn't load this media. Retry details or check the connection.", target.libraryId)
