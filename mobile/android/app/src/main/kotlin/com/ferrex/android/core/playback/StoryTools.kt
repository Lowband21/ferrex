package com.ferrex.android.core.playback

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** One position in memory only. A seek, hidden surface or discontinuity
 * starts a new run. Parking the same frame keeps the words just heard.
 * Never feed this sample into the optional coverage writer. */
internal class ExchangeRun {
    private var first = -1L
    private var prior = -1L
    private var wall = -1L

    fun clear() {
        first = -1L
        prior = -1L
        wall = -1L
    }

    fun sample(at: Long, now: Long, speed: Float) {
        if (at < 0 || now < 0 || speed !in .1f..4f) return clear()
        if (prior < 0 || at < prior || now < wall ||
            at > prior && (now - wall > 2_000 || at - prior > (now - wall) * speed + 125)) {
            first = at
        }
        first = maxOf(first, at - 30_000)
        prior = at
        wall = now
    }

    fun start(at: Long): Long? = first.takeIf { prior == at && it >= 0 && at - it in 1..30_000 }
}

@Serializable
internal class StoryExchangeRequest(
    @SerialName("file_id") val file: String,
    val revision: String,
    @SerialName("from_ms") val from: Long,
    @SerialName("position_ms") val at: Long,
    val language: String?,
    @SerialName("audio_language") val audio: String?,
)

@Serializable
internal class StoryAnchorRequest(
    @SerialName("file_id") val file: String,
    val revision: String,
    @SerialName("position_ms") val at: Long,
)

@Serializable
internal class StoryPlacesRequest(
    @SerialName("file_id") val file: String,
    @SerialName("limit_ms") val limit: Long?,
    val language: String?,
)

@Serializable
internal class StoryPlace(
    @SerialName("file_id") val file: String,
    @SerialName("file_revision") val edition: String,
    @SerialName("position_ms") val at: Long,
) {
    fun valid() = validStoryId(file) && edition.isNotBlank() && edition.length <= 512 &&
        at in 0 until MAX_POSITION

    companion object {
        const val MAX_POSITION = 604_800_000L
    }
}

@Serializable
internal class StoryAnchor(val anchor: StoryPlace?)

@Serializable
internal class StoryMark(
    @SerialName("start_ms") val at: Long,
    @SerialName("still_ms") val still: Long,
    val kind: String,
)

/** This response contains no dialogue or titles. Even a well-formed
 * response must not let the scan show anything beyond the resume point. */
@Serializable
internal class StoryPlaces(
    @SerialName("file_id") val file: String,
    @SerialName("file_revision") val edition: String,
    @SerialName("duration_ms") val duration: Long,
    val marks: List<StoryMark>,
) {
    fun valid(expected: String, limit: Long?): Boolean {
        if (!file.equals(expected, ignoreCase = true) || !validStoryId(file) ||
            edition.isBlank() || edition.length > 512 || duration !in 1..StoryPlace.MAX_POSITION ||
            marks.size !in 1..480 || marks.first().at != 0L) return false
        val ceiling = minOf(limit ?: duration, duration)
        return marks.indices.all { index ->
            val item = marks[index]
            item.at >= 0 && item.still in item.at until (marks.getOrNull(index + 1)?.at ?: ceiling) &&
                (index == 0 || marks[index - 1].at < item.at) &&
                (item.kind == "chapter" || item.kind == "dialogue" || item.kind == "interval")
        }
    }

    fun point(index: Int) = StoryPlace(file, edition, marks[index].at)
    fun photograph(index: Int) = StoryPlace(file, edition, marks[index].still)
}
