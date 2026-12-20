package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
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
        review.message?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        if (review.phase == DiscoveryReviewPhase.Restoring) Row(verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            Text("Restoring your review…")
        }
        if (record != null && (presentation.state.mode != PhoneSearchMode.Discovery ||
                record.query != presentation.state.query.trim() || record.filters != presentation.state.hardFilters)) {
            Text("Discover: ${record.query}")
            FerrexActionButton("Resume this review", { focus.clearFocus(); actions.onResumeDiscovery() }, enabled = !review.busy && !save.busy,
                role = FerrexActionRole.Secondary, testTag = "phone-discovery-resume")
            // Ordinary Search must not edit or dismiss a draft belonging to the separate review.
            return@Column
        }
        if (review.canBrowseConsidered) FerrexActionButton("Also considered", { focus.clearFocus(); actions.onOpenConsidered() },
            enabled = !save.busy, role = FerrexActionRole.Secondary, testTag = "phone-discovery-considered-entry")
        if (!review.additionsVerified && !review.pending && !review.busy) FerrexActionButton("Retry added titles", actions.onRetryAddedTitles,
            enabled = !save.busy, role = FerrexActionRole.Retry, testTag = "phone-discovery-added-retry")
        if (review.pending) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (review.busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                Text(when {
                    record?.cancelRequested == true -> "Checking cancellation…"
                    !review.busy -> "Discover result needs checking"
                    review.activeStage == "interpretation" -> "Interpreting your request…"
                    review.activeStage == "evidence" -> "Checking titles…"
                    review.activeStage == "picks" -> "Choosing suggestions…"
                    else -> "Discovering…"
                })
            }
            if (!review.busy) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FerrexActionButton("Check result", actions.onCheckDiscovery, enabled = !review.busy, role = FerrexActionRole.Retry,
                    testTag = "phone-discovery-check")
                if (!review.busy && review.phase == DiscoveryReviewPhase.Unknown) FerrexActionButton("Retry original request", actions.onRetryOriginalDiscovery,
                    role = FerrexActionRole.Secondary, testTag = "phone-discovery-retry-original")
            }
        }
        if (review.editable && record?.draft == null && record?.saveTitle == null) {
            record?.current?.let { operation ->
                operation.interpretation?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                operation.rule.steering.lastOrNull()?.let {
                    Text("Last change · ${it.instruction}", style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                FerrexActionButton("Follow up", { actions.onRefineDiscovery(null) }, enabled = canEdit, role = FerrexActionRole.Secondary,
                    testTag = "phone-discovery-refine-results")
                if (review.canContinueEvaluation) FerrexActionButton("Continue evaluating", actions.onContinueEvaluation, enabled = canEdit,
                    role = FerrexActionRole.Secondary, testTag = "phone-discovery-continue-evaluation")
                if (!save.completed) FerrexActionButton("Review & save", actions.onReviewSave, enabled = canEdit && review.canSave,
                    testTag = "phone-discovery-review-save")
            }
        }
        if (record != null && record.current != null) {
            Text("${review.reviewedIds.size} suggestions · ${record.kept.size} kept · ${record.selected.size} selected",
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (record.history.isNotEmpty()) {
                var historyOpen by rememberSaveable(review.visitId) { mutableStateOf(false) }
                TextButton({ historyOpen = !historyOpen }, modifier = Modifier.testTag("phone-discovery-history")) {
                    Text(if (historyOpen) "Hide earlier reviews" else "Earlier reviews (${record.history.size})")
                }
                if (historyOpen) record.history.filter { it.operation.requestId != record.current.requestId }.forEach { checkpoint ->
                    val label = checkpoint.operation.refinement?.steering?.instruction?.takeIf { it.isNotBlank() }
                        ?: if (checkpoint.operation.refinement?.continueEvaluation == true) "Continued evaluation" else "Original suggestions"
                    TextButton({ actions.onDiscoveryHistory(checkpoint.operation.requestId) }, enabled = canEdit && !review.busy,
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
                DiscoveryRefinementTarget.Results -> "Refine these suggestions"
                is DiscoveryRefinementTarget.Title -> "Refine from ${title ?: "this title"}"
                is DiscoveryRefinementTarget.Quality -> "Refine ${target.quality} in ${title ?: "this title"}"
            }
            Surface(color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(PhoneDiscoveryRefinementPadding).testTag("phone-discovery-refinement"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(context, style = MaterialTheme.typography.titleMedium)
                    if (draft.reviewing) {
                        Text(draft.instruction)
                        Text(if (draft.scope != DiscoveryDraftScope.Selection) "Apply to remaining suggestions" else if (record.selected.size == 1)
                            "Apply to the selected title" else "Apply to ${record.selected.size} selected titles")
                        Text("${record.kept.size} kept ${if (record.kept.size == 1) "title stays" else "titles stay"}. " +
                            "${record.excluded.size} excluded ${if (record.excluded.size == 1) "title stays" else "titles stay"} out.", style = MaterialTheme.typography.bodySmall)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FerrexActionButton("Continue", actions.onContinueRefinement, enabled = canEdit && !review.busy,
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
                            supportingText = if (compactEditing) null else ({ Text(review.draftError ?: "Keeps and exclusions are retained.") }),
                            isError = invalid, enabled = canEdit, minLines = if (compactEditing) 1 else 2,
                            maxLines = if (compactEditing) phoneDiscoveryVisibleLines(viewport.height) else Int.MAX_VALUE)
                        if (compactEditing) Text(review.draftError ?: "Keeps and exclusions are retained.",
                            style = MaterialTheme.typography.bodySmall,
                            color = if (invalid) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FilterChip(draft.scope == DiscoveryDraftScope.Remaining, { actions.onRefinementScope(DiscoveryDraftScope.Remaining) },
                                label = { Text("Remaining suggestions") }, enabled = canEdit)
                            FilterChip(draft.scope == DiscoveryDraftScope.Selection, { actions.onRefinementScope(DiscoveryDraftScope.Selection) },
                                label = { Text("Selection (${record.selected.size})") }, enabled = canEdit)
                        }
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            FerrexActionButton(if (draft.isFollowUp) "Update picks" else "Review", {
                                input.retire(); focus.clearFocus()
                                if (draft.isFollowUp) actions.onContinueRefinement() else actions.onReviewRefinement()
                            }, enabled = canEdit && !review.busy && review.draftError == null,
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
                    Text("Save a new live collection", style = MaterialTheme.typography.titleMedium)
                    var input by rememberSaveable(review.visitId, record.current?.proposalRevision, stateSaver = TextFieldValue.Saver) {
                        mutableStateOf(TextFieldValue(title, TextRange(title.length)))
                    }
                    val nameError = when { title.isBlank() -> "Enter a collection name."
                        title.trim().toByteArray().size > 512 -> "Use up to 512 UTF-8 bytes."; else -> null }
                    OutlinedTextField(input, { value -> if (value.text.toByteArray().size <= 8192) { input = value; actions.onSaveTitle(value.text) } },
                        Modifier.fillMaxWidth().testTag("phone-discovery-save-title"), label = { Text("Collection name") },
                        enabled = canEdit && !save.completed, isError = nameError != null, supportingText = { nameError?.let { Text(it) } }, singleLine = true)
                    Text("${review.reviewedIds.size} titles in the order below · Refresh manually", style = MaterialTheme.typography.bodySmall)
                    Text("Pin a title to keep it in the collection when suggestions refresh.", style = MaterialTheme.typography.bodySmall)
                }
            }
        }
        save.message?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        if (save.canReviewCompleted) FerrexActionButton("Review saved result", actions.onReviewCompletedSave, role = FerrexActionRole.Secondary,
            testTag = "phone-discovery-review-saved-result")
        if (save.canCheckPending || save.canRetryPending) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (save.canCheckPending) FerrexActionButton("Check saved result", actions.onCheckProposalSave, role = FerrexActionRole.Retry,
                testTag = "phone-discovery-save-check")
            if (save.canRetryPending) FerrexActionButton("Retry original Save", actions.onRetryProposalSave, role = FerrexActionRole.Secondary,
                testTag = "phone-discovery-save-retry")
        }
        if (save.canViewCollection) FerrexActionButton("View collection", actions.onViewSavedCollection, role = FerrexActionRole.Secondary,
            testTag = "phone-discovery-view-collection")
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
            FerrexActionButton(if (added) "Remove addition" else "Add to review", { actions.onToggleConsidered(entry.key) },
                enabled = review.editable && !presentation.proposalSave.busy && !review.considered.loading && candidate?.addable == true && id !in record.excluded,
                role = FerrexActionRole.Secondary, testTag = "phone-considered-add:${id.id}")
            if (id in record.excluded) FerrexActionButton("Reconsider", { actions.onReconsiderDiscovery(id) }, enabled = review.editable && !presentation.proposalSave.busy,
                role = FerrexActionRole.Secondary, testTag = "phone-considered-reconsider:${id.id}")
            if (id !in review.workingIds) return@Column
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            FilterChip(id in record.selected, { actions.onSelectDiscovery(entry.key) }, label = { Text("Select") }, enabled = enabled,
                modifier = Modifier.testTag("phone-discovery-select:${id.id}"))
            FilterChip(id in record.kept, { actions.onKeepDiscovery(entry.key) }, label = { Text(if (id in record.kept) "Kept" else "Keep") }, enabled = enabled,
                modifier = Modifier.testTag("phone-discovery-keep:${id.id}"))
            FerrexActionButton("Exclude", { actions.onExcludeDiscovery(entry.key) }, role = FerrexActionRole.Secondary, enabled = enabled,
                testTag = "phone-discovery-exclude:${id.id}")
            FerrexActionButton("Refine title", { actions.onRefineDiscovery(entry.key) }, role = FerrexActionRole.Secondary, enabled = enabled,
                testTag = "phone-discovery-refine:${id.id}")
        }
        val row = entry.row as? SearchResultRow.Resolved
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
        Text("Excluded (${record.excluded.size})", style = MaterialTheme.typography.titleSmall)
        record.excluded.forEach { id ->
            val title = record.retainedChoices.firstOrNull { it.mediaId == id }?.title ?: "Unavailable title"
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                FerrexActionButton("Reconsider", { presentation.actions.onReconsiderDiscovery(id) }, role = FerrexActionRole.Secondary,
                    enabled = review.editable && !presentation.proposalSave.busy && record.draft == null && record.saveTitle == null,
                    testTag = "phone-discovery-reconsider:${id.id}")
            }
        }
    }
}
