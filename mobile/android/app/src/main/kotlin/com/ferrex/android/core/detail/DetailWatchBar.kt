package com.ferrex.android.core.detail

import com.ferrex.presentation.core.BarControl
import com.ferrex.presentation.core.BarIcon
import com.ferrex.presentation.core.BarPlace
import com.ferrex.presentation.core.BarRoom
import com.ferrex.presentation.core.BarScope
import com.ferrex.presentation.core.BarSlot
import com.ferrex.presentation.core.BarWidths
import com.ferrex.presentation.core.DetailActionKind
import com.ferrex.presentation.ffi.watchBar
import com.ferrex.presentation.ffi.watchBarFit
import com.ferrex.presentation.ffi.watchBarList
import com.ferrex.presentation.ffi.watchBarRow

/**
 * A page's watch controls as every Ferrex client places them: Rust's watch bar over the page's own
 * actions and the controls this app adds. The phone and the TV draw it; neither decides what goes where.
 */
internal data class DetailWatchBar(
    val primary: WatchBarItem?,
    val inline: List<WatchBarItem>,
    /** Behind `⋯`, which shows when there are any. */
    val more: List<WatchBarItem>,
    /** Failed reads and writes, each shown with its retry. */
    val retries: List<WatchBarItem>,
    /** The row's places, `⋯` included. */
    val row: List<BarPlace>,
    /** Every control but the retries under one another, for a panel that has no row of its own. */
    val list: List<WatchBarItem>,
) {
    fun item(place: BarPlace): WatchBarItem? = (listOfNotNull(primary) + inline).firstOrNull { it.place == place }

    companion object {
        val Empty = DetailWatchBar(null, emptyList(), emptyList(), emptyList(), emptyList(), emptyList())
    }
}

/** The row's own width and what its controls take of it as they are drawn, all in one unit. */
internal class WatchBarWidth(val row: Double, val more: Double, val gap: Double, val control: (WatchBarItem) -> Double)

internal data class WatchBarItem(
    val place: BarPlace,
    val icon: BarIcon,
    /** The label in the row; [name] is the full one, for `⋯` and a screen reader. */
    val label: String,
    val name: String,
    val enabled: Boolean,
    val reason: String?,
    val target: WatchBarTarget,
)

/** What choosing an item does: one of the page's Rust actions, or a control this app adds. */
internal sealed interface WatchBarTarget {
    data class Action(val action: DetailPageAction) : WatchBarTarget
    data class Extra(val extra: WatchBarExtra) : WatchBarTarget
}

/** A control outside the page's Rust actions: Save, the season, playback or Story tools. */
internal class WatchBarExtra(
    val control: BarControl,
    val label: String,
    val enabled: Boolean = true,
    val reason: String? = null,
    val testTag: String? = null,
    val onSelect: () -> Unit,
) {
    companion object {
        fun save(enabled: Boolean, reason: String?, onSelect: () -> Unit) = WatchBarExtra(
            BarControl.Action(DetailActionKind.SaveToCollection, enabled), "Save to collection", enabled, reason, onSelect = onSelect)
    }
}

/**
 * Places [actions] and [extras] in one bar. With a [width], what the row has no room for waits behind
 * `⋯` too. A few bridge calls per change of controls or width.
 */
internal fun detailWatchBar(
    actions: List<DetailPageAction>,
    extras: List<WatchBarExtra>,
    scope: BarScope,
    room: BarRoom,
    width: WatchBarWidth? = null,
): DetailWatchBar {
    val targets = actions.mapNotNull { action ->
        action.source?.let { BarControl.Action(it, action.enabled) to WatchBarTarget.Action(action) }
    } + extras.map { it.control to WatchBarTarget.Extra(it) }
    if (targets.isEmpty()) return DetailWatchBar.Empty
    fun item(slot: BarSlot): WatchBarItem = when (val target = targets[slot.index.toInt()].second) {
        is WatchBarTarget.Action -> WatchBarItem(slot.place, slot.icon, slot.short?.en ?: target.action.label, target.action.label,
            target.action.enabled, target.action.disabledReason, target)
        is WatchBarTarget.Extra -> WatchBarItem(slot.place, slot.icon, slot.short?.en ?: target.extra.label, target.extra.label,
            target.extra.enabled, target.extra.reason, target)
    }
    val placed = watchBar(targets.map { it.first }, scope, room)
    val bar = if (width == null) placed else {
        val row = (listOfNotNull(placed.primary) + placed.inline).associateBy { it.index.toInt() }
        watchBarFit(placed, BarWidths(targets.indices.map { row[it]?.let { slot -> width.control(item(slot)) } ?: 0.0 },
            width.more, width.gap, width.row))
    }
    return DetailWatchBar(bar.primary?.let(::item), bar.inline.map(::item), bar.more.map(::item), bar.retries.map(::item),
        watchBarRow(bar), watchBarList(bar).map(::item))
}

/** A series' or season's Start over names its first episode, so its bar keeps it apart from Resume. */
internal val DetailPageKind.barScope: BarScope
    get() = when (this) {
        DetailPageKind.Series, DetailPageKind.Season -> BarScope.EPISODES
        else -> BarScope.TITLE
    }

/** The app's stroke icon for each of the bar's. */
internal val BarIcon.browseIcon: String
    get() = when (this) {
        BarIcon.PLAY -> "play"
        BarIcon.RESTART -> "restart"
        BarIcon.SAVE -> "collections"
        BarIcon.MARK_WATCHED -> "mark-watched"
        BarIcon.MARK_UNWATCHED -> "watched"
        BarIcon.CLEAR -> "close"
        BarIcon.UNDO -> "undo"
        BarIcon.RETRY -> "refresh"
        BarIcon.SEASON -> "episodes"
        BarIcon.DEVICES -> "devices"
        BarIcon.FOLLOW -> "channels"
        BarIcon.PREVIEW -> "image"
        BarIcon.REMINDER -> "story"
    }
