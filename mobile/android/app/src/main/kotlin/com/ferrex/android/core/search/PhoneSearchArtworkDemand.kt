package com.ferrex.android.core.search

import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.VisibleImageRequestPlanner

/** Built only when accepted pages/projection change; frame updates inspect a bounded row window. */
internal class PhoneSearchArtworkDemand(private val rows: List<PhoneSearchRow>) {
    val indexByKey = rows.mapIndexed { index, row -> row.key to index }.toMap()
    fun keys(visibleKeys: List<String>): List<ImageRequestKey> {
        val indices = visibleKeys.take(MAX_KEYS).mapNotNull(indexByKey::get).distinct().sorted()
        if (indices.isEmpty()) return emptyList()
        val visible = indices.mapNotNull { (rows[it].row as? SearchResultRow.Resolved)?.imageKey }.distinctBy { it.cacheKey }
        val neighbors = indices.flatMap { index ->
            val start = (index - OVERSCAN).coerceAtLeast(0)
            val end = (index + OVERSCAN + 1).coerceAtMost(rows.size)
            VisibleImageRequestPlanner.visibleWindowKeys(rows.subList(start, end), listOf(index - start), OVERSCAN) {
                (it.row as? SearchResultRow.Resolved)?.imageKey
            }
        }
        return VisibleImageRequestPlanner.mergeVisibleWithCappedPrefetch(visible, neighbors, MAX_KEYS - visible.size)
    }
    companion object { const val MAX_KEYS = 50; const val OVERSCAN = 4; const val MAX_READY = 256 }
}
