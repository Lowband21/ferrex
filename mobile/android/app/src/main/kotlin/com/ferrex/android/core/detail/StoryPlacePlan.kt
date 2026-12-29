package com.ferrex.android.core.detail

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackStartPositionResolver
import com.ferrex.android.core.playback.StoryPlace
import com.ferrex.android.core.playback.StoryPlaces
import com.ferrex.android.core.playback.validStoryId
import com.ferrex.presentation.core.EpisodeProgress
import com.ferrex.presentation.core.PlaybackFacts
import com.ferrex.presentation.core.ProgressFact
import java.io.IOException

/** A short-lived list of ordinary play targets from the current detail
 * visit. No names, synopses or thumbnails of potentially unseen episodes. */
internal class PlaceTitle(val route: PlaybackRouteContract, val label: String?, val season: Int? = null) {
    fun starting(at: Long) = route.copy(startOver = at == 0L, startPositionSeconds = at / 1000.0)
}

/** An explicit start keeps the old Resume time even after the new
 * player has begun writing progress. Never persist this second position. */
internal class StoryReturnPoint(val route: PlaybackRouteContract, val episode: String?, val at: Long)

internal class StoryPlacePlan(
    val titles: List<PlaceTitle>,
    val target: PlaybackRouteContract,
    val returning: Boolean,
    private val targetEpisode: String? = titles.lastOrNull { it.route.targetMediaId == target.targetMediaId }?.label,
) {
    /** Skip familiar seasons only on request. Use the first playable
     * opening in the selected list even if the library has gaps. */
    fun adjacentSeason(cursor: PlaceCursor, forward: Boolean): PlaceCursor? {
        if (!cursor.episodes || cursor.confirm) return null
        val here = titles.getOrNull(cursor.title)?.season ?: return null
        val adjacent = if (forward) titles.firstOrNull { (it.season ?: here) > here }
            else titles.lastOrNull { (it.season ?: here) < here }
        val season = adjacent?.season ?: return null
        return PlaceCursor(titles.indexOfFirst { it.season == season }, episodes = true)
    }

    fun returnPoint(limit: Long?, chosen: PlaybackRouteContract): StoryReturnPoint? {
        if (!returning) return null
        val at = limit ?: if (target.startOver) 0L else return null
        if (chosen.targetMediaId == target.targetMediaId && chosen.startPositionSeconds == at / 1000.0) return null
        val prior = target.copy(startPositionSeconds = at / 1000.0, startOver = at == 0L)
        return StoryReturnPoint(prior, targetEpisode, at)
    }

    /** A series resume can defer reading its timestamp until the user
     * actually presses Resume. The preview needs that ceiling as well.
     * Never turn an unavailable position into permission to look ahead. */
    suspend fun limit(progress: PlaybackResumeProgressProvider?): Long? {
        if (!returning || titles.last().route.targetMediaId != target.targetMediaId) return null
        // An episode may have an in-progress series badge before its
        // own position arrives. Do not treat that as a cold visit.
        val at = if (target.startOver || PlaybackStartPositionResolver.requiresServerResume(target)) {
            val result = progress?.fetchResumeProgress(target.logicalMediaId)
            if (result !is ApiResult.Success) throw IOException()
            val row = result.data
            if (row == null || row.mediaId != target.logicalMediaId) throw IOException()
            PlaybackStartPositionResolver.fromServerProgress(row)
        } else target.initialStartPositionMs
        if (at !in 1..StoryPlace.MAX_POSITION) throw IOException()
        return at
    }

    val first: PlaceCursor get() = when {
        titles.size == 1 -> PlaceCursor(0)
        !returning -> PlaceCursor(0, episodes = true)
        target.startOver -> PlaceCursor(titles.lastIndex)
        else -> PlaceCursor(titles.lastIndex - 1)
    }

    fun anchorIndex(anchor: StoryPlace?, limit: Long?): Int? {
        if (!returning || anchor == null || !anchor.valid()) return null
        return titles.indexOfFirst { it.route.targetMediaId.equals(anchor.file, ignoreCase = true) }
            .takeIf { it >= 0 && (it != titles.lastIndex || limit == null || anchor.at < limit) }
    }
}

/** Base the search on the admitted Play or Resume target. The series badge
 * includes watched episodes anywhere in the series, even when the selected
 * pilot has no resume. A missing progress read is a separate case. */
internal fun DetailPageModel.findPlacePlan(loaded: DetailLoadResult, action: DetailPageAction): StoryPlacePlan? {
    if (!action.enabled || loaded.route != route) return null
    val target = action.playbackContract ?: return null
    val episodes = detailFacts?.playback as? PlaybackFacts.Episodes
    if (episodes != null && episodes.progress != EpisodeProgress.Ready) return null
    val resume = action.kind == DetailPageActionKind.Resume || !target.startOver
    if (!resume) {
        if (episodes?.serverResume == true || episodes?.next == ProgressFact.Unread) return null
        // A completed season read checks every playable episode directly.
        // Its result stands even if the optional parent badge is missing.
        if (loaded !is DetailLoadResult.Season && watchState?.state == DetailWatchStateKind.Unknown) return null
    }
    val returning = resume || watchState?.state == DetailWatchStateKind.InProgress && episodes?.nextIsFirst != true
    return storyPlacePlan(loaded, target, returning)
}

/** A cold series starts with one still per regular episode. A returning
 * one can only move as far as the current target. An episode page is
 * scoped to its own file, just like the ordinary Play action. */
internal fun storyPlacePlan(
    detail: DetailLoadResult,
    target: PlaybackRouteContract,
    returning: Boolean,
): StoryPlacePlan? {
    if (target.channelOccurrence != null || !validStoryId(target.targetMediaId)) return null
    val all = when (detail) {
        is DetailLoadResult.Movie -> {
            if (target.mediaType != BrowseMediaType.Movie ||
                target.logicalMediaId != detail.detail.id || target.targetMediaId != detail.detail.fileId) return null
            listOf(PlaceTitle(target, null))
        }
        is DetailLoadResult.Missing -> return null
        else -> {
            if (target.mediaType != BrowseMediaType.Episode) return null
            val episodes = when (detail) {
                is DetailLoadResult.Series -> detail.detail.episodes
                is DetailLoadResult.Season -> detail.episodes
                is DetailLoadResult.Episode -> listOf(detail.detail)
                else -> return null
            }
            val current = episodes.singleOrNull { it.id == target.logicalMediaId && it.fileId == target.targetMediaId }
                ?: return null
            val ordered = episodes.asSequence().filter {
                it.libraryId == current.libraryId && it.seriesId == current.seriesId &&
                    (it.seasonNumber > 0 && it.episodeNumber > 0 || it.id == current.id)
            }.sortedWith(compareBy(EpisodeDetail::seasonNumber, EpisodeDetail::episodeNumber))
            ordered.mapNotNull {
                val route = DetailRouteContracts.episodeStartOver(it, detail.route) ?: return@mapNotNull null
                if (!validStoryId(route.targetMediaId)) return@mapNotNull null
                PlaceTitle(route, "S${it.seasonNumber} E${it.episodeNumber}", it.seasonNumber)
            }.toList()
        }
    }
    val index = all.indexOfFirst {
        it.route.logicalMediaId == target.logicalMediaId && it.route.targetMediaId == target.targetMediaId
    }
    if (index < 0) return null
    if (returning && target.startOver && index == 0 &&
        (detail is DetailLoadResult.Series || detail is DetailLoadResult.Season)) return null
    // "Play next" at 00:00 is a boundary before the next episode. The
    // last familiar episode can be explored, the new one stays hidden.
    val selected = when {
        !returning -> all
        target.startOver && index > 0 -> all.take(index)
        else -> all.take(index + 1)
    }
    // A multi-episode file without offsets could reveal an unstarted
    // episode even if that episode itself falls outside the selected range.
    val files = selected.mapTo(hashSetOf()) { it.route.targetMediaId.lowercase() }
    val logical = selected.mapTo(hashSetOf()) { it.route.logicalMediaId }
    if (files.size != selected.size || logical.size != selected.size ||
        all.drop(selected.size).any { it.route.targetMediaId.lowercase() in files || it.route.logicalMediaId in logical }) return null
    return StoryPlacePlan(selected, target, returning, all[index].label)
}

/** An episode pass narrows the search. A moment pass backs up one
 * picture and waits for explicit Play. A timer can never cross to the
 * next episode from a moment pass. */
internal data class PlaceCursor(
    val title: Int,
    val mark: Int = 0,
    val episodes: Boolean = false,
    val confirm: Boolean = false,
    val backedUp: Boolean = false,
) {
    fun step(lastTitle: Int, lastMark: Int): PlaceCursor? = when {
        confirm -> null
        episodes && title < lastTitle -> PlaceCursor(title + 1, episodes = true)
        episodes -> null
        mark < lastMark -> PlaceCursor(title, mark + 1)
        else -> null
    }

    // One read at a time. After a jump, prepare Earlier as well as
    // Next. Neither direction can cross a title in a pass through moments.
    fun nearby(lastTitle: Int, lastMark: Int): List<PlaceCursor> {
        if (confirm) return emptyList()
        val next = step(lastTitle, lastMark)
        val previous = if (episodes || mark > 0) earlier() else null
        val second = next?.step(lastTitle, lastMark)
        return listOfNotNull(next, previous, second, second?.step(lastTitle, lastMark))
    }

    fun newHere(): PlaceCursor = when {
        episodes -> PlaceCursor((title - 1).coerceAtLeast(0))
        else -> PlaceCursor(title, (mark - 1).coerceAtLeast(0), confirm = true, backedUp = mark > 0)
    }

    fun earlier(): PlaceCursor? = when {
        mark > 0 -> PlaceCursor(title, mark - 1, confirm = confirm)
        title > 0 -> PlaceCursor(title - 1, episodes = episodes)
        else -> null
    }

    fun withAnchor(anchor: StoryPlace, row: StoryPlaces): PlaceCursor? {
        if (!anchor.file.equals(row.file, ignoreCase = true) || anchor.edition != row.edition ||
            anchor.at !in 0 until row.duration) return null
        val found = row.marks.indexOfLast { it.at <= anchor.at && it.still <= anchor.at }
        return if (found < 0) null else PlaceCursor(title, found)
    }
}
