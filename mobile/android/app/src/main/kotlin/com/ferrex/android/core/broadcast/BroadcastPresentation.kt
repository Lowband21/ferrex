package com.ferrex.android.core.broadcast

import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.Serializable

@Serializable
internal data class WatchGroup(val id: String, val lead: String, val editions: List<WatchEdition>)

@Serializable
internal data class WatchEdition(
    val id: String,
    val position_ms: Long,
    val watched: Boolean,
    val resume: Boolean,
)

@Serializable
internal data class OnAir(
    val channel: String,
    val station: String,
    val number: String,
    val now: Long,
    val can_record: Boolean,
    val own_recording: Boolean? = null,
    val listings: List<AirTime>,
) {
    fun playing(at: Long) = listings.firstOrNull { it.start <= at && at < it.end }

    fun following(at: Long): AirTime? {
        val end = playing(at)?.end ?: at
        return listings.firstOrNull { it.start > at && it.start >= end }
    }
}

@Serializable
internal data class AirTime(
    val start: Long,
    val end: Long,
    val title: String,
    val subtitle: String? = null,
    val end_inferred: Boolean = false,
    val season: Int? = null,
    val episode: Int? = null,
) {
    val label
        get() =
            listOfNotNull(
                    title,
                    if (season != null && episode != null) "S" + season + " E" + episode else null,
                    subtitle?.takeUnless { it == title },
                )
                .joinToString(" · ")
}

internal fun Airing.airTime() = AirTime(start, end, title, subtitle, end_inferred, season, episode)

internal data class WatchCard(
    val lead: Recording,
    val progress: WatchEdition? = null,
    val count: Int = 1,
)

internal val Recording.playable: Boolean
    get() =
        status == "recording" ||
            status == "finalizing" ||
            (media != null && (status == "completed" || status == "partial"))

internal fun BroadcastSchedule.progress(id: String): WatchEdition? =
    shelf.asSequence().flatMap { it.editions }.firstOrNull { it.id == id }

/**
 * Group only editions the server matched by published identity. A growing recording is playable
 * immediately, as is each legacy ungrouped edition.
 */
internal fun BroadcastSchedule.watchCards(genre: String? = null): List<WatchCard> {
    val byId =
        recordings
            .filter { it.playable && (genre == null || it.programme.genre == genre) }
            .associateByTo(linkedMapOf()) { it.id }
    return buildList {
        for (job in byId.values.filter { it.media == null }) {
            add(WatchCard(job))
            byId.remove(job.id)
        }
        for (group in shelf) {
            val editions = group.editions.filter { it.id in byId }
            val mark = editions.find { it.id == group.lead } ?: editions.firstOrNull() ?: continue
            add(WatchCard(byId.getValue(mark.id), mark, editions.size))
            editions.forEach { byId.remove(it.id) }
        }
        byId.values.forEach { add(WatchCard(it)) }
    }
}

internal data class GuideSlot(val start: Long, val end: Long, val programmes: List<Airing>) {
    val span
        get() = end - start

    fun contains(time: Long) = time in start until end
}

/**
 * One half-hour scale in local time. Compute the snap as an elapsed delta so both instances of a
 * repeated hour remain reachable across a clock change.
 */
internal fun BroadcastGuide.anchor(fixed: Boolean, zone: ZoneId = ZoneId.systemDefault()): Long {
    if (fixed) return start
    val local = Instant.ofEpochSecond(now).atZone(zone).toLocalTime()
    return maxOf(start, now - local.toSecondOfDay() % 1800)
}

// A timer chosen from a gap can stop before the next programme.
internal fun Station.gapMinutes(from: Long): Int =
    programmes
        .firstOrNull { it.start >= from }
        ?.let { ((it.start - from) / 60).coerceIn(1L, 60L).toInt() } ?: 60

internal fun Station.slots(anchor: Long): List<GuideSlot> {
    val end = anchor + GuideQuery.WINDOW
    val result = mutableListOf<GuideSlot>()
    var cursor = anchor
    for (show in programmes) {
        val from = maxOf(anchor, show.start)
        val until = minOf(end, show.end)
        if (from >= until) continue
        if (from > cursor) result.add(GuideSlot(cursor, from, emptyList()))
        val last = result.lastOrNull()
        if (
            last != null &&
                last.programmes.isNotEmpty() &&
                (from < last.end || (from == last.end && last.span < 720 && until - from < 720))
        ) {
            result[result.lastIndex] =
                last.copy(end = maxOf(last.end, until), programmes = last.programmes + show)
        } else result.add(GuideSlot(from, until, listOf(show)))
        cursor = maxOf(cursor, until)
    }
    if (cursor < end) result.add(GuideSlot(cursor, end, emptyList()))
    return result
}

internal fun Station.nowAt(now: Long) = programmes.firstOrNull { now in it.start until it.end }

internal fun Station.nextAfter(now: Long): Airing? {
    val current = nowAt(now)
    return programmes.firstOrNull { it.start > now && (current == null || it.start >= current.end) }
}

/**
 * Prefer the decoder's presentation date. Fall back to a lag from the server edge, never the device
 * clock (which can disagree with the guide).
 */
internal fun Signal.playhead(decoderMs: Long?, lag: Long, elapsedMs: Long): Long? {
    val timeline = air ?: return null
    if (decoderMs != null && decoderMs > 0) return decoderMs / 1000
    val edge = first_ms?.plus(duration_ms) ?: (timeline.now * 1000L)
    val advance = if (ended) 0L else elapsedMs.coerceAtLeast(0L)
    return ((edge + advance) / 1000 - lag).coerceAtMost(timeline.now + advance / 1000)
}
