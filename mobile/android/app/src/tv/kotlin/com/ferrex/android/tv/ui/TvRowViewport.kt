package com.ferrex.android.tv.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.BringIntoViewSpec

/** Row scrolling runs after native focus search has chosen and attached a target. */
@OptIn(ExperimentalFoundationApi::class)
internal val TvRowOwnedScroll = object : BringIntoViewSpec {
    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float): Float = 0f
}

@OptIn(ExperimentalFoundationApi::class)
internal val TvDefaultFocusScroll = object : BringIntoViewSpec {}

internal data class TvGridRowWindow(val rows: Int, val rowHeight: Int, val height: Int) {
    fun firstRow(focused: Int, current: Int, total: Int): Int =
        current.coerceIn((focused + 1 - rows).coerceAtLeast(0), focused)
            .coerceAtMost((total - rows).coerceAtLeast(0))
}

internal fun tvGridRowWindow(capacity: Int, gap: Int, preferred: Int, minimum: Int): TvGridRowWindow {
    val height = capacity.coerceAtLeast(1)
    val minimumRows = if (height >= 2 * minimum + gap) 2 else 1
    val rows = ((height + gap) / (preferred + gap).coerceAtLeast(1)).coerceAtLeast(minimumRows)
    val rowHeight = ((height - (rows - 1) * gap) / rows).coerceAtLeast(1)
    return TvGridRowWindow(rows, rowHeight, rows * rowHeight + (rows - 1) * gap)
}

/**
 * Browse poster rows are chosen first: the most rows whose art (the row less its caption, at 2:3)
 * keeps [minimumArtShare] of the column width. The art never grows past its column. A 1080p TV
 * (960x540dp) gets three rows of posters about Home's three-row size.
 */
internal fun tvPosterGridRowWindow(
    capacity: Int, gap: Int, columnWidth: Int, caption: Int, minimumArtShare: Float = TvPosterGridArtShare,
): TvGridRowWindow {
    val height = capacity.coerceAtLeast(1)
    fun rowHeight(rows: Int) = (height - (rows - 1) * gap) / rows
    val rows = (TvPosterGridMaxRows downTo 2).firstOrNull { rows ->
        (rowHeight(rows) - caption) * 2f / 3f >= minimumArtShare * columnWidth
    } ?: 1
    val rowHeight = rowHeight(rows).coerceAtLeast(1)
    return TvGridRowWindow(rows, rowHeight, rows * rowHeight + (rows - 1) * gap)
}

internal const val TvPosterGridArtShare = 0.8f
private const val TvPosterGridMaxRows = 8

/** Edges include the inter-shelf spacing. The last edge is the content end. */
internal fun tvShelfEdges(
    keys: List<String>, sizes: Map<String, Int>, gap: Int, leading: Int, trailing: Int,
): List<Int>? {
    var top = leading
    val edges = mutableListOf(0)
    keys.forEachIndexed { index, key ->
        top += (sizes[key] ?: return null) + if (index < keys.lastIndex) gap else trailing
        edges.add(top)
    }
    return edges
}

internal fun tvShelfWindowEnd(edges: List<Int>, start: Int, capacity: Int): Int? =
    edges.lastOrNull { it > start && it - start <= capacity }

internal fun tvShelfStart(edges: List<Int>, target: Int, current: Int, capacity: Int): Int? {
    val top = edges[target]
    val end = edges[target + 1]
    if (end - top > capacity) return null
    val earliest = edges.first { end - it <= capacity }
    return edges.last { it <= current }.coerceIn(earliest, top)
}
