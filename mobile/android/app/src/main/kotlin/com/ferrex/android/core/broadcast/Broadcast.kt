package com.ferrex.android.core.broadcast

import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.util.UUID
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

internal enum class BroadcastAccess {
    Hidden,
    Recordings,
    Live,
}

@Serializable
internal data class BroadcastGuide(
    val version: Int,
    val now: Long,
    val start: Long,
    val end: Long,
    val total: Int,
    val sources: List<BroadcastSource>,
    val channels: List<Station>,
    val initializing: Boolean = false,
    val recordings_available: Boolean = false,
    val read_only: Boolean = false,
    val checks_airing: Boolean = false,
) {
    val access: BroadcastAccess
        get() =
            when {
                version != 1 -> BroadcastAccess.Hidden
                sources.isNotEmpty() -> BroadcastAccess.Live
                recordings_available -> BroadcastAccess.Recordings
                else -> BroadcastAccess.Hidden
            }

    val hasRecorder: Boolean
        get() = access != BroadcastAccess.Hidden

    fun shifted(seconds: Int, zone: ZoneId = ZoneId.systemDefault()): Long =
        when (seconds) {
            // A day button keeps the same local guide time even on a 23- or 25-hour day.
            -86400,
            86400 ->
                Instant.ofEpochSecond(start).atZone(zone).plusDays(seconds / 86400L).toEpochSecond()
            14400 -> end // A free-text search may span a full week.
            else -> start + seconds
        }
}

@Serializable
internal data class BroadcastSource(
    val id: String,
    val name: String,
    val can_record: Boolean,
    val streams: Int? = null,
    val in_use: Int,
    val problem: String? = null,
) {
    fun usage(loading: Boolean) =
        when (streams) {
            null -> "$in_use in use"
            0 -> if (loading && problem == null) "Loading…" else "Unavailable"
            else -> "$in_use of $streams streams in use"
        }
}

@Serializable
internal data class Station(
    val id: String,
    val source: String,
    val name: String,
    val number: String,
    val group: String? = null,
    val favourite: Boolean,
    val hidden: Boolean,
    val order: Int? = null,
    val programmes: List<Airing>,
) {
    val label
        get() =
            listOfNotNull("★".takeIf { favourite }, number.takeIf { it.isNotBlank() }, name)
                .joinToString("  ")

    fun preference(
        favourite: Boolean = this.favourite,
        hidden: Boolean = this.hidden,
        order: Int? = this.order,
    ) = buildJsonObject {
        put("op", "preference")
        put("channel", id)
        putJsonObject("preference") {
            put("favourite", favourite)
            put("hidden", hidden)
            put("order", order)
        }
    }
}

@Serializable
internal data class Airing(
    val id: String,
    val title: String,
    val subtitle: String? = null,
    val description: String? = null,
    val start: Long,
    val end: Long,
    val season: Int? = null,
    val episode: Int? = null,
    val genre: String,
    val new: Boolean? = null,
    val categories: List<String> = emptyList(),
    val end_inferred: Boolean = false,
) {
    val label
        get() = airTime().label

    val series
        get() = episode != null || genre == "series"
}

@Serializable
internal data class BroadcastSchedule(
    val now: Long,
    val storage: DiskStatus,
    val rules: List<Rule>,
    val recordings: List<Recording>,
    val destinations: List<Destination>,
    val shelf: List<WatchGroup> = emptyList(),
    val saved_rule: String? = null,
    val read_only: Boolean = false,
    val choices: List<AiringChoice> = emptyList(),
) {
    /** The channel can be recording even when the visible guide is a different day. */
    fun recordingOn(channel: String, current: String?) =
        recordings
            .asSequence()
            .filter { !it.shared && it.channel == channel && it.status == "recording" }
            .maxWithOrNull(compareBy({ it.programme.id == current }, { it.start }))

    fun alternatives(row: Recording): List<Pair<AiringChoice, Recording>> {
        if (read_only || row.shared || row.status != "conflict") return emptyList()
        return choices
            .filter { it.record.matches(row) }
            .mapNotNull { choice ->
                recordings
                    .firstOrNull { other ->
                        other.status == "upcoming" &&
                            !other.shared &&
                            !other.protected &&
                            choice.skip.matches(other)
                    }
                    ?.let { choice to it }
            }
    }
}

@Serializable
internal data class BookedAiring(
    val id: String,
    val programme: String,
    val revision: String,
    val start: Long,
    val end: Long,
) {
    fun matches(row: Recording) =
        row.id == id && row.programme.id == programme && row.start == start && row.end == end
}

@Serializable
internal data class AiringChoice(val record: BookedAiring, val skip: BookedAiring) {
    fun command() = buildJsonObject {
        put("op", "record_instead")
        put("choice", Json.encodeToJsonElement(AiringChoice.serializer(), this@AiringChoice))
    }
}

@Serializable
internal data class DiskStatus(
    val quota: Long,
    val used: Long,
    val available: Long,
    val trash_hours: Int,
    val problem: String? = null,
)

@Serializable
internal data class Destination(
    val id: String,
    val name: String,
    val series: Boolean,
    val sources: List<String>,
)

@Serializable
internal data class RecordingOptions(
    val before: Int = 0,
    val after: Int = 0,
    val priority: Int = 0,
    val keep_latest: Int? = null,
    val keep_days: Int? = null,
    val destination: String? = null,
    val allow_repeats: Boolean = false,
)

@Serializable
internal data class Rule(
    val id: String,
    val channel: String,
    val source: String,
    val title: String,
    val schedule: JsonObject,
    val options: RecordingOptions,
    val problem: String? = null,
) {
    val kind
        get() = schedule.getValue("kind").jsonPrimitive.content

    val weekly
        get() = kind == "timer" && schedule["weekdays"]?.jsonArray?.isNotEmpty() == true

    val newOnly
        get() = schedule["new_only"]?.jsonPrimitive?.booleanOrNull == true
}

@Serializable
internal data class Recording(
    val id: String,
    val channel: String,
    val source: String,
    val rule: String,
    val station: String,
    val programme: Airing,
    val start: Long,
    val end: Long,
    val status: String,
    val problem: String? = null,
    val protected: Boolean,
    val permanent: Boolean,
    val bytes: Long,
    val duration_ms: Long,
    val recover_until: Long? = null,
    val media: RecordedItem? = null,
    val overlaps: List<String> = emptyList(),
    val shared: Boolean = false,
) {
    fun action(op: String, destination: String? = null) = buildJsonObject {
        put("op", op)
        put("recording", id)
        if (op == "protect") put("protected", !protected)
        if (destination != null) put("library", destination)
    }
}

@Serializable
internal data class RecordedItem(
    val item: String,
    val library: String,
    val file: String,
    val series: String? = null,
) {
    val reference
        get() = ContentId(ContentKind.valueOf(if (series == null) "MOVIE" else "EPISODE"), item)
}

@Serializable
internal class ScreenTicket(
    val id: String,
    val manifest: String,
    val start_at_beginning: Boolean,
    val window_seconds: Int,
) {
    // Position relative to the start of the current window, including
    // growing recordings whose advertised default is the first frame.
    fun livePosition(durationMs: Long): Long? =
        durationMs.takeIf { it > 0 }?.let { (it - 1_500L).coerceAtLeast(0) }

    override fun toString() = "ScreenTicket(redacted)"
}

@Serializable
internal data class Signal(
    val ended: Boolean,
    val problem: String? = null,
    val duration_ms: Long,
    val start_ms: Long = 0,
    val first_ms: Long? = null,
    val air: OnAir? = null,
)

internal data class GuideQuery(
    val query: String = "",
    val favourites: Boolean = false,
    val hidden: Boolean = false,
    val start: Long? = null,
    val offset: Int = 0,
) {
    companion object {
        const val PAGE = 32
        const val WINDOW = 7200L
    }

    /** Start a fresh week at page one. Keep the viewer's hidden-channel choice. */
    fun showings(title: String): GuideQuery {
        val text = title.trim()
        val end = text.offsetByCodePoints(0, minOf(160, text.codePointCount(0, text.length)))
        return GuideQuery(query = text.substring(0, end), hidden = hidden)
    }

    fun adjacent(index: Int, delta: Int, total: Int): Pair<GuideQuery, Int>? {
        val current = offset.toLong() + index
        if (index < 0 || total < 2 || current !in 0L until total.toLong()) return null
        val next = Math.floorMod(current + delta, total.toLong()).toInt()
        if (next.toLong() == current) return null
        return copy(offset = next / PAGE * PAGE) to next % PAGE
    }
}

internal data class Tune(val channel: String? = null, val recording: String? = null) {
    fun body() = buildJsonObject {
        require((channel == null) != (recording == null))
        val kind = if (channel != null) "channel" else "recording"
        put("kind", kind)
        put(kind, channel ?: requireNotNull(recording))
    }
}

/** One UUID survives UI edits and a retry after an uncertain response. */
internal data class RecordingDraft(
    val source: String,
    val channel: String,
    val title: String,
    val kind: String,
    val episode: Boolean,
    val programme: String? = null,
    val rule: String? = null,
    val request: String = UUID.randomUUID().toString(),
    val options: RecordingOptions = RecordingOptions(),
    val start: Long = 0,
    val minutes: Int = 60,
    val weekdays: Set<Int> = emptySet(),
    val zone: String = ZoneId.systemDefault().id,
    val newOnly: Boolean = false,
    val expectedAiring: AirTime? = null,
) {
    val localStart
        get() = Instant.ofEpochSecond(start).atZone(ZoneId.of(zone))

    fun startOn(date: LocalDate): RecordingDraft =
        copy(start = localStart.with(date).toEpochSecond())

    fun startAt(time: LocalTime): RecordingDraft =
        copy(start = localStart.with(time).toEpochSecond())

    // A clock can show the same time twice. Prefer a later occurrence today
    // before treating an earlier reading as a request to cross midnight.
    fun endingAt(time: LocalTime): RecordingDraft? {
        val local = localStart
        val day = local.toLocalDate()
        fun later(date: LocalDate): Long? {
            val wall = date.atTime(time)
            return local.zone.rules
                .getValidOffsets(wall)
                .map { wall.toEpochSecond(it) }
                .firstOrNull { it > start }
        }
        val end = later(day) ?: if (time < local.toLocalTime()) later(day.plusDays(1)) else null
        return endingAtSecond(end ?: return null)
    }

    fun endingAtSecond(end: Long): RecordingDraft? {
        val duration = (end - start) / 60
        return if (duration in 1L..1440L) copy(minutes = duration.toInt()) else null
    }

    fun repeatOn(days: Set<Int>): RecordingDraft {
        val series = days.isNotEmpty()
        return copy(
            weekdays = days,
            episode = series,
            options = if (series == episode) options else options.copy(destination = null),
        )
    }

    fun command() = buildJsonObject {
        if (rule != null) {
            put("op", "revise")
            put("rule", rule)
            if (kind == "series") put("new_only", newOnly)
        } else {
            put("op", "schedule")
            put("request", request)
            put("channel", channel)
            if (kind != "timer" && expectedAiring != null) {
                put(
                    "expected_airing",
                    Json.encodeToJsonElement(AirTime.serializer(), expectedAiring),
                )
            }
            putJsonObject("schedule") {
                put("kind", kind)
                when (kind) {
                    "series",
                    "programme" -> {
                        put("programme", requireNotNull(programme))
                        if (kind == "series") put("new_only", newOnly)
                    }
                    "timer" -> {
                        put("title", title)
                        put("start", start)
                        put("end", start + minutes * 60L)
                        put("zone", zone)
                        putJsonArray("weekdays") { weekdays.sorted().forEach { add(it) } }
                    }
                    else -> {
                        require(kind == "now")
                        if (programme == null && expectedAiring == null) put("seconds", 3600)
                    }
                }
            }
        }
        put("options", Json.encodeToJsonElement(RecordingOptions.serializer(), options))
    }
}

internal fun cancelRule(id: String) = buildJsonObject {
    put("op", "cancel_rule")
    put("rule", id)
}
