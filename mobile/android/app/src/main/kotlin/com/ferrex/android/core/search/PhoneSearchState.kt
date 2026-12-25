package com.ferrex.android.core.search

internal enum class PhoneSearchMode { Search, CollectionIdea, Discovery }
internal enum class PhoneSearchPhase { Idle, KeepTyping, Unavailable, LoadingFirst, Ready }
internal enum class PhoneDiscoveryStatus { Inactive, Running, Complete, Failed, Cancelled }

internal data class PhoneSearchRow(val key: String, val row: SearchResultRow, val interpretation: String?)

/** Ranked drafts mix movies and series. Keep the type readable next to the year. */
internal val SearchResultRow.Resolved.builderSubtitle: String
    get() {
        val kind = when (sourceId.type) {
            SearchMediaType.Movie -> "Movie"
            SearchMediaType.Series -> "Series"
            else -> return subtitle
        }
        return when {
            subtitle.isBlank() -> kind
            subtitle.substringBefore(" • ").substringBefore(" · ").equals(kind, true) -> subtitle
            else -> "$kind · $subtitle"
        }
    }

/** Accepted outcomes stay in memory; none of this state is executable saved state. */
internal data class PhoneSearchState(
    val identityKey: String = "unbound",
    val generation: Long = 0,
    val query: String = "",
    val resultTab: PhoneSearchResultTab = PhoneSearchResultTab.Movies,
    val hardFilters: SearchMediaFilters = SearchMediaFilters(),
    val mode: PhoneSearchMode = PhoneSearchMode.Search,
    val phase: PhoneSearchPhase = PhoneSearchPhase.Unavailable,
    val outcome: MediaSearchOutcome? = null,
    val rows: List<PhoneSearchRow> = emptyList(),
    val appending: Boolean = false,
    val appendError: MediaSearchOutcome.Failure? = null,
    val nextCursor: String? = null,
    val discoveryStatus: PhoneDiscoveryStatus = PhoneDiscoveryStatus.Inactive,
    val canRetry: Boolean = false,
    val canLoadMore: Boolean = false,
    val canDiscover: Boolean = false,
    val canCancelDiscovery: Boolean = false,
    val canRerunDiscovery: Boolean = false,
    // Collections can open a verified cold draft directly. A newly edited
    // idea, even an empty one, keeps the previous draft behind Resume.
    val resumeOnEntry: Boolean = false,
    val review: DiscoveryReviewState? = null,
)
