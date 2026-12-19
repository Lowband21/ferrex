package com.ferrex.android.core.home

import com.ferrex.android.core.channels.ChannelHomeCardPresentation
import com.ferrex.android.core.channels.ChannelHomeItemPresentation
import com.ferrex.android.core.channels.ChannelHomePresentation
import com.ferrex.android.core.channels.HomeChannelKindV1
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey

/** The mixed row keeps both original action identities. A programme may also
 * have its own direct card in the very same row. */
internal sealed interface HomeContinueEntry {
    val key: String

    data class Media(val item: HomeFeatureCard) : HomeContinueEntry {
        override val key = "media:${item.card.stableKey}"
    }

    data class Channel(val id: String, val title: String, val programme: String, val progress: Float?,
        val art: ImageRequestKey?, val unavailable: Boolean,
        val backdrop: com.ferrex.android.core.artwork.ArtworkVariant? = null) : HomeContinueEntry {
        override val key = "channel:$id"
    }
}

internal fun ChannelHomeItemPresentation.resumeArt(): ImageRequestKey? =
    wideArt
        ?: posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }

internal fun HomeChannelPlacement?.canResume(card: ChannelHomeCardPresentation?): Boolean =
    this != null && hasPosition && card?.current != null && sessionId == card.sessionId &&
        sessionRevision == card.sessionRevision.toULong() && personal == (card.kind == HomeChannelKindV1.Personal)

internal fun HomeChannelPlacement?.progressFor(card: ChannelHomeCardPresentation?): Float? =
    if (canResume(card)) this?.progress?.takeIf { it.isFinite() && it in 0f..1f } else null

/** Absolute positions come from the authorized Home response. An older server
 * may supply just IDs, in which case it only establishes their own order. */
internal fun homeContinueEntries(row: HomeFeatureRow, ids: List<String>, placements: Map<String, HomeChannelPlacement>,
    presentation: ChannelHomePresentation?): List<HomeContinueEntry> = buildList {
    row.items.forEach { add(HomeContinueEntry.Media(it)) }
    val cards = presentation?.cards.orEmpty().associateBy { it.channelId }
    ids.distinct().forEachIndexed { ordinal, id ->
        val placement = placements[id]
        val denied = presentation?.supported == false || id in presentation?.unavailableChannelIds.orEmpty()
        val card = cards[id]?.takeUnless { denied }
        val unavailable = denied || (card == null && presentation?.failure != null)
        val title = card?.title ?: if (unavailable) "Channel unavailable" else placement?.title ?: "Loading channel…"
        val next = card?.disclosedNext(presentation?.stale == true)
        val programme = card?.current?.let {
            listOfNotNull(it.seriesTitle, it.episodeLabel, it.title).filter(String::isNotBlank).joinToString(" · ")
        } ?: when {
            unavailable -> ""
            card == null -> if (placement?.title == null) "" else "Loading programme…"
            card.sourceCount == 0 -> "No programmes scheduled"
            next != null -> "Up next · ${next.title}"
            else -> "No current programme"
        }
        val index = placement?.continueIndex ?: ordinal
        add(index.coerceIn(0, size), HomeContinueEntry.Channel(id, title, programme,
            placement.progressFor(card), (card?.current ?: next)?.resumeArt()?.takeIf { placement?.backdrop == null }, unavailable,
            placement?.backdrop?.takeIf { card != null }))
    }
}
