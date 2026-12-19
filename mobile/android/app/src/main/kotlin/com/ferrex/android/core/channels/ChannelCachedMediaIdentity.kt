package com.ferrex.android.core.channels

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.toUuidString

/** Presentation facts only. Never hydrate credits, sibling episodes, or complete detail pages. */
internal fun channelMediaIdentity(
    binding: ChannelBinding,
    media: CollectionMediaId,
    series: CanonicalSeriesKey?,
    programme: DetailLoadResult?,
    cachedState: () -> LibraryRepositoryState,
): ChannelMediaIdentity? {
    // A successful programme read must not even consult the library cache.
    if (programme != null) return when (programme) {
        is DetailLoadResult.Movie -> if (series == null && programme.detail.libraryId in binding.route.permittedLibraries)
            ChannelMediaIdentity(null, null, null, programme.detail.images.poster?.iid, programme.detail.images.backdrop) else null
        is DetailLoadResult.Episode -> if (programme.detail.libraryId in binding.route.permittedLibraries &&
            (series == null || (series.provider == "tmdb" && series.series_id == programme.detail.tmdbSeriesId)))
            ChannelMediaIdentity(programme.parentSeries?.title, programme.detail.seasonNumber, programme.detail.episodeNumber,
                programme.parentSeries?.images?.poster?.iid ?: programme.detail.images.poster?.iid,
                programme.detail.images.still ?: programme.parentSeries?.images?.backdrop) else null
        is DetailLoadResult.Series -> if (series == null && programme.detail.series.libraryId in binding.route.permittedLibraries)
            ChannelMediaIdentity(programme.detail.series.title, null, null, programme.detail.series.images.poster?.iid,
                programme.detail.series.images.backdrop) else null
        else -> null
    }

    val state = cachedState()
    val scope = state.scope ?: return null
    if (!ContentAccessAuthority.isCurrent(scope) ||
        !LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision).matchesCache(scope)) return null
    when (media.kind) {
        "movie" -> {
            if (series != null) return null
            for (cached in state.movieLibraries) {
                if (cached.library.id !in binding.route.permittedLibraries) continue
                val movie = cached.accessor.movieById(media.id) ?: continue
                if (movie.libraryId.toUuidString() != cached.library.id) continue
                return ChannelMediaIdentity(null, null, null, movie.details?.primaryPosterIid?.toUuidString(),
                    movie.details?.primaryBackdropIid?.let { ImageRequestKey(it.toUuidString(), BrowseImageCategory.Backdrop) })
            }
        }
        "series" -> {
            if (series != null) return null
            for (cached in state.seriesLibraries) {
                if (cached.library.id !in binding.route.permittedLibraries) continue
                val parent = cached.accessor.seriesById(media.id) ?: continue
                if (parent.libraryId.toUuidString() != cached.library.id) continue
                return ChannelMediaIdentity(parent.title, null, null, parent.details?.primaryPosterIid?.toUuidString(),
                    parent.details?.primaryBackdropIid?.let { ImageRequestKey(it.toUuidString(), BrowseImageCategory.Backdrop) })
            }
        }
        "episode" -> {
            for (cached in state.seriesLibraries) {
                if (cached.library.id !in binding.route.permittedLibraries) continue
                val episode = cached.accessor.episodeById(media.id) ?: continue
                if (episode.libraryId.toUuidString() != cached.library.id) continue
                val canonicalId = episode.tmdbSeriesId.toLong().takeIf { it > 0L }
                if (series != null && (series.provider != "tmdb" || series.series_id != canonicalId)) return null
                val parent = cached.accessor.seriesById(episode.seriesId.toUuidString())
                    ?.takeIf { it.libraryId.toUuidString() == cached.library.id }
                return ChannelMediaIdentity(parent?.title, episode.seasonNumber.toInt(), episode.episodeNumber.toInt(),
                    parent?.details?.primaryPosterIid?.toUuidString(),
                    episode.details?.primaryStillIid?.let { ImageRequestKey(it.toUuidString(), BrowseImageCategory.Episode) }
                        ?: parent?.details?.primaryBackdropIid?.let { ImageRequestKey(it.toUuidString(), BrowseImageCategory.Backdrop) })
            }
        }
    }
    return null
}
