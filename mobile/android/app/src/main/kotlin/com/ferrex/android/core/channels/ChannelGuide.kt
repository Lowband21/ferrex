package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId

/** A saved place in the guide is descriptive only. A persisted "playing" session can outlive its player. */
internal data class ChannelGuidePlace(
    val title: String? = null,
    val positionMs: Long = 0,
    val durationMs: Long? = null,
    val finished: Boolean = false,
    val waiting: Boolean = false,
    val needsAttention: Boolean = false,
) {
    val fraction: Float? get() = durationMs?.takeIf { it > 0 && positionMs > 0 }
        ?.let { (positionMs.toFloat() / it).coerceIn(0f, 1f) }
}

internal val ChannelDocument.archived: Boolean get() = when (this) {
    is ChannelDocument.Finite -> definition.archived
    is ChannelDocument.Personal -> definition.archived
}
internal val ChannelDocument.unavailable: Boolean get() =
    this is ChannelDocument.Finite && definition.collection_source_state == "unavailable"

internal fun ChannelDocument.guideItem(
    mode: ChannelMode?, device: String, session: ChannelSessionDocument?,
    identity: (CollectionMediaId, CanonicalSeriesKey?) -> ChannelMediaIdentity? = { _, _ -> null },
): ChannelDirectoryItem {
    // Only an admitted episode can use a series name. Guide rows never
    // fetch a detail page or try to recover a withdrawn title from cache.
    fun label(media: CollectionMediaId, title: String, series: CanonicalSeriesKey? = null): String {
        if (media.kind != "episode") return title
        val show = identity(media, series)?.seriesTitle?.trim()?.takeIf { it.isNotEmpty() } ?: return title
        return if (title.equals(show, ignoreCase = true) || title.startsWith("$show · ", ignoreCase = true)) title else "$show · $title"
    }
    val shared = access?.channel_progress == com.ferrex.android.core.collections.ChannelProgress.Shared
    val active = !shared && mode?.active_channel_id == id
    val place = if (archived || unavailable) null
    else if (shared) access?.shared_bookmark?.let { ChannelGuidePlace(it.title, it.position_ms) }
    else if (session?.channelId != id) null else when (this) {
        is ChannelDocument.Finite -> (session as? ChannelSessionDocument.Finite)?.session?.let { saved ->
            // Resume can still be pinned to an older lineup after a definition edit.
            if (saved.status == FiniteSessionStatus.Exhausted) ChannelGuidePlace(finished = true)
            else saved.lineup.entries.getOrNull(saved.cursor)?.let { item ->
                ChannelGuidePlace(if (saved.status == FiniteSessionStatus.NeedsAttention) item.title
                    else label(item.media_id, item.title), saved.position_ms, saved.duration_ms ?: item.duration_ms,
                    needsAttention = saved.status == FiniteSessionStatus.NeedsAttention)
            }
        }
        is ChannelDocument.Personal -> (session as? ChannelSessionDocument.Personal)?.session?.let { saved ->
            val row = saved.current_turn?.items?.getOrNull(saved.item_index)?.let(saved::displayItem)
            val item = row?.takeIf { it.notice == null && saved.status in setOf(PersonalSessionStatus.Playing, PersonalSessionStatus.Paused) }
            ChannelGuidePlace(item?.let { label(it.media_id, it.title, it.canonical_series_key) },
                if (item == null) 0 else saved.position_ms, item?.let { saved.duration_ms ?: it.duration_ms },
                waiting = saved.status == PersonalSessionStatus.Waiting,
                needsAttention = row?.notice != null || saved.status == PersonalSessionStatus.NeedsAttention)
        }
    }
    return ChannelDirectoryItem(id, revision, title, if (this is ChannelDocument.Personal) ChannelProgramKind.Personal else ChannelProgramKind.Finite,
        (this as? ChannelDocument.Finite)?.definition?.preview?.entries?.size,
        (this as? ChannelDocument.Personal)?.definition?.sources?.size, active, archived, unavailable,
        active && mode?.device_id != device, place, access)
}

internal val ChannelDirectoryItem.kindLabel: String get() = when (kind) {
    ChannelProgramKind.Personal -> "Personal · $sourceCount ${if (sourceCount == 1) "source" else "sources"}"
    ChannelProgramKind.Finite -> "Lineup · $savedItemCount ${if (savedItemCount == 1) "title" else "titles"}"
} + when {
    access == null || access.visibility == "private" -> ""
    else -> " · " + access.visibility.replaceFirstChar { it.uppercase() } + if (access.is_owner) "" else " · View only"
}

internal val ChannelDirectoryItem.statusLabel: String? get() = when {
    archived -> "Archived"
    unavailable -> "Collection unavailable"
    access?.channel_progress == com.ferrex.android.core.collections.ChannelProgress.Shared -> "Shared progress"
    activeElsewhere -> "Selected on another device"
    place?.needsAttention == true -> "Needs attention"
    place?.waiting == true -> "Waiting for new episodes"
    place?.finished == true -> "Lineup finished"
    activeMode -> "Selected here"
    else -> null
}

internal fun ChannelBoardPresentation.containsProgramme(expected: ChannelItemPresentation): Boolean {
    fun matches(item: ChannelItemPresentation) = item.canOpen(expected)
    return current?.items?.any(::matches) == true || (!forecastStale && future.any { it.items.any(::matches) })
}
