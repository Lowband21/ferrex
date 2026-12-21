package com.ferrex.android.tv.ui.channels

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.ui.channels.channelPartialTurnLabel

/** One scroll and focus target per occurrence, including multiple titles
 * from a single turn. Keep the original turn key for the details request. */
internal data class TvUpcomingTitle(
    val item: ChannelItemPresentation,
    val turnKey: String,
    val heading: String,
    val note: String? = null,
)

internal fun ChannelBoardReadModel.upcomingTitles(): List<TvUpcomingTitle> = buildList {
    val current = board.current
    val personal = (this@upcomingTitles as? ChannelBoardReadModel.Personal)?.session
    val replay = personal?.replayingItem == true
    val start = personal?.item_index ?: 0
    if (current != null) {
        current.items.drop(1).forEachIndexed { index, item ->
            val label = when {
                replay -> "Next title"
                current.items.size == 2 -> "This turn"
                else -> "This turn · ${start + index + 2} of ${start + current.items.size}"
            }
            add(TvUpcomingTitle(item, current.key, label))
        }
    }
    if (board.forecastStale) return@buildList
    val lineup = (this@upcomingTitles as? ChannelBoardReadModel.Finite)?.session
    board.future.forEachIndexed { number, turn ->
        turn.items.forEachIndexed { position, item ->
            val label = if (lineup != null) {
                "Title ${lineup.cursor + number + 2} of ${lineup.lineup.entries.size}"
            } else buildString {
                append("Preview · Turn ${number + 1}")
                when {
                    turn.partial -> append(" · Title ${position + 1}")
                    turn.items.size > 1 -> append(" · ${position + 1} of ${turn.items.size}")
                }
            }
            val note = if (turn.partial && position == turn.items.lastIndex)
                channelPartialTurnLabel(board.hasMore && number == board.future.lastIndex) else null
            add(TvUpcomingTitle(item, turn.key, label, note))
        }
    }
}

/** The current card stays on screen as individual titles scroll beside it. */
internal fun ChannelBoardPresentation.tvProgrammePosters(visible: Set<String>): Set<ImageRequestKey> = buildSet {
    fun request(item: ChannelItemPresentation) {
        if (!item.unavailable) item.posterId?.let { add(ImageRequestKey(it, BrowseImageCategory.Poster)) }
    }
    current?.items?.forEachIndexed { index, item -> if (index == 0 || item.key in visible) request(item) }
    if (!forecastStale) future.forEach { turn -> turn.items.forEach { if (it.key in visible) request(it) } }
}
