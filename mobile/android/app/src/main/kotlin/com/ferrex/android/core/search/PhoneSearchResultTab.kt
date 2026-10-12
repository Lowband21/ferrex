package com.ferrex.android.core.search

/** Phone result organization is independent of the selected Browse library. */
enum class PhoneSearchResultTab(val label: String, val mediaType: String) {
    Movies("Movies", "movie"),
    Series("Series", "series"),
}
