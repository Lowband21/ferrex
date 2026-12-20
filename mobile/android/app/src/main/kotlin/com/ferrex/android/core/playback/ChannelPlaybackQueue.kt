package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource

/** Retained channel sessions feed this projection even when their board is not mounted. */
internal fun channelPlaybackQueue(definition: ChannelDocument?, document: ChannelSessionDocument,
    currentKey: String?, canSkip: Boolean, followed: Boolean = false,
    identity: (CollectionMediaId) -> ChannelMediaIdentity? = { null }): PlaybackQueueSnapshot {
    val rows = mutableListOf<QueueItem>()
    fun row(key: String, media: CollectionMediaId, title: String, duration: Long?, position: Long,
        played: Boolean, attention: Boolean, forecast: Boolean = false, required: Boolean = false): QueueItem {
        val metadata = identity(media)
        val subtitle = listOfNotNull(metadata?.seriesTitle,
            metadata?.seasonNumber?.let { season -> metadata.episodeNumber?.let { episode -> "S%02d E%02d".format(season, episode) } },
            "Required".takeIf { required }).joinToString(" · ")
        return QueueItem(key, media.id, title, subtitle, metadata?.posterId?.let { "poster:$it" },
            duration?.takeIf { it > 0 }?.toULong(), position.coerceAtLeast(0).toULong(), played,
            attention, !forecast && !attention)
    }
    // A retained slot may outlive access to its media. Do not enrich it from the local cache.
    fun committed(item: CommittedTurnItem, played: Boolean, session: PersonalChannelSession): QueueItem {
        val current = item.occurrence_id == currentKey
        if (item.notice != null) return QueueItem(item.occurrence_id, null, "Unavailable programme",
            "", null, null, 0uL, false, true, false)
        return row(item.occurrence_id, item.media_id, item.title,
            if (current) session.duration_ms ?: item.duration_ms else item.duration_ms,
            if (current) session.position_ms else item.initial_position_ms,
            played, current && session.status == PersonalSessionStatus.NeedsAttention)
    }
    val previous: QueueItem?
    val next: QueueItem?
    val nextEnabled: Boolean
    val naturalNext: QueueItem?
    val nextTurn: Boolean
    when (document) {
        is ChannelSessionDocument.Finite -> {
            val session = document.session
            session.lineup.entries.forEachIndexed { index, item -> rows += row(item.occurrence_id, item.media_id,
                item.title, if (item.occurrence_id == currentKey) session.duration_ms ?: item.duration_ms else item.duration_ms,
                if (item.occurrence_id == currentKey) session.position_ms else item.resume_position_ms,
                index < session.cursor, item.occurrence_id == currentKey && session.status == FiniteSessionStatus.NeedsAttention, required = item.locked) }
            previous = rows.getOrNull(session.cursor - 1)?.takeIf { canSkip && !followed }
            next = rows.getOrNull(session.cursor + 1)
            nextEnabled = canSkip && next != null && session.status != FiniteSessionStatus.Exhausted
            naturalNext = next; nextTurn = false
        }
        is ChannelSessionDocument.Personal -> {
            val session = document.session
            session.current_turn?.items?.forEachIndexed { index, item ->
                rows += committed(session.displayItem(item), index < session.item_index, session)
            }
            // Replaying a delivery from an older turn gives us one real
            // successor, independent of the future schedule preview.
            val replay = session.replayNext?.let { committed(session.displayItem(it), false, session) }
            val successor = replay ?: session.next_item?.let { item -> rows.firstOrNull { it.key == item.occurrence_id } }
            if (replay != null) rows += replay
            val firstForecast = rows.size
            if (!session.future.stale) session.future.turns.forEach { turn -> turn.items.forEachIndexed { index, item ->
                rows += row("forecast:${turn.preview_turn_key}:$index", item.media_id, item.title,
                    item.duration_ms, item.resume_position_ms, false, false, forecast = true)
            } }
            val current = rows.indexOfFirst { it.key == currentKey }
            previous = session.previous_item?.let(session::displayItem)
                ?.takeIf { canSkip && !followed && it.notice == null && it.occurrence_id != currentKey }
                ?.let { committed(it, true, session) }
            naturalNext = successor ?: current.takeIf { it >= 0 }?.let { rows.getOrNull(it + 1) }
            // A companion can only request NextTurn on a personal channel.
            // The local player offers NextItem separately from skipping the turn.
            nextTurn = followed
            next = if (followed) rows.getOrNull(firstForecast)?.takeUnless { session.replayingItem } else naturalNext
            nextEnabled = canSkip && (!followed || !session.replayingItem)
        }
    }
    return PlaybackQueueSnapshot(QueueFacts(QueueSource.CHANNEL, definition?.title ?: "Channel",
        currentKey, rows.size.toUInt(), previous, next, nextEnabled, upNext = naturalNext, channelNextTurn = nextTurn), rows)
}
