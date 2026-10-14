package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import kotlinx.serialization.json.JsonObject

/** Foundation's existing All Libraries reader supplies this internally, never a Browse chooser. */
internal data class CollectionViewQueryIndex(
    val binding: LibraryIndexBinding,
    val query: LibraryBrowseQuery,
    /** null means the server's Movie/Series catalog query, not support for unseen other kinds. */
    val mediaType: BrowseMediaType?,
    val stamp: LibraryIndexStamp,
    val items: List<LibraryCatalogEntry>,
    val normalizedQuery: JsonObject?,
    val complete: Boolean,
    val generation: Long,
    val capabilities: LibraryIndexCapabilities? = null,
)

internal interface CollectionViewQueryReader {
    fun isCurrent(binding: LibraryIndexBinding): Boolean
    fun admitted(index: CollectionViewQueryIndex): Boolean
    suspend fun capabilities(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities> =
        LibraryIndexResult.Unsupported("Collection view capabilities are unavailable")
    suspend fun read(binding: LibraryIndexBinding, query: LibraryBrowseQuery, mediaType: BrowseMediaType?): LibraryIndexResult<CollectionViewQueryIndex>
}

internal sealed interface CollectionViewProjection {
    data class Applied(
        val rows: List<CollectionViewOccurrence>,
        /** Retained in the membership base; never reported as proven filter matches. */
        val unresolvedOrUnrepresented: List<CollectionEditableItem>,
        val base: CollectionEditableSnapshot,
    ) : CollectionViewProjection
    data class Unavailable(val message: String) : CollectionViewProjection
}
internal data class CollectionViewOccurrence(val source: CollectionEditableItem, val indexEntry: LibraryCatalogEntry, val viewPosition: Int)

/** Intersects admitted server query identities with a COMPLETE immutable membership base. */
internal fun projectCollectionViewQuery(
    binding: CollectionAuthoringBinding,
    base: CollectionEditableSnapshot,
    index: CollectionViewQueryIndex,
    admitted: Boolean,
    savedOrder: Boolean = false,
): CollectionViewProjection {
    // Executed once per query on the owner's Default dispatcher, never during card composition.
    if (runCatching { base.validate(binding) }.isFailure || index.mediaType !in setOf(null, BrowseMediaType.Movie, BrowseMediaType.Series) || !admitted || !index.complete || index.binding != binding.index || !base.complete ||
        base.state.authority != binding.observationAuthority || base.observation.authority != binding.observationAuthority ||
        base.observation.definition_revision != base.state.definition_revision ||
        index.stamp.account_id != binding.scope.account || index.stamp.server_id != binding.scope.server ||
        index.stamp.policy_revision != binding.index.policy || index.stamp.corpus_revision != binding.index.corpus ||
        index.items.size > LIBRARY_INDEX_MAX_MEMBERS || index.items.any { it.library_id !in binding.index.route.permittedLibraries } ||
        index.items.map { it.media_id }.distinct().size != index.items.size ||
        index.items.any { it.media_id.kind !in setOf("movie", "series") || index.mediaType?.routeValue?.let { kind -> it.media_id.kind != kind } == true })
        return CollectionViewProjection.Unavailable("Collection view query no longer matches its current complete scope")
    val byMedia = index.items.withIndex().associate { it.value.media_id to it }
    val eligible = base.items.filter { it.availability == "available" && it.media_id?.kind in setOf("movie", "series") }
    val included = eligible.mapNotNull { item -> byMedia[item.media_id]?.let { indexed -> item to indexed } }
    val ordered = if (savedOrder) included else included.sortedWith(compareBy({ it.second.index }, { it.first.position }))
    val rows = ordered.mapIndexed { position, (source, indexed) -> CollectionViewOccurrence(source, indexed.value, position) }
    val unrepresented = base.items.filter { it.availability != "available" || it.media_id?.kind !in setOf("movie", "series") }
    return CollectionViewProjection.Applied(rows, unrepresented, base)
}
