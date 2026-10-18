package com.ferrex.android.ui.home

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.remainingValidityMillis
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.navigation.*
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.ui.search.*
import coil.ImageLoader
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first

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
    retainedList: ((String) -> LazyListState)? = null,
    proposalSave: PhoneDiscoveryCollectionSaveState = PhoneDiscoveryCollectionSaveState(),
    onSaveProposal: ((String, ReviewedDiscoveryForSave, String) -> Unit)? = null,
    onViewSavedCollection: (() -> Unit)? = null,
    onCheckProposalSave: (() -> Unit)? = null,
    onRetryProposalSave: (() -> Unit)? = null,
    onReviewCompletedSave: (() -> Unit)? = null,
): PhoneSearchPresentation {
    val jobs = rememberCoroutineScope()
    val fallback = remember(shell, repository, retainedController) { if (shell == null && retainedController == null) repository?.let { PhoneSearchController(jobs, it, reviewedDiscovery = true) } else null }
    DisposableEffect(fallback) { onDispose { fallback?.close() } }
    val owner = retainedController ?: shell?.retainedSearch ?: fallback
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
    LaunchedEffect(owner, captured, authority) {
        if (captured != null) {
            delay(authority.remainingValidityMillis().coerceAtLeast(1L))
            if (liveBinding == captured && !ContentAccessAuthority.isCurrent(scope)) owner?.invalidate()
        }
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
    val viewportKey = "${display.identityKey}:${display.resultTab.name}"
    val list = remember(shell, retainedList, viewportKey, scope.authorizationEpoch) {
        val saved = shell?.viewport(viewportKey)
        retainedList?.invoke(viewportKey) ?: LazyListState(saved?.index ?: 0, saved?.offset ?: 0)
    }
    val saved = remember(shell, list, display.generation) { shell?.viewport(viewportKey) }
    var restored by remember(list, display.generation) { mutableStateOf(saved == null) }
    LaunchedEffect(list, display.identityKey, display.generation, display.phase, demand, visible) {
        if (!visible || !admitted || display.phase != PhoneSearchPhase.Ready || restored) return@LaunchedEffect
        snapshotFlow { list.layoutInfo }.first { info -> info.totalItemsCount > 0 &&
            (display.rows.isEmpty() || info.visibleItemsInfo.any { it.key.toString() in demand.indexByKey }) }
        val info = list.layoutInfo
        val firstRow = info.visibleItemsInfo.firstOrNull { it.key.toString() in demand.indexByKey }
        val leading = firstRow?.let { it.index - demand.indexByKey.getValue(it.key.toString()) }
        val stable = saved?.itemId?.let(demand.indexByKey::get)?.let { ordinal -> leading?.plus(ordinal) }
        list.scrollToItem((stable ?: saved?.index ?: 0).coerceIn(0, info.totalItemsCount - 1), saved?.offset ?: 0)
        restored = true
    }
    LaunchedEffect(shell, list, display.identityKey, display.generation, display.phase, restored, visible, demand) {
        if (!visible || !admitted || display.phase != PhoneSearchPhase.Ready || !restored) return@LaunchedEffect
        snapshotFlow {
            val info = list.layoutInfo
            val first = info.visibleItemsInfo.firstOrNull { it.index == list.firstVisibleItemIndex }
            if (first == null || (first.key.toString() !in demand.indexByKey && !first.key.toString().startsWith("search:"))) null else
                PhoneViewport(viewportKey, first.key.toString(), list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset)
        }.collectLatest { anchor -> if (anchor != null && liveBinding == captured && liveView()) shell?.recordViewport(anchor) }
    }
    val liveSelectionVisit by rememberUpdatedState(selectionVisitKey)
    fun bound() = captured != null && liveBinding == captured && owner?.isBound(captured) == true && ContentAccessAuthority.isCurrent(scope) && liveView()
    fun action() = bound() && owner?.accepts(display.identityKey, display.generation) == true
    fun reviewAction() = action() && !liveSaveState.busy
    fun discoveryRow(key: String) = owner?.row(key)?.sourceId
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
            if (onSelectSource != null) onSelectSource(it) else liveOpen(it.target)
        } },
        onVisibleRows = { keys -> if (action()) visibleRows = keys.take(PhoneSearchArtworkDemand.MAX_KEYS).filter { it in demand.indexByKey }.distinct() },
        onSelectDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.toggleSelection(it) } },
        onKeepDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.toggleKeep(it) } },
        onExcludeDiscovery = { key -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.exclude(it) } },
        onReconsiderDiscovery = { id -> if (reviewAction()) owner?.review?.reconsider(id) },
        onRefineDiscovery = { key -> if (reviewAction()) {
            if (key == null) owner?.review?.refine() else discoveryRow(key)?.let { owner?.review?.refine(DiscoveryRefinementTarget.Title(it)) }
        } },
        onRefineQuality = { key, quality -> if (reviewAction()) discoveryRow(key)?.let { owner?.review?.refine(DiscoveryRefinementTarget.Quality(it, quality)) } },
        onRefinementText = { if (reviewAction()) owner?.review?.editDraft(it) },
        onRefinementScope = { if (reviewAction()) owner?.review?.draftScope(it) },
        onReviewRefinement = { if (reviewAction()) owner?.review?.reviewDraft() },
        onCancelRefinement = { if (reviewAction()) owner?.review?.cancelDraft() },
        onContinueRefinement = { if (online && reviewAction()) owner?.review?.continueRefinement() },
        onContinueEvaluation = { if (online && reviewAction()) owner?.review?.continueRefinement(evaluation = true) },
        onReviewSave = { if (reviewAction()) owner?.review?.reviewSave() },
        onSaveTitle = { if (reviewAction()) owner?.review?.saveTitle(it) },
        onSavePin = { if (reviewAction()) owner?.review?.toggleSavePin(it) },
        onCancelSave = { if (reviewAction()) owner?.review?.closeSave() },
        onSaveProposal = { if (online && reviewAction() && liveSaveState.canSubmit) owner?.review?.state?.value?.let { review ->
            review.saveReview()?.let { capture -> review.record?.saveTitle?.let { title -> liveSave?.invoke(review.visitId, capture, title) } }
        } },
        onCheckDiscovery = { if (online && action()) owner?.review?.check() },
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
    return PhoneSearchPresentation(display, callbacks, list, artwork, proposalSave)
}
