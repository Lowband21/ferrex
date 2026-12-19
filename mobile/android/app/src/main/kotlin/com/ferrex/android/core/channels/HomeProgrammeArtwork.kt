package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.connectivity.ProgrammeReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withTimeoutOrNull

/** Presentation only, scoped to the admitted Home read. One batch of
 * programmes and at most one batch of their distinct parent series. */
internal class HomeProgrammeArtwork(
    private val resolve: suspend (ChannelBinding, List<CollectionMediaId>) -> List<ProgrammeReference>,
    private val current: (ChannelHomeReadState) -> Boolean,
    private val local: (ChannelBinding, CollectionMediaId) -> ChannelMediaIdentity?,
) {
    private var visit: ChannelHomeReadState? = null
    private val cache = linkedMapOf<CollectionMediaId, ProgrammeReference>()
    private var visible = emptySet<CollectionMediaId>()
    private val revision = MutableStateFlow(0L)
    val revisions = revision.asStateFlow()

    suspend fun load(next: ChannelHomeReadState) {
        if (visit === next) return
        val binding = next.key?.binding
        if (binding != visit?.key?.binding) cache.clear()
        visit = next
        visible = emptySet()
        val cards = next.summaries?.cards ?: return
        if (binding == null || !next.fresh || next.supported != true || !current(next)) return
        val programmes = cards.mapNotNull { it.current?.media_id } + cards.mapNotNull { card ->
            card.next_preview?.takeIf { !card.preview_stale || it.occurrence_id != null }?.media_id
        }
        visible = programmes.distinct().take(24).toSet()
        // Cached cards become eligible again when the viewport moves back.
        if (visible.any(cache::containsKey)) revision.value++
        val missing = visible.filter { id ->
            if (id in cache) false else {
                val identity = local(binding, id)
                identity?.posterId == null || identity.wideArt == null ||
                    (id.kind == "episode" && identity.seriesTitle.isNullOrBlank())
            }
        }
        suspend fun fetch(ids: List<CollectionMediaId>) {
            if (ids.isEmpty() || visit !== next || !current(next)) return
            val rows = try { withTimeoutOrNull(5_000) { resolve(binding, ids) } }
                catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { null }
            if (rows.isNullOrEmpty() || visit !== next || !current(next)) return
            for (row in rows) {
                val id = CollectionMediaId(row.route.item.kind.name.lowercase(), row.route.item.mediaId)
                if (id in ids && row.route.libraryId in binding.route.permittedLibraries) cache[id] = row
            }
            revision.value++
        }
        fetch(missing)
        if (visit !== next || !current(next)) return
        val parents = visible.mapNotNull { id -> cache[id]?.route?.seriesId?.let { CollectionMediaId("series", it) } }.distinct()
        fetch(parents.filterNot(cache::containsKey))
        if (visit !== next) return
        val keep = visible + parents
        cache.keys.filterNot(keep::contains).take((cache.size - 128).coerceAtLeast(0)).forEach(cache::remove)
    }

    fun read(binding: ChannelBinding, id: CollectionMediaId, series: CanonicalSeriesKey?): ChannelMediaIdentity? {
        val captured = visit ?: return null
        if (captured.key?.binding != binding || id !in visible || !current(captured)) return null
        val row = cache[id] ?: return null
        if (series != null && (series.provider != "tmdb" || series.series_id <= 0 ||
                series.series_id.toULong() != row.tmdbSeriesId)) return null
        val parent = row.route.seriesId?.let { cache[CollectionMediaId("series", it)] }
            ?.takeIf { it.route.libraryId == row.route.libraryId && it.tmdbSeriesId == row.tmdbSeriesId }
        return ChannelMediaIdentity(parent?.seriesTitle, row.seasonNumber?.toInt(), row.episodeNumber?.toInt(),
            row.poster ?: parent?.poster, row.still?.let { ImageRequestKey(it, BrowseImageCategory.Episode) }
                ?: (row.backdrop ?: parent?.backdrop)?.let { ImageRequestKey(it, BrowseImageCategory.Backdrop) })
    }

    fun clear() {
        visit = null
        visible = emptySet()
        cache.clear()
    }
}
