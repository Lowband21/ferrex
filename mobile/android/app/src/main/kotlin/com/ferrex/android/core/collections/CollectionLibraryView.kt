package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import kotlinx.serialization.json.*

/** Inert controls to seed the existing Library presentation under Collections, never membership. */
internal data class CollectionLibraryView(
    val collectionId: String, val title: String, val definitionRevision: Long,
    val libraryId: String, val mediaType: BrowseMediaType, val query: LibraryBrowseQuery,
) {
    val viewportKey get() = "collection-library:$collectionId:$libraryId"
}
internal sealed interface CollectionLibraryProjection {
    data class Supported(val view: CollectionLibraryView) : CollectionLibraryProjection
    data class Unavailable(val message: String) : CollectionLibraryProjection
}
/** Reject every unsupported clause or sort; never flatten a stored definition into simpler filters. */
internal fun CollectionAuthoringDefinitionState.libraryView(binding: CollectionAuthoringBinding): CollectionLibraryProjection = try {
    require(schema_version == 1 && authority == binding.observationAuthority && definition_revision >= 0)
    authoringUuid(collection_id)
    require(definition["kind"]?.jsonPrimitive?.content == "browse_query")
    val raw = definition.getValue("query").jsonObject
    val filters = raw.getValue("filters").jsonObject
    val libraries = filters.getValue("library_ids").jsonArray.map { it.jsonPrimitive.content }
    require(libraries.size == 1 && libraries.single() in binding.index.route.permittedLibraries)
    val mediaType = BrowseMediaType.fromApi(filters.getValue("media_type").jsonPrimitive.content)
    require(mediaType in setOf(BrowseMediaType.Movie, BrowseMediaType.Series))
    val sort = raw.getValue("sort").jsonObject
    fun range(key: String): ScalarRange? = filters[key]?.takeUnless { it == JsonNull }?.let { collectionAuthoringJson.decodeFromJsonElement<ScalarRange>(it) }
    val search = raw["search"]?.takeUnless { it == JsonNull }?.jsonObject?.getValue("text")?.jsonPrimitive?.content
    val query = LibraryBrowseQuery(
        sort = BrowseSortField.entries.single { it.wire == sort.getValue("primary").jsonPrimitive.content },
        direction = BrowseSortDirection.entries.single { it.wire == sort.getValue("order").jsonPrimitive.content },
        contentRatings = filters["content_ratings"]?.jsonArray.orEmpty().map { it.jsonPrimitive.content },
        genres = filters.getValue("genres").jsonArray.map { it.jsonPrimitive.content },
        yearRange = range("year_range"), ratingRange = range("rating_range"), resolutionRange = range("resolution_range"),
        watchStatus = filters["watch_status"]?.takeUnless { it == JsonNull }?.let { collectionAuthoringJson.decodeFromJsonElement<BrowseWatchStatus>(it) },
        search = search,
    ).canonical()
    require(query.normalizedQuery(libraries.single(), mediaType) == raw)
    CollectionLibraryProjection.Supported(CollectionLibraryView(collection_id, title, definition_revision, libraries.single(), mediaType, query))
} catch (_: Exception) {
    CollectionLibraryProjection.Unavailable("This collection keeps its saved definition; these Library controls cannot represent every clause")
}
