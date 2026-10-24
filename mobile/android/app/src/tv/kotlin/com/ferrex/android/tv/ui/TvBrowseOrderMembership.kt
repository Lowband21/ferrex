package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.ResolvedLibraryQueryIndex

/**
 * Membership of Browse cards in the live admitted order, indexed once per order instance.
 *
 * A [ResolvedLibraryQueryIndex] never changes its items in place, so a new membership can only
 * arrive with a new instance. Comparing instances by identity (never data-class equality, which
 * walks every item) lets each card check cost one hash lookup instead of a scan of the whole
 * order, with the same answer as `order.items.any { kind, library and id match }`.
 * Confined to the main thread: Browse cells and their callbacks both query from the UI thread.
 */
internal class TvBrowseOrderMembership {
    private data class Member(val kind: String, val libraryId: String, val mediaId: String)

    private var indexed: ResolvedLibraryQueryIndex? = null
    private var members: Set<Member> = emptySet()

    /**
     * [admitted] runs before anything else, so an order that is not the current admitted one is
     * never indexed. A route without a library cannot match, as no order entry lacks one.
     */
    fun contains(order: ResolvedLibraryQueryIndex, route: MediaRouteArgs, admitted: () -> Boolean): Boolean {
        if (!admitted()) return false
        val libraryId = route.libraryId ?: return false
        if (indexed !== order) {
            members = order.items.mapTo(HashSet(order.items.size * 2)) { Member(it.media_id.kind, it.library_id, it.media_id.id) }
            indexed = order
        }
        return Member(route.mediaType.routeValue, libraryId, route.mediaId) in members
    }
}
