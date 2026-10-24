package com.ferrex.android.core.home

import com.ferrex.android.core.browse.HomeBackdropModels
import com.ferrex.android.core.image.ImageRequestKey

/** Image demand for the artwork the native Homes actually draw from [HomeFeatureState] rows. */
internal object HomeImageDemand {
    /**
     * Keys in the former all-cards order (row by row, each card's poster before its backdrop),
     * minus backdrops that no Home surface draws.
     *
     * Poster keys stay for every ready row. Only Continue Watching rows draw backdrops on both
     * TV (TvResumeWideContent) and phone (FerrexMobileContinueCard); collection shelves draw
     * posters only, and channel rows request their own artwork keys. The phone theater-plate
     * stage also resolves [HomeBackdropModels.candidatesFromCards] over every Home card, so
     * [includeStageCandidates] keeps those backdrops (by cache key) wherever their card sits.
     */
    fun keys(feature: HomeFeatureState, includeStageCandidates: Boolean): Set<ImageRequestKey> {
        val stage = if (!includeStageCandidates) emptySet() else
            HomeBackdropModels.keys(HomeBackdropModels.candidatesFromCards(feature.cards)).mapTo(HashSet()) { it.cacheKey }
        val keys = LinkedHashSet<ImageRequestKey>()
        for (row in feature.rows) {
            val rowDrawsBackdrops = row.kind == HomeRowKind.ContinueWatching
            for (item in row.items) {
                item.card.imageKey?.let(keys::add)
                item.card.backdropKey?.takeIf { rowDrawsBackdrops || it.cacheKey in stage }?.let(keys::add)
            }
        }
        return keys
    }
}
