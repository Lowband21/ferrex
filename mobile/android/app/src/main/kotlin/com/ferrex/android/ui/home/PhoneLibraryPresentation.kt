@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.ferrex.android.ui.home

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import com.ferrex.android.ui.library.LibraryCursor
import com.ferrex.android.ui.library.rememberLibraryCaption
import com.ferrex.android.ui.library.LibraryGripWidth
import com.ferrex.android.ui.library.LocalLibrarySweep
import com.ferrex.android.ui.library.PhoneLibraryCursor
import com.ferrex.android.ui.library.rememberLibraryCursor
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.PhonePageGrid
import com.ferrex.android.ui.connections.PhonePoster
import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.connectivity.CatalogTitle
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
import androidx.compose.foundation.layout.aspectRatio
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
    var cursor by mutableStateOf<LibraryCursor?>(null)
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
    onConnections: ((LibraryMediaCard) -> Unit)? = null,
    onSave: ((LibraryMediaCard) -> Unit)? = null,
    seriesMetadataLoading: Boolean = false,
    seriesMetadataError: String? = null,
    onRetryQuery: () -> Unit = onSyncSelected,
    contextContent: (@Composable () -> Unit)? = null,
    shellPanels: PhoneBrowsePanels? = null,
    personal: PersonalLibraries? = null,
    downloads: (@Composable () -> Unit)? = null,
) {
    val selection=com.ferrex.android.ui.watch.LocalBulkWatchActions.current?.selection
    val personalFolder = personal?.screen?.selected
    // A background recheck can retire the selected folder.
    if (personalFolder == null) CatalogFeedback(personal?.screen)
    val indexed = movieLibraryInfos + seriesLibraryInfos + movieLibraries.map { it.library } + seriesLibraries.map { it.library }
    OpenRegularLibrary(personal, indexed.isEmpty())
    val panels = shellPanels ?: remember { PhoneBrowsePanels() }
    val activeCards = if (selectedTab == HomeLibraryTab.Movies) indexedMovieCards.cards else selectedSeriesCards
    val activeInfo = if (selectedTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val fullCachedCount = movieLibraries.firstOrNull { it.library.id == activeInfo?.id }?.accessor?.movieCount ?: 0
    val summary = libraryQueryStatusSummary(selectedTab, activeInfo?.name, freshness, browseQuery)
    if (browseQuery.currentOrder != null && personalFolder == null) {
        browseQuery.state.error?.let {
            FerrexFeedback("Couldn’t refresh Browse", it, FeedbackKind.WarningToast,
                action = FerrexStatusAction("Retry", onClick = onRetryQuery))
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding).padding(horizontal = 16.dp).testTag(FerrexQaTags.Phone.Libraries)) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val columns = policy.columns(wide = layout == PhoneLibraryViewMode.Wide)
        // Four 48 dp rows need a 128 dp cover. A tap always opens Details,
        // so leave that duplicate out when it would cover the title.
        val compactMenu = layout == PhoneLibraryViewMode.Posters &&
            policy.railCardWidth() < 128.dp && selection != null && onSave != null
        Column(Modifier.fillMaxSize()) {
            if (shellPanels == null && personalFolder == null) {
                FlowRow(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag(FerrexQaTags.Phone.LibraryTabs),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row {
                        PhoneLibraryViewMode.entries.forEach { mode ->
                            PhoneViewSwitch(mode.name, layout == mode) { onLayout(mode) }
                        }
                    }
                    PhoneBrowseGroupHint(panels, Modifier.weight(1f).height(48.dp))
                    Row {
                        PhoneToolbarAction("Sort/filter", "☷", FerrexQaTags.Phone.libraryControl("sort"), badge = browseQuery.activeFilterCount) { browseQuery.onOpenEditor() }
                        PhoneToolbarAction("Library status", "ⓘ", FerrexQaTags.Phone.LibraryIndexStatus) { panels.open = PhoneBrowsePanel.Status }
                        PhoneToolbarAction("Library recovery", "⋯", FerrexQaTags.Phone.LibraryRecovery) { panels.open = PhoneBrowsePanel.Recovery }
                    }
                }
                androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line)
            }
            personal?.screen?.animeProfile(personalFolder?.id ?: activeInfo?.id)?.let { profile ->
                TextButton(enabled = !personal.screen.busy && personal.screen.playback == null, onClick = {
                    if (personalFolder == null) personal.select(profile) else personal.browser.deselect()
                }) {
                    val title = if (profile.family == "movies") "Anime films" else "Anime orders"
                    Text(if (personalFolder == null) title else "Standard view")
                }
            }
            downloads?.invoke()
            contextContent?.invoke()
            // The results own all of the remaining height; summary status floats over them (BrowseSummaryStatus).
            Box(Modifier.fillMaxWidth().weight(1f)) {
                if (personal != null && personalFolder != null) {
                    if (personalFolder.isPrivate) ProtectLibraryWindow()
                    PersonalLibraryGrid(personal, columns, layout)
                    return@Box
                }
                if (indexed.isEmpty() && personal?.screen?.browseLibraries?.isNotEmpty() == true) {
                    Text("Choose a library", modifier = Modifier.align(Alignment.Center), color = PhoneMediaColors.Secondary)
                    return@Box
                }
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
                    val cursor = rememberLibraryCursor(queryOrder, activeCards.size)
                    PhonePageGrid(
                        showShortcut = seriesMetadataError == null,
                        // This page already has 16dp of horizontal padding.
                        shortcutRightInset = if (cursor != null) LibraryGripWidth - 16.dp else 16.dp,
                        columns = GridCells.Fixed(columns), state = gridState, modifier = Modifier.fillMaxSize(), gridModifier = Modifier.testTag(FerrexQaTags.Phone.LibraryGrid),
                        contentPadding = PaddingValues(top = if (shellPanels != null) 16.dp else 0.dp, bottom = 24.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        if (shellPanels == null) item("browse-section:${selectedTab.name}", span = { GridItemSpan(maxLineSpan) }) {
                            PhoneBrowseAppliedSummary(activeInfo?.name ?: selectedTab.label, browseQuery)
                        }
                        items(count = activeCards.size, key = { activeCards[it].stableKey }) { index ->
                            val card = activeCards[index]
                            val wide = layout == PhoneLibraryViewMode.Wide
                            val info = if (wide) presentationFor(card) else null
                            val caption = rememberLibraryCaption(card, info, wide)
                            val chosen=selection?.selected(card.route)==true
                            val select={ selection?.toggle(card.route); Unit }
                            val open={ if(selection?.active==true) select() else onSelect(card) }
                            val selectedModifier=Modifier.semantics {selected=chosen}.then(if(chosen) Modifier.border(2.dp,MaterialTheme.colorScheme.primary) else Modifier)

                            val explore = onConnections?.takeUnless { selection?.active == true }
                            val directSelect = select.takeIf { explore == null && selection != null }
                            CompositionLocalProvider(LocalLibrarySweep provides cursor?.member(index)) {
                                PhonePoster(card.title, scope to card.route, explore?.let { links -> { links(card) } },
                                    onDetails = open.takeUnless { compactMenu }, onSave = onSave?.let { save -> { save(card) } },
                                    onSelect = select.takeIf { selection != null },
                                    shape = if (layout == PhoneLibraryViewMode.Wide) PosterShape.Wide else PosterShape.Portrait,
                                ) { actions ->
                                    if (layout == PhoneLibraryViewMode.Wide) {
                                        FerrexMobileWideMediaCard(card.title, info, card.subtitle,
                                            mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                                            MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = card.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                                            card.imageKey?.let(imageResolutions::get), card.backdropKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                                            onDetails = open, onPlay = onPlay?.takeUnless {selection?.active==true}?.let { play -> { play(card) } },
                                            modifier = selectedModifier.then(actions).combinedClickable(onClick = open,
                                                onLongClick = directSelect, onLongClickLabel = directSelect?.let { "Select ${card.title}" }, role = Role.Button),
                                            availability = if (onPlay == null) "Open Details to choose playback" else null,
                                            testTag = "browse-member-${card.stableKey}", imageScope = scope, alignActionRows = columns > 1,
                                            libraryCaption = caption)
                                    } else {
                                        FerrexMobileMediaCard(card.title, caption.primary, null,
                                            mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", "browse", card.stableKey, card.title),
                                            card.imageKey?.let(imageResolutions::get), imageLoader.takeIf { imageLoaderAvailable }, scope.canonicalServerUrl,
                                            layout = MobileMediaCardLayout.Grid, alignTitleRows = columns > 1, fitFacts = true,
                                            state = MobileMediaCardState(), onClick = open, onLongClick = directSelect,
                                            modifier = selectedModifier.then(actions),
                                            testTag = "browse-member-${card.stableKey}")
                                    }
                                }
                            }
                        }
                    }
                    if (cursor != null) {
                        // Share the mounted grid's cursor with either header.
                        // Sorting, changing library or leaving releases it.
                        DisposableEffect(panels, cursor) {
                            panels.cursor = cursor
                            onDispose { if (panels.cursor === cursor) panels.cursor = null }
                        }
                        PhoneLibraryCursor(cursor, gridState,
                            headerCount = if (shellPanels == null) 1 else 0, columns = columns)
                    }
                }
                BrowseSummaryStatus(seriesMetadataLoading, seriesMetadataError, onRetryQuery)
            }
        }
    }
    if (libraryChooserRequested) {
        val choices = libraryChoices(indexed, personal?.screen)
        val secure = choices.any { it.folder != null }
        AlertDialog(
            onDismissRequest = onLibraryChooserDismiss, title = { Text("Choose library") },
            properties = androidx.compose.ui.window.DialogProperties(securePolicy = if (secure)
                androidx.compose.ui.window.SecureFlagPolicy.SecureOn else androidx.compose.ui.window.SecureFlagPolicy.Inherit),
            text = {
                LibraryPickerRows(choices, personalFolder?.id ?: activeInfo?.id) { library ->
                    if (library.folder != null) {
                        if (personalFolder != library.folder) personal?.select(library.folder)
                    } else {
                        personal?.browser?.deselect()
                        if (library.kind == LibraryTypeChoice.Movies) onSelectedMovieLibrary(library.id)
                        else onSelectedSeriesLibrary(library.id)
                    }
                    onLibraryChooserDismiss()
                }
            },
            confirmButton = { TextButton(onClick = onLibraryChooserDismiss) { Text("Close") } },
        )
    }
    if (personalFolder != null) {
        if (panels.open == PhoneBrowsePanel.Status) PersonalLibraryStatus(personal) { panels.open = null }
        return
    }
    if (panels.open == PhoneBrowsePanel.Status) LibraryStatusDialog(summary, freshness, activeInfo?.name, activeCards.size, fullCachedCount, selectedTab, { panels.open = null }, onSyncSelected, onOpenDiagnostics)
    if (panels.open == PhoneBrowsePanel.Recovery) LibraryRecoveryDialog(freshness, selectedLibraryId, { panels.open = null }, onSyncSelected, onClearSelected, onChangeServer, onResetConnection, onOpenDiagnostics, onRepairSeriesCache.takeIf { selectedTab == HomeLibraryTab.Series })
}

@Composable
internal fun LibraryPickerRows(libraries: List<LibraryChoice>, selectedId: String?, onSelect: (LibraryChoice) -> Unit) {
    LazyColumn {
        if (libraries.isEmpty()) item { Text("No permitted libraries are available.") }
        items(libraries, key = { it.id }) { library ->
            val chosen = library.id == selectedId
            val type = library.kind.label.takeUnless { library.name.trim().equals(it, ignoreCase = true) }
            TextButton(onClick = {
                onSelect(library)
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
}

@Composable
private fun MusicTrackRow(libraries: PersonalLibraries, title: CatalogTitle) {
    val visit = libraries.screen.visit
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).heightIn(min = 56.dp)
                .clickable(role = Role.Button, onClickLabel = "Track details") { libraries.open(visit, title) },
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(48.dp).background(MaterialTheme.colorScheme.surfaceVariant,
                androidx.compose.foundation.shape.RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
                if (title.coverPath == null) Text("♪", style = MaterialTheme.typography.titleLarge)
                else CatalogCover(libraries.browser, visit, title, Modifier.fillMaxSize())
            }
            Column(Modifier.weight(1f)) {
                Text(title.title, color = PhoneMediaColors.Primary, style = MaterialTheme.typography.titleSmall,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(title.kindLabel(), color = PhoneMediaColors.Secondary, style = MaterialTheme.typography.bodySmall,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        if (title.available) {
            TextButton(onClick = { libraries.open(visit, title, play = true) },
                modifier = Modifier.semantics { contentDescription = "Play " + title.title }) { Text("Play") }
        }
    }
}

@Composable
private fun MusicCover(libraries: PersonalLibraries, title: CatalogTitle, open: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = open),
        verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Box(Modifier.fillMaxWidth().aspectRatio(1f).background(MaterialTheme.colorScheme.surfaceVariant,
            androidx.compose.foundation.shape.RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
            if (title.coverPath == null) Text("♪", style = MaterialTheme.typography.headlineMedium)
            else CatalogCover(libraries.browser, libraries.screen.visit, title, Modifier.fillMaxSize())
        }
        Text(title.title, style = MaterialTheme.typography.titleSmall, color = PhoneMediaColors.Primary,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
        Text(title.kindLabel(), style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
internal fun PersonalLibraryGrid(libraries: PersonalLibraries, columns: Int, layout: PhoneLibraryViewMode) {
    val screen = libraries.screen
    val selected = screen.selected ?: return
    CatalogFeedback(screen)
    if (screen.busy) FerrexFeedback("Checking with the server…", kind = FeedbackKind.Progress)
    val state = rememberPersonalViewport(libraries, layout == PhoneLibraryViewMode.Wide)
    if (screen.visit.route is com.ferrex.presentation.core.CatalogRoute.Detail || screen.playback != null) {
        PersonalDetails(libraries, Modifier.fillMaxSize())
        return
    }
    val titles = screen.page?.titles.orEmpty()
    Column(Modifier.fillMaxSize()) {
        CatalogBrowseControls(libraries)
        if (titles.isEmpty()) {
            if (screen.busy) return@Column
            val canScan = selected in screen.managed && screen.controls?.scan == true
            val emptyMessage = when {
                canScan && selected.family == "mixed_video" ->
                    "No titles in this view. After scanning, open Review in the server console to approve new releases."
                !selected.isPrivate -> "No titles in this view."
                canScan -> "No videos yet. Scan folders in Libraries & scans."
                else -> "No videos yet."
            }
            Text(emptyMessage,
                color = PhoneMediaColors.Secondary, modifier = Modifier.padding(vertical = 16.dp))
        } else {
            val tracks = screen.trackRows
            PhonePageGrid(
                columns = GridCells.Fixed(if (tracks) 1 else columns), state = state,
                modifier = Modifier.fillMaxWidth().weight(1f), gridModifier = Modifier.testTag(FerrexQaTags.Phone.LibraryGrid),
                contentPadding = PaddingValues(top = 16.dp, bottom = 24.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalArrangement = Arrangement.spacedBy(if (tracks) 6.dp else 16.dp),
            ) {
                items(titles.size, key = { titles[it].target.item }) { index ->
                    val title = titles[index]
                    val open = { libraries.open(screen.visit, title) }
                    if (tracks) {
                        MusicTrackRow(libraries, title)
                        return@items
                    }
                    if (selected.family == "music" && layout != PhoneLibraryViewMode.Wide) {
                        MusicCover(libraries, title, open)
                        return@items
                    }
                    val poster = mobilePosterArt(null, null, "No poster", "browse", index.toString(), title.title)
                    val cover: (@Composable (Modifier) -> Unit)? = if (title.coverPath == null) null else { modifier ->
                        CatalogCover(libraries.browser, screen.visit, title, modifier)
                    }
                    if (layout == PhoneLibraryViewMode.Wide) {
                        FerrexMobileWideMediaCard(title.title, null, title.kindLabel(), poster,
                            MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = null, fallbackLabel = "No backdrop"),
                            null, null, null, "", onDetails = open,
                            onPlay = if (title.available && title.kind in setOf("personal.video", "music.recording", "film.movie", "tv.episode")) {
                                { libraries.open(screen.visit, title, play = true) }
                            } else null,
                            availability = if (title.available) null else "Unavailable",
                            alignActionRows = columns > 1, posterContent = cover,
                            modifier = Modifier.clickable(role = Role.Button, onClick = open))
                    } else {
                        FerrexMobileMediaCard(title.title, title.kindLabel(), null, poster,
                            null, null, "", layout = MobileMediaCardLayout.Grid,
                            alignTitleRows = columns > 1, onClick = open, posterContent = cover,
                            contentDescription = "${title.title}, ${title.kindLabel()}")
                    }
                }
            }
            LibraryPageButtons(libraries)
        }
    }
}

/**
 * Card summaries load in viewport batches that start and finish as the reader scrolls; after a
 * fling, almost every row starts one. Their status draws over the results and takes no layout
 * space: as a row above the grid it pushed every card down a line and back while a finger held it.
 * The progress line shows only for a batch still loading after a moment, so quick batches do not
 * flash it. A failed batch offers Retry in Issues without announcing every scroll.
 */
@Composable
private fun BoxScope.BrowseSummaryStatus(loading: Boolean, error: String?, onRetry: () -> Unit) {
    val showLoading by produceState(false, loading) { delay(if (loading) 400L else 250L); value = loading }
    if (error != null) {
        FerrexFeedback("Artwork and summaries", error, FeedbackKind.Issue,
            action = FerrexStatusAction("Retry", onClick = onRetry))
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
