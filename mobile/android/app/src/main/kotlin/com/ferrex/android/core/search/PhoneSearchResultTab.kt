package com.ferrex.android.core.search

/** Phone and TV use the same result groups and query hints. */
enum class PhoneSearchResultTab(val label: String, val mediaType: String, val hint: String) {
    Movies("Movies", "movie", "Movie title or person"),
    Series("Series", "series", "Series, episode or person"),
}
