package com.ferrex.android.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.MediaArtImageSnapshot
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.theaterplate.TheaterPlateColor
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** A cold/unprojected card and a referenced-but-pending/failed/revoked image are not absence. */
internal fun phoneWideBackdropIsAbsent(
    backdrop: MediaArtObject,
    resolution: ImageResolution?,
    known: Boolean,
): Boolean = known && backdrop.treatment.category == BrowseImageCategory.Backdrop &&
    backdrop.requestKey == null && resolution == null

/** The shared image owner supplies authority-fenced decoded-poster provenance, never media hints. */
internal fun phoneWidePosterSeedArgb(
    poster: MediaArtObject,
    resolution: ImageResolution?,
    displayedUrl: String?,
    snapshot: MediaArtImageSnapshot?,
): Int? = if (poster.treatment.category == BrowseImageCategory.Poster) {
    snapshot?.posterSeedFor(poster.requestKey, resolution, displayedUrl)?.argb
} else null

/** Approved052 uses the existing dark stage mapping; no usable current seed stays neutral. */
internal fun phoneWideMissingBackdropColor(seedArgb: Int?): Color {
    if (seedArgb == null) return ModernBrowseTheme.Card
    val wash = TheaterPlateColor.rgb(
        (seedArgb ushr 16) and 0xFF,
        (seedArgb ushr 8) and 0xFF,
        seedArgb and 0xFF,
    ).stageWash()
    return Color(wash.r, wash.g, wash.b)
}

@Composable
internal fun PhoneWideMissingBackdrop(title: String, seedArgb: Int?, modifier: Modifier = Modifier) {
    Box(
        modifier.background(phoneWideMissingBackdropColor(seedArgb))
            .semantics(mergeDescendants = true) { contentDescription = "No backdrop for $title" },
        contentAlignment = Alignment.Center,
    ) {
        Text("No backdrop", style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 18.sp),
            color = PhoneMediaColors.Secondary)
    }
}
