package com.ferrex.android.core.detail

/**
 * The title a caller label shows for a loaded detail, without building its full page.
 *
 * Each loaded case matches the title [DetailPageMapper.toPage] assigns to that page, so a
 * label can avoid projecting metadata, rails and credits only to read one string. A detail
 * that is still Missing reads as the generic "Details" caller rather than its recovery copy.
 */
internal val DetailLoadResult.displayTitle: String
    get() = when (this) {
        is DetailLoadResult.Movie -> detail.title
        is DetailLoadResult.Series -> detail.series.title
        is DetailLoadResult.Season -> season.title
        is DetailLoadResult.Episode -> detail.title
        is DetailLoadResult.Missing -> "Details"
    }
