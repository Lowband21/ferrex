package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import com.ferrex.presentation.ffi.seriesEpisodeOrderKey
import kotlinx.coroutines.launch

/** Reuse the archive projection between source/watch publications; ticks patch only native progress. */
internal class SeriesPlaybackQueueSource {
    private var route: PlaybackRouteContract? = null
    private var library: LibraryRepositoryState? = null
    private var watch: WatchRepositoryState? = null
    private var snapshot: PlaybackQueueSnapshot? = null
    private var sequence: EpisodeSequence? = null
    fun read(route: PlaybackRouteContract, library: LibraryRepositoryState, watch: WatchRepositoryState,
        sequence: EpisodeSequence? = null): PlaybackQueueSnapshot? {
        if (this.route == route && this.library === library && this.watch === watch && this.sequence === sequence) return snapshot
        this.route = route; this.library = library; this.watch = watch
        this.sequence = sequence
        return seriesPlaybackQueue(route, library, watch, sequence).also { snapshot = it }
    }
}

/** Uses G's canonical ordering policy; no native host interprets Specials independently. */
internal fun seriesPlaybackQueue(route: PlaybackRouteContract, library: LibraryRepositoryState,
    watch: WatchRepositoryState, sequence: EpisodeSequence? = null): PlaybackQueueSnapshot? {
    val source = ordinaryPlaybackTarget(route) ?: return null
    val detail = DetailCache.resolve(library, source)
    val episode = (detail as? DetailLoadResult.Episode)?.detail
    val series = episode?.let { DetailCache.resolve(library,
        source.copy(mediaType = BrowseMediaType.Series, mediaId = it.seriesId)) as? DetailLoadResult.Series }
    if (episode != null && series != null) {
        val caller = source.copy(mediaType = BrowseMediaType.Series, mediaId = series.detail.series.id)
        val ordered = if (sequence == null) {
            series.detail.episodes.mapNotNull { entry ->
                seriesEpisodeOrderKey(entry.seasonNumber.toUInt(), entry.episodeNumber.toUInt(), entry.playbackTargetId != null)
                    ?.let { it to entry }
            }.sortedBy { it.first }.map { it.second }
        } else {
            // An explicitly placed special is playable. A partial publication
            // cannot silently jump over an entry that has not been hydrated.
            val rows = series.detail.episodes.associateBy { it.id }
            val seen = HashSet<String>()
            sequence.episodes.mapNotNull { id ->
                rows[id]?.takeIf { it.playbackTargetId != null && seen.add(id) }
            }.takeIf { it.size == sequence.episodes.size }.orEmpty()
        }
        val entries = ordered.map { entry ->
            val progress = watch.mediaProgress(entry.id)
            QueueItem(key = entry.id, mediaId = entry.id, title = entry.title,
                subtitle = "${series.detail.series.title} · S%02d E%02d".format(entry.seasonNumber, entry.episodeNumber),
                poster = (series.detail.series.images.poster ?: entry.images.poster)?.let { "poster:${it.iid}" },
                durationMs = progress?.durationSeconds?.takeIf { it > 0 }?.let { (it * 1000).toULong() }
                    ?: entry.runtimeMinutes?.takeIf { it > 0 }?.let { it.toULong() * 60_000uL },
                positionMs = ((progress?.positionSeconds ?: 0.0).coerceAtLeast(0.0) * 1000).toULong(),
                played = progress?.isCompleted == true, needsAttention = false, available = entry.playbackTargetId != null)
        }
        val cursor = entries.indexOfFirst { it.key == episode.id }
        if (cursor >= 0) return PlaybackQueueSnapshot(
            QueueFacts(QueueSource.SERIES, series.detail.series.title, episode.id, entries.size.toUInt(),
                entries.getOrNull(cursor - 1), entries.getOrNull(cursor + 1), false, upNext = null, channelNextTurn = false), entries,
            ordered.mapNotNull { entry -> DetailRouteContracts.episodeStartOver(entry, caller)?.let { entry.id to it } }.toMap(),
            series.detail.seasons.firstOrNull { it.seasonNumber == episode.seasonNumber }?.let { season ->
                QueueSeriesReturn(episode.seriesId, season.id, episode.id, episode.libraryId)
            })
    }
    val movie = (detail as? DetailLoadResult.Movie)?.detail
    val title = episode?.title ?: movie?.title ?: "Now Playing"
    val progress = watch.mediaProgress(route.logicalMediaId)
    val entry = QueueItem(route.logicalMediaId, route.logicalMediaId, title, "",
        (movie?.images?.poster ?: (detail as? DetailLoadResult.Episode)?.parentSeries?.images?.poster)?.let { "poster:${it.iid}" },
        progress?.durationSeconds?.takeIf { it > 0 }?.let { (it * 1000).toULong() },
        ((progress?.positionSeconds ?: 0.0).coerceAtLeast(0.0) * 1000).toULong(), progress?.isCompleted == true, false, true)
    return PlaybackQueueSnapshot(QueueFacts(QueueSource.ONE_OFF, title, entry.key, 1u, null, null, false, upNext = null, channelNextTurn = false), listOf(entry))
}

/** Coalesces only presentation reads, keyed by the actual source and library publication. */
internal class SeriesQueueHydration {
    private var job: kotlinx.coroutines.Job? = null
    private var attempted: Pair<com.ferrex.android.core.channels.ChannelBinding,PlaybackRouteContract>? = null
    private var publication: LibraryRepositoryState? = null
    fun cancel() { job?.cancel();job=null;attempted=null;publication=null }
    fun request(scope: kotlinx.coroutines.CoroutineScope, binding: com.ferrex.android.core.channels.ChannelBinding,
        route: PlaybackRouteContract, read: () -> LibraryRepositoryState, current: () -> Boolean,
        force: Boolean=false, load: suspend () -> Unit, loaded: () -> Unit): Boolean {
        val demand=binding to route
        if (job?.isActive==true || !force && attempted==demand && publication===read()) return false
        job=scope.launch {
            try { load();if(current()) loaded() }
            finally { if(current()) {attempted=demand;publication=read()} }
        }
        return true
    }
}
