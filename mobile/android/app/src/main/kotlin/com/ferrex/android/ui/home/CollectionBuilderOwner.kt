package com.ferrex.android.ui.home

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import coil.ImageLoader
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.navigation.PhoneShellViewModel
import com.ferrex.android.ui.search.PhoneDiscoveryCollectionSaveState
import com.ferrex.android.ui.search.PhoneSearchPresentation
import kotlinx.coroutines.launch

/** One collection actor owns submissions on both phone and TV. The builder
 * can prepare a reviewed selection and observe or explicitly retry its receipt.
 * The shell search query, tab and results never cross this boundary.
 */
@Composable
internal fun rememberCollectionBuilderPresentation(
    controller: PhoneSearchController?,
    scope: ServerCacheScope,
    collectionAuthoringBinding: CollectionAuthoringBinding?,
    collectionAuthoringController: CollectionAuthoringController?,
    collectionSaveController: CollectionSaveController?,
    imageRepository: ImageRepository?,
    imageLoader: ImageLoader?,
    visible: Boolean,
    online: Boolean,
    viewCurrent: () -> Boolean,
    onOpenResult: (SearchDetailTarget) -> Unit,
    inspectCollection: (String, String) -> Unit,
    shell: PhoneShellViewModel? = null,
    retainedList: ((String) -> LazyListState)? = null,
    directoryVisible: Boolean = false,
): PhoneSearchPresentation = key(scope.directoryName, collectionAuthoringBinding?.authority?.userId) {
    val coroutineScope = rememberCoroutineScope()
    var idea by rememberSaveable { mutableStateOf("") }
    var tab by rememberSaveable { mutableStateOf(PhoneSearchResultTab.Movies.name) }
    val emptyDiscoveryActor = remember { mutableStateOf(CollectionAuthoringState()) }
    val discoveryActor by collectionAuthoringController?.state?.collectAsState() ?: emptyDiscoveryActor
    val emptyDiscoveryReview = remember { mutableStateOf(DiscoveryReviewState()) }
    val discoveryReview by controller?.review?.state?.collectAsState() ?: emptyDiscoveryReview
    val liveView by rememberUpdatedState(viewCurrent)
    fun discoverySaveViewCurrent() = liveView() && collectionAuthoringBinding != null &&
        collectionAuthoringController?.state?.value?.binding == collectionAuthoringBinding
    val acceptedDiscoverySave = collectionAuthoringBinding?.let { discoveryReview.acceptedCollectionResult(discoveryActor, it) }
    val completedDiscoverySave = collectionAuthoringBinding?.let { discoveryReview.completedCollectionResult(discoveryActor, it) }
        ?.takeIf { discoveryReview.record?.query == idea.trim() }
    val discoverySavePending = discoveryActor.pendingProtocol == CollectionAuthoringProtocol.ProposalCreation
    var discoveryCheckedPending by remember(collectionAuthoringBinding) { mutableStateOf<String?>(null) }
    val discoverySaveState = PhoneDiscoveryCollectionSaveState(
        canSubmit = online && discoverySaveViewCurrent() && collectionAuthoringBinding?.let { discoveryReview.canSubmitCollection(discoveryActor, it) } == true,
        busy = discoveryActor.busy || discoverySavePending,
        message = when {
            discoveryActor.storageBlocked -> "Collection recovery could not be saved. Reopen the app before continuing."
            discoverySavePending -> discoveryActor.message ?: "Save unconfirmed. Check the result before trying again."
            completedDiscoverySave != null -> when {
                !completedDiscoverySave.receipt.collection_available -> "Saved. This collection is no longer available."
                acceptedDiscoverySave != null -> "Collection saved."
                else -> "Already saved. Review the result to continue."
            }
            discoveryActor.pending != null || discoveryActor.draft != null -> "Finish your current collection change before saving this draft."
            else -> null
        },
        canViewCollection = completedDiscoverySave != null && acceptedDiscoverySave?.receipt?.collection_available == true && discoverySaveViewCurrent(),
        canCheckPending = discoverySavePending && !discoveryActor.busy && !discoveryActor.storageBlocked && discoveryActor.binding == collectionAuthoringBinding,
        canRetryPending = discoveryActor.canRetryPendingProposal && discoveryActor.binding == collectionAuthoringBinding &&
            discoveryCheckedPending == discoveryActor.pending?.command?.operation,
        completed = completedDiscoverySave != null,
        canReviewCompleted = completedDiscoverySave?.receipt?.collection_available == true && acceptedDiscoverySave == null && discoverySaveViewCurrent(),
    )
    // A reattached pending operation always needs its status / cancel actions.
    // Finished work stays available through an explicit resume affordance.
    LaunchedEffect(discoveryReview.visitId, discoveryReview.pending, discoverySavePending, discoveryReview.record?.current?.requestId) {
        if ((discoveryReview.pending || discoverySavePending) &&
            (idea.trim() != discoveryReview.record?.query || controller?.state?.value?.mode != PhoneSearchMode.Discovery)) {
            controller?.resumeReviewedDiscovery()?.let { idea = it }
        }
    }
    // Do not read a previous draft on launch or when opening Search. A
    // refusal can require the whole session to revalidate its grant. Once
    // Collections has attached, keep following this run across details and tabs.
    val route = collectionAuthoringBinding?.index?.route?.takeIf {
        (online && (visible || directoryVisible)) || controller?.isBound(PhoneSearchBinding(scope, it)) == true
    }
    rememberPhoneSearchPresentation(
        shell = shell, repository = null, scope = scope, binding = route,
        query = idea, resultTab = PhoneSearchResultTab.valueOf(tab), visible = visible, online = online,
        imageRepository = imageRepository, imageLoader = imageLoader,
        viewCurrent = viewCurrent, onQuery = { idea = it }, onTab = { tab = it.name },
        onOpenResult = onOpenResult, retainedController = controller, retainedList = retainedList,
        buildCollections = true,
        proposalSave = discoverySaveState,
        onSaveProposal = { visitId, reviewed, title ->
            val live = controller?.review?.state?.value
            val actor = collectionAuthoringController?.state?.value
            val expected = collectionAuthoringBinding
            if (discoverySaveViewCurrent() && live?.visitId == visitId && live.saveReview() == reviewed &&
                live.record?.saveTitle == title && actor != null && actor.generation == discoveryActor.generation && expected != null &&
                live.canSubmitCollection(actor, expected)) {
                live.collectionCapture(expected)?.let { collectionAuthoringController?.saveProposal(it) }
            }
        },
        onViewSavedCollection = {
            val live = controller?.review?.state?.value
            val actor = collectionAuthoringController?.state?.value
            val expected = collectionAuthoringBinding
            val accepted = if (live != null && actor != null && expected != null) live.acceptedCollectionResult(actor, expected) else null
            if (discoverySaveViewCurrent() && accepted != null && accepted == acceptedDiscoverySave && accepted.receipt.collection_available) {
                collectionSaveController?.loadDirectory()
                inspectCollection(accepted.receipt.collection_id, live?.completedCollectionTitle(accepted) ?: "Saved collection")
            }
        },
        onCheckProposalSave = {
            val actor = collectionAuthoringController?.state?.value
            if (discoverySaveViewCurrent() && actor?.binding == collectionAuthoringBinding && actor?.generation == discoveryActor.generation &&
                actor?.pending == discoveryActor.pending && actor?.pendingProtocol == CollectionAuthoringProtocol.ProposalCreation) {
                val original = actor.pending
                val generation = actor.generation
                val recovery = collectionAuthoringBinding?.let { binding ->
                    controller?.review?.state?.value?.prepareCollectionRecoveryCheck(actor, binding)
                }
                collectionAuthoringController?.checkPending()?.let { check -> coroutineScope.launch {
                    check.join()
                    val after = collectionAuthoringController.state.value
                    if (discoverySaveViewCurrent() && after.binding == collectionAuthoringBinding && after.generation == generation && !after.busy && !after.storageBlocked) {
                        if (after.pending == original) discoveryCheckedPending = original?.command?.operation
                        else recovery?.confirmed(after)?.let { controller?.review?.acceptCollectionRecovery(it) }
                    }
                } }
            }
        },
        onRetryProposalSave = {
            val actor = collectionAuthoringController?.state?.value
            if (discoverySaveViewCurrent() && actor?.binding == collectionAuthoringBinding && actor?.generation == discoveryActor.generation &&
                actor?.pending == discoveryActor.pending && actor?.canRetryPendingProposal == true &&
                discoveryCheckedPending == actor.pending?.command?.operation) {
                discoveryCheckedPending = null
                collectionAuthoringController?.retryPendingProposal()
            }
        },
        onReviewCompletedSave = {
            val reviewOwner = controller?.review
            val live = reviewOwner?.state?.value
            val actor = collectionAuthoringController?.state?.value
            val expected = collectionAuthoringBinding
            if (discoverySaveViewCurrent() && live != null && actor != null && expected != null && actor.generation == discoveryActor.generation &&
                live.completedCollectionResult(actor, expected) == completedDiscoverySave)
                live.acknowledgeCompletedCollection(actor, expected)?.let { reviewOwner.acceptCollectionRecovery(it) }
        },
    )
}

internal val PhoneSearchPresentation.builderLabel: String get() = when {
    proposalSave.canCheckPending -> "Check collection save"
    proposalSave.completed -> "Collection saved"
    state.review?.stalled == true -> "Check draft"
    state.review?.pending == true -> "View draft progress"
    state.resumeOnEntry || state.mode == PhoneSearchMode.Discovery && state.review?.record?.current != null -> "Resume draft"
    state.query.isNotBlank() -> "Resume idea"
    else -> "Build a collection"
}

internal val PhoneSearchPresentation.builderSummary: String get() = when {
    proposalSave.canCheckPending -> "Check whether the server saved your picks."
    proposalSave.completed -> "Start another draft or view the saved collection."
    state.review?.stalled == true -> "Check the original request or set it aside for later."
    state.review?.pending == true -> state.review.progress?.let { "${it.state} · ${it.total}" } ?: "Preparing your draft…"
    state.query.isNotBlank() -> state.query.trim()
    state.resumeOnEntry && state.review?.record?.current != null -> state.review.record.query
    else -> "Describe an idea, review the picks and save your favorites."
}
