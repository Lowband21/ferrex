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
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import com.ferrex.android.ui.components.FerrexMobileWideMediaCard
import com.ferrex.android.ui.components.PhoneMediaColors
import com.ferrex.android.ui.home.PhoneSectionHeading
import com.ferrex.android.ui.home.PhoneCatalogSectionHeading
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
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
                // AlertDialog bounds this body after measuring its title and footer.
                // Let measured rows determine its height, scrolling only when they exceed it.
                LazyColumn(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    item { Text("Save to collection") }
                    if (chooser.loading) item { CircularProgressIndicator(color = com.ferrex.android.ui.theme.ModernBrowseTheme.Teal) }
                    chooser.error?.let { error -> item {
                        Text(error)
                        TextButton(onClick = { controller.open(chooser.target) }) { Text("Retry") }
                    } }
                    if (!chooser.loading && chooser.error == null && chooser.destinations.isEmpty()) item { Text("No editable collections") }
                    items(chooser.destinations, key = { it.identity.id }) { destination ->
                        TextButton(onClick = { controller.choose(chooser.id, destination.identity.id) },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("collection-destination-${destination.identity.id}")) {
                            Text(destination.title, modifier = Modifier.fillMaxWidth(), textAlign = TextAlign.Start)
                        }
                    }
                }
            } else if (operation != null) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(operation.destination.title)
                    Text(operation.statusText())
                    operation.message?.let { Text(it) }
                    if (operation.busy) CircularProgressIndicator(color = com.ferrex.android.ui.theme.ModernBrowseTheme.Teal)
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
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    gridState: LazyGridState,
    onInspect: (String, String) -> Unit,
    cardForMember: (CollectionMember) -> LibraryMediaCard?,
    onMemberIdentity: (CollectionMember) -> Unit,
    onPlayMember: (CollectionMember) -> Unit,
    modifier: Modifier = Modifier,
    layout: CollectionViewMode = CollectionViewMode.Wide,
    onLayout: (CollectionViewMode) -> Unit = {},
    presentationFor: (LibraryMediaCard) -> BrowseMediaPresentation? = { null },
    playable: (CollectionMember) -> Boolean = { true },
    imageScope: ServerCacheScope? = null,
    metadataLoading: Boolean = false,
    metadataError: String? = null,
    contextContent: (@Composable () -> Unit)? = null,
    destinationContent: (@Composable (CollectionSummary) -> Unit)? = null,
) {
    val inspection = state.inspection
    val members = inspection?.snapshot?.members.orEmpty()
    val memberSections = remember(members) { members.groupBy { it.mediaId.kind } }
    val guard = {
        controller.state.value.authority == state.authority &&
            (inspection == null || controller.state.value.inspection?.id == inspection.id)
    }
    BoxWithConstraints(modifier.fillMaxSize().padding(horizontal = 16.dp)) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val columns = if (inspection == null) policy.columns(wide = true) else policy.columns(wide = layout == CollectionViewMode.Wide)
        Column(Modifier.fillMaxSize()) {
            if (inspection != null) {
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).background(androidx.compose.ui.graphics.Color.Transparent), verticalAlignment = Alignment.CenterVertically) {
                    CollectionViewMode.entries.forEach { mode ->
                        Column(Modifier.widthIn(min = 48.dp).width(IntrinsicSize.Max).clickable(role = Role.Tab) { onLayout(mode) }
                            .semantics { contentDescription = "Show ${mode.name.lowercase()} collection layout"; selected = layout == mode }, horizontalAlignment = Alignment.CenterHorizontally) {
                            Box(Modifier.heightIn(min = 46.dp).padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
                                Text(mode.name, color = if (layout == mode) PhoneMediaColors.Accent else PhoneMediaColors.Secondary, fontSize = 13.sp)
                            }
                            Box(Modifier.fillMaxWidth().height(2.dp).background(if (layout == mode) PhoneMediaColors.Accent else androidx.compose.ui.graphics.Color.Transparent))
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    TextButton(onClick = { controller.refreshInspection() }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Refresh", fontSize = 12.sp) }
                }
                HorizontalDivider(color = PhoneMediaColors.Line)
            }
            contextContent?.invoke()
            LazyVerticalGrid(
                columns = GridCells.Fixed(columns), state = gridState, modifier = Modifier.weight(1f),
                contentPadding = PaddingValues(bottom = 24.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(if (inspection == null) 0.dp else 16.dp),
            ) {
                if (inspection == null) {
                    if (state.directoryLoading) item("collections-loading", span = { GridItemSpan(maxLineSpan) }) { LinearProgressIndicator(Modifier.fillMaxWidth(), color = com.ferrex.android.ui.theme.ModernBrowseTheme.Teal) }
                    state.directoryError?.let { error -> item("collections-error", span = { GridItemSpan(maxLineSpan) }) {
                        Column {
                            Text(error, color = MaterialTheme.colorScheme.error)
                            TextButton(onClick = { controller.loadDirectory() }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Retry") }
                        }
                    } }
                    items(state.destinations, key = { "directory:${it.identity.id}" }) { collection ->
                        Column(Modifier.fillMaxWidth().heightIn(min = 72.dp).clickable(role = Role.Button) {
                            if (guard()) onInspect(collection.identity.id, collection.title)
                        }.testTag("phone-collection-${collection.identity.id}").padding(vertical = 12.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                com.ferrex.android.ui.artwork.EntityArtwork(
                                    com.ferrex.android.core.artwork.ArtworkEntity("collection", collection.identity.id), collection.title,
                                    Modifier.size(width = 112.dp, height = 76.dp), fallback = collection.artwork?.presentationOrLegacy())

                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Text(collection.title, style = MaterialTheme.typography.titleSmall, color = PhoneMediaColors.Primary)
                                    Text(collection.kind.replaceFirstChar { it.uppercase() }, style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
                                }
                                Text("›", color = PhoneMediaColors.Secondary, modifier = Modifier.padding(start = 12.dp))
                            }
                            destinationContent?.invoke(collection)
                            HorizontalDivider(Modifier.padding(top = 12.dp), color = PhoneMediaColors.Line)
                        }
                    }
                    if (!state.directoryLoading && state.destinations.isEmpty() && state.directoryError == null) item("collections-empty") { Text("No collections yet. Save a filtered library view or add titles while browsing.", modifier = Modifier.padding(vertical = 16.dp)) }
                    if (state.operations.isNotEmpty()) item("recent-saves") { PhoneSectionHeading("Recent saves") }
                    items(state.operations.asReversed(), key = { "save:${it.id}" }) { operation ->
                        TextButton(onClick = { controller.reopen(operation.id) }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Text(operation.target.title, color = PhoneMediaColors.Primary)
                                Text("${operation.destination.title} · ${operation.statusText()}", style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
                            }
                        }
                    }
                } else {
                    if (inspection.loading || metadataLoading) item("collection-loading", span = { GridItemSpan(maxLineSpan) }) { LinearProgressIndicator(Modifier.fillMaxWidth(), color = com.ferrex.android.ui.theme.ModernBrowseTheme.Teal) }
                    (inspection.error ?: metadataError)?.let { error -> item("collection-error", span = { GridItemSpan(maxLineSpan) }) { Text(error, color = MaterialTheme.colorScheme.error) } }
                    if (!inspection.loading && members.isEmpty() && inspection.error == null) item("collection-empty", span = { GridItemSpan(maxLineSpan) }) { Text("No members", modifier = Modifier.padding(vertical = 16.dp)) }
                    // Section order follows043; member order within each section remains server-owned.
                    listOf("movie" to "Movies", "series" to "Series", "season" to "Seasons", "episode" to "Episodes").forEach { (kind, title) ->
                        val section = memberSections[kind].orEmpty()
                        if (section.isNotEmpty()) {
                            item("collection-section:$kind", span = { GridItemSpan(maxLineSpan) }) { PhoneCatalogSectionHeading(title) }
                            items(section, key = { it.itemKey }) { member ->
                                val card = cardForMember(member)
                                val available = member.availability.status == "available"
                                val openDetails = { if (guard()) onMemberIdentity(member) }
                                val playMember: (() -> Unit)? = if (available && playable(member)) {
                                    { if (guard()) onPlayMember(member) }
                                } else null
                                val poster = MediaArtObject.forCategory(BrowseImageCategory.Poster,
                                    request = card?.imageKey?.let { MediaArtRequest(it, card.publicFallbackPath) }, fallbackLabel = "No poster",
                                    targetIdentity = MediaArtTargetIdentity("collection-${inspection.collectionId}", member.itemKey, member.title))
                                if (layout == CollectionViewMode.Wide) {
                                    FerrexMobileWideMediaCard(
                                        title = member.title, presentation = card?.let(presentationFor),
                                        subtitle = member.subtitle ?: card?.subtitle, poster = poster,
                                        backdrop = MediaArtObject.forCategory(BrowseImageCategory.Backdrop,
                                            request = card?.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                                        posterResolution = card?.imageKey?.let(imageResolutions::get), backdropResolution = card?.backdropKey?.let(imageResolutions::get),
                                        imageLoader = imageLoader, serverUrl = serverUrl,
                                        onDetails = openDetails,
                                        onPlay = playMember,
                                        availability = when { !available -> member.availability.status; card == null -> "Details not loaded"; playMember == null -> "Open Details to choose playback"; else -> null },
                                        testTag = "collection-member-${member.itemKey}",
                                        imageScope = imageScope,
                                        backdropKnown = card != null && available,
                                        alignActionRows = columns > 1,
                                    )
                                } else {
                                    FerrexMobileMediaCard(member.title, member.subtitle ?: card?.subtitle,
                                        if (!available) member.availability.status else if (card == null) "Details not loaded" else null, poster,
                                        card?.imageKey?.let(imageResolutions::get), imageLoader, serverUrl,
                                        layout = MobileMediaCardLayout.Grid, alignTitleRows = columns > 1, state = MobileMediaCardState(),
                                        onClick = openDetails, testTag = "collection-member-${member.itemKey}")
                                }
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
