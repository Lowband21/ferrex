package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.focusGroup
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.*

internal data class TvCollectionAction(val id: String, val label: String, val enabled: Boolean = true, val select: () -> Unit)

/** A separate window owns remote input; operation identity outlives dismissal. */
@Composable
internal fun TvCollectionSaveOverlay(state: CollectionSaveState, controller: CollectionSaveController,
    cards: List<LibraryMediaCard>, images: Map<ImageRequestKey,ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    onInspect: (CollectionSaveOperation) -> Unit, onDismissed: () -> Unit, onFocusObserved: (String)->Unit = {}) {
    val chooser = state.chooser
    val operation = state.visibleOperation
    if (chooser == null && operation == null) return
    val id = chooser?.id ?: operation!!.id
    val target = chooser?.target ?: operation!!.target
    val restorer = rememberTvFocusRestorer("collection-modal:$id")
    val focused = restorer.state.lastTarget(restorer.screen)?.item.orEmpty()
    SideEffect { onFocusObserved(focused) }
    fun current() = controller.state.value.authority == state.authority &&
        (controller.state.value.chooser?.id == id || controller.state.value.visibleOperationId == id)
    fun dismiss() { if (current()) { controller.dismiss(id); onDismissed() } }
    val actions = buildList {
        chooser?.let { c ->
            c.destinations.forEach { d -> add(TvCollectionAction("destination:${d.identity.id}", d.title, !c.loading) { if (current()) controller.choose(c.id,d.identity.id) }) }
            if (c.error != null) add(TvCollectionAction("retry", "Retry") { if (current()) controller.open(c.target) })
        }
        operation?.let { op ->
            if (op.canRead) add(TvCollectionAction("read", "Check again") { if (current()) controller.readMembership(op.id) })
            if (op.canRetrySave) add(TvCollectionAction("retry-save", "Save") { if (current()) controller.retryAbsent(op.id) })
            if (op.canUndo) add(TvCollectionAction("undo", "Undo") { if (current()) controller.undo(op.id) })
            add(TvCollectionAction("inspect", "View collection", !op.busy) { if (current()) onInspect(op) })
        }
        add(TvCollectionAction("close", "Close", select = ::dismiss))
    }
    Dialog(onDismissRequest = ::dismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        CompositionLocalProvider(LocalTvFocusAllowed provides true) {
            Surface(modifier = Modifier.widthIn(max=760.dp).fillMaxWidth().padding(24.dp), color=MaterialTheme.colorScheme.surface) {
                Column(Modifier.padding(24.dp), verticalArrangement=Arrangement.spacedBy(16.dp)) {
                    Row(horizontalArrangement=Arrangement.spacedBy(20.dp)) {
                        cards.firstOrNull { it.route.mediaId==target.mediaId.id && it.route.mediaType.routeValue==target.mediaId.kind }?.let { card ->
                            Box(Modifier.width(96.dp)) { Poster(card.imageKey,card.title,card.publicFallbackPath,images,imageLoader,scope) }
                        }
                        Column(Modifier.weight(1f),verticalArrangement=Arrangement.spacedBy(10.dp)) {
                            Text(target.title,style=MaterialTheme.typography.headlineSmall)
                            Text(operation?.destination?.title ?: "Save to collection",style=MaterialTheme.typography.titleMedium)
                            if (operation != null) Text(operation.tvStatus(),style=MaterialTheme.typography.titleLarge)
                            if (chooser?.loading == true || operation?.busy == true) CircularProgressIndicator()
                            chooser?.error?.let { Text("Couldn't load collections") }
                        }
                    }
                    TvCollectionActions(actions,restorer,"modal",true)
                }
            }
        }
    }
}

@Composable
internal fun TvCollectionActions(actions: List<TvCollectionAction>, restorer: TvFocusRestorer, surface: String, autoFocus: Boolean, modifier: Modifier=Modifier) {
    val keys=actions.filter { it.enabled }.map { it.id }
    val requesters=remember(keys) { keys.associateWith { FocusRequester() } }
    val target=keys.firstOrNull()?.let { restorer.restoreItem(surface,keys,it) }
    val allowed=LocalTvFocusAllowed.current
    LaunchedEffect(allowed,autoFocus,target,keys) { if (allowed && autoFocus && target!=null) requesters[target]?.requestFocus() }
    Row(modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(8.dp)) {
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
) {
    RememberTvFocusEntry(restorer)
    BackHandler(onBack=onBack)
    val inspection=state.inspection
    val snapshot = inspection?.snapshot ?: directoryPreview?.snapshot.takeIf { inspection == null }
    val shownCollectionId = inspection?.collectionId ?: directoryPreview?.collectionId
    val loading = inspection?.loading ?: directoryPreview?.loading ?: false
    val error = if (inspection != null) inspection.error else directoryPreview?.error
    val previewTitle = state.destinations.firstOrNull { it.identity.id == directoryPreview?.collectionId }?.title
    val members = snapshot?.members.orEmpty()
    val last=restorer.restorationState.lastTarget(restorer.screen)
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
    Column(Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(restorer), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (showHeader) {
        Row(Modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(24.dp)) {
            TvCompactText(inspection?.title ?: "Collections",TvCompactTextRole.Heading, Modifier.weight(1f), maxLines=1)
            TvCollectionActions(listOf(TvCollectionAction("back","Back",select=onBack),TvCollectionAction("refresh","Refresh") {
                if (controller.state.value.authority==state.authority) { if (inspection==null) controller.loadDirectory() else if (controller.state.value.inspection?.id==inspection.id) controller.refreshInspection() }
            }),restorer,"header",last?.surface=="header" || (inspection!=null && members.isEmpty()),Modifier.widthIn(max=160.dp))
        }
        }
        Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.directoryGap)) {
        if (inspection==null) {
            Column(Modifier.width(TvCompactGeometry.directoryWidth).fillMaxHeight(), verticalArrangement=Arrangement.spacedBy(8.dp)) {
            if (state.directoryLoading) TvCompactText("Loading collections…")
            state.directoryError?.let { TvCompactText("Couldn't load collections · Refresh to retry") }
            if (!state.directoryLoading && state.directoryError == null && state.destinations.isEmpty()) TvCompactText("No collections")
            val entries=state.destinations.map { d -> TvCollectionAction("destination:${d.identity.id}",d.title) { if (controller.state.value.authority==state.authority) onInspect(d.identity.id,d.title) } } +
                state.operations.asReversed().map { op -> TvCollectionAction("receipt:${op.id}","${op.target.title} · ${op.destination.title} · ${op.tvStatus()}") { if (controller.state.value.authority==state.authority) controller.reopen(op.id) } }
            val keys=entries.map { it.id };val req=remember(keys){keys.associateWith{FocusRequester()}}
            val target=keys.firstOrNull()?.let { restorer.restoreItem("directory",keys,it) };val allowed=LocalTvFocusAllowed.current
            LaunchedEffect(allowed,target,keys) { if (allowed && last?.surface !in setOf("header", "collection-view", TvGridFocusPolicy.SURFACE_CARDS) && target!=null) runCatching { directoryEntry.requestFocus() } }
            LazyColumn(Modifier.weight(1f).tvCompactFocusViewport().focusGroup().onPreviewKeyEvent { event ->
                event.type == KeyEventType.KeyDown && when(event.key) {
                    Key.DirectionRight -> runCatching { memberEntry.requestFocus(); true }.getOrDefault(false)
                    Key.DirectionUp -> if (last?.item == keys.firstOrNull()) onFocusHeader?.invoke() ?: false else false
                    else -> false
                }
            }, contentPadding = PaddingValues(TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset), verticalArrangement=Arrangement.spacedBy(8.dp)) {
                items(entries,key={it.id}) { a -> TvCompactButton(a.label,a.select,modifier=Modifier.fillMaxWidth(),
                    focusRequester=if(a.id==target) directoryEntry else req[a.id],onFocused={
                        restorer.record("directory",a.id)
                        state.destinations.firstOrNull { a.id == "destination:${it.identity.id}" }?.let { d ->
                            if (admitted() && shownCollectionId != d.identity.id) onPreview?.invoke(d.identity.id,d.title)
                        }
                    },testTag="tv-collection-${a.id}") }
            }
            }
        }
        Column(Modifier.weight(1f).fillMaxHeight(),verticalArrangement=Arrangement.spacedBy(8.dp)) {
            TvButtonRow(actions = listOf(
                TvButtonAction("wide", "Wide", TvActionRole.Cache, selected=showWide) { rememberedWide = true; onWideChanged(true) },
                TvButtonAction("posters", "Posters", TvActionRole.Cache, selected=!showWide) { rememberedWide = false; onWideChanged(false) },
            ), focusRestorer=restorer,surfaceKey="collection-view",autoFocus=last?.surface=="collection-view",compact=true,
                entryFocusRequester=toolbarEntry,onMoveDown={runCatching { memberEntry.requestFocus(); true }.getOrDefault(false)},onMoveUp=onFocusHeader)
            if (inspection == null && previewTitle != null) TvCompactText(previewTitle,TvCompactTextRole.Section,maxLines=1)
            if (shownCollectionId == null) TvCompactText("Select a collection")
            if (loading) TvCompactText("Loading collection…")
            error?.let { TvCompactText("Couldn't refresh collection") }
            if (shownCollectionId != null && !loading && members.isEmpty() && error == null) TvCompactText("No members")
            TvCollectionMemberGrid(members,cardForMember,showWide,inspection==null,images,imageLoader,scope,restorer,gridState,
                autoFocus=last?.surface !in setOf("header","collection-view","directory") && (inspection!=null || last?.surface==TvGridFocusPolicy.SURFACE_CARDS),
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

internal fun CollectionSaveOperation.tvStatus(): String = when(phase) {
    CollectionSavePhase.ReadingBeforeSave -> "Reading collection…"
    CollectionSavePhase.Submitting -> "Saving…"
    CollectionSavePhase.Added -> "Added"
    CollectionSavePhase.AlreadyPresent -> "Already in collection"
    CollectionSavePhase.Unknown -> "Save unconfirmed"
    CollectionSavePhase.ReadingSave,CollectionSavePhase.ReadingUndo -> "Checking collection…"
    CollectionSavePhase.PresentAfterRead -> "In collection"
    CollectionSavePhase.AbsentAfterRead,CollectionSavePhase.Removed -> "Not in collection"
    CollectionSavePhase.Undoing -> "Undoing…"
    CollectionSavePhase.UndoUnknown -> "Undo unconfirmed"
    CollectionSavePhase.PresentAfterUndoRead -> "Still in collection"
    CollectionSavePhase.Conflict -> "Collection changed"
    CollectionSavePhase.Unavailable -> "Unavailable"
    CollectionSavePhase.Rejected -> if (undoAttempted) "Undo rejected" else "Save rejected"
}
