package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntSize
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.distinctUntilChanged

import androidx.compose.material3.HorizontalDivider
import androidx.compose.foundation.shape.RoundedCornerShape

@Composable
internal fun PhoneCollectionBuilderPanel(
    presentation: PhoneSearchPresentation,
    modifier: Modifier,
    online: Boolean,
    density: FerrexStageDensityFamily,
    compact: Boolean,
) {
    val state = presentation.state
    val review = state.review
    val record = review?.record
    val attached = state.mode == PhoneSearchMode.Discovery && record != null
    val saving = attached && record?.saveTitle != null
    val refining = attached && record?.draft != null
    val working = review?.pending == true
    val editing = !attached || (!working && record?.current == null)
    val actions = presentation.actions
    val focus = LocalFocusManager.current
    val rowKeys = remember(state.rows) { state.rows.mapTo(HashSet()) { it.key } }
    val onVisibleRows by rememberUpdatedState(actions.onVisibleRows)
    var queryViewport by remember { mutableStateOf(IntSize.Zero) }
    var scanDetailsOpen by rememberSaveable(state.identityKey, review?.visitId) { mutableStateOf(false) }
    LaunchedEffect(presentation.listState, state.identityKey, state.generation, rowKeys) {
        snapshotFlow {
            presentation.listState.layoutInfo.visibleItemsInfo.mapNotNull { item ->
                (item.key as? String)?.takeIf { it in rowKeys }
            }
        }.distinctUntilChanged().collect { onVisibleRows(it) }
    }
    if (attached && review?.consideredOpen == true && !review.stalled &&
        !presentation.proposalSave.busy && !presentation.proposalSave.canCheckPending) {
        PhoneDiscoveryConsideredPanel(presentation, modifier, density)
        return
    }
    androidx.activity.compose.BackHandler(enabled = !working && (saving || refining) && !presentation.proposalSave.busy) {
        if (refining) actions.onCancelRefinement() else actions.onCancelSave()
    }
    LaunchedEffect(working, refining, saving) {
        if (working || refining || saving) presentation.listState.scrollToItem(0)
    }
    if (!online) FerrexFeedback("Reconnect to build or save a draft.", kind = FeedbackKind.WarningToast)
    if ((record?.excluded?.size ?: 0) >= 256) {
        FerrexFeedback("Restore a title before removing another one.", kind = FeedbackKind.WarningToast)
    }
    val save = presentation.proposalSave
    save.message?.let { FerrexFeedback(it, kind = if (save.completed) FeedbackKind.Toast else FeedbackKind.Alert) }
    review?.message?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
    if (!editing && !working && !saving && review?.stalled == false && !save.busy) {
        val outcome = state.outcome as? MediaSearchOutcome.Results
        if (outcome != null) {
            val notes = outcome.discoveryNotices.filterNot { outcome.discoveryCoverage != null && it.isFoldableDiscoveryDiagnostic() } +
                listOfNotNull(outcome.discoveryExplanationNotice)
            if (notes.isNotEmpty()) FerrexFeedback("About these picks", notes.distinct().joinToString("\n\n"),
                FeedbackKind.WarningToast)
        }
    }
    ModernBrowseTypography {
        Box(modifier.fillMaxSize().onSizeChanged { queryViewport = it }) {
            PhonePageColumn(
                state = presentation.listState, modifier = Modifier.fillMaxSize(), listModifier = Modifier.testTag("phone-collection-builder"),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = if (compact) 0.dp else 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (state.phase == PhoneSearchPhase.Unavailable || review == null) {
                    item("search:builder-unavailable") { Text("Waiting for library access…") }
                    return@PhonePageColumn
                }
                if (editing && !working && !review.stalled && !presentation.proposalSave.busy) {
                    item("search:builder-idea") {
                        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text("What belongs together?", style = MaterialTheme.typography.headlineSmall,
                                modifier = Modifier.semantics { heading() })
                            Text("Describe a theme, mood or time period. Review the library picks and save when you’re ready.",
                                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            val tooLong = state.query.trim().toByteArray().size > 2048
                            OutlinedTextField(
                                value = state.query, onValueChange = actions.onQueryChange, minLines = if (compact) 1 else 3,
                                maxLines = if (compact) 2 else 7, label = { Text("Collection description") },
                                placeholder = { Text("Quiet mysteries set by the sea") },
                                shape = RoundedCornerShape(14.dp),
                                isError = tooLong, enabled = !review.busy && !presentation.proposalSave.busy,
                                modifier = Modifier.fillMaxWidth().testTag("collection-idea"),
                            )
                            FerrexFieldGuidance(if (tooLong) "Try a shorter description." else null)
                            FerrexActionButton("Build draft", {
                                focus.clearFocus()
                                if (state.canRerunDiscovery) actions.onRerunDiscovery() else actions.onDiscover()
                            }, enabled = online && !presentation.proposalSave.busy && !tooLong &&
                                (state.canDiscover || state.canRerunDiscovery),
                                modifier = Modifier.fillMaxWidth(), testTag = "collection-build")
                            Text("Uses available movies and series. Your watch history is excluded.",
                                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                } else if (review.stalled) {
                    item("search:builder-stalled") {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text("Draft needs attention", style = MaterialTheme.typography.headlineSmall,
                                modifier = Modifier.semantics { heading() })
                            record?.query?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                        }
                    }
                } else if (!refining || working) {
                    item("search:builder-title") {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(when {
                                working -> if (record?.draft != null) "Updating picks" else "Your idea"
                                saving -> if (presentation.proposalSave.completed) "Collection saved" else "Save collection"
                                else -> "Review picks"
                            }, style = MaterialTheme.typography.headlineSmall, modifier = Modifier.semantics { heading() })
                            Text(record?.query ?: state.query, style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                }
                item("search:discovery-review", contentType = "review") {
                    PhoneDiscoveryReview(presentation, queryViewport, compact)
                    if (working && !review.stalled && !presentation.proposalSave.busy) {
                        Text("You can leave this screen and check back in Collections.",
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                if (review.stalled || presentation.proposalSave.busy) return@PhonePageColumn
                if (editing && !working) {
                    item("search:builder-examples") {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            HorizontalDivider()
                            Text("Try an idea", Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleMedium)
                            listOf("Witty heist films from the 1970s", "Short science fiction series about time travel",
                                "Animated adventures for a rainy day").forEach { idea ->
                                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(
                                    enabled = !review.busy && !presentation.proposalSave.busy,
                                    role = Role.Button, onClickLabel = "Use this description",
                                ) { focus.clearFocus(); actions.onQueryChange(idea) }, verticalAlignment = Alignment.CenterVertically) {
                                    Text(idea, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                                    Text("↖", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.titleLarge)
                                }
                            }
                        }
                    }
                    return@PhonePageColumn
                }
                if (working) return@PhonePageColumn
                if (saving) {
                    discoverySaveMembers(presentation)
                    return@PhonePageColumn
                }
                val outcome = state.outcome as? MediaSearchOutcome.Results
                outcome?.discoveryCoverage?.let { suppliedCoverage ->
                    item(key = "search:notice:coverage", contentType = "notice") {
                        val coverage = state.review?.record?.current?.record?.proposal?.coverage
                        Column {
                            val partial = coverage?.complete == false || outcome.discoveryNotices.any { it.startsWith("Partial coverage:") }
                            val summary = coverage?.let {
                                listOfNotNull(if (partial) "Partial coverage" else null, "${it.candidateWorks} considered").joinToString(" · ")
                            } ?: suppliedCoverage
                            TheaterPlateText(summary, TheaterPlateTypographyRole.RailSubtitle,
                                densityRole = density.toSearchTypographyDensity())
                            TextButton({ scanDetailsOpen = true }, modifier = Modifier.testTag("phone-discovery-scan-sources")
                                .semantics { contentDescription = "Show full scan counts, coverage limits and model sources" }) {
                                Text("Scan and sources")
                            }
                        }
                    }
                }
                outcome?.discoveryRequirements?.let { item(key = "search:notice:requirements", contentType = "notice") { SearchCopy(it, density, maxLines = Int.MAX_VALUE) } }
                if (!refining && review.reviewedIds.isEmpty()) item("search:builder-no-picks") {
                    Text(if (record?.excluded.isNullOrEmpty()) "No matching titles. Broaden the idea or start a different draft."
                        else "No picks left. Restore a removed title or refine the draft.")
                }
                items(state.rows, key = { it.key }, contentType = { "draft-pick" }) { entry ->
                    if (entry.row is SearchResultRow.Resolved) ResolvedSearchRow(entry, presentation, density, "Open")
                }
                item("search:discovery-excluded") { PhoneDiscoveryExclusions(presentation) }
                if (review.canSave && !refining && !presentation.proposalSave.completed) item("search:builder-review-save") {
                    FerrexActionButton("Review & save", actions.onReviewSave, enabled = !presentation.proposalSave.busy,
                        modifier = Modifier.fillMaxWidth())
                }
            }
            if (scanDetailsOpen) (state.outcome as? MediaSearchOutcome.Results)?.let { outcome ->
                DiscoveryDisclosure("Scan and sources", { scanDetailsOpen = false }) {
                    outcome.discoveryCoverage?.let { DiscoveryDetailText("Scan coverage", it, density) }
                    outcome.discoveryRequirements?.let { DiscoveryDetailText("Hard requirements", it, density) }
                    outcome.discoveryNotices.forEach { DiscoveryDetailCopy(it, density) }
                    outcome.discoveryExplanationNotice?.let { DiscoveryDetailCopy(it, density) }
                }
            }
        }
    }
}
