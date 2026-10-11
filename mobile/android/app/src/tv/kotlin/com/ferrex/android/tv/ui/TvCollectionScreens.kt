package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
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
    Row(modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(12.dp)) {
        actions.forEach { a -> TvFocusableButton(a.label,a.select,enabled=a.enabled,focusRequester=requesters[a.id],onFocused={restorer.record(surface,a.id)},testTag="tv-collection-${a.id}") }
    }
}

@Composable
internal fun TvCollectionsScreen(state: CollectionSaveState, controller: CollectionSaveController, cards: List<LibraryMediaCard>,
    images: Map<ImageRequestKey,ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    restorer: TvFocusRestorer, gridState: LazyGridState, onInspect: (String,String)->Unit, onMember:(LibraryMediaCard)->Unit, onBack:()->Unit) {
    BackHandler(onBack=onBack)
    val inspection=state.inspection
    val members=inspection?.snapshot?.members.orEmpty()
    val media=members.mapNotNull { m -> cards.firstOrNull { it.route.mediaId==m.mediaId.id && it.route.mediaType.routeValue==m.mediaId.kind } }
    val last=restorer.state.lastTarget(restorer.screen)
    TvScaffold(paintBackground = !com.ferrex.android.core.appearance.LocalSelectedBackground.current, contentMaxWidth=1600.dp,verticalArrangement=Arrangement.Top) {
        Row(Modifier.fillMaxWidth(),horizontalArrangement=Arrangement.spacedBy(24.dp)) {
            Text(inspection?.title ?: "Collections",Modifier.weight(1f),style=MaterialTheme.typography.headlineSmall)
            TvCollectionActions(listOf(TvCollectionAction("back","Back",select=onBack),TvCollectionAction("refresh","Refresh") {
                if (controller.state.value.authority==state.authority) { if (inspection==null) controller.loadDirectory() else if (controller.state.value.inspection?.id==inspection.id) controller.refreshInspection() }
            }),restorer,"header",last?.surface=="header" || (inspection!=null && media.isEmpty()),Modifier.widthIn(max=340.dp))
        }
        Spacer(Modifier.height(20.dp))
        if (inspection==null) {
            if (state.directoryLoading) CircularProgressIndicator()
            state.directoryError?.let { Text("Couldn't load collections") }
            val entries=state.destinations.map { d -> TvCollectionAction("destination:${d.identity.id}",d.title) { if (controller.state.value.authority==state.authority) onInspect(d.identity.id,d.title) } } +
                state.operations.asReversed().map { op -> TvCollectionAction("receipt:${op.id}","${op.target.title} · ${op.destination.title} · ${op.tvStatus()}") { if (controller.state.value.authority==state.authority) controller.reopen(op.id) } }
            val keys=entries.map { it.id };val req=remember(keys){keys.associateWith{FocusRequester()}}
            val target=keys.firstOrNull()?.let { restorer.restoreItem("directory",keys,it) };val allowed=LocalTvFocusAllowed.current
            LaunchedEffect(allowed,target,keys) { if (allowed && last?.surface!="header" && target!=null) req[target]?.requestFocus() }
            LazyColumn(Modifier.weight(1f),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                items(entries,key={it.id}) { a -> TvFocusableButton(a.label,a.select,modifier=Modifier.fillMaxWidth(),focusRequester=req[a.id],onFocused={restorer.record("directory",a.id)}) }
            }
        } else {
            if (inspection.loading) CircularProgressIndicator()
            inspection.error?.let { Text("Couldn't refresh collection") }
            members.filter { m -> media.none { it.route.mediaId==m.mediaId.id && it.route.mediaType.routeValue==m.mediaId.kind } }.forEach { Text("${it.title} · Details unavailable") }
            if (!inspection.loading && members.isEmpty() && inspection.error==null) Text("No members")
            TvPosterGrid(media,images,imageLoader,scope,restorer,gridState,autoFocus=last?.surface!="header",onSelect={ card ->
                if (controller.state.value.authority==state.authority && controller.state.value.inspection?.id==inspection.id) onMember(card)
            },modifier=Modifier.fillMaxWidth().weight(1f))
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
