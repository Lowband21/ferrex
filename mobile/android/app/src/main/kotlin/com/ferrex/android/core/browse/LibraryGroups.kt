package com.ferrex.android.core.browse

import kotlin.math.roundToInt

/** Compact ranges in the admitted order. Keep positions even for uncached cards. */
internal data class BrowseSortGroup(val start: Int, val label: String)

internal class LibraryGroups private constructor(
    val field: BrowseSortField,
    private val runs: List<BrowseSortGroup>,
    private val total: Int,
) {
    val last get() = runs.lastIndex
    fun label(at: Int) = runs[at].label
    fun members(at: Int) = runs[at].start until (runs.getOrNull(at + 1)?.start ?: total)
    fun at(position: Int): Int {
        val i = runs.binarySearchBy(position) { it.start }
        return if (i >= 0) i else (-i - 2).coerceAtLeast(0)
    }
    // Preserve useful fast seeking when a filter leaves a single long run.
    // That one label and its sweep remain stable as the position changes.
    val lastStop get() = if (last == 0) total - 1 else last
    fun ordinal(stop: Int): Int = if (last == 0) 0 else stop
    fun memberAt(stop: Int): Int = if (last == 0) stop else runs[stop].start
    fun stopAt(position: Int): Int = if (last == 0) position.coerceIn(0, lastStop) else at(position)
    fun destination(fraction: Float): Int = (fraction.coerceIn(0f, 1f) * lastStop).roundToInt()
    fun leading(firstVisible: Int, headerCount: Int, atEnd: Boolean): Int =
        if (atEnd) lastStop else stopAt(firstVisible - headerCount)

    companion object {
        fun from(order: ResolvedLibraryQueryIndex, cells: Int): LibraryGroups? =
            if (cells == order.items.size) create(order.query.sort, order.sortGroups, cells) else null

        fun create(field: BrowseSortField, runs: List<BrowseSortGroup>, total: Int): LibraryGroups? {
            if (runs.firstOrNull()?.start != 0 || runs.size > total) return null
            var previous = -1
            for (run in runs) {
                if (run.start <= previous || run.start >= total || run.label.isBlank()) return null
                previous = run.start
            }
            return LibraryGroups(field, runs, total)
        }
    }
}
