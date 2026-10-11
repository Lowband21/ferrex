package com.ferrex.android.core.browse

/** Optional facts already present in the admitted library cache; never fetched per displayed card. */
data class BrowseMediaPresentation(
    val year: String? = null,
    val runtimeMinutes: Int? = null,
    val genres: List<String> = emptyList(),
    val synopsis: String? = null,
)

/** A Collections preference; never reused as the Browse/library view preference. */
enum class CollectionViewMode { Wide, Posters }

/** Browse owns a separate preference and viewport from Collections. */
enum class BrowseViewMode { Wide, Posters }
