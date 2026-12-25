package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import com.ferrex.connectivity.BuilderProgress
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.LocalPinnableContainer
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.IntSize
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
internal fun PhoneDiscoveryReview(presentation: PhoneSearchPresentation, viewport: IntSize, compactEditing: Boolean) {
    val latestPresentation by rememberUpdatedState(presentation)
    val review = presentation.state.review ?: return
    val record = review.record
    val actions = presentation.actions
    val save = presentation.proposalSave
    val focus = LocalFocusManager.current
    val canEdit = review.phase == DiscoveryReviewPhase.Ready && !review.pending && !save.busy
    Column(Modifier.fillMaxWidth().testTag("phone-discovery-review"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        // A pending collection write is independent of draft editing. Its
        // receipt actions must remain reachable even if this draft is stale.
        save.message?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        if (save.canReviewCompleted) FerrexActionButton("Review saved result", actions.onReviewCompletedSave, enabled = presentation.online, role = FerrexActionRole.Secondary,
            testTag = "phone-discovery-review-saved-result")
        if (save.canCheckPending || save.canRetryPending) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (save.canCheckPending) FerrexActionButton("Check saved result", actions.onCheckProposalSave, enabled = presentation.online, role = FerrexActionRole.Retry,
                testTag = "phone-discovery-save-check")
            if (save.canRetryPending) FerrexActionButton("Retry original save", actions.onRetryProposalSave, enabled = presentation.online, role = FerrexActionRole.Secondary,
                testTag = "phone-discovery-save-retry")
        }
        if (save.canViewCollection) FerrexActionButton("View collection", actions.onViewSavedCollection, enabled = presentation.online, role = FerrexActionRole.Secondary,
            testTag = "phone-discovery-view-collection")
        review.message?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        var confirm by rememberSaveable(review.visitId) { mutableStateOf(false) }
        if (review.stalled || review.canReopen || review.canSetAside) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (review.stalled) FerrexActionButton("Check again", actions.onCheckDiscovery, enabled = presentation.online,
                    role = FerrexActionRole.Retry, testTag = "phone-discovery-check")
                if (review.canSetAside && review.stalled) FerrexActionButton("Set aside", { confirm = true }, enabled = !save.busy,
                    role = FerrexActionRole.Secondary, testTag = "builder-set-aside")
                if (review.canReopen && presentation.state.mode == PhoneSearchMode.CollectionIdea) {
                    var choosing by rememberSaveable(review.visitId) { mutableStateOf(false) }
                    FerrexActionButton("Stored drafts (${review.paused.size})", { choosing = !choosing }, enabled = !save.busy,
                        role = FerrexActionRole.Secondary, testTag = "builder-reopen")
                    if (choosing) Column(Modifier.fillMaxWidth()) {
                        if (record != null) Text("Reopening a draft sets the current one aside on this device.")
                        review.paused.forEach { paused ->
                            TextButton({ actions.onReopenDraft(paused.key) }, enabled = !save.busy) {
                                Text("Reopen · ${paused.label}")
                            }
                        }
                    }
                }
                if (review.phase == DiscoveryReviewPhase.Unknown && record?.cancelRequested != true) {
                    FerrexActionButton("Retry original request", actions.onRetryOriginalDiscovery, enabled = presentation.online && !save.busy,
                        role = FerrexActionRole.Secondary, testTag = "phone-discovery-retry-original")
                }
            }
            if (confirm && review.canSetAside && !save.busy) AlertDialog(
                onDismissRequest = { confirm = false },
                title = { Text("Set this draft aside?") },
                text = { Text("A build may still finish on the server. This keeps the original request on this device and lets you start another idea. Saved collections stay unchanged.") },
                confirmButton = { TextButton({ confirm = false; actions.onSetAsideDraft() }) { Text("Set aside") } },
                dismissButton = { TextButton({ confirm = false }) { Text("Go back") } },
            )
        }
        if (review.phase == DiscoveryReviewPhase.Restoring) Row(verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            Text("Restoring your review…")
        }
        if (record != null && (presentation.state.mode != PhoneSearchMode.Discovery ||
                record.query != presentation.state.query.trim() || record.filters != presentation.state.hardFilters)) {
            if (!review.stalled) {
                Text("Previous draft", style = MaterialTheme.typography.titleSmall)
                Text(record.query, style = MaterialTheme.typography.bodyMedium)
            }
            if (!review.stalled && record.current != null) {
                FerrexActionButton("Resume draft", { focus.clearFocus(); actions.onResumeDiscovery() }, enabled = !review.busy && !save.busy,
                    role = FerrexActionRole.Secondary, testTag = "phone-discovery-resume")
            }
            // Actions only apply to an exact match with the stored idea.
            return@Column
        }
        if (presentation.online && review.canBrowseConsidered && record?.saveTitle == null && record?.draft == null) FerrexActionButton("Also considered", { focus.clearFocus(); actions.onOpenConsidered() },
            enabled = !save.busy, role = FerrexActionRole.Secondary, testTag = "phone-discovery-considered-entry")
        if (!review.additionsVerified && !review.pending && !review.busy) FerrexActionButton("Retry added titles", actions.onRetryAddedTitles,
            enabled = presentation.online && !save.busy, role = FerrexActionRole.Retry, testTag = "phone-discovery-added-retry")
        if (review.pending && (!review.stalled || review.progress != null)) {
            Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(14.dp),
                modifier = Modifier.fillMaxWidth().testTag("builder-progress")) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (review.busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        Text(when {
                            review.stalled -> "Last update"
                            record?.cancelRequested == true || review.progress?.cancelling == true -> "Checking cancellation…"
                            !review.busy -> "Check draft status"
                            review.missedStatus -> "Checking the last update…"
                            else -> review.progress?.state ?: "Preparing your draft…"
                        }, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f)
                            .semantics { liveRegion = LiveRegionMode.Polite })
                        if (!review.stalled && presentation.state.canCancelDiscovery) {
                            TextButton(actions.onCancelDiscovery, modifier = Modifier.testTag("cancel-collection-build")) { Text("Cancel") }
                        }
                    }
                    review.progress?.let { BuilderMeasurements(it) }
                        ?: Text("Waiting for activity details.", style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
        if (review.canSetAside && !review.stalled) {
            TextButton({ confirm = true }, enabled = !save.busy, modifier = Modifier.testTag("builder-set-aside")) {
                Text("Set aside")
            }
        }
        if (review.pending || review.stalled || save.busy) return@Column
        if (review.editable && record?.draft == null && record?.saveTitle == null) {
            record?.current?.let { operation ->
                operation.progress?.let { progress ->
                    var showTiming by rememberSaveable(operation.requestId) { mutableStateOf(false) }
                    TextButton({ showTiming = !showTiming }) {
                        Text(if (showTiming) "Hide build times" else "Build times · ${progress.total}")
                    }
                    if (showTiming) BuilderMeasurements(progress)
                }
                operation.interpretation?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                operation.rule.steering.lastOrNull()?.let {
                    Text("Last change · ${it.instruction}", style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                FerrexActionButton("Refine picks", { actions.onRefineDiscovery(null) }, enabled = canEdit, role = FerrexActionRole.Secondary,
                    testTag = "phone-discovery-refine-results")
                if (review.canContinueEvaluation) FerrexActionButton("Review more titles", actions.onContinueEvaluation, enabled = presentation.online && canEdit,
                    role = FerrexActionRole.Secondary, testTag = "phone-discovery-continue-evaluation")
                if (!save.completed) FerrexActionButton("Review & save", actions.onReviewSave, enabled = canEdit && review.canSave,
                    testTag = "phone-discovery-review-save")
            }
        }
        if (record != null && record.current != null) {
            if (record.saveTitle == null && record.draft == null) {
                Text("${review.reviewedIds.size} in draft · ${record.excluded.size} removed",
                    style = MaterialTheme.typography.titleSmall)
                if (record.excluded.size >= 256) Text("Restore a title before removing another one.", color = MaterialTheme.colorScheme.error)
                Text("Lock favorites to keep them through changes. Select titles to refine together.",
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (record.history.isNotEmpty() && record.draft == null && record.saveTitle == null) {
                var historyOpen by rememberSaveable(review.visitId) { mutableStateOf(false) }
                TextButton({ historyOpen = !historyOpen }, modifier = Modifier.testTag("phone-discovery-history")) {
                    Text(if (historyOpen) "Hide earlier reviews" else "Earlier reviews (${record.history.size})")
                }
                if (historyOpen) record.history.filter { it.operation.requestId != record.current.requestId }.forEach { checkpoint ->
                    val label = checkpoint.operation.refinement?.steering?.instruction?.takeIf { it.isNotBlank() }
                        ?: if (checkpoint.operation.refinement?.continueEvaluation == true) "Continued evaluation" else "Original suggestions"
                    TextButton({ actions.onDiscoveryHistory(checkpoint.operation.requestId) }, enabled = presentation.online && canEdit && !review.busy,
                        modifier = Modifier.fillMaxWidth().testTag("phone-discovery-history:${checkpoint.operation.requestId}")) { Text(label.take(100)) }
                }
            }
        }
        record?.draft?.let { draft ->
            val targetId = when (val target = draft.target) {
                DiscoveryRefinementTarget.Results -> null
                is DiscoveryRefinementTarget.Title -> target.mediaId
                is DiscoveryRefinementTarget.Quality -> target.mediaId
            }
            val title = targetId?.let { id -> record.retainedChoices.firstOrNull { it.mediaId == id }?.title }
            val context = when (val target = draft.target) {
                DiscoveryRefinementTarget.Results -> "What should change?"
                is DiscoveryRefinementTarget.Title -> "Refine from ${title ?: "this title"}"
                is DiscoveryRefinementTarget.Quality -> "Refine ${target.quality} in ${title ?: "this title"}"
            }
            Surface(color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(PhoneDiscoveryRefinementPadding).testTag("phone-discovery-refinement"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(context, style = MaterialTheme.typography.titleMedium)
                    if (draft.reviewing) {
                        Text(draft.instruction)
                        Text(if (draft.scope != DiscoveryDraftScope.Selection) "Apply to remaining picks" else if (record.selected.size == 1)
                            "Apply to the selected title" else "Apply to ${record.selected.size} selected titles")
                        Text("${record.kept.size} kept ${if (record.kept.size == 1) "title stays" else "titles stay"}. " +
                            "${record.excluded.size} excluded ${if (record.excluded.size == 1) "title stays" else "titles stay"} out.", style = MaterialTheme.typography.bodySmall)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FerrexActionButton("Continue", actions.onContinueRefinement, enabled = presentation.online && canEdit && !review.busy,
                                testTag = "phone-discovery-refinement-continue")
                            FerrexActionButton("Edit", { actions.onRefinementText(draft.instruction) }, enabled = canEdit,
                                role = FerrexActionRole.Secondary)
                            FerrexActionButton("Cancel", actions.onCancelRefinement, enabled = canEdit, role = FerrexActionRole.Secondary,
                                testTag = "phone-discovery-refinement-cancel")
                        }
                    } else {
                        // Reuse Search's saveable editing metadata within this exact refinement visit.
                        // Text and scope edits keep the same owner; review/caller changes retire it.
                        val identity = listOf("discovery-refinement", presentation.queryIdentity, review.visitId,
                            draft.proposalId, draft.proposalRevision, draft.target)
                        val input = rememberPhoneSearchQueryInput(identity, draft.instruction, current = current@{
                            val latest = latestPresentation
                            val active = latest.state.review ?: return@current false
                            val currentRecord = active.record ?: return@current false
                            val currentDraft = currentRecord.draft ?: return@current false
                            latest.queryCurrent() && latest.state.mode == PhoneSearchMode.Discovery &&
                                active.visitId == review.visitId && active.phase == DiscoveryReviewPhase.Ready &&
                                !active.pending && !latest.proposalSave.busy && !currentDraft.reviewing &&
                                currentRecord.query == latest.state.query.trim() && currentRecord.filters == latest.state.hardFilters &&
                                currentDraft.proposalId == draft.proposalId && currentDraft.proposalRevision == draft.proposalRevision &&
                                currentDraft.target == draft.target && currentRecord.current?.record?.proposalId == draft.proposalId &&
                                currentRecord.current?.proposalRevision == draft.proposalRevision
                        })
                        val bringIntoView = remember { BringIntoViewRequester() }
                        val requester = remember { FocusRequester() }
                        val widget = remember(input) { input.beginWidget() }
                        val pinnable = LocalPinnableContainer.current
                        val windowInfo = LocalWindowInfo.current
                        val windowFocused = windowInfo.isWindowFocused
                        val imeVisible = WindowInsets.isImeVisible
                        val keyboard = LocalSoftwareKeyboardController.current
                        val focused = input.hasFocus(widget)
                        DisposableEffect(input, widget, windowInfo) { onDispose { input.endWidget(widget, windowInfo.isWindowFocused) } }
                        LaunchedEffect(input, widget, windowInfo, windowFocused, canEdit) {
                            if (!canEdit || !windowFocused || !input.shouldRestore(widget)) return@LaunchedEffect
                            withFrameNanos { }
                            if (!windowInfo.isWindowFocused || !input.shouldRestore(widget)) return@LaunchedEffect
                            requester.requestFocus()
                            withFrameNanos { }
                            if (windowInfo.isWindowFocused && input.hasFocus(widget) && input.shouldRestore(widget)) {
                                if (input.imeWanted) keyboard?.show() else keyboard?.hide()
                                input.finishRestore(widget)
                            }
                        }
                        // Keep this same native editor/caret while its lazy item moves out of the
                        // resized viewport; release the item as soon as editing loses focus.
                        DisposableEffect(pinnable, focused) {
                            val pin = if (focused) pinnable?.pin() else null
                            onDispose { pin?.release() }
                        }
                        LaunchedEffect(input, widget, focused, windowFocused, imeVisible, input.restorePending, viewport, compactEditing) {
                            input.keyboardChanged(widget, imeVisible, windowInfo.isWindowFocused)
                            if (focused && windowInfo.isWindowFocused && !input.restorePending) {
                                withFrameNanos { }
                                if (windowInfo.isWindowFocused && input.hasFocus(widget)) bringIntoView.bringIntoView()
                            }
                        }
                        val invalid = draft.instruction.isNotBlank() && review.draftError != null
                        OutlinedTextField(input.value, { value -> if (value.text.toByteArray().size <= 8192 && input.change(widget, value)) actions.onRefinementText(value.text) },
                            Modifier.fillMaxWidth().testTag("phone-discovery-refinement-text")
                                .bringIntoViewRequester(bringIntoView).focusRequester(requester).onFocusChanged {
                                    // An actual handoff after focus arrives wins over pending restoration.
                                    if (!it.isFocused && windowInfo.isWindowFocused && input.hasFocus(widget)) input.retire()
                                    else input.focusChanged(widget, it.isFocused, windowInfo.isWindowFocused)
                                }
                                .semantics { if (compactEditing) contentDescription = "What should change?" },
                            label = if (compactEditing) null else ({ Text("What should change?") }),
                            placeholder = if (compactEditing) ({ Text("What should change?") }) else null,
                            supportingText = if (compactEditing) null else ({ Text(review.draftError ?: "Locked titles stay in. Removed titles stay out.") }),
                            isError = invalid, enabled = canEdit, minLines = if (compactEditing) 1 else 2,
                            maxLines = if (compactEditing) phoneDiscoveryVisibleLines(viewport.height) else Int.MAX_VALUE)
                        if (compactEditing) Text(review.draftError ?: "Locked titles stay in. Removed titles stay out.",
                            style = MaterialTheme.typography.bodySmall,
                            color = if (invalid) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilterChip(draft.scope == DiscoveryDraftScope.Remaining, { actions.onRefinementScope(DiscoveryDraftScope.Remaining) },
                                label = { Text("Remaining picks") }, enabled = canEdit)
                            FilterChip(draft.scope == DiscoveryDraftScope.Selection, { actions.onRefinementScope(DiscoveryDraftScope.Selection) },
                                label = { Text("Selection (${record.selected.size})") }, enabled = canEdit)
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FerrexActionButton(if (draft.isFollowUp) "Update picks" else "Review", {
                                input.retire(); focus.clearFocus()
                                if (draft.isFollowUp) actions.onContinueRefinement() else actions.onReviewRefinement()
                            }, enabled = presentation.online && canEdit && !review.busy && review.draftError == null,
                                testTag = "phone-discovery-refinement-review")
                            FerrexActionButton("Cancel", { input.retire(); focus.clearFocus(); actions.onCancelRefinement() }, enabled = canEdit, role = FerrexActionRole.Secondary,
                                testTag = "phone-discovery-refinement-cancel")
                        }
                    }
                }
            }
        }
        record?.saveTitle?.let { title ->
            Surface(color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(12.dp).testTag("phone-discovery-save-review"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Name your collection", style = MaterialTheme.typography.titleMedium)
                    var input by rememberSaveable(review.visitId, record.current?.proposalRevision, stateSaver = TextFieldValue.Saver) {
                        mutableStateOf(TextFieldValue(title, TextRange(title.length)))
                    }
                    val nameError = when { title.isBlank() -> "Enter a collection name."
                        title.trim().toByteArray().size > 512 -> "Choose a shorter name."; else -> null }
                    OutlinedTextField(input, { value -> if (value.text.toByteArray().size <= 8192) { input = value; actions.onSaveTitle(value.text) } },
                        Modifier.fillMaxWidth().testTag("phone-discovery-save-title"), label = { Text("Collection name") },
                        enabled = canEdit && !save.completed, isError = nameError != null, supportingText = { nameError?.let { Text(it) } }, singleLine = true)
                    Text("${review.reviewedIds.size} titles · Private · Automatic updates off", style = MaterialTheme.typography.bodySmall)
                    Text("Pin a title to keep it in the collection when suggestions refresh.", style = MaterialTheme.typography.bodySmall)
                }
            }
        }

    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneDiscoveryRowActions(entry: PhoneSearchRow, presentation: PhoneSearchPresentation) {
    val review = presentation.state.review ?: return
    val record = review.record ?: return
    val id = entry.row.sourceId
    val enabled = review.editable && !presentation.proposalSave.busy &&
        record.draft == null && record.saveTitle == null && id !in record.excluded
    val actions = presentation.actions
    Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        val candidate = if (review.consideredOpen) review.considered.page?.items?.firstOrNull { it.mediaId == id } else record.additions.firstOrNull { it.mediaId == id }
        candidate?.let { Text(it.status, style = MaterialTheme.typography.bodySmall) }
        if (review.consideredOpen) {
            val added = record.additions.any { it.mediaId == id }
            FerrexActionButton(if (added) "Remove from draft" else "Add to draft", { actions.onToggleConsidered(entry.key) },
                enabled = review.editable && !presentation.proposalSave.busy && !review.considered.loading && candidate?.addable == true && id !in record.excluded,
                role = FerrexActionRole.Secondary, testTag = "phone-considered-add:${id.id}")
            if (id in record.excluded) FerrexActionButton("Restore", { actions.onReconsiderDiscovery(id) }, enabled = review.editable && !presentation.proposalSave.busy,
                role = FerrexActionRole.Secondary, testTag = "phone-considered-reconsider:${id.id}")
            if (id !in review.workingIds) return@Column
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            FilterChip(id in record.kept, { actions.onKeepDiscovery(entry.key) }, label = { Text(if (id in record.kept) "Locked" else "Lock") }, enabled = enabled,
                modifier = Modifier.testTag("phone-discovery-keep:${id.id}"))
            FilterChip(id in record.selected, { actions.onSelectDiscovery(entry.key) },
                label = { Text(if (id in record.selected) "Selected" else "Select") }, enabled = enabled,
                modifier = Modifier.testTag("phone-discovery-select:${id.id}")
                    .semantics { contentDescription = "Select for refinement" })
            AssistChip({ actions.onExcludeDiscovery(entry.key) }, label = { Text("Remove") },
                enabled = enabled && record.excluded.size < 256, modifier = Modifier.testTag("phone-discovery-exclude:${id.id}"))
        }
        val row = entry.row as? SearchResultRow.Resolved
        if (id in record.selected) FerrexActionButton("Refine this title", { actions.onRefineDiscovery(entry.key) },
            role = FerrexActionRole.Secondary, enabled = enabled, testTag = "phone-discovery-refine:${id.id}")
        if (id in record.selected && !row?.discoveryFacts.isNullOrEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            row!!.discoveryFacts.filter { it.isNotBlank() && it.toByteArray(Charsets.UTF_8).size <= 160 }.take(4).forEach { quality ->
                FerrexActionButton("Refine $quality", { actions.onRefineQuality(entry.key, quality) }, role = FerrexActionRole.Secondary, enabled = enabled)
            }
        }
    }
}

@Composable
internal fun PhoneDiscoveryExclusions(presentation: PhoneSearchPresentation) {
    val review = presentation.state.review ?: return
    val record = review.record ?: return
    if (record.excluded.isEmpty()) return
    Column(Modifier.fillMaxWidth().testTag("phone-discovery-exclusions"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Removed (${record.excluded.size})", style = MaterialTheme.typography.titleSmall)
        record.excluded.forEach { id ->
            val title = record.retainedChoices.firstOrNull { it.mediaId == id }?.title ?: "Unavailable title"
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                FerrexActionButton("Restore", { presentation.actions.onReconsiderDiscovery(id) }, role = FerrexActionRole.Secondary,
                    enabled = review.editable && !presentation.proposalSave.busy && record.draft == null && record.saveTitle == null,
                    testTag = "phone-discovery-reconsider:${id.id}")
            }
        }
    }
}

@Composable
private fun BuilderMeasurements(progress: BuilderProgress) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(progress.total, style = MaterialTheme.typography.labelLarge)
        progress.stages.forEachIndexed { index, stage ->
            val color = if (stage.active || stage.finished) MaterialTheme.colorScheme.primary
                else MaterialTheme.colorScheme.onSurfaceVariant
            Row(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Surface(shape = RoundedCornerShape(14.dp), color = color.copy(alpha = .12f)) {
                    Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) {
                        Text(if (stage.finished) "✓" else (index + 1).toString(), color = color, style = MaterialTheme.typography.labelLarge)
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text(stage.title, color = color, style = MaterialTheme.typography.titleSmall)
                    Text(stage.status, style = MaterialTheme.typography.bodyMedium)
                    stage.details?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                }
            }
        }
    }
}
