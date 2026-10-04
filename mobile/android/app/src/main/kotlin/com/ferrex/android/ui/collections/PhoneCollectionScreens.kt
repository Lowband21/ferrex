package com.ferrex.android.ui.collections

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.mediaart.MediaArtTargetIdentity
import com.ferrex.android.ui.components.FerrexMobileMediaCard
import com.ferrex.android.ui.components.MobileMediaCardLayout
import com.ferrex.android.ui.components.MobileMediaCardState

@Composable
fun CollectionSaveDialog(state: CollectionSaveState, controller: CollectionSaveController, onInspect: (CollectionSaveOperation) -> Unit) {
    val chooser = state.chooser
    val operation = state.visibleOperation
    if (chooser == null && operation == null) return
    val dismiss = { controller.dismiss(chooser?.id ?: operation!!.id) }
    BackHandler(onBack = dismiss)
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(chooser?.target?.title ?: operation!!.target.title) },
        text = {
            if (chooser != null) {
                LazyColumn(modifier = Modifier.height((64 + chooser.destinations.size.coerceAtMost(5) * 56).dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    item { Text("Save to collection") }
                    if (chooser.loading) item { CircularProgressIndicator() }
                    chooser.error?.let { error -> item {
                        Text(error)
                        TextButton(onClick = { controller.open(chooser.target) }) { Text("Retry") }
                    } }
                    if (!chooser.loading && chooser.error == null && chooser.destinations.isEmpty()) item { Text("No editable collections") }
                    items(chooser.destinations, key = { it.identity.id }) { destination ->
                        TextButton(onClick = { controller.choose(chooser.id, destination.identity.id) }, modifier = Modifier.fillMaxWidth().testTag("collection-destination-${destination.identity.id}")) { Text(destination.title) }
                    }
                }
            } else if (operation != null) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(operation.destination.title)
                    Text(operation.statusText())
                    operation.message?.let { Text(it) }
                    if (operation.busy) CircularProgressIndicator()
                    if (operation.canRead) TextButton(onClick = { controller.readMembership(operation.id) }) { Text("Check again") }
                    if (operation.canRetrySave) TextButton(onClick = { controller.retryAbsent(operation.id) }) { Text("Retry save") }
                    if (operation.canUndo) TextButton(onClick = { controller.undo(operation.id) }) { Text("Undo") }
                    TextButton(onClick = { onInspect(operation) }) { Text("View collection") }
                }
            }
        },
        confirmButton = { TextButton(onClick = dismiss) { Text(if (operation?.busy == true) "Continue browsing" else "Close") } },
    )
}

@Composable
fun PhoneCollectionsScreen(
    state: CollectionSaveState,
    controller: CollectionSaveController,
    cachedCards: List<LibraryMediaCard>,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    gridState: LazyGridState,
    onInspect: (String, String) -> Unit,
    onMember: (LibraryMediaCard) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val inspection = state.inspection
    Column(modifier = modifier.fillMaxSize().then(if (inspection != null) Modifier.windowInsetsPadding(WindowInsets.safeDrawing) else Modifier).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            if (inspection != null) TextButton(onClick = onBack) { Text("Back") }
            Text(inspection?.title ?: "Collections", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            TextButton(onClick = { if (inspection == null) controller.loadDirectory() else controller.refreshInspection() }) { Text("Refresh") }
        }
        if (inspection == null) {
            if (state.directoryLoading) CircularProgressIndicator()
            state.directoryError?.let { Text(it) }
            LazyColumn(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(state.destinations, key = { it.identity.id }) { collection ->
                    TextButton(onClick = { if (controller.state.value.authority == state.authority) onInspect(collection.identity.id, collection.title) }, modifier = Modifier.fillMaxWidth()) { Text(collection.title) }
                }
                if (!state.directoryLoading && state.destinations.isEmpty() && state.directoryError == null) item { Text("No editable collections") }
                if (state.operations.isNotEmpty()) item { Text("Recent saves", style = MaterialTheme.typography.titleMedium) }
                items(state.operations.asReversed(), key = { it.id }) { operation ->
                    TextButton(onClick = { controller.reopen(operation.id) }, modifier = Modifier.fillMaxWidth()) {
                        Text("${operation.target.title} · ${operation.destination.title}\n${operation.statusText()}")
                    }
                }
            }
        } else {
            if (inspection.loading) CircularProgressIndicator()
            inspection.error?.let { Text(it) }
            val members = inspection.snapshot?.members.orEmpty()
            if (!inspection.loading && members.isEmpty() && inspection.error == null) Text("No members")
            LazyVerticalGrid(columns = GridCells.Adaptive(120.dp), state = gridState, modifier = Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                items(members, key = { it.itemKey }) { member ->
                    val card = cachedCards.firstOrNull { it.route.mediaId == member.mediaId.id && it.route.mediaType.routeValue == member.mediaId.kind }
                    if (card != null) {
                        FerrexMobileMediaCard(
                            title = member.title, subtitle = member.subtitle ?: card.subtitle,
                            metadata = if (member.availability.status == "available") member.mediaId.kind else member.availability.status,
                            art = MediaArtObject.forCategory(BrowseImageCategory.Poster,
                                request = card.imageKey?.let { MediaArtRequest(it) }, fallbackLabel = "No poster",
                                targetIdentity = MediaArtTargetIdentity("collection-${inspection.collectionId}", member.itemKey, member.title)),
                            resolution = card.imageKey?.let(imageResolutions::get), imageLoader = imageLoader, serverUrl = serverUrl,
                            layout = MobileMediaCardLayout.Grid, state = MobileMediaCardState(),
                            contentDescription = "${member.title}. ${member.subtitle ?: card.subtitle.orEmpty()}. Open",
                            onClick = { if (controller.state.value.inspection?.id == inspection.id && controller.state.value.authority == state.authority) onMember(card) }, testTag = "collection-member-${member.itemKey}",
                        )
                    } else {
                        Surface(tonalElevation = 1.dp) {
                            Column(modifier = Modifier.padding(12.dp)) {
                                Text(member.title, style = MaterialTheme.typography.titleSmall)
                                Text(member.availability.status)
                                Text("Details not cached", style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun CollectionSaveOperation.statusText(): String = when (phase) {
    CollectionSavePhase.ReadingBeforeSave -> "Reading collection…"
    CollectionSavePhase.Submitting -> "Saving…"
    CollectionSavePhase.Added -> "Added"
    CollectionSavePhase.AlreadyPresent -> "Already in collection"
    CollectionSavePhase.Unavailable -> "Unavailable; not added"
    CollectionSavePhase.Rejected -> if (undoAttempted) "Undo rejected" else "Save rejected"
    CollectionSavePhase.Conflict -> "Collection changed"
    CollectionSavePhase.Unknown -> "Save unconfirmed"
    CollectionSavePhase.ReadingSave, CollectionSavePhase.ReadingUndo -> "Reading membership…"
    CollectionSavePhase.PresentAfterRead -> "In collection"
    CollectionSavePhase.AbsentAfterRead -> "Not in collection"
    CollectionSavePhase.Undoing -> "Undoing…"
    CollectionSavePhase.UndoUnknown -> "Undo unconfirmed"
    CollectionSavePhase.Removed -> "Not in collection"
    CollectionSavePhase.PresentAfterUndoRead -> "Still in collection · Undo unconfirmed"
}
