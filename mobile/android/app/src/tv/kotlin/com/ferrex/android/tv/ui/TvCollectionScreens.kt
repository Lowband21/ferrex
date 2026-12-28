package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.Alignment
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.ui.artwork.EntityArtwork
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.focusGroup
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.PopupProperties
import com.ferrex.presentation.core.SaveNotice
import com.ferrex.presentation.core.SavePhase
import kotlinx.coroutines.delay
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.FerrexDesignTokens

internal data class TvCollectionAction(val id: String, val label: String, val enabled: Boolean = true, val failed: Boolean = false, val select: () -> Unit)

/**
 * A save outcome reached out of sight (D24), as one remote-focusable line over the current screen:
 * select reopens its operation; Back, or a few seconds, close it.
 */
@Composable
internal fun TvCollectionSaveNotice(notice: SaveNotice, onSelect: () -> Unit, onDismiss: () -> Unit) {
    LaunchedEffect(notice) { delay(6_000); onDismiss() }
    TvScaledPopup(alignment = Alignment.BottomCenter, onDismissRequest = onDismiss, properties = PopupProperties(focusable = true)) {
        // The popup composes in its own window; focus is requested there, once its button exists.
        val focus = remember(notice) { FocusRequester() }
        LaunchedEffect(notice) { runCatching { focus.requestFocus() } }
        CompositionLocalProvider(LocalTvFocusAllowed provides true) {
            Surface(Modifier.padding(28.dp).widthIn(max = 620.dp), color = MaterialTheme.colorScheme.surface) {
                TvCompactButton(notice.text.en, onSelect, Modifier.padding(8.dp), focusRequester = focus, testTag = "tv-collection-notice") {
                    TvCompactText(notice.text.en, TvCompactTextRole.Control, maxLines = 2,
                        color = if (notice.failed) MaterialTheme.colorScheme.error else null)
                }
            }
        }
    }
}

/** A separate window owns remote input; operation identity outlives dismissal. */
@Composable
internal fun TvCollectionSaveOverlay(state: CollectionSaveState, controller: CollectionSaveController,
    cards: List<LibraryMediaCard>, images: Map<ImageRequestKey,ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    onInspect: (CollectionOpenRequest) -> Unit, onDismissed: () -> Unit, onFocusObserved: (String)->Unit = {},
    viewCurrent: () -> Boolean = { true }) {
    val presentation = tvCollectionSavePresentation(state, controller, viewCurrent, onInspect, onDismissed) ?: return
    val layer = presentation.layer
    val restorer = rememberTvFocusRestorer("collection-modal:${presentation.layerId}")
    val focused = restorer.state.lastTarget(restorer.screen)?.item.orEmpty()
    SideEffect { onFocusObserved(focused) }
    TvScaledDialog(onDismissRequest = presentation.dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        CompositionLocalProvider(LocalTvFocusAllowed provides true) {
            BoxWithConstraints(Modifier.fillMaxSize().padding(28.dp), contentAlignment = Alignment.Center) {
            Surface(modifier = Modifier.widthIn(max = 620.dp).fillMaxWidth().heightIn(max = maxHeight),
                color = MaterialTheme.colorScheme.surface) {
                Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    TvCompactText(layer.title, TvCompactTextRole.Heading, maxLines = 2)
                    TvCompactText("Save to collection", TvCompactTextRole.Section, maxLines = 2)
                    // One status line names the collection and the outcome (D24); one reason when it failed.
                    layer.status?.let { TvCompactText(it.short, color = if (layer.phase == SavePhase.FAILED) MaterialTheme.colorScheme.error else null) }
                    layer.notes.firstOrNull()?.let { TvCompactText(it.en, TvCompactTextRole.Metadata) }
                    if (layer.busy) LinearProgressIndicator(Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary, trackColor = MaterialTheme.colorScheme.surfaceVariant)
                    // Remote text entry stays with the phone and desktop: the new collection takes the prefilled name.
                    layer.name?.let { TvCompactText("New collection: ${it.value.trim()}") }
                    val destinations = presentation.actions.filter { it.id.startsWith("destination:") }
                    if (destinations.isNotEmpty()) {
                        val first = remember(presentation.layerId) { FocusRequester() }
                        LaunchedEffect(presentation.layerId) { runCatching { first.requestFocus() } }
                        LazyColumn(Modifier.weight(1f, fill = false).tvCompactFocusViewport(),
                            contentPadding = PaddingValues(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            items(destinations, key = { it.id }) { action ->
                                TvCompactButton(action.label, action.select, modifier = Modifier.fillMaxWidth(), enabled = action.enabled,
                                    focusRequester = first.takeIf { action == destinations.first() },
                                    onFocused = { restorer.record("modal-destinations", action.id) }, testTag = "tv-collection-${action.id}") {
                                    TvCompactText(action.label, TvCompactTextRole.Control, maxLines = 2)
                                }
                            }
                        }
                    }
                    TvCollectionActions(presentation.actions.filterNot { it.id.startsWith("destination:") }, restorer, "modal", destinations.isEmpty())
                }
            }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun TvCollectionActions(actions: List<TvCollectionAction>, restorer: TvFocusRestorer, surface: String, autoFocus: Boolean, modifier: Modifier=Modifier) {
    val keys=actions.filter { it.enabled }.map { it.id }
    val requesters=remember(keys) { keys.associateWith { FocusRequester() } }
    // Derived so a focus record elsewhere on this screen recomposes these actions only when their own target changes.
    val target=remember(restorer,surface,keys) { derivedStateOf { keys.firstOrNull()?.let { restorer.restoreItem(surface,keys,it) } } }.value
    val allowed=LocalTvFocusAllowed.current
    LaunchedEffect(allowed,autoFocus,target,keys) { if (allowed && autoFocus && target!=null) requesters[target]?.requestFocus() }
    FlowRow(modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(8.dp), verticalArrangement=Arrangement.spacedBy(8.dp)) {
        actions.forEach { a -> TvCompactButton(a.label,a.select,enabled=a.enabled,focusRequester=requesters[a.id],onFocused={restorer.record(surface,a.id)},testTag="tv-collection-${a.id}") }
    }
}

@Composable
internal fun TvCollectionsScreen(state: CollectionSaveState, controller: CollectionSaveController,
    images: Map<ImageRequestKey,ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    restorer: TvFocusRestorer, gridState: LazyGridState, onInspect: (String,String)->Unit, onMemberOccurrence:(CollectionMember)->Unit, onBack:()->Unit,
    cardForMember: (CollectionMember) -> LibraryMediaCard?,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    wide: Boolean? = null, onWideChanged: (Boolean) -> Unit = {},
    directoryPreview: CollectionPreview? = null, onPreview: ((String, String) -> Unit)? = null,
    memberPresentation: (LibraryMediaCard) -> BrowseMediaPresentation? = { null },
    playable: (CollectionMember) -> Boolean = { it.availability.status == "available" }, playLabel: (CollectionMember) -> String = { "Play" },
    onPlayOccurrence: ((CollectionMember) -> Unit)? = null, onFocusHeader: (() -> Boolean)? = null,
    showHeader: Boolean = true,
    directoryList: LazyListState = rememberLazyListState(),
    directoryRestorer: TvFocusRestorer = restorer,
    builderLabel: String = "Build a collection",
    builderSummary: String = "",
    onBuild: (() -> Unit)? = null,
    onConnections: (() -> Unit)? = null,
) {
    RememberTvFocusEntry(restorer)
    val inspection=state.inspection
    val builderSelected = inspection == null && onBuild != null &&
        directoryRestorer.state.lastTarget(directoryRestorer.screen)?.item == "builder"
    val snapshot = inspection?.snapshot ?: directoryPreview?.snapshot.takeIf { inspection == null }
    val shownCollectionId = inspection?.collectionId ?: directoryPreview?.collectionId
    val loading = inspection?.loading ?: directoryPreview?.loading ?: false
    val error = if (inspection != null) inspection.error else directoryPreview?.error
    val previewTitle = state.destinations.firstOrNull { it.identity.id == directoryPreview?.collectionId }?.title
    val members = snapshot?.members.orEmpty()
    // Only the last focused surface drives this screen's autofocus choices. Deriving it keeps in-grid
    // D-pad moves (same surface) from recomposing the whole screen; read once so effects capture it.
    val lastSurface=remember(restorer) { derivedStateOf { restorer.restorationState.lastTarget(restorer.screen)?.surface } }.value
    var rememberedWide by rememberSaveable { mutableStateOf(true) }
    val showWide = wide ?: rememberedWide
    val toolbarEntry = remember { FocusRequester() }
    val memberEntry = remember { FocusRequester() }
    val directoryEntry = remember { FocusRequester() }
    val admitted = { controller.state.value.authority == state.authority }
    // A directory focus change fences the old rendered member immediately, before recomposition.
    fun memberAdmitted(member: CollectionMember): Boolean {
        val current = controller.state.value
        if (current.authority != state.authority || snapshot == null || member.availability.status != "available") return false
        return if (inspection != null) {
            current.inspection?.let { it.id == inspection.id && it.collectionId == inspection.collectionId && it.snapshot === snapshot } == true
        } else {
            current.inspection == null && directoryPreview != null && current.preview?.let {
                it.requestId == directoryPreview.requestId && it.collectionId == directoryPreview.collectionId && it.snapshot === snapshot
            } == true
        }
    }
    TvFullScreenSurface(paintBackground = !com.ferrex.android.core.appearance.LocalSelectedBackground.current, contentPadding = contentPadding) {
    Column(
        Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(restorer)
            .padding(horizontal = TvCompactGeometry.gridSideInset)
            .padding(top = 12.dp, bottom = TvCompactGeometry.pageVerticalInset),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (!showHeader && inspection != null && onConnections == null) {
            TvCompactText(inspection.title, TvCompactTextRole.Heading, maxLines = 2)
        }
        if (showHeader) {
        Row(Modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(24.dp)) {
            TvCompactText(inspection?.title ?: "Collections",TvCompactTextRole.Heading, Modifier.weight(1f), maxLines=1)
            TvCollectionActions(listOf(TvCollectionAction("back","Back",select=onBack),TvCollectionAction("refresh","Refresh") {
                if (controller.state.value.authority==state.authority) { if (inspection==null) controller.loadDirectory() else if (controller.state.value.inspection?.id==inspection.id) controller.refreshInspection() }
            }),restorer,"header",lastSurface=="header" || (inspection!=null && members.isEmpty()),Modifier.widthIn(max=160.dp))
        }
        }
        Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.directoryGap)) {
        if (inspection==null) {
            Column(Modifier.width(TvCompactGeometry.directoryWidth).fillMaxHeight(), verticalArrangement=Arrangement.spacedBy(8.dp)) {
            if (state.directoryLoading) TvCompactText("Loading collections…")
            state.directoryError?.let { TvCompactText("Couldn't load collections · Refresh to retry") }
            if (!state.directoryLoading && state.directoryError == null && state.destinations.isEmpty()) TvCompactText("No saved collections yet")
            val entries = listOfNotNull(onBuild?.let { TvCollectionAction("builder", builderLabel, select = it) }) +
                state.destinations.map { d -> TvCollectionAction("destination:${d.identity.id}",d.title) { if (controller.state.value.authority==state.authority) onInspect(d.identity.id,d.title) } } +
                state.save.recent.map { op -> TvCollectionAction("receipt:${op.op}","${op.title} · ${op.status.short}", failed = op.phase == SavePhase.FAILED) { if (controller.state.value.authority==state.authority) controller.reopen(op.op) } }
            val keys=entries.map { it.id };val req=remember(keys){keys.associateWith{FocusRequester()}}
            val target=remember(directoryRestorer,keys) { derivedStateOf { keys.firstOrNull()?.let { directoryRestorer.restoreItem("directory",keys,it) } } }.value
            val allowed=LocalTvFocusAllowed.current
            LaunchedEffect(allowed,target,keys) { if (allowed && lastSurface !in setOf("header", "collection-view", TvGridFocusPolicy.SURFACE_CARDS) && target!=null) runCatching { directoryEntry.requestFocus() } }
            LazyColumn(Modifier.weight(1f).tvPageTop(directoryList).tvCompactFocusViewport().focusGroup().onPreviewKeyEvent { event ->
                event.type == KeyEventType.KeyDown && when(event.key) {
                    Key.DirectionRight -> !builderSelected && runCatching { memberEntry.requestFocus(); true }.getOrDefault(false)
                    Key.DirectionUp -> if (directoryRestorer.state.lastTarget(directoryRestorer.screen)?.item == keys.firstOrNull()) onFocusHeader?.invoke() ?: false else false
                    else -> false
                }
            }, state = directoryList, verticalArrangement=Arrangement.spacedBy(8.dp)) {
                items(entries,key={it.id}) { a -> TvCompactButton(a.label,a.select,modifier=Modifier.fillMaxWidth(),
                    focusRequester=if(a.id==target) directoryEntry else req[a.id],onFocused={
                        directoryRestorer.record("directory",a.id)
                        restorer.record("directory",a.id)
                        state.destinations.firstOrNull { a.id == "destination:${it.identity.id}" }?.let { d ->
                            if (admitted() && shownCollectionId != d.identity.id) onPreview?.invoke(d.identity.id,d.title)
                        }
                    },testTag="tv-collection-${a.id}") {
                        val destination = state.destinations.firstOrNull { a.id == "destination:${it.identity.id}" }
                        if (destination != null) {
                            EntityArtwork(ArtworkEntity("collection", destination.identity.id), destination.title,
                                Modifier.width(48.dp).height(32.dp), fallback = destination.artwork?.presentationOrLegacy())
                            Spacer(Modifier.width(FerrexDesignTokens.Space.Md))
                        }
                        TvCompactText(a.label, TvCompactTextRole.Control, Modifier.weight(1f), maxLines = 2,
                            color = if (a.failed) MaterialTheme.colorScheme.error else null)
                    } }
            }
            }
        }
        Column(Modifier.weight(1f).fillMaxHeight(),verticalArrangement=Arrangement.spacedBy(8.dp)) {
            if (builderSelected) {
                Spacer(Modifier.height(TvCompactGeometry.pageVerticalInset))
                TvCompactText("COLLECTION BUILDER", TvCompactTextRole.Metadata, color = com.ferrex.android.ui.theme.ModernBrowseTheme.Teal)
                TvCompactText(builderLabel, TvCompactTextRole.Heading)
                TvCompactText(builderSummary, maxLines = 4)
                TvCompactText("You choose what to keep. Nothing is saved until you confirm.", TvCompactTextRole.Metadata, maxLines = 3)
                return@Column
            }
            val summary = state.destinations.firstOrNull {
                it.identity.id == shownCollectionId && it.owner.type == "user" && it.kind != "system"
            }
            val owned = summary?.takeIf { state.authority != null && it.owner.userId == state.authority.userId }
            val visibility = owned?.let {
                tvVisibilityAction(SharingTarget(SharingKind.Collection, it.identity.id), it.title, it.visibility,
                    !loading && !state.directoryLoading)
            }
            TvButtonRow(actions = listOfNotNull(
                TvButtonAction("wide", "Wide", TvActionRole.Cache, selected=showWide) { rememberedWide = true; onWideChanged(true) },
                TvButtonAction("posters", "Posters", TvActionRole.Cache, selected=!showWide) { rememberedWide = false; onWideChanged(false) },
                onConnections?.takeIf { inspection != null }?.let { open ->
                    TvButtonAction("connections", "Connections", TvActionRole.Cache, onSelect = open)
                },
                visibility,
            ), focusRestorer=restorer,surfaceKey="collection-view",autoFocus=lastSurface=="collection-view",compact=true,
                entryFocusRequester=toolbarEntry,onMoveDown={runCatching { memberEntry.requestFocus(); true }.getOrDefault(false)},onMoveUp=onFocusHeader)
            if (inspection == null && previewTitle != null) TvCompactText(previewTitle,TvCompactTextRole.Section,maxLines=1)
            if (owned == null && summary != null && summary.visibility in setOf("shared", "public")) {
                TvCompactText("${summary.visibility.replaceFirstChar { it.uppercase() }} · View only", TvCompactTextRole.Metadata)
            }
            if (shownCollectionId == null) TvCompactText("Select a collection")
            if (loading) TvCompactText("Loading collection…")
            error?.let {
                TvCompactText("Couldn't refresh collection")
                TvCollectionActions(listOf(TvCollectionAction("retry-members", "Retry") {
                    if (admitted()) {
                        if (inspection != null && controller.state.value.inspection?.id == inspection.id) controller.refreshInspection()
                        else directoryPreview?.let { controller.preview(it.collectionId) }
                    }
                }), restorer, "collection-recovery", members.isEmpty())
            }
            if (shownCollectionId != null && !loading && members.isEmpty() && error == null) TvCompactText("No members")
            TvCollectionMemberGrid(members,cardForMember,showWide,inspection==null,images,imageLoader,scope,restorer,gridState,
                autoFocus=lastSurface !in setOf("header","collection-view","directory") && (inspection!=null || lastSurface==TvGridFocusPolicy.SURFACE_CARDS),
                onMember={member -> if(memberAdmitted(member)) onMemberOccurrence(member)},
                onPlay=onPlayOccurrence?.let { play -> { member -> if(memberAdmitted(member)) play(member) } },
                presentation=memberPresentation,playable=playable,playLabel=playLabel,
                modifier=Modifier.fillMaxWidth().weight(1f),entryFocusRequester=memberEntry,
                onMoveUp={runCatching { toolbarEntry.requestFocus(); true }.getOrDefault(false)},
                onMoveLeft=if(inspection==null) { {runCatching {directoryEntry.requestFocus(); true}.getOrDefault(false)} } else null)
        }
        }
    }
    }
}

