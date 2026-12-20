package com.ferrex.android.core.channels

/** The server protects a prefix only once the lineup has started. A fresh session includes its first title. */
internal val FiniteChannelSession.upcoming: List<FiniteEntry>
    get() = if (!has_started && ticket == null && status == FiniteSessionStatus.Paused) lineup.entries
        else lineup.entries.drop(cursor + 1)

internal fun FiniteChannelSession.acceptsUpcoming(order: List<String>): Boolean {
    if (order.size > 50 || order.distinct().size != order.size || status == FiniteSessionStatus.Exhausted) return false
    if (!has_started && order.isEmpty()) return false
    val available = upcoming
    return order.all { id -> available.any { it.occurrence_id == id } } &&
        available.none { it.locked && it.occurrence_id !in order }
}

/** The only editable identity is an occurrence, even when two episodes have the same name. */
internal data class UpcomingEdit(
    val base: FiniteChannelSession,
    val rows: List<FiniteEntry> = base.upcoming,
    private val history: List<List<FiniteEntry>> = emptyList(),
) {
    val canUndo get() = history.isNotEmpty()
    val changed get() = rows != base.upcoming
    val canReview get() = changed && base.acceptsUpcoming(ids)
    val removed get() = base.upcoming.filterNot { it in rows }
    val ids get() = rows.map { it.occurrence_id }
    fun undo() = history.lastOrNull()?.let { copy(rows = it, history = history.dropLast(1)) } ?: this
    private fun update(next: List<FiniteEntry>) = copy(rows = next, history = (history + listOf(rows)).takeLast(100))
    fun move(index: Int, delta: Int): UpcomingEdit {
        if (index !in rows.indices || index + delta !in rows.indices || delta == 0) return this
        return update(rows.toMutableList().apply { add(index + delta, removeAt(index)) })
    }
    fun remove(index: Int) = if (rows.getOrNull(index)?.locked == false) update(rows.filterIndexed { i, _ -> i != index }) else this
}
