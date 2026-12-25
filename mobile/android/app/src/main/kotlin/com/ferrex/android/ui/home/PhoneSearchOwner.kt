package com.ferrex.android.ui.home

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.platform.LocalFocusManager
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.navigation.*
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.ui.search.*
import coil.ImageLoader
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.filterNotNull

/** Always composed by the root, including while Search detaches for Details. */
@Composable
internal fun rememberPhoneSearchPresentation(
    shell: PhoneShellViewModel?,
    repository: MediaSearchRepository?,
    scope: ServerCacheScope,
    binding: RouteRestoreBinding?,
    query: String,
    resultTab: PhoneSearchResultTab,
    visible: Boolean,
    online: Boolean,
    imageRepository: ImageRepository?,
    imageLoader: ImageLoader?,
    viewCurrent: () -> Boolean,
    onQuery: (String) -> Unit,
    onTab: (PhoneSearchResultTab) -> Unit,
    onOpenResult: (SearchDetailTarget) -> Unit,
    onSelectSource: ((SearchResultRow.Resolved) -> Unit)? = null,
    selectionVisitKey: String? = null,
    retainedController: PhoneSearchController? = null,
    buildCollections: Boolean = false,
    retainedList: ((String) -> LazyListState)? = null,
    proposalSave: PhoneDiscoveryCollectionSaveState = PhoneDiscoveryCollectionSaveState(),
    onSaveProposal: ((String, ReviewedDiscoveryForSave, String) -> Unit)? = null,
    onViewSavedCollection: (() -> Unit)? = null,
    onCheckProposalSave: (() -> Unit)? = null,
    onRetryProposalSave: (() -> Unit)? = null,
    onReviewCompletedSave: (() -> Unit)? = null,
): PhoneSearchPresentation {
    val jobs = rememberCoroutineScope()
    val fallback = remember(shell, repository, retainedController, buildCollections) {
        if (shell == null && retainedController == null) repository?.let {
            PhoneSearchController(jobs, it, buildCollections = buildCollections)
        } else null
    }
    DisposableEffect(fallback) { onDispose { fallback?.close() } }
    val owner = retainedController ?: (if (buildCollections) shell?.retainedBuilder else shell?.retainedSearch) ?: fallback
    val active = remember(owner) { booleanArrayOf(true) }
    DisposableEffect(active) { onDispose { active[0] = false } }
    val authority by ContentAccessAuthority.state.collectAsState()
    val captured = binding?.takeIf { it.grantKey == scope.authorizationKey && it.epoch == scope.authorizationEpoch && ContentAccessAuthority.isCurrent(scope) }
        ?.let { PhoneSearchBinding(scope, it) }
    val liveBinding by rememberUpdatedState(captured)
    val liveView by rememberUpdatedState(viewCurrent)
    val liveQuery by rememberUpdatedState(onQuery)
    val liveTab by rememberUpdatedState(onTab)
    val liveOpen by rememberUpdatedState(onOpenResult)
    val liveSave by rememberUpdatedState(onSaveProposal)
    val liveViewSaved by rememberUpdatedState(onViewSavedCollection)
    val liveSaveState by rememberUpdatedState(proposalSave)
    val liveCheckSave by rememberUpdatedState(onCheckProposalSave)
    val liveRetrySave by rememberUpdatedState(onRetryProposalSave)
    val liveReviewCompleted by rememberUpdatedState(onReviewCompletedSave)
    val empty = remember { mutableStateOf(PhoneSearchState()) }
    val observed by owner?.state?.collectAsState() ?: empty
    LaunchedEffect(owner, captured, query, resultTab, visible, online) {
        owner?.bind(captured, query, resultTab, owner.state.value.hardFilters, visible && online)
    }
    // Each publication of the lifecycle's access re-runs this: a lapse is one (D6).
    LaunchedEffect(owner, captured, authority) {
        if (captured != null && liveBinding == captured && !ContentAccessAuthority.isCurrent(scope)) owner?.invalidate()
    }
    val admitted = captured != null && owner?.isBound(captured) == true && ContentAccessAuthority.isCurrent(scope) &&
        owner?.accepts(observed.identityKey, observed.generation) == true
    val display = when {
        !admitted -> PhoneSearchState(query = query, resultTab = resultTab)
        !online -> observed.copy(canRetry = false, canLoadMore = false, canDiscover = false, canCancelDiscovery = observed.canCancelDiscovery, canRerunDiscovery = false)
        else -> observed
    }
    val demand = remember(display.rows) { PhoneSearchArtworkDemand(display.rows) }
    var visibleRows by remember(display.identityKey, display.generation, display.resultTab) { mutableStateOf(emptyList<String>()) }
    val imageKeys = remember(demand, visibleRows, visible, admitted) { if (visible && admitted) demand.keys(visibleRows) else emptyList() }
    val images = rememberVisibleImageResolutionState(scope, imageRepository, imageKeys, maximumReadyEntries = PhoneSearchArtworkDemand.MAX_READY)
    val viewportKey = if (buildCollections && display.review?.consideredOpen != true) display.identityKey
        else "${display.identityKey}:${display.resultTab.name}"
    val list = remember(shell, retainedList, viewportKey, scope.authorizationEpoch) {
        val saved = shell?.viewport(viewportKey)
        retainedList?.invoke(viewportKey) ?: LazyListState(saved?.index ?: 0, saved?.offset ?: 0)
    }
    val focus = LocalFocusManager.current
    var refinementCaller by rememberSaveable(stateSaver = PhoneSearchRefinementCallerSaver) {
        mutableStateOf<PhoneSearchRefinementCaller?>(null)
    }
    val refinementVisit = phoneSearchRefinementVisit(display, scope.authorizationEpoch, selectionVisitKey)
    val callbackRefinementId = refinementCaller?.id
    val renderedDraft = display.review?.record?.draft
    val liveSelectionVisit by rememberUpdatedState(selectionVisitKey)
    fun bound() = active[0] && captured != null && liveBinding == captured && owner?.isBound(captured) == true && ContentAccessAuthority.isCurrent(scope) && liveView()
    fun action() = bound() && owner?.accepts(display.identityKey, display.generation) == true
    fun reviewAction() = action() && !liveSaveState.busy
    fun discoveryRow(key: String) = owner?.row(key)?.sourceId
    fun currentRefinementVisit(): PhoneSearchRefinementVisit? {
        val currentOwner = owner ?: return null
        return phoneSearchRefinementVisit(currentOwner.state.value.copy(review = currentOwner.review?.state?.value),
            scope.authorizationEpoch, liveSelectionVisit)
    }
    fun refinementAction(): Boolean {
        val expected = renderedDraft ?: return false
        val draft = owner?.review?.state?.value?.record?.draft ?: return false
        return reviewAction() && refinementVisit != null && currentRefinementVisit() == refinementVisit &&
            refinementCaller?.id == callbackRefinementId && refinementCaller?.returning != true &&
            expected.proposalId == draft.proposalId && expected.proposalRevision == draft.proposalRevision && expected.target == draft.target
    }
    LaunchedEffect(admitted, refinementVisit) {
        if (admitted && refinementCaller?.visit != refinementVisit) refinementCaller = null
    }
    // Reattach to the latest caller anchor, rather than this result generation's first snapshot.
    val saved = remember(shell, list, display.generation, visible) { shell?.viewport(viewportKey) }
    var restored by remember(list, display.generation, visible) { mutableStateOf(saved == null) }
    LaunchedEffect(list, display.generation, visible, refinementCaller) {
        val pendingReturn = refinementCaller?.takeIf { it.returning }
        if (visible && (!restored || pendingReturn != null)) list.interactionSource.interactions.collectLatest {
            if (it is DragInteraction.Start) {
                restored = true
                if (pendingReturn != null && refinementCaller == pendingReturn) refinementCaller = null
            }
        }
    }
    LaunchedEffect(list, display.identityKey, display.generation, display.phase, demand, visible, restored, refinementCaller?.returning) {
        if (!visible || !admitted || display.phase != PhoneSearchPhase.Ready || restored || refinementCaller?.returning == true) return@LaunchedEffect
        val caller = saved ?: return@LaunchedEffect
        val target = snapshotFlow {
            val info = list.layoutInfo
            if (list.isScrollInProgress) null else phoneSearchRestoreTarget(caller, info.totalItemsCount,
                info.visibleItemsInfo.map { it.key.toString() to it.index }, demand.indexByKey)
        }.filterNotNull().first()
        if (!action() || refinementCaller?.returning == true) return@LaunchedEffect
        list.scrollToItem(target.index, target.offset)
        restored = true
    }
    fun currentViewport(): PhoneViewport? {
        val info = list.layoutInfo
        return phoneSearchCaptureViewport(viewportKey, list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset,
            info.visibleItemsInfo.map { it.key.toString() to it.index }, demand.indexByKey.keys)
    }
    LaunchedEffect(list, refinementCaller, refinementVisit, display.phase, display.review?.busy, renderedDraft != null, demand, visible) {
        val pending = refinementCaller?.takeIf { it.returning } ?: return@LaunchedEffect
        val caller = pending.returnViewport(refinementVisit, pending.id) ?: return@LaunchedEffect
        val review = display.review ?: return@LaunchedEffect
        if (!visible || !admitted || display.phase != PhoneSearchPhase.Ready || review.busy || renderedDraft != null) return@LaunchedEffect
        // Let removal dispose the focused/pinned editor before resolving the caller's item.
        withFrameNanos { }
        val target = snapshotFlow {
            val info = list.layoutInfo
            if (list.isScrollInProgress) null else phoneSearchRestoreTarget(caller, info.totalItemsCount,
                info.visibleItemsInfo.map { it.key.toString() to it.index }, demand.indexByKey, pending.resultLeadingIndex)
        }.filterNotNull().first()
        fun current() = action() && refinementCaller == pending && owner?.review?.state?.value?.record?.draft == null &&
            pending.returnViewport(currentRefinementVisit(), pending.id) != null
        if (!current()) return@LaunchedEffect
        list.scrollToItem(target.index, target.offset)
        if (!current()) return@LaunchedEffect
        // A recreated layout can have a different prefix. Once rows are rendered,
        // prefer their live stable-key position to the editor's captured prefix.
        val info = list.layoutInfo
        val aligned = phoneSearchRestoreTarget(caller, info.totalItemsCount,
            info.visibleItemsInfo.map { it.key.toString() to it.index }, demand.indexByKey) ?: target
        if (aligned != target) list.scrollToItem(aligned.index, aligned.offset)
        if (current()) {
            shell?.recordViewport(aligned)
            restored = true
            refinementCaller = null
        }
    }
    LaunchedEffect(shell, list, display.identityKey, display.generation, display.phase, restored, visible, demand, refinementCaller?.returning) {
        if (!visible || !admitted || display.phase != PhoneSearchPhase.Ready || !restored || refinementCaller?.returning == true) return@LaunchedEffect
        snapshotFlow {
            currentViewport()
        }.collectLatest { anchor -> if (anchor != null && action() && refinementCaller?.returning != true) shell?.recordViewport(anchor) }
    }
    fun beginRefinement(target: DiscoveryRefinementTarget) {
        val review = owner?.review ?: return
        val visit = refinementVisit ?: return
        if (!reviewAction() || visit != currentRefinementVisit() || !review.state.value.editable ||
            review.state.value.record?.draft != null || refinementCaller?.returning == true) return
        val viewport = currentViewport()
        // Draft/review content changes inside one lazy item. Its result prefix remains valid
        // for this exact visit/proposal, including when the editor has scrolled all rows away.
        val leading = viewport?.let { anchor -> anchor.itemId?.let(demand.indexByKey::get)?.let { anchor.index - it } }
        val caller = PhoneSearchRefinementCaller(visit, java.util.UUID.randomUUID().toString(), viewport, leading)
        review.refine(target)
        if (review.state.value.record?.draft?.target == target && visit == currentRefinementVisit()) refinementCaller = caller
    }
    // Reopening a completed stored draft should go straight to its picks
    // once the server has revalidated it. Never attach a different visit.
    var reopening by remember(owner, captured) { mutableStateOf<String?>(null) }
    val review = display.review
    // The directory already offered Resume draft. Wait for this exact
    // verified visit and for the builder to become the visible destination.
    LaunchedEffect(visible, online, display.resumeOnEntry, review?.visitId, proposalSave.busy) {
        if (buildCollections && visible && online && reopening == null && display.resumeOnEntry &&
            review != null && reviewAction()) owner?.resumeOnEntry(review.visitId)?.let(liveQuery)
    }
    LaunchedEffect(reopening, review?.visitId, review?.busy, review?.phase) {
        val previous = reopening ?: return@LaunchedEffect
        if (review == null || review.busy || review.phase == DiscoveryReviewPhase.Restoring ||
            (previous == review.visitId && !review.stalled)) return@LaunchedEffect
        if (review.visitId != previous && review.record?.current != null && owner?.review?.state?.value?.visitId == review.visitId) {
            owner.resumeReviewedDiscovery()?.let(liveQuery)
        }
        reopening = null
    }
    val callbacks = PhoneSearchActions(
        onQueryChange = { value -> if (bound() && !liveSaveState.busy && owner?.editQuery(value) == true) liveQuery(value) },
        onResultTab = { tab -> if (bound()) { owner?.selectTab(tab); liveTab(tab) } },
        onHardFilters = { if (action()) owner?.editFilters(it) },
        onClear = { if (bound() && !liveSaveState.busy && owner?.clear() == true) liveQuery("") },
        onRetry = { if (online && action()) owner?.retry() },
        onLoadMore = { if (online && action()) owner?.loadMore() },
        onDiscover = { if (online && reviewAction()) owner?.discover() },
        onCancelDiscovery = { if (action()) owner?.cancelDiscovery() },
        onRerunDiscovery = { if (online && reviewAction()) owner?.rerunDiscovery() },
        onOpenRow = { key -> if (selectionVisitKey == liveSelectionVisit && action()) owner?.row(key)?.takeIf { ContentAccessAuthority.permits(scope, it.libraryId) }?.let {
            if (onSelectSource != null) onSelectSource(it) else {
                // Commit the click's actual viewport before navigation can cancel its observer.
                if (refinementCaller?.returning == true) refinementCaller = null
                currentViewport()?.let { anchor -> shell?.recordViewport(anchor) }
                restored = true
                liveOpen(it.target)
            }
        } },
        onVisibleRows = { keys -> if (action()) {
            visibleRows = keys.take(PhoneSearchArtworkDemand.MAX_KEYS).filter { it in demand.indexByKey }.distinct()
            if (online) owner?.visibleRows(visibleRows)
        } },
        onSelectDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.toggleSelection(it) } },
        onKeepDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.toggleKeep(it) } },
        onExcludeDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.exclude(it) } },
        onReconsiderDiscovery = { id -> if (reviewAction()) owner?.review?.reconsider(id) },
        onRefineDiscovery = { key -> if (reviewAction()) {
            if (key == null) beginRefinement(DiscoveryRefinementTarget.Results) else discoveryRow(key)?.let { beginRefinement(DiscoveryRefinementTarget.Title(it)) }
        } },
        onRefineQuality = { key, quality -> if (reviewAction()) discoveryRow(key)?.let { beginRefinement(DiscoveryRefinementTarget.Quality(it, quality)) } },
        onRefinementText = { if (refinementAction()) owner?.review?.editDraft(it) },
        onRefinementScope = { if (refinementAction()) owner?.review?.draftScope(it) },
        onReviewRefinement = { if (refinementAction()) owner?.review?.reviewDraft() },
        onCancelRefinement = { if (refinementAction()) {
            focus.clearFocus()
            owner?.review?.cancelDraft()
            if (owner?.review?.state?.value?.record?.draft == null) {
                refinementCaller = refinementCaller?.cancel(refinementVisit, callbackRefinementId)
                    ?.takeIf { it.viewport != null }
            }
        } },
        onContinueRefinement = { if (online && refinementAction()) owner?.review?.continueRefinement() },
        onContinueEvaluation = { if (online && reviewAction()) owner?.review?.continueRefinement(evaluation = true) },
        onReviewSave = { if (reviewAction()) owner?.review?.reviewSave() },
        onSaveTitle = { if (reviewAction()) owner?.review?.saveTitle(it) },
        onSavePin = { if (reviewAction()) owner?.review?.toggleSavePin(it) },
        onCancelSave = { if (reviewAction()) owner?.review?.closeSave() },
        onSaveProposal = { if (online && reviewAction() && liveSaveState.canSubmit) owner?.review?.state?.value?.let { review ->
            review.saveReview()?.let { capture -> review.record?.saveTitle?.let { title -> liveSave?.invoke(review.visitId, capture, title) } }
        } },
        onCheckDiscovery = { if (online && action()) owner?.review?.check() },
        onSetAsideDraft = {
            if (reviewAction()) display.review?.let { review ->
                if (review.canSetAside && owner?.review?.state?.value?.visitId == review.visitId) {
                    owner?.review?.setAside(review.visitId)
                    liveQuery("")
                }
            }
        },
        onReopenDraft = { key ->
            if (reviewAction()) display.review?.let {
                if (it.canReopen && it.paused.any { entry -> entry.key == key }) {
                    owner?.review?.reopen(it.visitId, key)
                    reopening = it.visitId
                }
            }
        },
        onRetryOriginalDiscovery = { if (online && action()) owner?.review?.retryOriginal() },
        onViewSavedCollection = { if (online && action() && liveSaveState.canViewCollection) liveViewSaved?.invoke() },
        onCheckProposalSave = { if (online && action() && liveSaveState.canCheckPending) liveCheckSave?.invoke() },
        onRetryProposalSave = { if (online && action() && liveSaveState.canRetryPending) liveRetrySave?.invoke() },
        onDiscoveryHistory = { if (online && reviewAction()) owner?.review?.visitHistory(it) },
        onResumeDiscovery = { if (reviewAction()) owner?.resumeReviewedDiscovery()?.let(liveQuery) },
        onReviewCompletedSave = { if (online && action() && liveSaveState.canReviewCompleted) liveReviewCompleted?.invoke() },
        onOpenConsidered = { if (online && reviewAction()) owner?.review?.openConsidered() },
        onCloseConsidered = { if (reviewAction()) owner?.review?.closeConsidered() },
        onNextConsidered = { if (online && reviewAction()) owner?.review?.nextConsidered() },
        onPreviousConsidered = { if (online && reviewAction()) owner?.review?.previousConsidered() },
        onSortConsidered = { if (online && reviewAction()) owner?.review?.sortConsidered(it) },
        onRetryConsidered = { if (online && reviewAction()) owner?.review?.retryConsidered() },
        onToggleConsidered = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.toggleConsidered(it) } },
        onAddConsideredPage = { if (reviewAction()) owner?.review?.addConsideredPage(if (display.resultTab == PhoneSearchResultTab.Movies) SearchMediaType.Movie else SearchMediaType.Series) },
        onRetryAddedTitles = { if (online && reviewAction()) owner?.review?.retryAddedTitles() },
    )
    val artwork = PhoneSearchArtwork(display.identityKey, scope, imageLoader.takeIf { admitted }) { key ->
        if (ContentAccessAuthority.isCurrent(scope) && images.controllerState.scope == scope) images.controllerState.resolutionFor(key) else null
    }
    return PhoneSearchPresentation(display, callbacks, list, artwork, proposalSave,
        queryIdentity = Triple(captured, selectionVisitKey, buildCollections), queryCurrent = ::bound, opensDetail = onSelectSource == null, online = online)
}

/** Resolve an existing shell viewport against the rendered Search item keys. */
internal fun phoneSearchRestoreTarget(saved: PhoneViewport, itemCount: Int,
    visible: List<Pair<String, Int>>, rowIndices: Map<String, Int>, fallbackLeadingIndex: Int? = null): PhoneViewport? {
    if (itemCount <= 0) return null
    val resultAnchor = saved.itemId?.let(rowIndices::containsKey) == true
    if (resultAnchor && visible.none { it.first in rowIndices } && fallbackLeadingIndex == null) return null
    val sameItem = visible.firstOrNull { it.first == saved.itemId }?.second
    val firstRow = visible.firstOrNull { it.first in rowIndices }
    val leading = firstRow?.let { it.second - rowIndices.getValue(it.first) } ?: fallbackLeadingIndex
    val stable = saved.itemId?.let(rowIndices::get)?.let { ordinal -> leading?.plus(ordinal) }
    return saved.copy(index = (sameItem ?: stable ?: saved.index).coerceIn(0, itemCount - 1))
}

internal fun phoneSearchCaptureViewport(key: String, index: Int, offset: Int,
    visible: List<Pair<String, Int>>, rowKeys: Set<String>): PhoneViewport? {
    val item = visible.firstOrNull { it.second == index }?.first ?: return null
    if (item !in rowKeys && !item.startsWith("search:")) return null
    return PhoneViewport(key, item, index, offset)
}
