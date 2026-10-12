package com.ferrex.android.ui.home

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode
import com.ferrex.android.core.browse.SeriesSortMode
import com.ferrex.android.core.browse.SeriesFilterMode
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.ui.components.FerrexMobileMediaCard
import com.ferrex.android.ui.components.FerrexMobileWideMediaCard
import com.ferrex.android.ui.components.MobileMediaCardLayout
import com.ferrex.android.ui.components.MobileMediaCardState
import com.ferrex.android.ui.components.PhoneMediaColors
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily

/** Library preference is retained by the root independently of Collections. */
internal enum class PhoneLibraryViewMode { Wide, Posters }

@Composable
internal fun LibraryDestinationContent(
    contentPadding: PaddingValues,
    connectionStatus: AuthenticatedConnectionUi,
    selectedTab: HomeLibraryTab,
    movieLibraries: List<CachedMovieLibrary>,
    seriesLibraries: List<CachedSeriesLibrary>,
    movieLibraryInfos: List<LibraryInfo>,
    seriesLibraryInfos: List<LibraryInfo>,
    selectedMovieLibraryId: String?,
    selectedSeriesLibraryId: String?,
    onSelectedMovieLibrary: (String) -> Unit,
    onSelectedSeriesLibrary: (String) -> Unit,
    selectedMovieInfo: LibraryInfo?,
    selectedSeriesInfo: LibraryInfo?,
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    onMovieSort: (MovieSortMode) -> Unit,
    onMovieFilter: (MovieFilterMode) -> Unit,
    movieIndexState: MovieIndexUiState,
    seriesSort: SeriesSortMode,
    seriesFilter: SeriesFilterMode,
    onSeriesSort: (SeriesSortMode) -> Unit,
    onSeriesFilter: (SeriesFilterMode) -> Unit,
    seriesIndexState: SeriesIndexUiState,
    indexedMovieCards: com.ferrex.android.core.browse.IndexedMovieCards,
    selectedSeriesCards: List<LibraryMediaCard>,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoaderAvailable: Boolean,
    imageLoader: coil.ImageLoader?,
    scope: ServerCacheScope,
    gridState: LazyGridState,
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    onSelect: (LibraryMediaCard) -> Unit,
    onSyncSelected: () -> Unit,
    onClearSelected: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    layout: PhoneLibraryViewMode = PhoneLibraryViewMode.Posters,
    onLayout: (PhoneLibraryViewMode) -> Unit = {},
    libraryChooserRequested: Boolean = false,
    onLibraryChooserDismiss: () -> Unit = {},
    presentationFor: (LibraryMediaCard) -> BrowseMediaPresentation? = { null },
    onPlay: ((LibraryMediaCard) -> Unit)? = null,
    onRepairSeriesCache: (() -> Unit)? = null,
    seriesMetadataLoading: Boolean = false,
    seriesMetadataError: String? = null,
) {
    var showStatus by remember { mutableStateOf(false) }
    var showRecovery by remember { mutableStateOf(false) }
    var showSortFilter by remember { mutableStateOf(false) }
    val columns = if (layout == PhoneLibraryViewMode.Wide) 1 else if (LocalDensity.current.fontScale >= 1.3f) 2 else 3
    val activeCards = if (selectedTab == HomeLibraryTab.Movies) indexedMovieCards.cards else selectedSeriesCards
    val activeInfo = if (selectedTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val fullCount = if (selectedTab == HomeLibraryTab.Movies) {
        movieLibraries.firstOrNull { it.library.id == selectedMovieLibraryId }?.accessor?.movieCount ?: activeCards.size
    } else (seriesIndexState as? SeriesIndexUiState.Applied)?.order?.items?.size
        ?: seriesLibraries.firstOrNull { it.library.id == selectedSeriesLibraryId }?.accessor?.seriesReferenceCount ?: activeCards.size
    val summary = libraryGridStatusSummary(selectedTab, activeInfo?.name, activeCards.size, fullCount, freshness,
        movieIndexState, movieSort, movieFilter, indexedMovieCards.invalidIndexCount, indexedMovieCards.appendedMissingCount,
        seriesIndexState, seriesSort, seriesFilter)
    Column(Modifier.fillMaxSize().padding(contentPadding).padding(horizontal = 16.dp).testTag(FerrexQaTags.Phone.Libraries)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag(FerrexQaTags.Phone.LibraryTabs), verticalAlignment = Alignment.CenterVertically) {
            PhoneLibraryViewMode.entries.forEach { mode ->
                PhoneViewSwitch(mode.name, layout == mode) { onLayout(mode) }
            }
            Spacer(Modifier.weight(1f))
            PhoneToolbarAction("Sort/filter", "☷", FerrexQaTags.Phone.libraryControl("sort")) { showSortFilter = true }
            PhoneToolbarAction("Library status", "ⓘ", FerrexQaTags.Phone.LibraryIndexStatus) { showStatus = true }
            PhoneToolbarAction("Library recovery", "⋯", FerrexQaTags.Phone.LibraryRecovery) { showRecovery = true }
        }
        androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line)
        if (selectedTab == HomeLibraryTab.Series && (seriesMetadataLoading || seriesMetadataError != null)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(seriesMetadataError ?: "Loading series artwork and summaries…", style = MaterialTheme.typography.bodySmall,
                    color = PhoneMediaColors.Secondary, modifier = Modifier.weight(1f))
                if (seriesMetadataError != null) TextButton(onClick = onSyncSelected) { Text("Retry") }
            }
        }
        if (activeCards.isEmpty() && (movieIndexState is MovieIndexUiState.Applied && selectedTab == HomeLibraryTab.Movies || seriesIndexState is SeriesIndexUiState.Applied && selectedTab == HomeLibraryTab.Series)) {
            val filter = if (selectedTab == HomeLibraryTab.Movies) movieFilter.label else seriesFilter.label
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                Text("No ${selectedTab.label.lowercase()} match $filter in ${activeInfo?.name.orEmpty()}.", color = PhoneMediaColors.Secondary)
            }
        } else if (activeCards.isEmpty()) {
            LibraryEmptyStatePanel(selectedTab, activeInfo?.name, freshness, selectedLibraryId, summary,
                FerrexStageDensityFamily.Compact, Modifier.weight(1f), onSyncSelected, onClearSelected,
                onChangeServer, onResetConnection, onOpenDiagnostics)
        } else {
            androidx.compose.foundation.lazy.grid.LazyVerticalGrid(
                columns = GridCells.Fixed(columns), state = gridState, modifier = Modifier.weight(1f).testTag(FerrexQaTags.Phone.LibraryGrid),
                contentPadding = PaddingValues(bottom = 24.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                item("browse-section:${selectedTab.name}", span = { GridItemSpan(maxLineSpan) }) {
                    val appliedSort = if (selectedTab == HomeLibraryTab.Movies)
                        (movieIndexState as? MovieIndexUiState.Applied)?.sortMode?.label
                    else (seriesIndexState as? SeriesIndexUiState.Applied)?.order?.sort?.label
                    PhoneCatalogSectionHeading(activeInfo?.name ?: selectedTab.label,
                        "${activeCards.size} titles" + appliedSort?.let { " · $it" }.orEmpty())
                }
                items(count = activeCards.size, key = { activeCards[it].stableKey }) { index ->
                    val card = activeCards[index]
                    if (layout == PhoneLibraryViewMode.Wide) {
                        FerrexMobileWideMediaCard(card.title, presentationFor(card), card.subtitle,
                            mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                            MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = card.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                            card.imageKey?.let(imageResolutions::get), card.backdropKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                            onDetails = { onSelect(card) }, onPlay = onPlay?.let { play -> { play(card) } },
                            availability = if (onPlay == null) "Open Details to choose playback" else null,
                            testTag = "browse-member-${card.stableKey}", imageScope = scope)
                    } else {
                        FerrexMobileMediaCard(card.title, card.subtitle, null,
                            mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                            card.imageKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                            layout = MobileMediaCardLayout.Grid, state = MobileMediaCardState(), onClick = { onSelect(card) },
                            testTag = "browse-member-${card.stableKey}")
                    }
                }
            }
        }
    }
    if (libraryChooserRequested) AlertDialog(onDismissRequest = onLibraryChooserDismiss, title = { Text("Choose library") }, text = {
        val libraries = (movieLibraryInfos + seriesLibraryInfos + movieLibraries.map { it.library } + seriesLibraries.map { it.library }).distinctBy { it.id }
        LazyColumn {
            if (libraries.isEmpty()) item { Text("No permitted libraries are available.") }
            items(libraries, key = { it.id }) { library ->
                val chosen = library.id == activeInfo?.id
                val type = library.kind.name.takeUnless { library.name.trim().equals(it, ignoreCase = true) }
                TextButton(onClick = {
                    if (library.kind == com.ferrex.android.core.library.LibraryKind.Movies) onSelectedMovieLibrary(library.id)
                    else onSelectedSeriesLibrary(library.id)
                    onLibraryChooserDismiss()
                }, Modifier.fillMaxWidth().semantics { selected = chosen; contentDescription = listOfNotNull(library.name, type).joinToString(", ") }) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(library.name, color = if (chosen) PhoneMediaColors.Accent else PhoneMediaColors.Primary)
                            if (type != null) Text(type, style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
                        }
                        if (chosen) Text("✓", color = PhoneMediaColors.Accent)
                    }
                }
            }
        }
    }, confirmButton = { TextButton(onClick = onLibraryChooserDismiss) { Text("Close") } })
    if (showSortFilter) AlertDialog(onDismissRequest = { showSortFilter = false }, title = { Text("${selectedTab.label} · Sort and filter") }, text = {
        LazyColumn {
            if (selectedTab == HomeLibraryTab.Movies) {
                items(MovieSortMode.entries) { mode -> TextButton(onClick = { onMovieSort(mode) }, Modifier.fillMaxWidth()) { Text(mode.label, color = if (movieSort == mode) PhoneMediaColors.Accent else PhoneMediaColors.Primary) } }
                item { androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line) }
                items(MovieFilterMode.entries) { mode -> TextButton(onClick = { onMovieFilter(mode) }, Modifier.fillMaxWidth()) { Text(mode.label, color = if (movieFilter == mode) PhoneMediaColors.Accent else PhoneMediaColors.Primary) } }
            } else {
                items(SeriesSortMode.entries) { mode -> TextButton(onClick = { onSeriesSort(mode) }, Modifier.fillMaxWidth()) { Text(mode.label, color = if (seriesSort == mode) PhoneMediaColors.Accent else PhoneMediaColors.Primary) } }
                item { androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line) }
                items(SeriesFilterMode.entries) { mode -> TextButton(onClick = { onSeriesFilter(mode) }, Modifier.fillMaxWidth()) { Text(mode.label, color = if (seriesFilter == mode) PhoneMediaColors.Accent else PhoneMediaColors.Primary) } }
            }
        }
    }, confirmButton = { TextButton(onClick = { showSortFilter = false }) { Text("Done") } })
    if (showStatus) LibraryStatusDialog(summary, freshness, activeInfo?.name, activeCards.size, fullCount, selectedTab, { showStatus = false }, onSyncSelected, onOpenDiagnostics)
    if (showRecovery) LibraryRecoveryDialog(freshness, selectedLibraryId, { showRecovery = false }, onSyncSelected, onClearSelected, onChangeServer, onResetConnection, onOpenDiagnostics, onRepairSeriesCache.takeIf { selectedTab == HomeLibraryTab.Series })
}

@Composable
internal fun PhoneViewSwitch(label: String, selected: Boolean, onClick: () -> Unit) {
    Column(Modifier.widthIn(min = 48.dp).width(androidx.compose.foundation.layout.IntrinsicSize.Max)
        .clickable(role = Role.Tab, onClick = onClick).semantics { this.selected = selected }) {
        Box(Modifier.heightIn(min = 46.dp).padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
            Text(label, fontSize = 13.sp, color = if (selected) PhoneMediaColors.Accent else PhoneMediaColors.Secondary)
        }
        Box(Modifier.fillMaxWidth().height(2.dp).background(if (selected) PhoneMediaColors.Accent else Color.Transparent))
    }
}

@Composable
internal fun PhoneToolbarAction(description: String, icon: String, tag: String, onClick: () -> Unit) {
    Box(Modifier.size(48.dp).testTag(tag).clickable(role = Role.Button, onClick = onClick)
        .semantics(mergeDescendants = true) { contentDescription = description }, contentAlignment = Alignment.Center) {
        Canvas(Modifier.size(20.dp)) {
            val color = PhoneMediaColors.Secondary
            val stroke = 1.5.dp.toPx()
            when (icon) {
                "☷" -> {
                    listOf(.2f to .35f, .5f to .65f, .8f to .4f).forEach { (y, x) ->
                        drawLine(color, Offset(0f, size.height * y), Offset(size.width, size.height * y), strokeWidth = stroke)
                        drawLine(color, Offset(size.width * x, size.height * (y - .12f)), Offset(size.width * x, size.height * (y + .12f)), strokeWidth = stroke * 1.4f)
                    }
                }
                "ⓘ" -> {
                    drawCircle(color, size.minDimension * .44f, style = Stroke(stroke))
                    drawCircle(color, 1.dp.toPx(), Offset(size.width * .5f, size.height * .29f))
                    drawLine(color, Offset(size.width * .5f, size.height * .45f), Offset(size.width * .5f, size.height * .73f), strokeWidth = stroke)
                }
                else -> listOf(.2f, .5f, .8f).forEach { x -> drawCircle(color, 1.5.dp.toPx(), Offset(size.width * x, size.height * .5f)) }
            }
        }
    }
}
