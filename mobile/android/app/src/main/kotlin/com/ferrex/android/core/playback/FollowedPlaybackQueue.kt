package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.remote.Item
import com.ferrex.android.core.remote.Session
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource

/** Pushed session facts provide ordinary order; channel order stays with its retained controller. */
internal fun followedPlaybackQueue(session: Session, positionUs: Long?, display: (Item) -> CompanionDisplay?,
    channel: Pair<ChannelDocument?, ChannelSessionDocument>? = null): PlaybackQueueSnapshot {
    if (session.channel != null && channel != null) {
        val current = when (val document = channel.second) {
            is ChannelSessionDocument.Finite -> document.session.lineup.entries.getOrNull(document.session.cursor)
                ?.takeIf { it.media_id.id == session.item.id.value }?.occurrence_id
            is ChannelSessionDocument.Personal -> document.session.current_turn?.items?.getOrNull(document.session.item_index)
                ?.takeIf { it.media_id.id == session.item.id.value }?.occurrence_id
        }
        return channelPlaybackQueue(channel.first, channel.second, current, canSkip = true)
    }
    val items = listOf(session.item) + session.queue
    val rows = items.mapIndexed { index, item ->
        val metadata = display(item)
        QueueItem("remote:${session.id.value}:$index:${item.id.value}", item.id.value,
            metadata?.title ?: "Title unavailable", metadata?.subtitle.orEmpty(), null,
            if (index == 0) session.duration_us?.let { it / 1000uL } else null,
            if (index == 0) (positionUs ?: 0).coerceAtLeast(0).toULong() / 1000uL else 0uL,
            false, false, true)
    }
    return PlaybackQueueSnapshot(QueueFacts(if (session.channel != null) QueueSource.CHANNEL else QueueSource.SERIES,
        session.channel?.title ?: display(session.item)?.title ?: "Now Playing", rows.first().key,
        rows.size.toUInt(), null, rows.getOrNull(1), session.channel != null), rows)
}
