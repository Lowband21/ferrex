package com.ferrex.android.ui.home

import androidx.compose.runtime.mutableStateMapOf
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailLoadResult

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
