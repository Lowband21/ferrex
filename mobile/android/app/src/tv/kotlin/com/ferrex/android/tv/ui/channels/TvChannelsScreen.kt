package com.ferrex.android.tv.ui.channels

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.core.broadcast.BroadcastTransport
import com.ferrex.android.ui.broadcast.BroadcastEntry
import com.ferrex.android.ui.broadcast.BroadcastScreen
import com.ferrex.android.ui.broadcast.BroadcastTab
import com.ferrex.android.ui.broadcast.PlayRecorded
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import kotlinx.coroutines.launch
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.ui.channels.*
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.ui.artwork.EntityArtwork
import com.ferrex.android.ui.artwork.LocalArtworkUi
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.theme.FerrexDesignTokens

/** Shared Material fields and list choices must participate in D-pad focus
 * even if the preceding screen was left in touch mode. */
@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
private fun ChannelRemoteInput() {
    val input = androidx.compose.ui.platform.LocalInputModeManager.current
    val allowed = LocalTvFocusAllowed.current
    LaunchedEffect(input, allowed) {
        if (allowed) input.requestInputMode(androidx.compose.ui.input.InputMode.Keyboard)
    }
}

/** TV viewing over the retained shared feature. */
@Composable
internal fun TvChannelsScreen(
    presentation: TvChannelPresentation,
    focus: TvFocusRestorer,
    images: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    onBack: () -> Unit,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    showHeader: Boolean = true,
    directoryList: LazyListState = rememberLazyListState(),
    forecastList: LazyListState = rememberLazyListState(),
    directoryAutoFocus: Boolean = false,
    currentScroll: androidx.compose.foundation.ScrollState = rememberScrollState(),
    repository: LibraryRepositoryState? = null,
    editorDemand: (Set<ImageRequestKey>) -> Unit = {},
    syncLibrary: (String) -> Unit = {},
    broadcast: BroadcastTransport? = null,
    playRecording: PlayRecorded = { _, _ -> false },
) {
    val p = presentation
    val manager = p.management
    val binding = p.model.fence?.binding
    var live by rememberSaveable(binding) { mutableStateOf<BroadcastTab?>(null) }
    val filters = remember(binding) { GuideFilters() }
    val panels = remember(p.model.fence) { TvChannelPanels() }
    val library = manager?.let { ChannelLibrary(it.feature, binding, repository) }
    val editorList = manager?.let { rememberChannelAuthoringListState(it.feature, p.model) }
    var options by remember(binding, p.state.capabilities) { mutableStateOf<StandardDesktopChannelsCapabilityV1?>(null) }
    if (manager != null) {
        OpenSavedChannel(manager.feature, p.model, manager::active)
        LaunchedEffect(manager.feature, binding, p.state.capabilities) {
            if (binding != null) options = manager.feature.controller.programmeOptions(binding)
        }
    }
    ChannelRemoteInput()
    CompositionLocalProvider(LocalChannelBackInShell provides true) {
    ModernBrowseTypography {
    MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(background = ModernBrowseTheme.Canvas)) {
    TvFullScreenSurface(contentPadding = contentPadding) {
        Column(
            Modifier.fillMaxSize().padding(horizontal = TvCompactGeometry.pageSideInset, vertical = TvCompactGeometry.pageVerticalInset),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            val panel = panels.showing
            val readyGuide = p.board == null && p.state.scene.surface == ChannelSurface.Directory &&
                p.state.status == ChannelFeatureStatus.Ready && p.model.directory != null && manager != null
            if (manager != null && library != null && editorList != null && p.model.authoring != null) {
                val form = p.model.authoring.form
                val replacing = (form.draft as? ChannelAuthoringDraft.Finite)?.replacing != null
                val source = remember(form.key.binding, form.editingChannelId) { FocusRequester() }
                var previous by remember(source) { mutableStateOf(replacing) }
                val allowed = LocalTvFocusAllowed.current
                // A confirmed switch creates a new form to retire stale actions.
                // Return to its counterpart after the new controls are attached.
                LaunchedEffect(source, replacing, allowed) {
                    if (previous != replacing) {
                        previous = replacing
                        withFrameNanos { }
                        if (allowed && manager.active()) runCatching { source.requestFocus() }
                    }
                }
                key(form.key.binding, form.key.generation) {
                    CompositionLocalProvider(LocalChannelSourceAction provides Modifier.focusRequester(source)) {
                        TvChannelEditor(p, manager, library, editorList, images, imageLoader, editorDemand, syncLibrary, focus)
                    }
                }
                return@Column
            }
            if (manager != null && library != null && panel != null) {
                key(p.model.fence, panel) { TvChannelPanel(p, manager, panel, panels, focus, library, options, images, imageLoader, editorDemand) }
                return@Column
            }
            panels.message?.let { FerrexFeedback("Channels", it, kind = FeedbackKind.WarningToast) }
            if (broadcast != null && binding != null && p.board == null && p.state.scene.surface == ChannelSurface.Directory) {
                val tab = live
                if (tab != null) {
                    BroadcastScreen(broadcast, binding, tab, television = true, play = playRecording, leave = { live = null })
                    return@Column
                }
                BroadcastEntry { live = it }
            }
            val directory = p.model.directory
            if (readyGuide && library != null &&
                directory.items.isEmpty() && directory.archived.isEmpty() && !directory.loading && filters.search.isEmpty() &&
                (directory.canCreatePersonal || directory.canCreateFinite) && manager.feature.retainedForm() == null &&
                directory.failure == null && p.state.failure == null && p.state.pending == null && !p.state.sending && p.state.recoveryRestored) {
                TvChannelChoices(p, manager, panels, library, options, enabled = manager.active(),
                    guideBack = onBack, autoFocus = directoryAutoFocus)
                return@Column
            }
            if (showHeader || p.board != null) TvCompactText(p.board?.board?.title ?: "Channels", TvCompactTextRole.Heading)
            if (!p.state.recoveryRestored && p.state.binding != null) {
                FerrexFeedback("Loading channel recovery…", kind = FeedbackKind.Progress)
            } else if (p.state.sending) {
                FerrexFeedback("Updating channel…", kind = FeedbackKind.Progress)
            } else if (p.state.pending != null || p.state.failure != null) {
                val kind = if (p.state.pending == null && p.state.failure?.delivery == ChannelDelivery.ReadOnly)
                    FeedbackKind.WarningToast else FeedbackKind.Alert
                FerrexFeedback("Channels", p.state.failure?.displayMessage ?: "Action needs recovery",
                    kind = kind, subject = p.state.pending, actions = buildList {
                        if (p.state.pending?.mutation?.canRetryIdentically == true) {
                            add(FerrexStatusAction("Retry original action") { p.actions.retryPending() })
                        }
                        if (p.state.binding != null) add(FerrexStatusAction("Reload") { p.actions.reload() })
                    })
            }
            if (!readyGuide && p.board == null) {
                TvButtonRow(buildList {
                    add(TvButtonAction("back", "Back", TvActionRole.Back, onSelect = onBack))
                    if (p.state.status == ChannelFeatureStatus.Ready) {
                        add(TvButtonAction("reload", "Reload", TvActionRole.Retry, enabled = p.state.binding != null) { p.actions.reload() })
                    }
                }, focusRestorer = focus, surfaceKey = "channel-recovery",
                    autoFocus = p.state.scene.surface != ChannelSurface.Directory, compact = true)
            }
            if (manager != null && p.board != null) ChannelTools(p, manager, panels, options, focus)
            when (val board = p.board) {
                is ChannelBoardReadModel.Finite -> ChannelBoard(board.board, p, panels, focus, images, imageLoader, scope,
                    currentLabel = board.session?.takeIf { it.cursor in it.lineup.entries.indices }?.let {
                        "Title ${it.cursor + 1} of ${it.lineup.entries.size}"
                    } ?: "Saved lineup", nextLabel = board.advanceLabel, forecastList, currentScroll,
                    modifier = Modifier.weight(1f))
                is ChannelBoardReadModel.Personal -> ChannelBoard(board.board, p, panels, focus, images, imageLoader, scope,
                    currentLabel = when {
                        board.session?.replayingItem == true -> "Replay"
                        board.board.current != null -> "Current programme"
                        else -> "Personal channel"
                    }, nextLabel = board.advanceLabel, forecastList, currentScroll,
                    modifier = Modifier.weight(1f))
                null -> when (p.state.scene.surface) {
                    ChannelSurface.Directory -> Directory(p, focus, directoryList, directoryAutoFocus, Modifier.weight(1f), panels, filters, onBack)
                    ChannelSurface.TurnBoard -> TvCompactText(if (p.state.status == ChannelFeatureStatus.Loading) "Loading channel…" else "Channel unavailable")
                    ChannelSurface.Authoring -> {
                        TvCompactText("Return to your channels to continue.")
                        TvCompactButton("All channels", { if (manager?.active() == true) manager.feature.controller.showDirectory() else onBack() })
                    }
                }
            }
        }
    }
    }
    }
    }
}

@Composable
private fun Directory(
    p: TvChannelPresentation, focus: TvFocusRestorer, list: LazyListState, autoFocus: Boolean, modifier: Modifier,
    panels: TvChannelPanels, filters: GuideFilters, onBack: () -> Unit,
) {
    if (p.state.status == ChannelFeatureStatus.Loading) TvCompactText("Loading channels…")
    val directory = p.model.directory
    val all = directory?.items.orEmpty()
    val archived = directory?.archived.orEmpty()
    val manager = p.management
    val retained = manager?.feature?.retainedForm()
    val scope = rememberCoroutineScope()
    val filter = filters.selected
    var finding by remember { mutableStateOf(false) }
    if (finding && directory != null) {
        TvGuideSearch(filters, directory, onClose = { finding = false }, onApply = { query ->
            filters.search = query
            finding = false
            scope.launch { list.scrollToItem(0) }
        })
        return
    }
    val rows = filters.rows(directory)
    val ready = p.state.status == ChannelFeatureStatus.Ready && p.state.pending == null && !p.state.sending && p.state.recoveryRestored
    val allowed = LocalTvFocusAllowed.current
    val lastSurface = focus.state.lastTarget(focus.screen)?.surface
    if (manager != null && directory != null) {
        val choices = buildList {
            if (retained == null) {
                if (directory.canCreatePersonal || directory.canCreateFinite)
                    add(TvButtonAction("new", "New channel", TvActionRole.Primary, ready) { panels.open(ChannelPanel.Create) })
            } else {
                add(TvButtonAction("draft", "Continue draft", TvActionRole.Primary, ready) { panels.act(manager.resume(retained.key)) })
                add(TvButtonAction("discard", "Discard draft…", TvActionRole.Cache, ready) { panels.open(ChannelPanel.Discard(retained.key)) })
            }
            if (all.size + archived.size >= 4 || filters.search.isNotEmpty()) {
                add(TvButtonAction("search", "Find", TvActionRole.Cache) { finding = true })
                if (filters.search.isNotEmpty()) {
                    add(TvButtonAction("clear", "Clear search", TvActionRole.Cache) {
                        filters.search = ""
                        scope.launch { list.scrollToItem(0) }
                    })
                }
            }
            for (group in GuideFilter.entries) {
                if (group != filter && when (group) {
                    GuideFilter.All -> false
                    GuideFilter.Archive -> archived.isEmpty()
                    GuideFilter.Personal -> all.none { it.kind == ChannelProgramKind.Personal }
                    GuideFilter.Finite -> all.none { it.kind == ChannelProgramKind.Finite }
                }) continue
                add(TvButtonAction("show-$group", group.label, TvActionRole.Cache, selected = filter == group) {
                    filters.selected = group
                    panels.message = null
                    scope.launch { list.scrollToItem(0) }
                })
            }
            if (ready && p.state.failure == null) {
                add(TvButtonAction("refresh", "Refresh", TvActionRole.Retry) { p.actions.reload() })
                add(TvButtonAction("back", "Back", TvActionRole.Back, onSelect = onBack))
            }
        }
        TvButtonRow(choices, focusRestorer = focus, surfaceKey = "channel-filters", autoFocus = autoFocus && ready &&
            (rows.isEmpty() || lastSurface == "channel-filters"), compact = true)
    }
    if (filters.search.isNotEmpty()) TvCompactText("Results for “${filters.search}”", TvCompactTextRole.Metadata)
    if (rows.isEmpty() && ready) TvCompactText(when {
        filters.search.isNotEmpty() -> "No matches. Try another filter or clear your search."
        filter == GuideFilter.Archive -> "No archived channels."
        all.isNotEmpty() -> "No channels here. Choose All to see your guide."
        manager != null && archived.isNotEmpty() -> "Check Archived to restore a channel or start a new one."
        manager != null -> "Choose New channel to set up a rotation or a lineup."
        else -> "Your channels will appear here."
    })
    val keys = rows.map { it.id }
    val target = keys.firstOrNull()?.let { focus.restoreItem("channel-directory", keys, it) }
    LazyColumn(modifier.tvPageTop(list).tvCompactFocusViewport(), state = list, contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        items(rows, key = { it.id }) { definition ->
            val requester = remember(definition.id) { FocusRequester() }
            LaunchedEffect(allowed, autoFocus, target, definition.id) {
                if (allowed && autoFocus && target == definition.id && lastSurface !in setOf("channel-filters", "channel-recovery")) {
                    runCatching { requester.requestFocus() }
                }
            }
            val restore = definition.archived
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TvCompactButton(definition.title, {
                    if (restore) panels.open(ChannelPanel.Archive(definition)) else p.actions.open(definition.id)
                }, Modifier.weight(1f), enabled = !definition.unavailable && (!restore || ready),
                    focusRequester = requester,
                    contentDescription = listOfNotNull(if (restore) "Restore" else null, definition.title, definition.kindLabel,
                        definition.statusLabel, definition.place?.title,
                        definition.place?.positionMs?.takeIf { it >= 1000 }?.let { "Resume at ${channelTime(it)}" }).joinToString(", "),
                    onFocused = { focus.record("channel-directory", definition.id) },
                    testTag = "tv-channel:${definition.id}") {
                    EntityArtwork(ArtworkEntity("channel", definition.id), definition.title, Modifier.width(108.dp).height(68.dp))
                    Spacer(Modifier.width(FerrexDesignTokens.Space.Md))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        TvCompactText(definition.title, TvCompactTextRole.Section, maxLines = 2)
                        TvCompactText(listOfNotNull(definition.kindLabel, definition.statusLabel).joinToString(" · "), TvCompactTextRole.Metadata)
                    }
                    if (!restore) Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        definition.place?.title?.let { TvCompactText(it, TvCompactTextRole.WideTitle, maxLines = 2) }
                        definition.place?.positionMs?.takeIf { it >= 1000 }?.let {
                            TvCompactText("Resume at ${channelTime(it)}", TvCompactTextRole.Control, color = ModernBrowseTheme.Teal)
                        }
                        definition.place?.fraction?.let { position ->
                            LinearProgressIndicator(progress = { position }, color = ModernBrowseTheme.Progress,
                                trackColor = ModernBrowseTheme.DetailsAction, modifier = Modifier.fillMaxWidth(.85f))
                        }
                    }
                    Spacer(Modifier.width(FerrexDesignTokens.Space.Md))
                    TvCompactText(if (restore) "Restore" else "Guide  ›", TvCompactTextRole.Control)
                }
                if (!restore && manager != null && definition.access?.is_owner != false && !definition.activeMode && !definition.unavailable && definition.id != retained?.editingChannelId)
                    TvCompactButton("Archive", { panels.open(ChannelPanel.Archive(definition)) }, enabled = ready,
                        contentDescription = "Archive ${definition.title}", onFocused = { focus.record("channel-directory", definition.id) })
            }
        }
    }
}

@Composable
private fun ChannelTools(p: TvChannelPresentation, manager: TvChannelManagement, panels: TvChannelPanels,
    options: StandardDesktopChannelsCapabilityV1?, focus: TvFocusRestorer) {
    val board = p.board ?: return
    val held = manager.feature.retainedForm()
    val matches = held?.editingChannelId == board.board.channelId
    val mode = p.state.mode
    val fence = p.model.fence ?: return
    val artwork = LocalArtworkUi.current?.controller
    val cover = artwork?.state?.collectAsState()?.value
    val visibility = if (board.board.access?.is_owner != false) {
        com.ferrex.android.tv.ui.tvVisibilityAction(
            com.ferrex.android.core.collections.SharingTarget(
                com.ferrex.android.core.collections.SharingKind.Channel, board.board.channelId),
            board.board.title, board.board.access?.visibility, board.board.canEdit) { p.actions.reload() }
    } else null
    val actions = buildList {
        if (visibility != null) add(visibility)
        if (board is ChannelBoardReadModel.Personal)
            add(TvButtonAction("schedule", "Schedule", TvActionRole.Cache) { panels.open(ChannelPanel.Info(ProgrammeSection.Schedule)) })
        if (board is ChannelBoardReadModel.Finite && board.updated?.canResume == true)
            add(TvButtonAction("updated", "Review updated lineup", TvActionRole.Cache) { panels.open(ChannelPanel.Updated(board.updated)) })
        if (board is ChannelBoardReadModel.Finite) board.session?.takeIf {
            it.upcoming.isNotEmpty() && it.status != FiniteSessionStatus.Exhausted
        }?.let { session ->
            add(TvButtonAction("upcoming", "Edit upcoming", TvActionRole.Cache, board.board.canEdit) {
                panels.open(ChannelPanel.Upcoming(session))
            })
        }
        if (options?.recent_activity_version == 1)
            add(TvButtonAction("activity", "Recent activity", TvActionRole.Cache) { panels.open(ChannelPanel.Info(ProgrammeSection.Activity)) })
        if (board.board.sourceEditable) add(TvButtonAction("edit", when {
            matches -> "Continue draft"
            held != null -> "Draft in Channels"
            board is ChannelBoardReadModel.Personal -> "Edit sources & schedule"
            else -> "Edit saved lineup"
        }, TvActionRole.Cache, board.board.canEdit && (matches || held == null)) {
            panels.act(manager.edit())
        })
        if (board.board.access?.is_owner != false && artwork != null && cover?.supported == true) {
            add(TvButtonAction("artwork", if (cover.busy) "Opening artwork…" else "Edit artwork", TvActionRole.Cache,
                board.board.canEdit && !cover.busy && cover.draft == null) {
                manager.currentForArtwork()?.let { current ->
                    artwork.open(ArtworkEntity("channel", current.channelId), current.title)
                }
            })
        }
        if (mode != null && manager.feature.canRelease(fence, mode))
            add(TvButtonAction("exit", "Exit and keep my place", TvActionRole.Cache) { panels.open(ChannelPanel.Release(mode)) })
    }
    TvButtonRow(actions, supportingText = cover?.takeIf { it.draft == null }?.message,
        focusRestorer = focus, surfaceKey = "channel-tools", compact = true,
        autoFocus = focus.state.lastTarget(focus.screen)?.surface in setOf("channel-tools", "channel-records", "channel-order", "channel-edit-occurrence")
            || (!p.playBound && p.state.failure == null && p.state.pending == null))
}

@Composable
private fun ChannelBoard(board: ChannelBoardPresentation, p: TvChannelPresentation, panels: TvChannelPanels, focus: TvFocusRestorer,
    images: Map<ImageRequestKey, ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    currentLabel: String, nextLabel: String, forecastList: LazyListState, currentScroll: androidx.compose.foundation.ScrollState, modifier: Modifier) {
    val preferred = focus.state.lastTarget(focus.screen)?.surface
    if (p.board?.playChoices?.shared == true) {
        Column(modifier.fillMaxWidth().verticalScroll(currentScroll), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            TvCompactText("Shared progress", TvCompactTextRole.Section)
            board.access?.shared_bookmark?.let { place ->
                TvCompactText(place.title, TvCompactTextRole.Section)
                if (place.position_ms >= 1_000) TvCompactText("Resume at ${channelTime(place.position_ms)}", TvCompactTextRole.Control)
            }
            PlaybackActions(p, panels, focus, nextLabel, preferred)
        }
        return
    }
    val scrollScope = rememberCoroutineScope()
    val upcoming = remember(p.board) { p.board?.upcomingTitles().orEmpty() }
    val previousEnabled by remember(forecastList) { derivedStateOf { forecastList.canScrollBackward } }
    val laterEnabled by remember(forecastList) { derivedStateOf { forecastList.canScrollForward } }
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
        Column(Modifier.weight(1.15f).tvPageTop(currentScroll).verticalScroll(currentScroll), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            TvCompactText(currentLabel, TvCompactTextRole.Section)
            val current = board.current?.items.orEmpty()
            current.firstOrNull()?.let { item ->
                val imageKey = item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
                val art = rememberTvArtworkMaterial(imageKey, imageKey?.let(images::get), scope, imageLoader)
                TvArtworkReadingPlane(art, Modifier.fillMaxWidth().heightIn(min = 284.dp)) {
                    Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(20.dp)) {
                        val poster = Modifier.width(122.dp).aspectRatio(2f / 3f)
                        if (imageKey == null || imageLoader == null) ChannelCover(item.seriesTitle ?: item.title, poster)
                        else TvArtworkForeground(art, item.title, poster)
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Identity(item, primary = true)
                            TvCompactText(item.progressPolicy.phoneLabel(), TvCompactTextRole.Metadata)
                            if (item.positionMs >= 1_000) TvCompactText("Resume at ${channelTime(item.positionMs)}", TvCompactTextRole.Control)
                            item.durationMs?.takeIf { it > 0 }?.let {
                                val left = (it - item.positionMs).coerceAtLeast(0)
                                LinearProgressIndicator(progress = { (item.positionMs.toFloat() / it).coerceIn(0f, 1f) },
                                    color = ModernBrowseTheme.Progress, trackColor = ModernBrowseTheme.DetailsAction, modifier = Modifier.fillMaxWidth())
                                TvCompactText("${left / 60_000 + if (left % 60_000 > 0) 1 else 0} min left", TvCompactTextRole.Metadata)
                            }
                            Spacer(Modifier.height(12.dp))
                            PlaybackActions(p, panels, focus, nextLabel, preferred)
                            if (p.detailsBound && !item.unavailable) DetailsAction(item, p, focus)
                        }
                    }
                }
            } ?: Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                TvCompactText(when {
                    (p.board as? ChannelBoardReadModel.Finite)?.session?.status == FiniteSessionStatus.Exhausted -> "Lineup finished"
                    (p.board as? ChannelBoardReadModel.Personal)?.session?.status == PersonalSessionStatus.Waiting -> "Waiting for new episodes"
                    (p.board as? ChannelBoardReadModel.Personal)?.definition?.sources?.isEmpty() == true -> "Add a series or collection to begin"
                    (p.board as? ChannelBoardReadModel.Personal)?.session?.status == PersonalSessionStatus.NeedsAttention -> "Needs attention"
                    else -> "Ready to start"
                })
                PlaybackActions(p, panels, focus, nextLabel, preferred)
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            TvCompactText("Up next", TvCompactTextRole.Section)
            p.state.forecastFailure?.let {
                FerrexFeedback("Up next", it.displayMessage, FeedbackKind.WarningToast, action = FerrexStatusAction("Refresh") { p.actions.refreshForecast() })
            }
            val stale = board.forecastStale && p.board is ChannelBoardReadModel.Personal
            if (stale && p.state.forecastFailure == null) FerrexFeedback("Later turns may have changed", kind = FeedbackKind.WarningToast)
            if (board.notices.isNotEmpty()) FerrexFeedback("Channel", board.notices.map { it.message }.distinct().joinToString("\n\n"), FeedbackKind.WarningToast)
            val forecastActions = buildList {
                if (p.board is ChannelBoardReadModel.Personal && (stale || p.state.forecastFailure != null))
                    add(TvButtonAction("refresh", "Refresh", TvActionRole.Retry) { p.actions.refreshForecast() })
                if (previousEnabled || laterEnabled) {
                    add(TvButtonAction("earlier", "Earlier", TvActionRole.Cache, enabled = previousEnabled) {
                        scrollScope.launch { forecastList.animateScrollToItem((forecastList.firstVisibleItemIndex - 1).coerceAtLeast(0)) }
                    })
                    add(TvButtonAction("later", "Later", TvActionRole.Cache, enabled = laterEnabled) {
                        scrollScope.launch { forecastList.animateScrollToItem((forecastList.firstVisibleItemIndex + 1).coerceAtMost((forecastList.layoutInfo.totalItemsCount - 1).coerceAtLeast(0))) }
                    })
                }
            }
            TvButtonRow(forecastActions, focusRestorer = focus, surfaceKey = "channel-forecast",
                autoFocus = preferred == "channel-forecast", compact = true)
            LazyColumn(Modifier.weight(1f).tvPageTop(forecastList).tvCompactFocusViewport(), state = forecastList,
                contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(upcoming, key = { it.item.key }) { row ->
                    val item = row.item
                    if (p.detailsBound && !item.unavailable) {
                        val requester = remember(item.key) { FocusRequester() }
                        val allowed = LocalTvFocusAllowed.current
                        val target = focus.state.lastTarget(focus.screen)
                        LaunchedEffect(allowed, target, item.key) {
                            if (allowed && target?.surface == "channel-upcoming" && target.item == item.key)
                                runCatching { requester.requestFocus() }
                        }
                        TvCompactButton("Details", { p.actions.details(item.key, row.turnKey) }, Modifier.fillMaxWidth(),
                            contentDescription = listOfNotNull("Details for ${item.title}", row.heading,
                                item.seriesTitle, item.episodeLabel, if (item.required) "Required" else null, row.note).joinToString(". "),
                            focusRequester = requester, onFocused = { focus.record("channel-upcoming", item.key) }) {
                            MediaRow(row, images, imageLoader, scope)
                        }
                    } else Column(Modifier.fillMaxWidth().channelReadingStop()) {
                        MediaRow(row, images, imageLoader, scope)
                    }
                }
                if (board.hasMore) item(key = "channel:more-forecast") { TvCompactText("More turns will appear as you watch.") }
                else if (!stale && upcoming.isEmpty()) item(key = "channel:end") {
                    TvCompactText(if (p.board is ChannelBoardReadModel.Finite) "The lineup stops here." else "No upcoming turns.")
                }
            }
        }
    }
}

@Composable
private fun PlaybackActions(p: TvChannelPresentation, panels: TvChannelPanels, focus: TvFocusRestorer, nextLabel: String, preferred: String?) {
    val model = p.board ?: return
    val finite = model as? ChannelBoardReadModel.Finite
    val choices = model.playChoices
    val update = finite?.updated?.takeUnless { choices.shared }
    val reviewFirst = update != null && !update.canResume
    if (!choices.shared && finite?.hasNewerOrder == true && update == null && p.state.mode?.active_channel_id != null)
        TvCompactText("Exit the selected channel to start the updated lineup.", TvCompactTextRole.Metadata, maxLines = 3)
    val elsewhere = choices.elsewhere
    var confirming by remember(p.model.fence, choices.move, p.state.mode?.revision) { mutableStateOf(false) }
    var confirmNext by remember(p.model.fence, p.board, p.state.mode?.revision) { mutableStateOf(false) }
    val consequence = p.board?.advanceConfirmation
    fun advance() { if (p.nextTurnBound) p.actions.nextTurn() else p.actions.advanceSaved() }
    if (confirmNext && consequence != null) {
        androidx.activity.compose.BackHandler { confirmNext = false }
        TvCompactText(consequence, maxLines = 4)
        TvButtonRow(listOf(
            TvButtonAction("cancel", "Cancel", TvActionRole.Back) { confirmNext = false },
            TvButtonAction("next", nextLabel, TvActionRole.Primary, (p.nextTurnBound || p.savedAdvanceBound) && !elsewhere) {
                confirmNext = false
                advance()
            },
        ), surfaceKey = "channel-confirm-advance", autoFocus = true, compact = true)
        return
    }
    if (!confirming) choices.explanation?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 4) }
    if (confirming) TvCompactText(choices.confirmation, TvCompactTextRole.Metadata, maxLines = 4)
    if (confirming) {
        TvButtonRow(listOf(
            TvButtonAction("cancel", "Cancel", TvActionRole.Back) { confirming = false },
            TvButtonAction("takeover", "Move here", TvActionRole.Primary, enabled = p.playBound) {
                confirming = false
                choices.move?.let { p.actions.playOption(ChannelPlayChoice.Move(it)) }
            }
        ), surfaceKey = "channel-takeover", autoFocus = true, compact = true)
        return
    }
    TvButtonRow(listOfNotNull(
        TvButtonAction("play", if (reviewFirst) "Review updated lineup" else choices.playLabel(model),
            TvActionRole.Primary, enabled = p.playBound) {
            if (reviewFirst) panels.open(ChannelPanel.Updated(update))
            else p.actions.play()
        },
        if (choices.canSeparate && !reviewFirst) TvButtonAction("alone", choices.separate, TvActionRole.Cache, enabled = p.playBound) {
            if (choices.move != null) confirming = true else p.actions.playOption(ChannelPlayChoice.Solo)
        } else null,
        if (choices.shared) null else TvButtonAction("next-turn", nextLabel, TvActionRole.Cache, enabled = (p.nextTurnBound || p.savedAdvanceBound) && !elsewhere) {
            if (consequence == null) advance() else confirmNext = true
        },
    ), focusRestorer = focus, surfaceKey = "channel-playback",
        autoFocus = p.playBound && preferred !in setOf("channel-tools", "channel-current", "channel-upcoming",
            "channel-forecast", "channel-records", "channel-order", "channel-edit-occurrence"), compact = true)
}

@Composable
private fun MediaRow(row: TvUpcomingTitle, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope) {
    val item = row.item
    val imageKey = item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
    val art = rememberTvArtworkMaterial(imageKey, imageKey?.let(images::get), scope, loader)
    TvArtworkReadingPlane(art, Modifier.fillMaxWidth().heightIn(min = 108.dp)) {
        Row(Modifier.fillMaxWidth().padding(10.dp), horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
            val poster = Modifier.width(62.dp).aspectRatio(2f / 3f)
            if (imageKey == null || loader == null) ChannelCover(item.seriesTitle ?: item.title, poster)
            else TvArtworkForeground(art, item.title, poster)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                TvCompactText(row.heading, TvCompactTextRole.Control, color = ModernBrowseTheme.Teal, maxLines = 2)
                Identity(item, false)
                val time = listOfNotNull(
                    item.positionMs.takeIf { it >= 1_000 }?.let { "Resume at ${channelTime(it)}" },
                    item.durationMs?.takeIf { it > 0 }?.let { channelTime(it) },
                ).joinToString(" · ")
                if (time.isNotEmpty()) TvCompactText(time, TvCompactTextRole.Metadata)
                row.note?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 3) }
            }
        }
    }
}

@Composable
private fun Identity(item: ChannelItemPresentation, primary: Boolean) {
    if (item.required) TvCompactText("Required", TvCompactTextRole.Metadata)
    item.seriesTitle?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
    item.episodeLabel?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
    Text(item.title, style = MaterialTheme.typography.titleMedium.copy(fontSize = if (primary) 24.sp else 16.sp,
        lineHeight = if (primary) 28.sp else 22.sp, fontWeight = FontWeight.SemiBold),
        color = ModernBrowseTheme.Text, maxLines = 3, overflow = TextOverflow.Ellipsis)
}

@Composable
private fun DetailsAction(item: ChannelItemPresentation, p: TvChannelPresentation, focus: TvFocusRestorer) {
    val requester = remember(item.key) { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    val target = focus.state.lastTarget(focus.screen)
    LaunchedEffect(allowed, target, item.key) {
        if (allowed && target?.surface == "channel-current" && target.item == item.key) runCatching { requester.requestFocus() }
    }
    TvCompactButton("Details", { p.actions.details(item.key) }, focusRequester = requester,
        contentDescription = "Details for ${item.title}", onFocused = { focus.record("channel-current", item.key) })
}
