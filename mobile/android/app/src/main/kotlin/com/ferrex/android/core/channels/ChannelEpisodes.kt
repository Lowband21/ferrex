package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
internal data class EpisodeWindow(val season_number: Int, val first_episode: Int? = null, val last_episode: Int? = null) {
    fun validate() {
        require(season_number in 0..65535)
        require(if (first_episode == null) last_episode == null
            else last_episode != null && first_episode in 0..65535 && last_episode in first_episode..65535)
    }

    fun label() = when {
        first_episode == null -> "Season $season_number"
        first_episode == last_episode -> "S$season_number · E$first_episode"
        else -> "S$season_number · E$first_episode–E$last_episode"
    }
}

@Serializable
internal sealed class IncludedEpisodes {
    @Serializable @SerialName("all") data object All : IncludedEpisodes()
    @Serializable @SerialName("only") data class Only(val windows: List<EpisodeWindow>) : IncludedEpisodes()

    fun label() = when (this) {
        All -> "All episodes"
        is Only -> if (windows.isEmpty()) "No episodes selected" else windows.joinToString("   ·   ", transform = EpisodeWindow::label)
    }
}

/** Compare the union the server saves. An empty include list deliberately
 * skips a series. A missing edit preserves the saved selection. */
internal fun episodeUnion(windows: List<EpisodeWindow>): IncludedEpisodes.Only {
    windows.forEach(EpisodeWindow::validate)
    val result = mutableListOf<EpisodeWindow>()
    for ((season, values) in windows.groupBy { it.season_number }.toSortedMap()) {
        if (values.any { it.first_episode == null }) result += EpisodeWindow(season)
        else for (next in values.sortedBy { it.first_episode }) {
            val last = result.lastOrNull()
            if (last != null && last.season_number == season && next.first_episode!! <= last.last_episode!! + 1)
                result[result.lastIndex] = last.copy(last_episode = maxOf(last.last_episode, next.last_episode!!))
            else result += next
        }
    }
    return IncludedEpisodes.Only(result)
}

internal fun episodeWindow(season: String, first: String, last: String): EpisodeWindow? {
    fun number(input: String) = input.trim().takeIf { it.all { c -> c in '0'..'9' } }?.toIntOrNull()?.takeIf { it in 0..65535 }
    val index = number(season) ?: return null
    if (first.isBlank() && last.isBlank()) return EpisodeWindow(index)
    val a = number(first) ?: return null
    val b = if (last.isBlank()) a else number(last) ?: return null
    return EpisodeWindow(index, a, b).takeIf { b >= a }
}

@Serializable
internal data class QualifiedEpisodes(
    val canonical_series_key: CanonicalSeriesKey, val selection: IncludedEpisodes, val selection_revision: Long,
    val content_revision: Long, val policy_revision: Long, val series_id: CollectionMediaId? = null,
    val title: String? = null, val editable: Boolean,
)

@Serializable
internal data class EpisodeEdit(
    val series_id: CollectionMediaId, val expected_selection_revision: Long, val selection: IncludedEpisodes,
)

internal typealias EpisodeEdits = Map<CanonicalSeriesKey, EpisodeEdit>

@Serializable
internal data class EpisodePreviewRequest(val version: Int = 1, val preview: PersonalPreviewRequest, val edits: List<EpisodeEdit>)

@Serializable
internal data class EpisodePreviewResponse(
    val version: Int, val channel_id: String? = null, val expected_definition_revision: Long? = null,
    val preview: PersonalChannelPreview, val selections: List<QualifiedEpisodes>,
)

@Serializable
internal data class SavedEpisodePage(
    val version: Int, val channel_id: String, val definition_revision: Long,
    val items: List<QualifiedEpisodes>, val next_cursor: String? = null,
)

internal fun EpisodeEdits.validate() {
    require(size <= 50 && values.distinctBy { it.series_id }.size == size)
    for ((key, edit) in this) {
        ChannelFollowTarget(edit.series_id, key).validate()
        require(edit.expected_selection_revision >= 0)
        if (edit.selection is IncludedEpisodes.Only) {
            require(edit.selection.windows.size <= 100 && edit.selection == episodeUnion(edit.selection.windows))
        }
    }
}

internal fun validateEpisodeChoices(binding: ChannelBinding, rows: List<QualifiedEpisodes>, edits: EpisodeEdits = emptyMap()) {
    val byKey = rows.associateBy { it.canonical_series_key }
    require(byKey.size == rows.size)
    require(rows.mapNotNull { it.series_id }.let { it.size == it.distinct().size })
    for (row in rows) {
        require(row.content_revision == binding.corpusRevision && row.policy_revision == binding.policyRevision)
        require(row.selection_revision >= 0 && row.canonical_series_key.provider == "tmdb" && row.canonical_series_key.series_id > 0)
        if (row.series_id == null) require(row.title == null && !row.editable)
        else {
            ChannelFollowTarget(row.series_id, row.canonical_series_key).validate()
            require(!row.title.isNullOrBlank())
        }
        if (row.selection is IncludedEpisodes.Only) {
            require(row.selection.windows.size <= 100)
            row.selection.windows.forEach(EpisodeWindow::validate)
        }
    }
    edits.validate()
    for ((key, edit) in edits) {
        val row = requireNotNull(byKey[key])
        require(row.editable && row.selection_revision == edit.expected_selection_revision && row.selection == edit.selection)
    }
}

@Serializable internal enum class ChannelActivityKind { @SerialName("played") Played, @SerialName("skipped") Skipped }

/** History contains no playback authority. Redacted items have no fallback
 * from the local catalogue, even when an occurrence is still in memory. */
@Serializable
internal data class ChannelActivityEvent(
    val event_id: String, val recorded_at_ms: Long, val kind: ChannelActivityKind, val occurrence_id: String,
    val viewing_id: String? = null, val turn_id: String? = null, val source_id: String? = null, val item: ChannelSummaryItemV1? = null,
) {
    fun validate() {
        channelUuid(event_id)
        channelUuid(occurrence_id)
        require(recorded_at_ms > 0)
        listOfNotNull(viewing_id, turn_id, source_id).forEach(::channelUuid)
        item?.let {
            channelUuid(it.media_id.id)
            require(it.media_id.kind in setOf("movie", "episode") && it.title.isNotBlank())
            require(it.occurrence_id == occurrence_id && it.turn_id == turn_id && it.source_id == source_id)
            it.canonical_media_key?.let { key ->
                key.validate()
                require((key is CanonicalMediaKey.Movie) == (it.media_id.kind == "movie"))
            }
        }
    }
}

@Serializable
internal data class ChannelActivityPage(
    val version: Int, val channel_id: String, val items: List<ChannelActivityEvent>, val next_cursor: String? = null,
)

internal fun validChannelCursor(value: String?) = value == null || (value.isNotBlank() && value.length <= 8192 && value.none(Char::isISOControl))
