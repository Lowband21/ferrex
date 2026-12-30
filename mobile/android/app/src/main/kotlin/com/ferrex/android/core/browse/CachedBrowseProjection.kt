package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionMember
import com.ferrex.android.core.collections.CollectionCardSummary
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.LibraryRepositoryState
import kotlin.math.roundToInt

// An absent FlatBuffers scalar reads as zero in these cache records.
private fun Float.score() = takeIf { it > 0f && it <= 10f }?.let { (it * 10).roundToInt() }

/** Bounded card/metadata projection over authorized cached typed references, with no detail requests. */
class CachedBrowseProjection(private val state: LibraryRepositoryState?, private val backdropSize: com.ferrex.android.core.image.BackdropImageSize? = null) {
    private data class Entry(val card: LibraryMediaCard, val presentation: BrowseMediaPresentation)
    private val retained = object : LinkedHashMap<String, Entry?>(128, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Entry?>?) = size > 256
    }

    /** Callers supply current authority-fenced summaries, including explicit unavailable results. */
    fun cardForMember(member: CollectionMember, summaries: Map<CollectionMediaId, CollectionCardSummary> = emptyMap()): LibraryMediaCard? {
        val summary = summaries[member.mediaId]
        return if (summary != null) summary.card(backdropSize)
        else resolve(BrowseMediaType.fromApi(member.mediaId.kind), member.mediaId.id, null)?.card
    }

    fun presentation(card: LibraryMediaCard, summaries: Map<CollectionMediaId, CollectionCardSummary> = emptyMap()): BrowseMediaPresentation? {
        val summary = if (summaries.isEmpty()) null else runCatching {
            CollectionMediaId(card.route.mediaType.routeValue, card.route.mediaId)
        }.getOrNull()?.let(summaries::get)
        return if (summary != null) summary.takeIf { it.library_id == card.route.libraryId }?.presentation()
        else resolve(card.route.mediaType, card.route.mediaId, card.route.libraryId)?.presentation
    }

    private fun resolve(type: BrowseMediaType, id: String, libraryId: String?): Entry? {
        val key = "${type.routeValue}:$libraryId:$id"
        if (retained.containsKey(key)) return retained[key]
        val entry = when (type) {
            BrowseMediaType.Movie -> state?.movieLibraries.orEmpty().asSequence()
                .filter { libraryId == null || it.library.id == libraryId }
                .mapNotNull { library -> library.accessor.movieById(id)?.let { movie ->
                    val details = movie.details
                    val file = movie.file
                    val video = file?.metadata
                    Entry(LibraryBrowseModels.movieCard(library.library, movie, backdropSize), BrowseMediaPresentation(
                        year = details?.releaseDate?.take(4)?.takeIf { it.length == 4 && it.all(Char::isDigit) },
                        runtimeMinutes = details?.runtime?.toInt()?.takeIf { it > 0 },
                        video = BrowseVideoFacts(
                            ratingTenths = details?.voteAverage?.score(),
                            contentRating = details?.contentRating?.takeIf { it.length <= 16 },
                            resolution = video?.height?.toInt()?.takeIf { it > 0 },
                            bitrate = video?.bitrate?.toLong()?.takeIf { it > 0 },
                            fileSize = file?.size?.toLong()?.takeIf { it > 0 },
                        ),
                        genres = buildList { if (details != null) for (i in 0 until details.genresLength) details.genres(i)?.name?.trim()?.takeIf(String::isNotEmpty)?.let(::add) },
                        synopsis = details?.overview?.boundedSynopsis(),
                    ))
                } }.firstOrNull()
            BrowseMediaType.Series -> state?.seriesLibraries.orEmpty().asSequence()
                .filter { libraryId == null || it.library.id == libraryId }
                .mapNotNull { library -> library.accessor.seriesById(id)?.let { series ->
                    val details = series.details
                    val video = library.accessor.seriesVideo(id)
                    Entry(LibraryBrowseModels.seriesCard(library.library, series, backdropSize), BrowseMediaPresentation(
                        year = details?.firstAirDate?.take(4)?.takeIf { it.length == 4 && it.all(Char::isDigit) },
                        video = BrowseVideoFacts(
                            ratingTenths = details?.voteAverage?.score(),
                            contentRating = details?.contentRating?.takeIf { it.length <= 16 },
                            resolution = video?.resolution,
                            bitrate = video?.bitrate,
                            fileSize = video?.fileSize,
                        ),
                        availableSeasons = details?.availableSeasons?.toInt()?.takeIf { it > 0 },
                        numberOfSeasons = details?.numberOfSeasons?.toInt()?.takeIf { it > 0 },
                        genres = buildList { if (details != null) for (i in 0 until details.genresLength) details.genres(i)?.name?.trim()?.takeIf(String::isNotEmpty)?.let(::add) },
                        synopsis = details?.overview?.boundedSynopsis(),
                    ))
                } }.firstOrNull()
            else -> null
        }
        retained[key] = entry
        return entry
    }
}

/** One immutable membership index; scrolling only visits visible keys and their small overscan. */
class BrowseViewportIndex<T>(private val items: List<T>, key: (T) -> String) {
    private val index = items.mapIndexed { i, item -> key(item) to i }.toMap()
    fun window(visibleKeys: List<String>, overscan: Int = 12): List<T> {
        if (items.isEmpty()) return emptyList()
        val visible = visibleKeys.mapNotNull(index::get)
        if (visible.isEmpty()) return items.take(overscan * 2)
        val wanted = sortedSetOf<Int>()
        visible.forEach { i -> for (j in (i - overscan).coerceAtLeast(0)..(i + overscan).coerceAtMost(items.lastIndex)) wanted += j }
        return wanted.map(items::get)
    }
}

object BrowseViewportDemand {
    /** [includeBackdrops] is false only for a surface that draws these cards as posters alone. */
    fun imageKeys(cards: List<LibraryMediaCard>, includeBackdrops: Boolean = true): Set<ImageRequestKey> =
        cards.flatMap { listOfNotNull(it.imageKey, it.backdropKey?.takeIf { includeBackdrops }) }.toSet()
}
