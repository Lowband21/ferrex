package com.ferrex.android.ui.collections

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import com.ferrex.android.ui.components.PhonePageGrid
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.home.*
import com.ferrex.android.ui.library.PhoneBrowseQueryPresentation
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Inline collection context in the reused Library; it owns no request or operation state. */
@Composable
internal fun PhoneCollectionLibraryContext(feature: PhoneCollectionLibraryBinding) {
    val state = feature.authoring
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp).testTag("phone-collection-context")) {
        val entry = feature.artwork
        val summary = feature.ownedSummary
        val id = summary?.identity?.id ?: entry?.definition?.collection_id
        val title = summary?.title ?: entry?.definition?.title
        if (id != null && title != null) {
            val enabled = !state.busy && state.pending == null && !state.storageBlocked && !state.draftNeedsReload
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                com.ferrex.android.ui.sharing.VisibilityButton(
                    SharingTarget(SharingKind.Collection, id), title,
                    enabled && !feature.queryChanged && !feature.membersEditing && !feature.savingQuery,
                    summary?.visibility, feature.onReload)
                if (entry != null) com.ferrex.android.ui.artwork.EditArtworkButton(
                    com.ferrex.android.core.artwork.ArtworkEntity("collection", id), title,
                    enabled = enabled, openIfCurrent = entry::open)
            }
        }
        when {
            state.pending != null && state.busy -> FerrexFeedback("Checking save…", kind = FeedbackKind.Progress)
            state.pending != null -> {
                val title = when {
                    state.storageBlocked -> state.message ?: "Recovery storage needs inspection"
                    state.pending.command.collection == feature.collectionId && feature.collectionId != null -> "Save result unknown"
                    state.pending.command.collection != null -> "Another collection's save result is unknown"
                    else -> "A collection save result is unknown"
                }
                // A journal restored at launch still needs its recovery controls.
                val kind = if (state.message != null && !state.storageBlocked) FeedbackKind.Alert else FeedbackKind.WarningToast
                FerrexFeedback(title, kind = kind, subject = state.pending, actions = buildList {
                    add(FerrexStatusAction("Check saved result", enabled = !state.busy && !state.storageBlocked, onClick = feature.onCheckSavedResult))
                    if (state.pendingProtocol == CollectionAuthoringProtocol.ProposalCreation)
                        add(FerrexStatusAction("Retry original Save", enabled = state.canRetryPendingProposal, onClick = feature.onResolvePending))
                    else if (state.capabilities?.terminal_operation_resolution_v1 == true)
                        add(FerrexStatusAction("Resolve saved result", enabled = !state.busy, onClick = feature.onResolvePending))
                })
            }
            state.busy && state.definition == null -> FerrexFeedback("Loading collection…", kind = FeedbackKind.Progress)
            state.storageBlocked -> FerrexFeedback(state.message ?: "Save unavailable. Recovery storage needs inspection.", kind = FeedbackKind.WarningToast)
            state.draftNeedsReload -> FerrexFeedback("Collection changed", state.message ?: "Reload and review your edits.",
                if (state.message != null) FeedbackKind.Alert else FeedbackKind.WarningToast,
                action = FerrexStatusAction("Reload", enabled = !state.busy, onClick = feature.onReload))
            state.message != null -> {
                val saved = state.lastReceipt != null || state.lastProposalResult != null
                FerrexFeedback(state.message, kind = if (saved) FeedbackKind.Toast else FeedbackKind.Alert)
            }
        }
        when {
            feature.membersEditing -> Unit // Approved actions live in the fixed bottom footer.
            feature.view != null -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(if (feature.queryChanged) "Unsaved changes" else "Saved view", Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                if (feature.queryChanged || feature.savingQuery)
                    TextButton(enabled = feature.canSaveQuery, onClick = feature.onSaveQuery,
                        modifier = Modifier.heightIn(min = 48.dp).testTag("phone-collection-save-query")) { Text(if (feature.savingQuery) "Saving…" else "Save changes") }
            }
            feature.canEditMembers -> Row(Modifier.fillMaxWidth()) {
                Text("Saved members", Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                TextButton(onClick = feature.onEditMembers, modifier = Modifier.heightIn(min = 48.dp)) { Text("Edit members") }
            }
        }
        state.readNotice?.let { FerrexFeedback(it.message, kind = FeedbackKind.WarningToast) }
        feature.querySaveMessage?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
        feature.projectionMessage?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
    }
}

/** Same actual Library leaf, scoped to the saved definition; no standalone builder or second preview. */
@Composable
internal fun PhoneCollectionQueryLibrary(
    feature: PhoneCollectionLibraryBinding,
    contentPadding: PaddingValues,
    connectionStatus: AuthenticatedConnectionUi,
    movieLibraries: List<CachedMovieLibrary>,
    seriesLibraries: List<CachedSeriesLibrary>,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    gridState: LazyGridState,
    freshness: LibraryFreshness,
    layout: CollectionViewMode,
    onLayout: (CollectionViewMode) -> Unit,
    presentationFor: (LibraryMediaCard) -> BrowseMediaPresentation?,
    onDetails: (LibraryMediaCard) -> Unit,
    onPlay: (LibraryMediaCard) -> Unit,
    onRefresh: () -> Unit,
    onClearSelected: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val library = feature.library
    val movies = library?.kind != LibraryKind.Series
    LibraryDestinationContent(contentPadding, connectionStatus,
        if (movies) HomeLibraryTab.Movies else HomeLibraryTab.Series,
        movieLibraries, seriesLibraries, listOfNotNull(library.takeIf { movies }), listOfNotNull(library.takeIf { !movies }),
        library?.id.takeIf { movies }, library?.id.takeIf { !movies }, {}, {},
        library.takeIf { movies }, library.takeIf { !movies },
        IndexedMovieCards(if (movies) feature.query.cards else emptyList(), 0, 0),
        if (movies) emptyList() else feature.query.cards,
        PhoneBrowseQueryPresentation(feature.query.state, feature.query.admittedOrder, feature.onOpenEditor),
        imageResolutions, imageLoader != null, imageLoader, scope, gridState, freshness, library?.id,
        onDetails, onRefresh, onClearSelected, onChangeServer, onResetConnection, onOpenDiagnostics,
        layout = PhoneLibraryViewMode.valueOf(layout.name), onLayout = { onLayout(CollectionViewMode.valueOf(it.name)) },
        presentationFor = presentationFor, onPlay = onPlay,
        seriesMetadataLoading = feature.query.summaries.loading, seriesMetadataError = feature.query.summaries.error,
        contextContent = {
            feature.view?.title?.let { Text(it, style = MaterialTheme.typography.titleMedium, color = PhoneMediaColors.Primary) }
            PhoneCollectionLibraryContext(feature)
        })
}

/** Deliberate manual/live edits keep every opaque occurrence and the complete original order. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneCollectionMemberEditLibrary(
    feature: PhoneCollectionLibraryBinding,
    controller: CollectionAuthoringController,
    gridState: LazyGridState,
    layout: CollectionViewMode,
    onLayout: (CollectionViewMode) -> Unit,
    cardFor: (CollectionEditableItem) -> LibraryMediaCard?,
    presentationFor: (LibraryMediaCard) -> BrowseMediaPresentation?,
    onDetails: (CollectionEditableItem) -> Unit,
    onPlay: (CollectionEditableItem) -> Unit,
    canActivate: (CollectionEditableItem) -> Boolean,
    actionsCurrent: () -> Boolean,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    modifier: Modifier = Modifier,
    onAdd: () -> Unit = {},
    onRename: () -> Unit = {},
    stagedFor: (CollectionMediaId) -> com.ferrex.android.core.search.SearchResultRow.Resolved? = { null },
) {
    val draft = feature.authoring.draft as? CollectionAuthoringDraft.Members ?: return
    val plan = draft.plan
    val original = plan.snapshot.items.associateBy { it.item_key }
    val selected = feature.memberSelection?.itemKey?.takeIf { it in plan.orderKeys } ?: plan.orderKeys.firstOrNull()
    BoxWithConstraints(modifier.fillMaxSize().padding(horizontal = 16.dp)) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val columns = policy.columns(wide = layout == CollectionViewMode.Wide)
        Column(Modifier.fillMaxSize()) {
            FlowRow(Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                CollectionViewMode.entries.forEach { mode -> PhoneViewSwitch(mode.name, mode == layout) { onLayout(mode) } }
                TextButton(enabled = actionsCurrent(), onClick = onAdd) { Text("Add") }
                TextButton(enabled = actionsCurrent(), onClick = onRename) { Text("Rename") }
            }
            HorizontalDivider(color = PhoneMediaColors.Line)
            PhoneCollectionLibraryContext(feature)
            if (selected != null) {
                Column(Modifier.fillMaxWidth().background(ModernBrowseTheme.DetailsAction).padding(horizontal = 8.dp)) {
                    val selectedItem = original[selected]
                    val selectedAddition = plan.additions.firstOrNull { it.clientKey == selected }?.mediaId?.let(stagedFor)
                    Text(if (selectedItem?.availability == "restricted") "Unavailable title" else selectedItem?.title ?: selectedAddition?.title ?: "Selected title",
                        style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 4.dp))
                    FlowRow(Modifier.fillMaxWidth()) {
                        val enabled = actionsCurrent() && feature.authoring.pending == null && !feature.authoring.busy && !feature.authoring.draftNeedsReload
                        TextButton(enabled = enabled && plan.orderKeys.firstOrNull() != selected, onClick = { if (actionsCurrent()) controller.move(draft.id, selected, -1) }) { Text("Earlier") }
                        TextButton(enabled = enabled && plan.orderKeys.lastOrNull() != selected, onClick = { if (actionsCurrent()) controller.move(draft.id, selected, 1) }) { Text("Later") }
                        TextButton(enabled = enabled, onClick = { if (actionsCurrent()) controller.remove(draft.id, selected) }) { Text("Remove") }
                    }
                }
            }
            PhonePageGrid(GridCells.Fixed(columns), state = gridState, modifier = Modifier.weight(1f),
                contentPadding = PaddingValues(bottom = 24.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                item("collection-edit-title", span = { GridItemSpan(maxLineSpan) }) {
                    Text(plan.title, style = MaterialTheme.typography.titleMedium, color = PhoneMediaColors.Primary)
                }
                items(plan.orderKeys, key = { it }) { key ->
                    val item = original[key] ?: plan.additions.firstOrNull { it.clientKey == key }?.let {
                        CollectionEditableItem(key, plan.orderKeys.indexOf(key), it.mediaId, null, "available")
                    } ?: return@items
                    val available = item.availability == "available" && item.media_id != null
                    val activatable = available && canActivate(item)
                    val added = item.media_id?.takeIf { plan.additions.any { addition -> addition.clientKey == key } }?.let(stagedFor)
                    val card = if (available) cardFor(item) ?: added?.let { source ->
                        LibraryMediaCard("collection-edit:$key", source.title, source.subtitle, "",
                            MediaRouteArgs(BrowseMediaType.fromApi(source.sourceId.type.routeSegment), source.sourceId.id,
                                source.libraryId, BrowseSourceSurface.Search), source.imageKey, source.publicFallbackPath, null)
                    } else null
                    val title = if (item.availability == "restricted") "Unavailable title" else item.title ?: card?.title ?: "Unavailable title"
                    val poster = MediaArtObject.forCategory(BrowseImageCategory.Poster,
                        request = card?.imageKey?.let { MediaArtRequest(it, card.publicFallbackPath) }, fallbackLabel = "No poster",
                        targetIdentity = MediaArtTargetIdentity("collection-edit:${plan.snapshot.state.collection_id}", key, title))
                    Column {
                        if (layout == CollectionViewMode.Wide) {
                            FerrexMobileWideMediaCard(title, card?.let(presentationFor), card?.subtitle, poster,
                                MediaArtObject.forCategory(BrowseImageCategory.Backdrop, request = card?.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                                card?.imageKey?.let(imageResolutions::get), card?.backdropKey?.let(imageResolutions::get), imageLoader, scope.canonicalServerUrl,
                                onDetails = if (activatable) ({ if (actionsCurrent()) onDetails(item) }) else null,
                                onPlay = if (activatable) ({ if (actionsCurrent()) onPlay(item) }) else null,
                                availability = if (!available) item.availability else if (!activatable) "Details not loaded" else null, modifier = Modifier.clickable(enabled = actionsCurrent(), role = Role.Button, onClickLabel = "Select title for editing") { if (actionsCurrent()) feature.memberSelection?.select?.invoke(key) }.semantics { this.selected = key == selected },
                                testTag = "collection-edit-$key", imageScope = scope,
                                backdropKnown = card != null && available, alignActionRows = columns > 1)
                        } else {
                            FerrexMobileMediaCard(title, card?.subtitle, item.availability.takeUnless { available }, poster,
                                card?.imageKey?.let(imageResolutions::get), imageLoader, scope.canonicalServerUrl,
                                layout = MobileMediaCardLayout.Grid, alignTitleRows = columns > 1,
                                state = MobileMediaCardState(), onClick = { if (actionsCurrent()) feature.memberSelection?.select?.invoke(key) },
                                modifier = Modifier.semantics { this.selected = key == selected },
                                testTag = "collection-edit-$key")
                        }
                    }
                }
            }
            Row(Modifier.fillMaxWidth().background(ModernBrowseTheme.Drawer).padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                TextButton(enabled = !feature.authoring.busy, onClick = feature.onCancelMembers, modifier = Modifier.weight(1f)) { Text("Cancel") }
                TextButton(enabled = actionsCurrent() && draft.undoPlans.isNotEmpty(),
                    onClick = { if (actionsCurrent()) controller.undo(draft.id) }, modifier = Modifier.weight(1f)) { Text("Undo") }
                Button(enabled = feature.canSaveMembers, onClick = feature.onSaveMembers,
                    modifier = Modifier.weight(1.7f).heightIn(min = 48.dp).testTag("phone-collection-save-members")) { Text(if (feature.authoring.busy) "Saving…" else "Save changes") }
            }
        }
    }
}
