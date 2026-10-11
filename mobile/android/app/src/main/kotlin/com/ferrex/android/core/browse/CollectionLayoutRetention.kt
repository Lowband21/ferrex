package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionAuthority

/** Bounded transient view state only; route ownership and persisted phone viewports stay elsewhere. */
internal class CollectionLayoutRetention<V>(private val authority: CollectionAuthority?, private val maxVisits: Int = 16) {
    private val visits = LinkedHashMap<String, MutableMap<CollectionViewMode, V>>(maxVisits + 1, .75f, true)
    init { require(maxVisits > 0) }

    fun get(current: CollectionAuthority?, visit: String, mode: CollectionViewMode): V? =
        if (current == null || current != authority) null else visits[visit]?.get(mode)

    fun put(current: CollectionAuthority?, visit: String, mode: CollectionViewMode, value: V): Boolean {
        if (current == null || current != authority || visit.isBlank()) return false
        visits.getOrPut(visit) { mutableMapOf() }[mode] = value
        while (visits.size > maxVisits) visits.remove(visits.keys.first())
        return true
    }
}
