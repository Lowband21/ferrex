package com.ferrex.android.ui.library

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.browse.ResolvedLibraryQueryIndex
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** The root supplies its exact current order only after the shared owner's admission check. */
internal data class PhoneBrowseQueryPresentation(
    val state: LibraryBrowseControlsState,
    val admittedOrder: ResolvedLibraryQueryIndex?,
    val onOpenEditor: () -> Unit,
) {
    val currentOrder get() = admittedOrder?.takeIf {
        !state.loading && it === state.order && it.query == state.applied && it.library.id == state.library?.id
    }
    val activeFilterCount get() = state.applied.requiredFilterModes.size - 1
    val countLabel get() = when {
        state.loading -> "Updating…"
        state.error != null -> "Unavailable"
        currentOrder == null -> "Not ready"
        else -> currentOrder!!.counts.let { if (it.matched == it.total) "${it.total} titles" else "${it.matched} of ${it.total}" }
    }
    val queryDescription get() = "$countLabel, ${state.applied.sort.phoneLabel()}, ${state.applied.sort.directionLabel(state.applied.direction)}, $activeFilterCount filter groups"
}

/** Labels only accepted applied state; a requested query or unsent draft never supplies counts. */
@Composable
internal fun PhoneBrowseAppliedSummary(
    title: String?,
    presentation: PhoneBrowseQueryPresentation,
    modifier: Modifier = Modifier,
) {
    val state = presentation.state
    val result = presentation.currentOrder
    val sort = state.applied.sort.phoneLabel()
    val direction = state.applied.direction
    val filters = presentation.activeFilterCount
    val metadata = when {
        state.loading -> "Updating Browse…"
        state.error != null -> "Browse unavailable"
        result == null -> "Browse results not ready"
        else -> buildString {
            append("${result.counts.matched} of ${result.counts.total} · $sort ")
            append("· ${state.applied.sort.directionSummary(direction)}")
            if (filters > 0) append(" · $filters ${if (filters == 1) "filter" else "filters"}")
        }
    }
    val accessibleMetadata = if (result == null) metadata else
        "${result.counts.matched} of ${result.counts.total} titles, $sort, ${state.applied.sort.directionLabel(direction)}, $filters filter groups"
    val accessibleSummary = listOfNotNull(title, accessibleMetadata).joinToString(", ")
    if (title == null) {
        Text(
            metadata, modifier.fillMaxWidth().padding(top = 4.dp).semantics { contentDescription = accessibleSummary },
            color = ModernBrowseTheme.Muted, fontSize = 11.sp, lineHeight = 16.sp,
            maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
        return
    }
    Row(
        modifier.fillMaxWidth().heightIn(min = 35.dp)
            .semantics(mergeDescendants = true) { contentDescription = accessibleSummary },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(title, Modifier.weight(1f), color = ModernBrowseTheme.Text,
            fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold)
        Text(metadata, Modifier.widthIn(max = 220.dp), color = ModernBrowseTheme.Muted,
            fontSize = 11.sp, lineHeight = 16.sp)
    }
}

internal fun BrowseSortField.phoneLabel(): String = when (this) {
    BrowseSortField.DateAdded -> "Date Added"
    BrowseSortField.CreatedAt -> "File Created"
    BrowseSortField.Title -> "Title"
    BrowseSortField.ReleaseDate -> "Release Year"
    BrowseSortField.Rating -> "Rating"
    BrowseSortField.Runtime -> "Runtime"
    BrowseSortField.FileSize -> "File Size"
    BrowseSortField.Resolution -> "Resolution"
    BrowseSortField.LastWatched -> "Last Watched"
    BrowseSortField.Popularity -> "Popularity"
    BrowseSortField.Bitrate -> "Bitrate"
    BrowseSortField.ContentRating -> "Parental Rating"
}

/** Matches the visible desktop parity order; the shared kind/capability gate selects from it. */
internal val PhoneBrowseSortFields = listOf(
    BrowseSortField.DateAdded, BrowseSortField.CreatedAt, BrowseSortField.Title,
    BrowseSortField.ReleaseDate, BrowseSortField.Rating, BrowseSortField.Runtime,
    BrowseSortField.FileSize, BrowseSortField.Resolution, BrowseSortField.LastWatched,
    BrowseSortField.Popularity, BrowseSortField.Bitrate, BrowseSortField.ContentRating,
)
