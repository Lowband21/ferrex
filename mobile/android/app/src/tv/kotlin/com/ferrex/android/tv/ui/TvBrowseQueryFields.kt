package com.ferrex.android.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.browse.BrowseDraftInputIntent
import com.ferrex.android.core.browse.BrowseFilterField
import com.ferrex.android.core.browse.BrowseInputField
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.BrowseWatchChoice
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.ui.theme.ModernBrowseTheme

internal enum class TvBrowseQueryPage(val overviewKey: String, val filter: BrowseFilterField? = null) {
    Overview("sort"), Sort("sort"), Direction("direction"),
    ContentRatings("parental", BrowseFilterField.ContentRatings),
    Genres("genres", BrowseFilterField.Genres), Year("year", BrowseFilterField.Year),
    Rating("rating", BrowseFilterField.Rating), Resolution("resolution", BrowseFilterField.Resolution),
    Watch("watch", BrowseFilterField.WatchStatus), Days("watch", BrowseFilterField.WatchStatus),
    Search("search", BrowseFilterField.Search),
}

internal fun TvBrowseQueryPage.title(kind: LibraryKind?) = when (this) {
    TvBrowseQueryPage.Overview -> "Sort & filter"
    TvBrowseQueryPage.Sort -> "Sort by"
    TvBrowseQueryPage.Direction -> "Order"
    TvBrowseQueryPage.ContentRatings -> "Parental rating"
    TvBrowseQueryPage.Genres -> "Genres"
    TvBrowseQueryPage.Year -> if (kind == LibraryKind.Series) "First-air year" else "Year"
    TvBrowseQueryPage.Rating -> "Rating"
    TvBrowseQueryPage.Resolution -> "Resolution"
    TvBrowseQueryPage.Watch -> "Watch status"
    TvBrowseQueryPage.Days -> "Recently watched"
    TvBrowseQueryPage.Search -> "Title or overview"
}

/** Visible desktop parity order; capability intersection still belongs to the shared state. */
internal val tvBrowseSortFields = listOf(BrowseSortField.DateAdded, BrowseSortField.CreatedAt, BrowseSortField.Title,
    BrowseSortField.ReleaseDate, BrowseSortField.Rating, BrowseSortField.Runtime, BrowseSortField.FileSize,
    BrowseSortField.Resolution, BrowseSortField.LastWatched, BrowseSortField.Popularity, BrowseSortField.Bitrate, BrowseSortField.ContentRating)

internal fun BrowseSortField.tvLabel(kind: LibraryKind?) = when (this) {
    BrowseSortField.DateAdded -> "Date added"
    BrowseSortField.CreatedAt -> "File created"
    BrowseSortField.Title -> "Title"
    BrowseSortField.ReleaseDate -> if (kind == LibraryKind.Series) "First aired" else "Release year"
    BrowseSortField.Rating -> "Rating"
    BrowseSortField.Runtime -> "Runtime"
    BrowseSortField.FileSize -> "File size"
    BrowseSortField.Resolution -> "Resolution"
    BrowseSortField.LastWatched -> "Last watched"
    BrowseSortField.Popularity -> "Popularity"
    BrowseSortField.Bitrate -> "Bitrate"
    BrowseSortField.ContentRating -> "Parental rating"
}

internal fun BrowseWatchChoice.tvLabel() = when (this) {
    BrowseWatchChoice.Any -> "Any"
    BrowseWatchChoice.Unwatched -> "Unwatched"
    BrowseWatchChoice.InProgress -> "In progress"
    BrowseWatchChoice.Completed -> "Completed"
    BrowseWatchChoice.RecentlyWatched -> "Recently watched…"
}

/** Show controlled buffers, including incomplete input; never parse or replace the owner's query. */
internal fun TvBrowseQueryPage.summary(state: LibraryBrowseControlsState): String {
    fun range(low: String, high: String, suffix: String = "") =
        if (low.isBlank() && high.isBlank()) "Any" else "${low.ifBlank { "…" }} – ${high.ifBlank { "…" }}$suffix"
    return when (this) {
        TvBrowseQueryPage.Sort -> state.draft.sort.tvLabel(state.library?.kind)
        TvBrowseQueryPage.Direction -> state.draft.sort.directionSummary(state.draft.direction)
        TvBrowseQueryPage.ContentRatings -> state.draft.contentRatings.joinToString(" · ").ifBlank { "Any" }
        TvBrowseQueryPage.Genres -> state.draft.genres.joinToString(" · ") { name ->
            state.genreChoices.firstOrNull { it.queryName == name }?.apiName ?: name
        }.ifBlank { "Any" }
        TvBrowseQueryPage.Year -> range(state.inputs.yearMin, state.inputs.yearMax)
        TvBrowseQueryPage.Rating -> range(state.inputs.ratingMin, state.inputs.ratingMax)
        TvBrowseQueryPage.Resolution -> range(state.inputs.resolutionMin, state.inputs.resolutionMax, "p")
        TvBrowseQueryPage.Watch, TvBrowseQueryPage.Days -> if (state.inputs.watch == BrowseWatchChoice.RecentlyWatched) {
            "Last ${state.inputs.recentDays.ifBlank { "…" }} days"
        } else state.inputs.watch.tvLabel()
        TvBrowseQueryPage.Search -> state.inputs.search.ifBlank { "Any" }
        TvBrowseQueryPage.Overview -> ""
    }
}

internal fun TvBrowseQueryPage.inputFields(): List<BrowseInputField> = when (this) {
    TvBrowseQueryPage.Year -> listOf(BrowseInputField.YearMin, BrowseInputField.YearMax)
    TvBrowseQueryPage.Rating -> listOf(BrowseInputField.RatingMin, BrowseInputField.RatingMax)
    TvBrowseQueryPage.Resolution -> listOf(BrowseInputField.ResolutionMin, BrowseInputField.ResolutionMax)
    TvBrowseQueryPage.Days -> listOf(BrowseInputField.RecentDays)
    TvBrowseQueryPage.Search -> listOf(BrowseInputField.Search)
    else -> emptyList()
}

internal fun TvBrowseQueryPage.editorCopy(kind: LibraryKind?) = when (this) {
    TvBrowseQueryPage.Year -> "${if (kind == LibraryKind.Series) "First-air" else "Release"} year, including both limits."
    TvBrowseQueryPage.Rating -> "Rating from 0.0 to 10.0, including both limits."
    TvBrowseQueryPage.Resolution -> "Vertical pixels, including both limits."
    TvBrowseQueryPage.Days -> "Watched within the last number of days."
    TvBrowseQueryPage.Search -> "Match words in the title or overview."
    else -> ""
}

@Composable
internal fun TvBrowseQueryInput(
    field: BrowseInputField,
    page: TvBrowseQueryPage,
    state: LibraryBrowseControlsState,
    enabled: Boolean,
    requester: FocusRequester,
    tag: String,
    onInput: (BrowseDraftInputIntent) -> Unit,
    onFocused: () -> Unit,
    onNext: () -> Unit,
    onDone: () -> Unit,
) {
    val label = when (field) {
        BrowseInputField.YearMin, BrowseInputField.RatingMin, BrowseInputField.ResolutionMin -> "From"
        BrowseInputField.YearMax, BrowseInputField.RatingMax, BrowseInputField.ResolutionMax -> "To"
        BrowseInputField.RecentDays -> "Days"
        BrowseInputField.Search -> "Title or overview"
    }
    val last = page.inputFields().lastOrNull() == field
    val inputError = state.inputErrors[field]
    var focused by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth()) {
        TvCompactText(label, TvCompactTextRole.Control, modifier = Modifier.padding(bottom = 7.dp))
        BasicTextField(
            value = state.inputs.value(field),
            onValueChange = { onInput(BrowseDraftInputIntent.Text(field, it)) },
            enabled = enabled,
            singleLine = true,
            textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = ModernBrowseTheme.FontFamily,
                fontSize = 12.sp, lineHeight = 16.sp, color = ModernBrowseTheme.Text),
            cursorBrush = SolidColor(ModernBrowseTheme.Teal),
            keyboardOptions = KeyboardOptions(
                keyboardType = when (field) {
                    BrowseInputField.Search -> KeyboardType.Text
                    BrowseInputField.RatingMin, BrowseInputField.RatingMax -> KeyboardType.Decimal
                    else -> KeyboardType.Number
                },
                imeAction = if (last) ImeAction.Done else ImeAction.Next,
            ),
            keyboardActions = KeyboardActions(onNext = { onNext() }, onDone = { onDone() }),
            modifier = Modifier.fillMaxWidth().focusRequester(requester).onFocusChanged {
                focused = it.isFocused
                if (it.isFocused) onFocused()
            }.testTag(tag).semantics {
                contentDescription = "${page.title(state.library?.kind)} $label"
                inputError?.let { error(it) }
            }.drawWithContent {
                drawContent()
                // Native input focus, with the same approved cosmetic outline as compact buttons.
                if (focused) {
                    val stroke = 1.5.dp.toPx()
                    val gap = 3.dp.toPx() + stroke / 2
                    drawRoundRect(ModernBrowseTheme.Teal, Offset(-gap, -gap), Size(size.width + gap * 2, size.height + gap * 2),
                        cornerRadius = CornerRadius(4.dp.toPx() + gap), style = Stroke(stroke))
                }
            },
            decorationBox = { input ->
                Box(Modifier.fillMaxWidth().heightIn(min = 32.dp)
                    .background(ModernBrowseTheme.Canvas, RoundedCornerShape(4.dp))
                    .border(1.dp, ModernBrowseTheme.Muted.copy(alpha = .5f), RoundedCornerShape(4.dp))
                    .padding(horizontal = 8.dp, vertical = 6.dp)) {
                    if (state.inputs.value(field).isEmpty()) TvCompactText(
                        if (field == BrowseInputField.RecentDays) "Enter days" else "Any",
                        TvCompactTextRole.Control, color = ModernBrowseTheme.Muted)
                    input()
                }
            },
        )
        inputError?.let { TvCompactText(it, modifier = Modifier.padding(top = 8.dp), color = ModernBrowseTheme.Copper) }
    }
}
