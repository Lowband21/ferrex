@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.ferrex.android.ui.home

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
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
import com.ferrex.android.ui.library.PhoneBrowseAppliedSummary
import com.ferrex.android.ui.library.PhoneBrowseQueryPresentation
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import kotlinx.coroutines.delay

/** Library preference is retained by the root independently of Collections. */
internal enum class PhoneLibraryViewMode { Wide, Posters }

internal enum class PhoneBrowsePanel { Status, Recovery }

internal class PhoneBrowsePanels {
    var open by mutableStateOf<PhoneBrowsePanel?>(null)
}

@OptIn(ExperimentalLayoutApi::class)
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
    indexedMovieCards: com.ferrex.android.core.browse.IndexedMovieCards,
    selectedSeriesCards: List<LibraryMediaCard>,
    browseQuery: PhoneBrowseQueryPresentation,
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
    onRetryQuery: () -> Unit = onSyncSelected,
    contextContent: (@Composable () -> Unit)? = null,
    shellPanels: PhoneBrowsePanels? = null,
) {
    val selection=com.ferrex.android.ui.watch.LocalBulkWatchActions.current?.selection
    val panels = shellPanels ?: remember { PhoneBrowsePanels() }
    val activeCards = if (selectedTab == HomeLibraryTab.Movies) indexedMovieCards.cards else selectedSeriesCards
    val activeInfo = if (selectedTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val fullCachedCount = movieLibraries.firstOrNull { it.library.id == activeInfo?.id }?.accessor?.movieCount ?: 0
    val summary = libraryQueryStatusSummary(selectedTab, activeInfo?.name, freshness, browseQuery)
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding).padding(horizontal = 16.dp).testTag(FerrexQaTags.Phone.Libraries)) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val columns = policy.columns(wide = layout == PhoneLibraryViewMode.Wide)
        Column(Modifier.fillMaxSize()) {
            if (shellPanels == null) {
                FlowRow(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag(FerrexQaTags.Phone.LibraryTabs),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row {
                        PhoneLibraryViewMode.entries.forEach { mode ->
                            PhoneViewSwitch(mode.name, layout == mode) { onLayout(mode) }
                        }
                    }
                    Row {
                        PhoneToolbarAction("Sort/filter", "☷", FerrexQaTags.Phone.libraryControl("sort"), badge = browseQuery.activeFilterCount) { browseQuery.onOpenEditor() }
                        PhoneToolbarAction("Library status", "ⓘ", FerrexQaTags.Phone.LibraryIndexStatus) { panels.open = PhoneBrowsePanel.Status }
                        PhoneToolbarAction("Library recovery", "⋯", FerrexQaTags.Phone.LibraryRecovery) { panels.open = PhoneBrowsePanel.Recovery }
                    }
                }
                androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line)
            }
            contextContent?.invoke()
            // The results own all of the remaining height; summary status floats over them (BrowseSummaryStatus).
            Box(Modifier.fillMaxWidth().weight(1f)) {
                val queryOrder = browseQuery.currentOrder
                if (queryOrder == null) {
                    Box(Modifier.fillMaxSize().padding(vertical = 16.dp), contentAlignment = Alignment.Center) {
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            Text(browseQuery.state.error ?: if (browseQuery.state.loading) "Updating Browse…" else "Browse results not ready",
                                color = PhoneMediaColors.Secondary)
                            if (!browseQuery.state.loading) TextButton(onClick = onRetryQuery) { Text("Retry") }
                        }
                    }
                } else if (queryOrder.counts.matched == 0) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        Text("No ${selectedTab.label.lowercase()} match the applied filters in ${activeInfo?.name.orEmpty()}.", color = PhoneMediaColors.Secondary)
                    }
                } else if (activeCards.isEmpty()) {
                    LibraryEmptyStatePanel(selectedTab, activeInfo?.name, freshness, selectedLibraryId, summary,
                        FerrexStageDensityFamily.Compact, Modifier.fillMaxSize(), onSyncSelected, onClearSelected,
                        onChangeServer, onResetConnection, onOpenDiagnostics)
                } else {
                    androidx.compose.foundation.lazy.grid.LazyVerticalGrid(
                        columns = GridCells.Fixed(columns), state = gridState, modifier = Modifier.fillMaxSize().testTag(FerrexQaTags.Phone.LibraryGrid),
                        contentPadding = PaddingValues(top = if (shellPanels != null) 16.dp else 0.dp, bottom = 24.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        if (shellPanels == null) item("browse-section:${selectedTab.name}", span = { GridItemSpan(maxLineSpan) }) {
                            val title = if (shellPanels == null) activeInfo?.name ?: selectedTab.label else null
                            PhoneBrowseAppliedSummary(title, browseQuery)
                        }
                        items(count = activeCards.size, key = { activeCards[it].stableKey }) { index ->
                            val card = activeCards[index]
                            val chosen=selection?.selected(card.route)==true
                            val select={ selection?.toggle(card.route); Unit }
                            val open={ if(selection?.active==true) select() else onSelect(card) }
                            val selectedModifier=Modifier.semantics {selected=chosen}.then(if(chosen) Modifier.border(2.dp,MaterialTheme.colorScheme.primary) else Modifier)

                            if (layout == PhoneLibraryViewMode.Wide) {
                                FerrexMobileWideMediaCard(card.title, presentationFor(card), card.subtitle,
                                    mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                                    MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = card.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                                    card.imageKey?.let(imageResolutions::get), card.backdropKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                                    onDetails = open, onPlay = onPlay?.takeUnless {selection?.active==true}?.let { play -> { play(card) } },
                                    modifier=selectedModifier.combinedClickable(onClick=open,onLongClick=select,onLongClickLabel="Select ${card.title}",role=Role.Button),
                                    availability = if (onPlay == null) "Open Details to choose playback" else null,
                                    testTag = "browse-member-${card.stableKey}", imageScope = scope, alignActionRows = columns > 1)
                            } else {
                                FerrexMobileMediaCard(card.title, card.subtitle, null,
                                    mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                                    card.imageKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                                    layout = MobileMediaCardLayout.Grid, alignTitleRows = columns > 1,
                                    state = MobileMediaCardState(), onClick = open, onLongClick=select, modifier=selectedModifier,
                                    testTag = "browse-member-${card.stableKey}")
                            }
                        }
                    }
                }
                BrowseSummaryStatus(seriesMetadataLoading, seriesMetadataError, onRetryQuery)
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
    if (panels.open == PhoneBrowsePanel.Status) LibraryStatusDialog(summary, freshness, activeInfo?.name, activeCards.size, fullCachedCount, selectedTab, { panels.open = null }, onSyncSelected, onOpenDiagnostics)
    if (panels.open == PhoneBrowsePanel.Recovery) LibraryRecoveryDialog(freshness, selectedLibraryId, { panels.open = null }, onSyncSelected, onClearSelected, onChangeServer, onResetConnection, onOpenDiagnostics, onRepairSeriesCache.takeIf { selectedTab == HomeLibraryTab.Series })
}

/**
 * Card summaries load in viewport batches that start and finish as the reader scrolls; after a
 * fling, almost every row starts one. Their status draws over the results and takes no layout
 * space: as a row above the grid it pushed every card down a line and back while a finger held it.
 * The progress line shows only for a batch still loading after a moment, so quick batches do not
 * flash it; a failure stays, with Retry, until a later batch succeeds.
 */
@Composable
private fun BoxScope.BrowseSummaryStatus(loading: Boolean, error: String?, onRetry: () -> Unit) {
    val showLoading by produceState(false, loading) { delay(if (loading) 400L else 250L); value = loading }
    if (error != null) {
        Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(bottom = 8.dp)
            .background(com.ferrex.android.ui.theme.ModernBrowseTheme.Drawer, RoundedCornerShape(4.dp)).padding(start = 12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(error, style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary, modifier = Modifier.weight(1f))
            TextButton(onClick = onRetry) { Text("Retry") }
        }
    } else if (showLoading) {
        LinearProgressIndicator(Modifier.align(Alignment.TopCenter).fillMaxWidth().height(2.dp)
            .semantics { contentDescription = "Loading artwork and summaries" },
            color = PhoneMediaColors.Accent, trackColor = Color.Transparent)
    }
}

internal val PhoneViewSwitchTextSize = 13.sp
internal val PhoneViewSwitchLabelInset = 8.dp

@Composable
internal fun PhoneViewSwitch(
    label: String,
    selected: Boolean,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    maxLines: Int = Int.MAX_VALUE,
    onClick: () -> Unit,
) {
    Column(modifier.widthIn(min = 48.dp).width(androidx.compose.foundation.layout.IntrinsicSize.Max)
        .clickable(enabled = enabled, role = Role.Tab, onClick = onClick).semantics { this.selected = selected }) {
        Box(Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(horizontal = PhoneViewSwitchLabelInset), contentAlignment = Alignment.Center) {
            Text(label, fontSize = PhoneViewSwitchTextSize, color = if (selected) PhoneMediaColors.Accent else PhoneMediaColors.Secondary,
                maxLines = maxLines, overflow = TextOverflow.Ellipsis)
        }
        Box(Modifier.fillMaxWidth().height(2.dp).background(if (selected) PhoneMediaColors.Accent else Color.Transparent))
    }
}

@Composable
internal fun PhoneToolbarAction(description: String, icon: String, tag: String, badge: Int = 0, enabled: Boolean = true, onClick: () -> Unit) {
    Box(Modifier.size(48.dp).testTag(tag).clickable(enabled = enabled, role = Role.Button, onClick = onClick)
        .semantics(mergeDescendants = true) { contentDescription = if (badge > 0) "$description, $badge applied filter groups" else description }, contentAlignment = Alignment.Center) {
        if (badge > 0) Box(Modifier.align(Alignment.TopEnd).padding(3.dp).size(16.dp)
            .background(PhoneMediaColors.Accent, androidx.compose.foundation.shape.CircleShape), contentAlignment = Alignment.Center) {
            Text(badge.toString(), color = com.ferrex.android.ui.theme.ModernBrowseTheme.Canvas, fontSize = 10.sp, lineHeight = 12.sp)
        }
        Canvas(Modifier.size(20.dp)) {
            val color = PhoneMediaColors.Secondary.let { if (enabled) it else it.copy(alpha = .38f) }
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
                "poster-layout" -> repeat(2) { column ->
                    drawRoundRect(color, Offset((.08f + column * .5f) * size.width, .12f * size.height),
                        Size(.34f * size.width, .76f * size.height), CornerRadius(stroke), style = Stroke(stroke))
                }
                "wide-layout" -> repeat(2) { row ->
                    drawRoundRect(color, Offset(.08f * size.width, (.08f + row * .5f) * size.height),
                        Size(.84f * size.width, .34f * size.height), CornerRadius(stroke), style = Stroke(stroke))
                }
                else -> listOf(.2f, .5f, .8f).forEach { x -> drawCircle(color, 1.5.dp.toPx(), Offset(size.width * x, size.height * .5f)) }
            }
        }
    }
}
