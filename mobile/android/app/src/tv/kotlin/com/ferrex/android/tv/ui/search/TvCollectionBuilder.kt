package com.ferrex.android.tv.ui.search

import com.ferrex.android.ui.components.FerrexFieldGuidance
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.search.*
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.components.PhoneSearchResultArtwork
import com.ferrex.android.ui.components.rememberPhoneSearchRowArtwork
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.flow.distinctUntilChanged

private enum class Step { Restoring, Receipt, Check, Working, Idea, Review, Refine, Name, Considered }

private fun PhoneSearchPresentation.step(): Step {
    val review = state.review
    return when {
        proposalSave.canCheckPending || proposalSave.canRetryPending || proposalSave.completed ||
            proposalSave.canReviewCompleted || proposalSave.busy -> Step.Receipt
        review == null || review.phase == DiscoveryReviewPhase.Restoring -> Step.Restoring
        review.stalled -> Step.Check
        review.pending || review.busy && (state.mode == PhoneSearchMode.CollectionIdea || review.record?.current == null) -> Step.Working
        state.mode != PhoneSearchMode.Discovery || review.record?.current == null -> Step.Idea
        review.consideredOpen -> Step.Considered
        review.record.draft != null -> Step.Refine
        review.record.saveTitle != null -> Step.Name
        else -> Step.Review
    }
}

/** The left pane changes in place. Only the picks scroll on the right, and
 * their stable keys also identify the exact target when returning from Details. */
@Composable
internal fun TvCollectionBuilder(p: PhoneSearchPresentation, focus: TvFocusRestorer,
    contentPadding: PaddingValues, onBack: () -> Unit) {
    val step = p.step()
    val main = remember { FocusRequester() }
    val back = remember { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    val picks = step in setOf(Step.Review, Step.Refine, Step.Name, Step.Considered)
    val requester = remember { FocusRequester() }
    val returnKey = remember(step, allowed) {
        focus.state.lastTarget(focus.screen)?.takeIf { it.surface == step.name }?.item
    }
    val rows = p.state.rows
    val target = returnKey?.takeIf { key -> picks && rows.any { it.key == key && it.row is SearchResultRow.Resolved } }
    val hasPrimaryAction = when (step) {
        Step.Restoring -> false
        Step.Receipt -> p.online && (p.proposalSave.canCheckPending || p.proposalSave.canViewCollection)
        Step.Working -> p.state.canCancelDiscovery
        Step.Check -> p.online
        else -> true
    }
    LaunchedEffect(step, allowed, target, hasPrimaryAction) {
        if (!allowed || target != null) return@LaunchedEffect
        if (hasPrimaryAction) main.requestFocus() else back.requestFocus()
    }
    LaunchedEffect(step, target, p.listState) {
        if (target != null && p.listState.layoutInfo.visibleItemsInfo.none { it.key == target }) {
            rows.indexOfFirst { it.key == target }.takeIf { it >= 0 }?.let { p.listState.scrollToItem(it) }
        }
    }
    val visible by rememberUpdatedState(p.actions.onVisibleRows)
    LaunchedEffect(p.listState, p.state.identityKey, p.state.generation, picks) {
        if (picks) snapshotFlow { p.listState.layoutInfo.visibleItemsInfo.map { it.key.toString() } }
            .distinctUntilChanged().collect { visible(it) }
    }
    TvFullScreenSurface(contentPadding = contentPadding) {
        Row(Modifier.fillMaxSize().padding(horizontal = TvCompactGeometry.pageSideInset,
            vertical = TvCompactGeometry.pageVerticalInset), horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            key(step) {
                val scroll = rememberScrollState()
                Column(Modifier.weight(0.43f).fillMaxHeight().tvPageTop(scroll)
                    .onFocusChanged { if (it.hasFocus) focus.record("controls", step.name) }.focusGroup()
                    .verticalScroll(scroll).padding(8.dp),
                    verticalArrangement = Arrangement.spacedBy(9.dp)) {
                    BuilderControls(p, step, main)
                    TvCompactButton("Back to collections", onBack, Modifier.fillMaxWidth(),
                        role = TvActionRole.Back, focusRequester = back)
                }
            }
            Column(Modifier.weight(0.57f).fillMaxHeight()
                .background(ModernBrowseTheme.Muted.copy(alpha = .08f), RoundedCornerShape(14.dp)).padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (picks) {
                    val review = p.state.review ?: return@Column
                    val record = review.record ?: return@Column
                    val considered = step == Step.Considered
                    TvCompactText(if (considered) "Also considered" else
                        if (step == Step.Name) "${review.reviewedIds.size} in collection  ·  ${record.savePinned.size} pinned"
                        else "${review.reviewedIds.size} in draft  ·  ${record.kept.size} locked",
                        TvCompactTextRole.Section, maxLines = 1)
                    LazyColumn(Modifier.fillMaxSize().tvPageTop(p.listState).tvCompactFocusViewport(), state = p.listState,
                        verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(6.dp)) {
                        items(rows, key = { it.key }) { entry ->
                            val restore = entry.key == target
                            LaunchedEffect(allowed, restore) {
                                if (restore && allowed) runCatching { requester.requestFocus() }
                            }
                            BuilderPick(p, step, entry, requester.takeIf { restore }) {
                                focus.record(step.name, entry.key)
                            }
                        }
                        if (rows.isEmpty()) item("builder:empty") {
                            TvCompactText(when {
                                considered && review.considered.loading -> "Loading titles…"
                                considered -> "No other titles of this type on this page."
                                record.excluded.isNotEmpty() -> "Restore a title below or refine your idea."
                                else -> "No picks yet. Try a broader description."
                            })
                        }
                        if (step == Step.Review && record.excluded.isNotEmpty()) {
                            item("builder:removed") { TvCompactText("Removed", TvCompactTextRole.Section) }
                            items(record.excluded, key = { "removed:${it.type}:${it.id}" }) { id ->
                                val title = record.retainedChoices.firstOrNull { it.mediaId == id }?.title ?: "Unavailable title"
                                TvCompactButton("Restore $title", { p.actions.onReconsiderDiscovery(id) },
                                    Modifier.fillMaxWidth(), enabled = review.editable)
                            }
                        }
                    }
                } else {
                    BuilderGuide(p, step)
                }
            }
        }
    }
}

@Composable
private fun BuilderField(label: String, text: String, change: (String) -> Unit, main: FocusRequester) {
    val manager = LocalFocusManager.current
    val density = LocalDensity.current
    val ime = WindowInsets.ime
    var focused by remember { mutableStateOf(false) }
    var input by rememberSaveable(stateSaver = TextFieldValue.Saver) {
        mutableStateOf(TextFieldValue(text, TextRange(text.length)))
    }
    LaunchedEffect(text, focused) {
        if (!focused && text != input.text) input = TextFieldValue(text, TextRange(text.length))
    }
    OutlinedTextField(input, { next ->
        if (next.text.toByteArray().size <= 8192) { input = next; change(next.text) }
    }, Modifier.fillMaxWidth().focusRequester(main).onFocusChanged { focused = it.isFocused }
        .onPreviewKeyEvent { event ->
            val direction = when (event.key) {
                Key.DirectionDown -> FocusDirection.Next
                Key.DirectionUp -> FocusDirection.Previous
                else -> null
            }
            if (direction == null || ime.getBottom(density) > 0) false
            else if (event.type == KeyEventType.KeyDown) manager.moveFocus(direction) else true
        },
        label = { Text(label) }, singleLine = true, textStyle = TextStyle(fontSize = 14.sp),
        colors = OutlinedTextFieldDefaults.colors(focusedBorderColor = ModernBrowseTheme.Teal,
            unfocusedBorderColor = ModernBrowseTheme.Muted.copy(alpha = .45f), cursorColor = ModernBrowseTheme.Teal),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
        keyboardActions = KeyboardActions(onNext = { manager.moveFocus(FocusDirection.Next) }))
}

@Composable
private fun PauseDraft(p: PhoneSearchPresentation) {
    val review = p.state.review ?: return
    if (!review.canSetAside || p.proposalSave.busy) return
    var confirm by rememberSaveable(review.visitId) { mutableStateOf(false) }
    val safe = remember { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    var returning by remember { mutableStateOf(false) }
    LaunchedEffect(confirm, allowed) {
        if (allowed && (confirm || returning)) {
            safe.requestFocus()
            returning = false
        }
    }
    if (confirm) {
        TvCompactText("This build may still finish. Keep its request on this TV and start a different draft?")
        TvCompactButton("Confirm set aside", p.actions.onSetAsideDraft, Modifier.fillMaxWidth())
        TvCompactButton("Go back", { returning = true; confirm = false }, Modifier.fillMaxWidth(), focusRequester = safe)
    } else TvCompactButton("Set aside", { confirm = true }, Modifier.fillMaxWidth(), focusRequester = safe)
}

@Composable
private fun BuilderControls(p: PhoneSearchPresentation, step: Step, main: FocusRequester) {
    val state = p.state
    val a = p.actions
    val save = p.proposalSave
    val review = state.review
    val record = review?.record
    val width = Modifier.fillMaxWidth()
    if (!p.online) FerrexFeedback("Reconnect to build, check progress or save.", kind = FeedbackKind.WarningToast)
    save.message?.let { FerrexFeedback(it, kind = if (save.completed) FeedbackKind.Toast else FeedbackKind.Alert) }
    if (step != Step.Check) review?.message?.let { FerrexFeedback(it, kind = FeedbackKind.WarningToast) }
    when (step) {
        Step.Restoring -> TvCompactText("Checking for a draft…")
        Step.Receipt -> {
            if (save.canCheckPending) TvCompactButton("Check save", a.onCheckProposalSave, width,
                enabled = p.online, role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f), focusRequester = main)
            if (save.canRetryPending) TvCompactButton("Retry original save", a.onRetryProposalSave, width,
                enabled = p.online)
            if (save.canReviewCompleted) TvCompactButton("Review saved result", a.onReviewCompletedSave, width,
                enabled = p.online && !save.busy)
            if (save.canViewCollection) TvCompactButton("View collection", a.onViewSavedCollection, width,
                enabled = p.online && !save.busy, role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f),
                focusRequester = main.takeUnless { save.canCheckPending })
            if (save.completed) TvCompactButton("New idea", a.onClear, width, enabled = !save.busy)
        }
        Step.Check -> {
            TvCompactText("Draft needs attention", TvCompactTextRole.Section)
            review?.message?.let { TvCompactText(it, maxLines = 4) }
            TvCompactButton("Check again", a.onCheckDiscovery, width, enabled = p.online, role = TvActionRole.Retry,
                containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f),
                focusRequester = main)
            if (review?.phase == DiscoveryReviewPhase.Unknown && record?.cancelRequested != true)
                TvCompactButton("Retry original request", a.onRetryOriginalDiscovery, width, enabled = p.online)
            PauseDraft(p)
        }
        Step.Working -> {
            val idea = record?.takeIf { it.pending != null }?.query ?: state.query
            TvCompactText(idea, TvCompactTextRole.Section, maxLines = 4)
            TvCompactText("You can leave this screen and check back in Collections.")
            if (state.canCancelDiscovery) TvCompactButton("Cancel build", a.onCancelDiscovery, width,
                focusRequester = main)
            PauseDraft(p)
        }
        Step.Idea -> {
            TvCompactText("What belongs together?", TvCompactTextRole.Section)
            TvCompactText("Describe a mood, theme or occasion. Review picks from your library before saving.")
            BuilderField("Collection idea", state.query, a.onQueryChange, main)
            FerrexFieldGuidance(if (state.query.trim().toByteArray().size > 2048) "Shorten your description to continue." else null)
            TvCompactButton("Build draft", if (state.canRerunDiscovery) a.onRerunDiscovery else a.onDiscover, width, enabled = state.canDiscover || state.canRerunDiscovery, role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f))
            if (state.query.isNotBlank()) TvCompactButton("Clear idea", a.onClear, width)
            if (record?.current != null) {
                TvCompactText(record.query, TvCompactTextRole.Metadata, maxLines = 3)
                TvCompactButton("Resume draft", a.onResumeDiscovery, width, enabled = !review.busy)
            }
            if (review?.canReopen == true) {
                TvCompactText("Stored drafts", TvCompactTextRole.Metadata)
                if (record != null) TvCompactText("Reopening a draft sets the current one aside on this TV.")
                review.paused.forEach { paused ->
                    TvCompactButton("Reopen · ${paused.label}", { a.onReopenDraft(paused.key) }, width)
                }
            }
        }
        Step.Name -> {
            val title = record?.saveTitle ?: return
            val valid = title.isNotBlank() && title.trim().toByteArray().size <= 512
            TvCompactText("Save a private collection", TvCompactTextRole.Section)
            BuilderField("Collection name", title, a.onSaveTitle, main)
            FerrexFieldGuidance(if (valid) null else if (title.isBlank()) "Enter a name." else "Try a shorter name.")
            TvCompactText("Refresh manually. Pin a pick to keep it when the collection refreshes.")
            TvCompactButton("Save collection", a.onSaveProposal, width, enabled = valid && p.online && save.canSubmit,
                role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f))
            TvCompactButton("Back to picks", a.onCancelSave, width)
        }
        Step.Refine -> {
            val draft = record?.draft ?: return
            TvCompactText("Refine your draft", TvCompactTextRole.Section)
            TvCompactText("Locked picks stay. Removed titles stay out.")
            BuilderField("What should change?", draft.instruction, a.onRefinementText, main)
            FerrexFieldGuidance(review.draftError)
            TvCompactButton("Update draft",
                if (draft.isFollowUp || draft.reviewing) a.onContinueRefinement else a.onReviewRefinement,
                width, enabled = p.online && review.editable && review.draftError == null, role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f))
            TvCompactButton("Keep current picks", a.onCancelRefinement, width)
        }
        Step.Review -> {
            if (review == null || record == null) return
            TvCompactText(record.query, TvCompactTextRole.Section, maxLines = 3)
            record.current?.interpretation?.let { TvCompactText(it, maxLines = 4) }
            record.current?.rule?.steering?.lastOrNull()?.let { TvCompactText(it.instruction, TvCompactTextRole.Metadata, maxLines = 2) }
            TvCompactText("Lock favorites to keep them through changes. Remove any titles you don’t want to save.",
                TvCompactTextRole.Metadata, maxLines = 3)
            TvCompactButton("Review & save", a.onReviewSave, width, enabled = review.canSave,
                role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f), focusRequester = main.takeIf { review.canSave })
            if (!review.additionsVerified) TvCompactButton("Retry added titles", a.onRetryAddedTitles, width, enabled = p.online)
            TvCompactButton("Refine draft", { a.onRefineDiscovery(null) }, width, enabled = review.additionsVerified,
                focusRequester = main.takeUnless { review.canSave })
            if (review.canBrowseConsidered) TvCompactButton("Also considered", a.onOpenConsidered, width, enabled = p.online)
            if (review.canContinueEvaluation) TvCompactButton("Review more titles", a.onContinueEvaluation, width, enabled = p.online)
            TvCompactButton("New idea", a.onClear, width, enabled = !review.busy)
            if (record.history.isNotEmpty()) {
                TvCompactText("Earlier drafts", TvCompactTextRole.Metadata)
                record.history.asReversed().filter { it.operation.requestId != record.current?.requestId }.forEach { checkpoint ->
                    val previous = checkpoint.operation
                    val label = previous.refinement?.steering?.instruction?.takeIf(String::isNotBlank)
                        ?: if (previous.refinement?.continueEvaluation == true) "More picks" else "Original draft"
                    TvCompactButton(label, { a.onDiscoveryHistory(previous.requestId) }, width, enabled = p.online && review.editable)
                }
            }
        }
        Step.Considered -> {
            if (review == null) return
            val more = review.considered
            val canLoad = p.online && !more.loading
            TvCompactButton("Return to picks", a.onCloseConsidered, width, role = TvActionRole.Primary, containerColor = ModernBrowseTheme.Teal.copy(alpha = .16f), focusRequester = main)
            TvCompactText("Add other titles the builder reviewed.", maxLines = 2)
            PhoneSearchResultTab.entries.forEach {
                TvCompactButton(it.label, { a.onResultTab(it) }, width, selected = it == state.resultTab)
            }
            more.error?.let { FerrexFeedback(it, action = FerrexStatusAction("Try again", enabled = canLoad, rereads = true, onClick = a.onRetryConsidered)) }
            if (more.page?.nextCursor != null) TvCompactButton("Next page", a.onNextConsidered, width, enabled = canLoad)
            if (!more.view?.history.isNullOrEmpty()) TvCompactButton("Previous page", a.onPreviousConsidered, width, enabled = canLoad)
        }
    }
}

@Composable
private fun BuilderGuide(p: PhoneSearchPresentation, step: Step) {
    val review = p.state.review
    val scroll = rememberScrollState()
    Column(Modifier.fillMaxSize().tvPageTop(scroll).verticalScroll(scroll).padding(6.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (step == Step.Idea) {
            TvCompactText("Try an idea", TvCompactTextRole.Section)
            TvCompactText("Choose one to edit, then select Build draft.", TvCompactTextRole.Metadata)
            listOf("Quiet mysteries set in small towns", "Fast, funny movies for a Friday night",
                "Short series about people starting over").forEach { idea ->
                TvCompactButton(idea, { p.actions.onQueryChange(idea) }, Modifier.fillMaxWidth(),
                    containerColor = ModernBrowseTheme.Muted.copy(alpha = .09f), containerShape = RoundedCornerShape(8.dp)) {
                    TvCompactText(idea, TvCompactTextRole.Control, maxLines = 3)
                }
            }
            TvCompactText("Uses available movies and series. Your watch history is excluded.",
                TvCompactTextRole.Metadata, maxLines = 3)
        } else if (step == Step.Receipt) {
            TvCompactText(when {
                p.proposalSave.completed -> "Collection saved"
                p.proposalSave.busy -> "Checking your save…"
                else -> "Save needs attention"
            }, TvCompactTextRole.Section)
            review?.record?.saveTitle?.let { TvCompactText(it, maxLines = 3) }
            if (p.proposalSave.canCheckPending) TvCompactText("Check the original save before making another change.")
        } else if (review != null) {
            if (step == Step.Check) {
                TvCompactText(review.record?.query ?: "Stored draft", TvCompactTextRole.Section, maxLines = 4)
                TvCompactText("Checking looks up the original request. Set it aside to start a new idea and reopen it later on this TV.",
                    maxLines = 4)
                if (review.progress == null) return@Column
            }
            val progress = review.progress.takeIf { review.pending || step == Step.Check }
            TvCompactText(when {
                step == Step.Restoring -> "Restoring draft"
                step == Step.Check -> "Last update"
                !review.pending -> "Preparing your draft…"
                review.record?.cancelRequested == true || progress?.cancelling == true -> "Checking cancellation…"
                review.missedStatus -> "Waiting for the next update…"
                else -> progress?.state ?: "Preparing your draft…"
            }, TvCompactTextRole.Section)
            if (progress == null) {
                TvCompactText("The builder reviews your idea, checks your library and selects titles.")
            } else {
                progress.stages.forEachIndexed { index, stage ->
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        TvCompactText(if (stage.finished) "✓" else "${index + 1}", TvCompactTextRole.Control,
                            color = if (stage.active || stage.finished) ModernBrowseTheme.Teal else null)
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            TvCompactText(stage.title, TvCompactTextRole.Control)
                            TvCompactText(stage.status, TvCompactTextRole.Metadata)
                            stage.details?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
                        }
                    }
                }
                TvCompactText(progress.total, TvCompactTextRole.Metadata)
            }
        }
    }
}

@Composable
private fun BuilderPick(p: PhoneSearchPresentation, step: Step, entry: PhoneSearchRow,
    requester: FocusRequester?, onFocus: () -> Unit) {
    val review = p.state.review ?: return
    val record = review.record ?: return
    val id = entry.row.sourceId
    val a = p.actions
    val row = entry.row as? SearchResultRow.Resolved
    val art = rememberPhoneSearchRowArtwork(p.artwork, entry)
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (row != null) {
            TvFocusableSurface({ a.onOpenRow(entry.key) }, "Details for ${row.title}", Modifier.fillMaxWidth(),
                focusRequester = requester, onFocused = onFocus, compact = true, contentPadding = PaddingValues(8.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    PhoneSearchResultArtwork(art, null, Modifier.width(46.dp).height(69.dp))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        TvCompactText(row.title, TvCompactTextRole.Control, maxLines = 2)
                        TvCompactText(row.builderSubtitle.substringBefore(" • Library "), TvCompactTextRole.Metadata, maxLines = 1)
                        entry.interpretation?.takeIf(String::isNotBlank)?.let {
                            TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 3)
                        }
                    }
                }
            }
        } else TvCompactText((entry.row as SearchResultRow.CacheMiss).title, TvCompactTextRole.Control)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            when (step) {
                Step.Review -> {
                    val kept = id in record.kept
                    TvCompactButton(if (kept) "Unlock" else "Lock", { a.onKeepDiscovery(entry.key) },
                        enabled = review.editable && row != null, selected = kept,
                        containerColor = if (kept) ModernBrowseTheme.Teal.copy(alpha = .2f) else ModernBrowseTheme.Muted.copy(alpha = .09f))
                    TvCompactButton("Remove", { a.onExcludeDiscovery(entry.key) },
                        enabled = review.editable && row != null && record.excluded.size < 256,
                        containerColor = ModernBrowseTheme.Muted.copy(alpha = .09f))
                }
                Step.Name -> {
                    val pinned = id in record.savePinned
                    TvCompactButton(if (pinned) "Unpin" else "Pin on refresh", { a.onSavePin(id) },
                        enabled = review.editable, selected = pinned,
                        containerColor = if (pinned) ModernBrowseTheme.Teal.copy(alpha = .2f) else ModernBrowseTheme.Muted.copy(alpha = .09f))
                }
                Step.Considered -> {
                    val added = record.additions.any { it.mediaId == id }
                    val canAdd = review.considered.page?.items?.any { it.mediaId == id && it.addable } == true
                    if (id in record.excluded) {
                        TvCompactButton("Restore", { a.onReconsiderDiscovery(id) }, enabled = review.editable)
                    } else TvCompactButton(if (added) "Remove from draft" else "Add to draft", { a.onToggleConsidered(entry.key) },
                        enabled = review.editable && row != null && canAdd && !review.considered.loading, selected = added)
                }
                else -> Unit
            }
        }
    }
}
