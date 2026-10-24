package com.ferrex.android.core.browse

import androidx.compose.runtime.Immutable

/**
 * Optional facts already present in the admitted library cache; never fetched per displayed card.
 * Immutable: every producer builds [genres] once (buildList/map/orEmpty) and never mutates it, so
 * Compose may compare presentations by equality and skip unchanged Wide cards.
 */
@Immutable
data class BrowseMediaPresentation(
    val year: String? = null,
    val runtimeMinutes: Int? = null,
    val genres: List<String> = emptyList(),
    val synopsis: String? = null,
)

/** Keep previews within 200 code points, including an ellipsis when text is omitted locally. */
internal fun String.boundedSynopsis(): String? {
    val source = trim().takeIf(String::isNotEmpty) ?: return null
    if (source.codePointCount(0, source.length) < 200) return source
    return source.substring(0, source.offsetByCodePoints(0, 199)).trimEnd() + "…"
}

/** A Collections preference; never reused as the Browse/library view preference. */
enum class CollectionViewMode { Wide, Posters }

/** Browse owns a separate preference and viewport from Collections. */
enum class BrowseViewMode { Wide, Posters }
