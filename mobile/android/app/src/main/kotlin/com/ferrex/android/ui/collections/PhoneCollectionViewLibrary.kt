package com.ferrex.android.ui.collections

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import com.ferrex.android.ui.components.PhonePageGrid
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.home.PhoneToolbarAction
import com.ferrex.android.ui.home.PhoneViewSwitch
import com.ferrex.android.ui.library.phoneLabel

/** Root maps original opaque occurrences through its current verified display index. */
internal data class PhoneCollectionViewRow(
    val occurrence: CollectionEditableItem,
    val card: LibraryMediaCard?,
    val presentation: BrowseMediaPresentation?,
    val canActivate: Boolean,
)

/**
 * Controlled normal Library content for a collection view. No physical LibraryInfo, second preview,
 * parser, query job or image owner. Root supplies admitted rows, viewport and guarded intents.
 */
@Composable
internal fun PhoneCollectionViewLibrary(
    view: PhoneCollectionViewQueryBinding,
    rows: List<PhoneCollectionViewRow>,
    contentPadding: PaddingValues,
    gridState: LazyGridState,
    layout: CollectionViewMode,
    onLayout: (CollectionViewMode) -> Unit,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    onOpenEditor: () -> Unit,
    onDetails: (CollectionEditableItem) -> Unit,
    onPlay: (CollectionEditableItem) -> Unit,
    contextContent: (@Composable () -> Unit)? = null,
) {
    val state = view.state
    val projection = state.projection?.takeIf { it.base == state.base && state.index?.query == state.appliedQuery }
    val ready = state.base != null && !state.loading && (state.order == CollectionViewOrder.SavedOrder || projection != null)
    val matches = projection?.rows?.associateBy { it.source.item_key }.orEmpty()
    val shown = if (!ready) emptyList() else if (state.order == CollectionViewOrder.SavedOrder) rows
        else rows.filter { matches[it.occurrence.item_key]?.source == it.occurrence }
            .sortedBy { matches[it.occurrence.item_key]?.viewPosition }
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding).padding(horizontal = 16.dp).testTag("phone-collection-view-library")) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val columns = policy.columns(wide = layout == CollectionViewMode.Wide)
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                CollectionViewMode.entries.forEach { mode -> PhoneViewSwitch(mode.name, mode == layout) { onLayout(mode) } }
                Spacer(Modifier.weight(1f))
                if (state.order == CollectionViewOrder.Query)
                    TextButton(onClick = view.onSavedOrder, modifier = Modifier.heightIn(min = 48.dp)) { Text("Saved order") }
                PhoneToolbarAction("Sort/filter", "☷", "phone-collection-view-sort",
                    badge = if (state.order == CollectionViewOrder.Query) (state.appliedQuery?.requiredFilterModes?.size ?: 1) - 1 else 0,
                    onClick = onOpenEditor)
            }
            HorizontalDivider(color = PhoneMediaColors.Line)
            contextContent?.invoke()
            if (!ready) {
                Column(Modifier.fillMaxWidth().weight(1f).padding(vertical = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(state.error ?: if (state.loading) "Updating collection view…" else "Collection view is unavailable",
                        color = PhoneMediaColors.Secondary)
                    if (!state.loading && state.requested != null) TextButton(onClick = view.onRetry) { Text("Retry") }
                    if (state.order == CollectionViewOrder.Query && state.base != null)
                        TextButton(onClick = view.onSavedOrder) { Text("Saved order") }
                }
            } else {
                PhonePageGrid(GridCells.Fixed(columns), state = gridState, modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(bottom = 24.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    item("collection-view-summary", span = { GridItemSpan(maxLineSpan) }) {
                        Column {
                            Text(state.base?.state?.title.orEmpty(), style = MaterialTheme.typography.titleMedium, color = PhoneMediaColors.Primary)
                            Text(if (state.order == CollectionViewOrder.SavedOrder) "${shown.size} ${if (shown.size == 1) "title" else "titles"} · Saved order"
                                else "${shown.size} movie and series ${if (shown.size == 1) "match" else "matches"} · ${state.appliedQuery?.sort?.phoneLabel().orEmpty()} ${state.appliedQuery?.let { it.sort.directionSummary(it.direction) }.orEmpty()}",
                                style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
                            if (state.order == CollectionViewOrder.Query && !projection?.unresolvedOrUnrepresented.isNullOrEmpty())
                                Text("Other titles remain available in Saved order", style = MaterialTheme.typography.bodySmall,
                                    color = PhoneMediaColors.Secondary)
                            if (shown.isEmpty()) Text(if (state.order == CollectionViewOrder.Query) "No available titles match this view" else "This collection is empty",
                                style = MaterialTheme.typography.bodyMedium, color = PhoneMediaColors.Secondary)
                        }
                    }
                    items(shown, key = { it.occurrence.item_key }) { row ->
                        val item = row.occurrence
                        val available = item.availability == "available" && item.media_id != null
                        val card = row.card.takeIf { available }
                        val title = if (item.availability == "restricted") "Unavailable title" else item.title ?: card?.title ?: "Unavailable title"
                        val poster = MediaArtObject.forCategory(BrowseImageCategory.Poster,
                            request = card?.imageKey?.let { MediaArtRequest(it, card.publicFallbackPath) }, fallbackLabel = "No poster",
                            targetIdentity = MediaArtTargetIdentity("collection-view:${state.base?.state?.collection_id}", item.item_key, title))
                        val executable = available && row.canActivate
                        if (layout == CollectionViewMode.Wide) {
                            FerrexMobileWideMediaCard(title, row.presentation.takeIf { available }, card?.subtitle, poster,
                                MediaArtObject.forCategory(BrowseImageCategory.Backdrop,
                                    request = card?.backdropKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop"),
                                card?.imageKey?.let(imageResolutions::get), card?.backdropKey?.let(imageResolutions::get), imageLoader, scope.canonicalServerUrl,
                                onDetails = if (executable) ({ onDetails(item) }) else null,
                                onPlay = if (executable) ({ onPlay(item) }) else null,
                                availability = if (!available) item.availability else if (!executable) "Details not loaded" else null,
                                testTag = "collection-view-${item.item_key}", imageScope = scope, alignActionRows = columns > 1)
                        } else {
                            FerrexMobileMediaCard(title, card?.subtitle, if (!available) item.availability else if (!executable) "Details not loaded" else null, poster,
                                card?.imageKey?.let(imageResolutions::get), imageLoader, scope.canonicalServerUrl,
                                layout = MobileMediaCardLayout.Grid, alignTitleRows = columns > 1, state = MobileMediaCardState(),
                                onClick = { if (executable) onDetails(item) }, testTag = "collection-view-${item.item_key}")
                        }
                    }
                }
            }
        }
    }
}
