package com.ferrex.android.core.browse

import kotlinx.serialization.*
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*
import java.security.MessageDigest
import java.util.Locale

@Serializable
internal enum class BrowseSortField(val wire: String) {
    @SerialName("title") Title("title"),
    @SerialName("date_added") DateAdded("date_added"),
    @SerialName("created_at") CreatedAt("created_at"),
    @SerialName("release_date") ReleaseDate("release_date"),
    @SerialName("last_watched") LastWatched("last_watched"),
    @SerialName("rating") Rating("rating"),
    @SerialName("runtime") Runtime("runtime"),
    @SerialName("popularity") Popularity("popularity"),
    @SerialName("bitrate") Bitrate("bitrate"),
    @SerialName("file_size") FileSize("file_size"),
    @SerialName("content_rating") ContentRating("content_rating"),
    @SerialName("resolution") Resolution("resolution"),
    ;

    val defaultDirection: BrowseSortDirection get() = when (this) {
        Title, ContentRating -> BrowseSortDirection.Ascending
        else -> BrowseSortDirection.Descending
    }

    fun directionLabel(direction: BrowseSortDirection): String {
        val labels = when (this) {
            Title -> "A–Z" to "Z–A"
            ContentRating -> "Least restrictive first" to "Most restrictive first"
            DateAdded -> "Least recently added" to "Most recently added"
            CreatedAt -> "Oldest files first" to "Newest files first"
            ReleaseDate -> "Oldest first" to "Newest first"
            LastWatched -> "Least recently watched" to "Most recently watched"
            Rating -> "Lowest rated first" to "Highest rated first"
            Runtime -> "Shortest first" to "Longest first"
            Popularity -> "Least popular first" to "Most popular first"
            Bitrate -> "Lowest bitrate first" to "Highest bitrate first"
            FileSize -> "Smallest first" to "Largest first"
            Resolution -> "Lowest resolution first" to "Highest resolution first"
        }
        return if (direction == BrowseSortDirection.Ascending) labels.first else labels.second
    }

    fun directionSummary(direction: BrowseSortDirection): String =
        "${directionLabel(direction)} ${if (direction == BrowseSortDirection.Ascending) "↑" else "↓"}"

    fun visibleFor(kind: com.ferrex.android.core.library.LibraryKind): Boolean =
        when (kind) {
            com.ferrex.android.core.library.LibraryKind.Movies -> true
            com.ferrex.android.core.library.LibraryKind.Series -> this != CreatedAt && this != Runtime
            else -> false
        }
}

@Serializable
internal enum class BrowseSortDirection(val wire: String) {
    @SerialName("ascending") Ascending("ascending"),
    @SerialName("descending") Descending("descending"),
}

internal enum class BrowseFilterField(val capability: String) {
    MediaType("media_type"), Genres("genres_any"), Year("year_range"), Rating("rating_range"),
    Resolution("resolution_range"), WatchStatus("watch_status"), Search("title_overview_search"),
    ContentRatings("content_ratings_any"),
}

/** The server uses Rust's externally tagged enum, including a structured recent-days variant. */
@Serializable(with = BrowseWatchStatusSerializer::class)
internal sealed interface BrowseWatchStatus {
    data object Unwatched : BrowseWatchStatus
    data object InProgress : BrowseWatchStatus
    data object Completed : BrowseWatchStatus
    data class RecentlyWatched(val days: Int) : BrowseWatchStatus
}

internal object BrowseWatchStatusSerializer : KSerializer<BrowseWatchStatus> {
    override val descriptor: SerialDescriptor = JsonElement.serializer().descriptor
    override fun serialize(encoder: Encoder, value: BrowseWatchStatus) =
        (encoder as JsonEncoder).encodeJsonElement(value.wireValue())
    override fun deserialize(decoder: Decoder): BrowseWatchStatus = when (val value = (decoder as JsonDecoder).decodeJsonElement()) {
        JsonPrimitive("Unwatched") -> BrowseWatchStatus.Unwatched
        JsonPrimitive("InProgress") -> BrowseWatchStatus.InProgress
        JsonPrimitive("Completed") -> BrowseWatchStatus.Completed
        else -> {
            val outer = value.jsonObject
            require(outer.keys == setOf("RecentlyWatched"))
            val recent = outer.getValue("RecentlyWatched").jsonObject
            require(recent.keys == setOf("days"))
            val days = recent.getValue("days").jsonPrimitive
            require(!days.isString)
            BrowseWatchStatus.RecentlyWatched(days.int).also { it.wireValue() }
        }
    }
}

@Serializable
internal data class LibraryBrowseSelection(val applied: LibraryBrowseQuery = LibraryBrowseQuery(), val draft: LibraryBrowseQuery = applied,
    val inputs: LibraryBrowseDraftInputs? = null) {
    fun canonical() = LibraryBrowseSelection(applied.canonical(), draft.canonical(), inputs?.validateStored())
}

private fun BrowseWatchStatus.wireValue(): JsonElement = when (this) {
    BrowseWatchStatus.Unwatched -> JsonPrimitive("Unwatched")
    BrowseWatchStatus.InProgress -> JsonPrimitive("InProgress")
    BrowseWatchStatus.Completed -> JsonPrimitive("Completed")
    is BrowseWatchStatus.RecentlyWatched -> {
        require(days in 1..36500)
        buildJsonObject { putJsonObject("RecentlyWatched") { put("days", days) } }
    }
}

/** Presentation selection only; concrete kind/library and content authority belong to the caller. */
@Serializable
internal data class LibraryBrowseQuery(
    val sort: BrowseSortField = BrowseSortField.Title,
    val direction: BrowseSortDirection = BrowseSortDirection.Ascending,
    val genres: List<String> = emptyList(),
    val yearRange: ScalarRange? = null,
    val ratingRange: ScalarRange? = null,
    val resolutionRange: ScalarRange? = null,
    val watchStatus: BrowseWatchStatus? = null,
    val search: String? = null,
    @OptIn(ExperimentalSerializationApi::class)
    @EncodeDefault(EncodeDefault.Mode.NEVER)
    val contentRatings: List<String> = emptyList(),
) {
    /** Only an explicit change of field chooses a default; restoration keeps the stored pair. */
    fun withSelectedSort(field: BrowseSortField): LibraryBrowseQuery =
        if (field == sort) this else copy(sort = field, direction = field.defaultDirection)

    fun canonical(): LibraryBrowseQuery {
        val value = copy(genres = genres.map { it.trim().lowercase(Locale.ROOT) }.distinct().sortedWith { a, b -> compareGenreKeys(a, b) },
            contentRatings = contentRatings.map { it.trim().uppercase(Locale.ROOT) }.distinct().sorted(),
            search = search?.trim()?.takeIf { it.isNotEmpty() })
        require(contentRatings.size <= 100 && value.contentRatings.all { it in parentalRatingChoices })
        require(value.genres.size <= 100 && value.genres.all { it.isNotEmpty() && it.toByteArray(Charsets.UTF_8).size <= 200 })
        fun range(range: ScalarRange?, maximum: Int) { range?.let { require(it.min >= 0 && it.min <= it.max && it.max <= maximum) } }
        range(yearRange, 9999); range(ratingRange, 100); range(resolutionRange, 65535)
        require(value.search == null || value.search.toByteArray(Charsets.UTF_8).size <= 512)
        watchStatus?.wireValue()
        return value
    }

    val requiredFilterModes: Set<String> get() = buildSet {
        add("media_type")
        if (genres.isNotEmpty()) add("genres_any")
        if (contentRatings.isNotEmpty()) add("content_ratings_any")
        if (yearRange != null) add("year_range")
        if (ratingRange != null) add("rating_range")
        if (resolutionRange != null) add("resolution_range")
        if (watchStatus != null) add("watch_status")
        if (!search.isNullOrBlank()) add("title_overview_search")
    }
    val narrowsMembership get() = canonical().requiredFilterModes.size > 1
    /**
     * Per-instance memo of the canonical query digest. Safe because a query is an immutable value: its lists must never
     * be mutated after construction (copy() makes a new instance with an empty memo). The memo lives in the class body,
     * so it is not part of equals/hashCode/copy/toString, and @Transient keeps it out of the serialized form. A racing
     * first read at worst computes the same string twice.
     */
    @kotlinx.serialization.Transient private var identityKeyMemo: String? = null
    val identityKey: String get() = identityKeyMemo ?: MessageDigest.getInstance("SHA-256")
        .digest(indexJson.encodeToString(canonical()).toByteArray(Charsets.UTF_8)).toLowerHex().also { identityKeyMemo = it }

    fun requestFilters(kind: BrowseMediaType): MovieFilterIndicesRequest {
        require(kind == BrowseMediaType.Movie || kind == BrowseMediaType.Series)
        val q = canonical()
        return MovieFilterIndicesRequest(kind.routeValue, q.genres, q.yearRange, q.ratingRange, q.resolutionRange,
            q.watchStatus, q.search, q.sort.wire, q.direction.wire, q.contentRatings)
    }

    fun normalizedQuery(libraryId: String, kind: BrowseMediaType): JsonObject = normalizedForLibraries(listOf(libraryId), kind)
    private fun normalizedForLibraries(libraries: List<String>, kind: BrowseMediaType?): JsonObject {
        val q = canonical()
        fun ScalarRange?.wireRange(): JsonElement = this?.let { buildJsonObject { put("min", it.min); put("max", it.max) } } ?: JsonNull
        return buildJsonObject {
            put("expression", JsonNull)
            put("search", q.search?.let { text -> buildJsonObject {
                put("text", text); putJsonArray("fields") { add("title"); add("overview") }; put("fuzzy", false)
            } } ?: JsonNull)
            putJsonObject("filters") {
                put("media_type", kind?.routeValue?.let(::JsonPrimitive) ?: JsonNull)
                putJsonArray("library_ids") { libraries.forEach { add(it) } }
                put("genres", JsonArray(q.genres.map(::JsonPrimitive)))
                if (q.contentRatings.isNotEmpty()) put("content_ratings", JsonArray(q.contentRatings.map(::JsonPrimitive)))
                put("year_range", q.yearRange.wireRange()); put("rating_range", q.ratingRange.wireRange())
                put("resolution_range", q.resolutionRange.wireRange()); put("watch_status", q.watchStatus?.wireValue() ?: JsonNull)
            }
            putJsonObject("sort") { put("primary", q.sort.wire); put("order", q.direction.wire); put("secondary", JsonNull) }
        }
    }

    fun toggleContentRating(label: String) = copy(contentRatings =
        if (label in contentRatings) contentRatings - label else contentRatings + label)

    companion object {
        val parentalRatingChoices = listOf("TV-Y", "G", "TV-G", "TV-Y7", "TV-Y7-FV", "PG", "TV-PG",
            "PG-13", "TV-14", "R", "TV-MA", "NC-17", "OTHER", "UNRATED")

        fun from(sort: MovieSortMode, filter: MovieFilterMode) = LibraryBrowseQuery(
            sort = BrowseSortField.entries.first { it.wire == sort.endpointSort },
            direction = if (sort.endpointOrder == "desc") BrowseSortDirection.Descending else BrowseSortDirection.Ascending,
            ratingRange = if (filter == MovieFilterMode.HighRated) ScalarRange(70, 100) else null)
        fun from(sort: SeriesSortMode, filter: SeriesFilterMode) = LibraryBrowseQuery(
            sort = BrowseSortField.entries.first { it.wire == sort.endpointSort },
            direction = if (sort.endpointOrder == "descending") BrowseSortDirection.Descending else BrowseSortDirection.Ascending,
            ratingRange = if (filter == SeriesFilterMode.HighRated) ScalarRange(70, 100) else null)
    }
}

private val LOWER_HEX = "0123456789abcdef".toCharArray()
/** Same output as joinToString("") { "%02x".format(it) } without a Formatter per byte. */
private fun ByteArray.toLowerHex(): String {
    val out = CharArray(size * 2)
    for (index in indices) {
        val value = this[index].toInt() and 0xff
        out[2 * index] = LOWER_HEX[value ushr 4]; out[2 * index + 1] = LOWER_HEX[value and 0x0f]
    }
    return String(out)
}

/** Rust strings sort by UTF-8/code-point order; JVM String order compares UTF-16 units. */
private fun compareGenreKeys(a: String, b: String): Int {
    var left = 0
    var right = 0
    while (left < a.length && right < b.length) {
        val ac = a.codePointAt(left)
        val bc = b.codePointAt(right)
        if (ac != bc) return ac.compareTo(bc)
        left += Character.charCount(ac)
        right += Character.charCount(bc)
    }
    return (a.length - left).compareTo(b.length - right)
}
