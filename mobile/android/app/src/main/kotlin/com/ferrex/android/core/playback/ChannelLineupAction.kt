package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.android.core.channels.ChannelSessionDocument
import com.ferrex.android.core.channels.FiniteSessionStatus
import com.ferrex.android.core.channels.PersonalSessionStatus
import com.ferrex.android.core.channels.displayItem
import com.ferrex.android.core.channels.replayingItem

/** The open lineup can advance a whole turn, or explicitly finish a finite list.
 * Only an active native source can issue this action. It cannot start a forecast row.
 */
internal data class ChannelLineupAction(
    val kind: Kind,
    val key: String,
    val generation: Long,
    private val directive: String,
) {
    enum class Kind { NextTurn, SkipLast, NextTitle }
}

internal fun channelLineupAction(
    context: ChannelPlaybackContext,
    document: ChannelSessionDocument?,
    generation: Long,
    itemNavigation: Boolean,
): ChannelLineupAction? {
    val kind = when (context) {
        is ChannelPlaybackContext.Personal -> {
            val session = (document as? ChannelSessionDocument.Personal)?.session ?: return null
            val turn = session.current_turn ?: return null
            val current = turn.items.getOrNull(session.item_index) ?: return null
            if (session.status != PersonalSessionStatus.Playing || session.ticket != context.ticket ||
                session.displayItem(current).notice != null || current.occurrence_id != context.ticket.ticket.occurrence_id ||
                current.viewing_id != context.ticket.viewing_binding.viewing_id) return null
            // A replay is a single delivery. The subsequent history item is not another turn to skip.
            if (session.replayingItem) return null
            ChannelLineupAction.Kind.NextTurn
        }
        is ChannelPlaybackContext.Finite -> {
            val session = (document as? ChannelSessionDocument.Finite)?.session ?: return null
            if (session.status != FiniteSessionStatus.Playing || session.ticket != context.ticket ||
                session.lineup.entries.getOrNull(session.cursor)?.occurrence_id != context.ticket.occurrence_id) return null
            when {
                session.cursor == session.lineup.entries.lastIndex -> ChannelLineupAction.Kind.SkipLast
                !itemNavigation -> ChannelLineupAction.Kind.NextTitle
                else -> return null
            }
        }
    }
    val ticket = when (context) {
        is ChannelPlaybackContext.Finite -> context.ticket
        is ChannelPlaybackContext.Personal -> context.ticket.ticket
    }
    return ChannelLineupAction(kind, ticket.occurrence_id, generation, ticket.directive_id)
}
