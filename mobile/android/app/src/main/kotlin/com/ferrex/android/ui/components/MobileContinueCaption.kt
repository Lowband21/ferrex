package com.ferrex.android.ui.components

import com.ferrex.android.core.home.ContinueDetailsAvailability
import com.ferrex.android.core.home.HomeContinueCaption

/** Approved051 groups unavailable copy without parsing, shortening or inventing supplied values. */
internal fun unavailableContinueCaptionBlocks(
    caption: HomeContinueCaption,
    resumeLabel: String?,
    progressLabel: String?,
): List<String>? {
    if (caption.detailsAvailability != ContinueDetailsAvailability.Unavailable) return null
    return listOfNotNull(
        resumeLabel?.takeIf(String::isNotBlank) ?: progressLabel?.takeIf(String::isNotBlank),
        "Details unavailable",
        caption.subtitle?.takeIf(String::isNotBlank),
    )
}
