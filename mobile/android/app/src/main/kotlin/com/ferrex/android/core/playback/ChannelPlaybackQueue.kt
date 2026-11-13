package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource

/** Retained channel sessions feed this projection even when their board is not mounted. */
internal fun channelPlaybackQueue(definition: ChannelDocument?, document: ChannelSessionDocument,
    currentKey: String?, canSkip: Boolean,
    identity: (CollectionMediaId) -> ChannelMediaIdentity? = { null }): PlaybackQueueSnapshot {
    val rows = mutableListOf<QueueItem>()
    fun row(key: String, media: CollectionMediaId, title: String, duration: Long?, position: Long,
        played: Boolean, attention: Boolean, forecast: Boolean = false): QueueItem {
        val metadata = identity(media)
        val subtitle = listOfNotNull(metadata?.seriesTitle,
            metadata?.seasonNumber?.let { season -> metadata.episodeNumber?.let { episode -> "S%02d E%02d".format(season, episode) } }).joinToString(" · ")
        return QueueItem(key, media.id, title, subtitle, metadata?.posterId?.let { "poster:$it" },
            duration?.takeIf { it > 0 }?.toULong(), position.coerceAtLeast(0).toULong(), played,
            attention, !forecast && !attention)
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
                index < session.cursor, item.occurrence_id == currentKey && session.status == FiniteSessionStatus.NeedsAttention) }
            previous = rows.getOrNull(session.cursor - 1)?.takeIf { canSkip }
            next = rows.getOrNull(session.cursor + 1)
            nextEnabled = canSkip && next != null && session.status != FiniteSessionStatus.Exhausted
            naturalNext = next; nextTurn = false
        }
        is ChannelSessionDocument.Personal -> {
            val session = document.session
            session.current_turn?.items?.forEachIndexed { index, item -> rows += row(item.occurrence_id, item.media_id,
                item.title, if (item.occurrence_id == currentKey) session.duration_ms ?: item.duration_ms else item.duration_ms,
                if (item.occurrence_id == currentKey) session.position_ms else item.initial_position_ms,
                index < session.item_index, item.notice != null || (item.occurrence_id == currentKey && session.status == PersonalSessionStatus.NeedsAttention)) }
            session.future.turns.forEach { turn -> turn.items.forEachIndexed { index, item ->
                rows += row("forecast:${turn.preview_turn_key}:$index", item.media_id, item.title,
                    item.duration_ms, item.resume_position_ms, false, false, forecast = true)
            } }
            val current = rows.indexOfFirst { it.key == currentKey }
            fun neighbor(item: CommittedTurnItem) = row(item.occurrence_id, item.media_id,
                item.title, item.duration_ms, 0, false, item.notice != null)
            previous = session.previous_item?.takeIf { canSkip }?.let(::neighbor)
            naturalNext = session.next_item?.let(::neighbor) ?: rows.getOrNull(current + 1)
            next = naturalNext
            nextTurn = false
            nextEnabled = canSkip
        }
    }
    return PlaybackQueueSnapshot(QueueFacts(QueueSource.CHANNEL, definition?.title ?: "Channel",
        currentKey, rows.size.toUInt(), previous, next, nextEnabled, upNext = naturalNext, channelNextTurn = nextTurn), rows)
}
