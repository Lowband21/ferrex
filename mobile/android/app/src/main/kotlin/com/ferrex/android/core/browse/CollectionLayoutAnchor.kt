package com.ferrex.android.core.browse

/** A first visit to another layout carries identity, never pixels from a different row geometry. */
internal data class CollectionLayoutAnchor(val itemKey: String?, val index: Int, val offset: Int = 0) {
    fun forUnvisitedLayout(itemKeys: List<String>): CollectionLayoutAnchor? {
        if (itemKeys.isEmpty()) return null
        val nextIndex = itemKey?.let(itemKeys::indexOf)?.takeIf { it >= 0 } ?: index.coerceIn(itemKeys.indices)
        return CollectionLayoutAnchor(itemKeys[nextIndex], nextIndex)
    }
}
