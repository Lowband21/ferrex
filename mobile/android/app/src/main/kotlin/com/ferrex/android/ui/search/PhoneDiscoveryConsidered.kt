package com.ferrex.android.ui.search

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.home.PhoneViewSwitch
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theme.ModernBrowseTypography

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneDiscoveryConsideredPanel(presentation: PhoneSearchPresentation, modifier: Modifier, density: FerrexStageDensityFamily) {
    val review = presentation.state.review ?: return
    val record = review.record ?: return
    val page = review.considered
    val actions = presentation.actions
    BackHandler(enabled = !presentation.proposalSave.busy) { actions.onCloseConsidered() }
    ModernBrowseTypography {
        PhonePageColumn(state = presentation.listState, modifier = modifier.fillMaxSize(), listModifier = Modifier.testTag("phone-discovery-considered"),
            contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item(key = "search:considered:heading") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    FerrexActionButton(if (record.saveTitle != null) "Back to save review" else "Back to picks", actions.onCloseConsidered,
                        enabled = !presentation.proposalSave.busy, role = FerrexActionRole.Secondary, testTag = "phone-considered-back")
                    Text("Also considered", style = MaterialTheme.typography.titleLarge)
                    Text(record.query, style = MaterialTheme.typography.titleMedium)
                    Text("${review.reviewedIds.size} in your review · ${record.kept.size} kept · ${record.selected.size} selected", style = MaterialTheme.typography.bodySmall)
                    Row { PhoneSearchResultTab.entries.forEach { tab -> PhoneViewSwitch(tab.label, presentation.state.resultTab == tab) { actions.onResultTab(tab) } } }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        DiscoveryConsideredSort.entries.forEach { sort -> FilterChip(record.consideredView?.sort == sort,
                            { actions.onSortConsidered(sort) }, label = { Text(sort.name) }, enabled = review.canBrowseConsidered && !page.loading && !presentation.proposalSave.busy) }
                    }
                    if (page.page != null) Text("${page.page.total} stored candidates · Page ${(record.consideredView?.history?.size ?: 0) + 1}", style = MaterialTheme.typography.bodySmall)
                    ConsideredPager(presentation)
                    FerrexActionButton("Add eligible ${presentation.state.resultTab.label.lowercase()} on this page", actions.onAddConsideredPage,
                        enabled = review.editable && !page.loading && !presentation.proposalSave.busy && page.page?.items?.any {
                            it.addable && it.mediaId.type.routeSegment == presentation.state.resultTab.mediaType && it.mediaId !in review.workingIds && it.mediaId !in record.excluded
                        } == true, role = FerrexActionRole.Secondary, testTag = "phone-considered-add-page")
                    if (page.loading) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp); Text("Loading stored titles…")
                    }
                    page.error?.let { Text(it); FerrexActionButton("Retry this page", actions.onRetryConsidered, enabled = review.editable,
                        role = FerrexActionRole.Retry, testTag = "phone-considered-retry") }
                    if (!page.loading && page.error == null && presentation.state.rows.isEmpty()) Text("No other ${presentation.state.resultTab.label.lowercase()} on this page. Switch tabs or use Next.")
                }
            }
            items(presentation.state.rows, key = { it.key }, contentType = { "considered-title" }) { entry ->
                when (val row = entry.row) {
                    is SearchResultRow.Resolved -> ResolvedSearchRow(entry, presentation, density, "Open")
                    is SearchResultRow.CacheMiss -> Column { Text(row.title, style = MaterialTheme.typography.titleMedium); Text(row.message) }
                }
            }
            item(key = "search:considered:footer") { ConsideredPager(presentation) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConsideredPager(presentation: PhoneSearchPresentation) {
    val review = presentation.state.review ?: return
    val enabled = review.canBrowseConsidered && !review.considered.loading && !presentation.proposalSave.busy
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FerrexActionButton("Previous", presentation.actions.onPreviousConsidered,
            enabled = enabled && review.record?.consideredView?.history?.isNotEmpty() == true, role = FerrexActionRole.Secondary,
            testTag = "phone-considered-previous")
        FerrexActionButton("Next", presentation.actions.onNextConsidered,
            enabled = enabled && review.considered.page?.nextCursor != null, role = FerrexActionRole.Secondary,
            testTag = "phone-considered-next")
    }
}

/** Membership rows are direct lazy items, even for a large explicitly reviewed set. */
@OptIn(ExperimentalLayoutApi::class)
internal fun LazyListScope.discoverySaveMembers(presentation: PhoneSearchPresentation) {
    val review = presentation.state.review ?: return
    val record = review.record ?: return
    val title = record.saveTitle ?: return
    val save = presentation.proposalSave
    val enabled = review.editable && !save.busy
    val ids = review.reviewedIds.toHashSet()
    items(review.choices.filter { it.mediaId in ids }, key = { "search:save-member:${it.mediaId.type}:${it.mediaId.id}" }, contentType = { "save-member" }) { choice ->
        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(choice.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            Checkbox(choice.mediaId in record.savePinned, { presentation.actions.onSavePin(choice.mediaId) }, enabled = enabled && !save.completed,
                modifier = Modifier.testTag("phone-discovery-save-pin:${choice.mediaId.type.routeSegment}:${choice.mediaId.id}"))
            Text("Pin", style = MaterialTheme.typography.bodySmall)
        }
    }
    item(key = "search:save-actions") {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            FerrexActionButton(if (save.completed) "Saved" else if (save.canCheckPending) "Save unconfirmed" else if (save.busy) "Saving…" else "Save collection", presentation.actions.onSaveProposal,
                enabled = enabled && save.canSubmit && title.isNotBlank() && title.trim().toByteArray().size <= 512, testTag = "phone-discovery-save")
            FerrexActionButton(if (save.completed) "Back to picks" else "Edit picks", presentation.actions.onCancelSave, enabled = enabled, role = FerrexActionRole.Secondary)
        }
    }
}
