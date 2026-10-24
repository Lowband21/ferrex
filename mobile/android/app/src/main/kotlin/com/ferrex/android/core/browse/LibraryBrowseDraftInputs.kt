package com.ferrex.android.core.browse

import kotlinx.serialization.Serializable

// Compiled once instead of per parsed field; parse() runs on every draft edit and recomposition of Browse controls.
private val RATING_INPUT = Regex("[0-9]+(?:\\.[0-9])?")
private val INTEGER_INPUT = Regex("[0-9]+")

internal enum class BrowseInputField { YearMin, YearMax, RatingMin, RatingMax, ResolutionMin, ResolutionMax, RecentDays, Search }

@Serializable
internal enum class BrowseWatchChoice { Any, Unwatched, InProgress, Completed, RecentlyWatched }

internal sealed interface BrowseDraftInputIntent {
    data class Text(val field: BrowseInputField, val value: String) : BrowseDraftInputIntent
    data class Watch(val choice: BrowseWatchChoice) : BrowseDraftInputIntent
}

/** Presentation buffers accompany the valid typed draft; incomplete text is never a query. */
@Serializable
internal data class LibraryBrowseDraftInputs(
    val yearMin: String = "", val yearMax: String = "",
    val ratingMin: String = "", val ratingMax: String = "",
    val resolutionMin: String = "", val resolutionMax: String = "",
    val watch: BrowseWatchChoice = BrowseWatchChoice.Any,
    val recentDays: String = "", val search: String = "",
) {
    fun value(field: BrowseInputField) = when (field) {
        BrowseInputField.YearMin -> yearMin
        BrowseInputField.YearMax -> yearMax
        BrowseInputField.RatingMin -> ratingMin
        BrowseInputField.RatingMax -> ratingMax
        BrowseInputField.ResolutionMin -> resolutionMin
        BrowseInputField.ResolutionMax -> resolutionMax
        BrowseInputField.RecentDays -> recentDays
        BrowseInputField.Search -> search
    }

    fun edit(field: BrowseInputField, value: String) = when (field) {
        BrowseInputField.YearMin -> copy(yearMin = value)
        BrowseInputField.YearMax -> copy(yearMax = value)
        BrowseInputField.RatingMin -> copy(ratingMin = value)
        BrowseInputField.RatingMax -> copy(ratingMax = value)
        BrowseInputField.ResolutionMin -> copy(resolutionMin = value)
        BrowseInputField.ResolutionMax -> copy(resolutionMax = value)
        BrowseInputField.RecentDays -> copy(recentDays = value)
        BrowseInputField.Search -> copy(search = value)
    }

    fun validateStored() = also {
        require(listOf(yearMin, yearMax, ratingMin, ratingMax, resolutionMin, resolutionMax, recentDays, search).all { it.length <= 8192 })
    }

    /** Typed sort/genre edits cannot overwrite an unrelated partially entered range. */
    fun mergeTypedChanges(previous: LibraryBrowseQuery, next: LibraryBrowseQuery): LibraryBrowseDraftInputs {
        val formatted = from(next)
        return copy(
            yearMin = if (previous.yearRange != next.yearRange) formatted.yearMin else yearMin,
            yearMax = if (previous.yearRange != next.yearRange) formatted.yearMax else yearMax,
            ratingMin = if (previous.ratingRange != next.ratingRange) formatted.ratingMin else ratingMin,
            ratingMax = if (previous.ratingRange != next.ratingRange) formatted.ratingMax else ratingMax,
            resolutionMin = if (previous.resolutionRange != next.resolutionRange) formatted.resolutionMin else resolutionMin,
            resolutionMax = if (previous.resolutionRange != next.resolutionRange) formatted.resolutionMax else resolutionMax,
            watch = if (previous.watchStatus != next.watchStatus) formatted.watch else watch,
            recentDays = if (previous.watchStatus != next.watchStatus) formatted.recentDays else recentDays,
            search = if (previous.search != next.search) formatted.search else search,
        )
    }

    fun parse(base: LibraryBrowseQuery): BrowseDraftInputResult {
        val errors = linkedMapOf<BrowseInputField, String>()
        fun number(raw: String, field: BrowseInputField, maximum: Int, rating: Boolean = false): Int? {
            val text = raw.trim()
            val value = if (rating && text.matches(RATING_INPUT)) {
                val parts = text.split('.')
                parts[0].toIntOrNull()?.takeIf { it <= 10 }?.let { it * 10 + if (parts.size == 2) parts[1].single().digitToInt() else 0 }
            } else if (!rating && text.matches(INTEGER_INPUT)) text.toIntOrNull() else null
            if (value == null || value !in 0..maximum) {
                errors[field] = if (rating) "Enter 0.0 to 10.0 with at most one decimal place" else "Enter a whole number from 0 to $maximum"
                return null
            }
            return value
        }
        fun range(min: String, max: String, minField: BrowseInputField, maxField: BrowseInputField, maximum: Int, rating: Boolean = false): ScalarRange? {
            if (min.isBlank() && max.isBlank()) return null
            if (min.isBlank()) errors[minField] = "Enter both bounds, or clear both for Any"
            if (max.isBlank()) errors[maxField] = "Enter both bounds, or clear both for Any"
            val low = if (min.isBlank()) null else number(min, minField, maximum, rating)
            val high = if (max.isBlank()) null else number(max, maxField, maximum, rating)
            if (low == null || high == null) return null
            if (low > high) { errors[minField] = "From must not exceed To"; errors[maxField] = "To must not be below From"; return null }
            return ScalarRange(low, high)
        }
        val year = range(yearMin, yearMax, BrowseInputField.YearMin, BrowseInputField.YearMax, 9999)
        val rating = range(ratingMin, ratingMax, BrowseInputField.RatingMin, BrowseInputField.RatingMax, 100, rating = true)
        val resolution = range(resolutionMin, resolutionMax, BrowseInputField.ResolutionMin, BrowseInputField.ResolutionMax, 65535)
        val status = when (watch) {
            BrowseWatchChoice.Any -> null
            BrowseWatchChoice.Unwatched -> BrowseWatchStatus.Unwatched
            BrowseWatchChoice.InProgress -> BrowseWatchStatus.InProgress
            BrowseWatchChoice.Completed -> BrowseWatchStatus.Completed
            BrowseWatchChoice.RecentlyWatched -> {
                val days = number(recentDays, BrowseInputField.RecentDays, 36500)
                if (days == null || days == 0) { errors[BrowseInputField.RecentDays] = "Enter days from 1 to 36500"; null }
                else BrowseWatchStatus.RecentlyWatched(days)
            }
        }
        if (search.trim().toByteArray(Charsets.UTF_8).size > 512) errors[BrowseInputField.Search] = "Use at most 512 UTF-8 bytes"
        return BrowseDraftInputResult(if (errors.isEmpty()) base.copy(yearRange = year, ratingRange = rating,
            resolutionRange = resolution, watchStatus = status, search = search).canonical() else null, errors)
    }

    companion object {
        fun from(query: LibraryBrowseQuery): LibraryBrowseDraftInputs {
            fun Int.rating() = "${this / 10}.${this % 10}"
            return LibraryBrowseDraftInputs(query.yearRange?.min?.toString().orEmpty(), query.yearRange?.max?.toString().orEmpty(),
                query.ratingRange?.min?.rating().orEmpty(), query.ratingRange?.max?.rating().orEmpty(),
                query.resolutionRange?.min?.toString().orEmpty(), query.resolutionRange?.max?.toString().orEmpty(),
                when (query.watchStatus) {
                    null -> BrowseWatchChoice.Any
                    BrowseWatchStatus.Unwatched -> BrowseWatchChoice.Unwatched
                    BrowseWatchStatus.InProgress -> BrowseWatchChoice.InProgress
                    BrowseWatchStatus.Completed -> BrowseWatchChoice.Completed
                    is BrowseWatchStatus.RecentlyWatched -> BrowseWatchChoice.RecentlyWatched
                }, (query.watchStatus as? BrowseWatchStatus.RecentlyWatched)?.days?.toString().orEmpty(), query.search.orEmpty())
        }
    }
}

internal data class BrowseDraftInputResult(val query: LibraryBrowseQuery?, val errors: Map<BrowseInputField, String>)
