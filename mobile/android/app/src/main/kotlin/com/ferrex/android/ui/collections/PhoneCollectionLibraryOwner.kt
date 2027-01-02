package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.*
import com.ferrex.android.ui.components.RereadAfterOutage
import com.ferrex.android.ui.home.PhoneBrowseQueryBinding
import com.ferrex.android.ui.home.rememberPhoneBrowseQuery
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import java.util.UUID

/** Composed once in the admitted root, including while Details/Play hides the Library leaf. */
internal class PhoneCollectionLibraryBinding(
    val authoring: CollectionAuthoringState,
    val view: CollectionLibraryView?,
    val projectionMessage: String?,
    val library: LibraryInfo?,
    val query: PhoneBrowseQueryBinding,
    val editorOpen: Boolean,
    val editorCallbacks: LibraryBrowseControlsCallbacks,
    val onOpenEditor: () -> Unit,
    val queryChanged: Boolean,
    val querySaveMessage: String?,
    val canSaveQuery: Boolean,
    val savingQuery: Boolean,
    val onSaveQuery: () -> Unit,
    val membersEditing: Boolean,
    val canEditMembers: Boolean,
    val canSaveMembers: Boolean,
    val onEditMembers: () -> Unit,
    val onCancelMembers: () -> Unit,
    val onSaveMembers: () -> Unit,
    val onReload: () -> Unit,
    val onCheckSavedResult: () -> Unit,
    val onResolvePending: () -> Unit,
    val artwork: PhoneCollectionArtworkEntry? = null,
    val memberSelection: PhoneCollectionMemberSelection? = null,
    val collectionId: String? = null,
    val ownedSummary: CollectionSummary? = null,
)

/** Retained authoring data is not an invitation to open artwork outside its originating inspection. */
internal class PhoneCollectionArtworkEntry(
    val definition: CollectionAuthoringDefinitionState,
    private val current: () -> Boolean,
) {
    fun open(openArtwork: () -> Unit) { if (current()) openArtwork() }
}

internal fun phoneCollectionArtworkEntry(
    binding: CollectionAuthoringBinding?,
    collectionId: String?,
    rendered: CollectionAuthoringState,
    current: () -> CollectionAuthoringState?,
    authorityCurrent: () -> Boolean,
    viewCurrent: () -> Boolean,
): PhoneCollectionArtworkEntry? {
    val definition = rendered.definition?.takeIf { it.collection_id == collectionId } ?: return null
    if (binding == null || rendered.binding != binding) return null
    // Keep the supplied visit predicate, not rememberUpdatedState's later inspection.
    fun admitted() = current()?.takeIf {
        viewCurrent() && authorityCurrent() && it.binding == binding &&
            it.generation == rendered.generation && it.definition == definition
    }
    if (admitted() == null) return null
    return PhoneCollectionArtworkEntry(definition) {
        admitted()?.let { !it.busy && !it.storageBlocked && it.pending == null && !it.draftNeedsReload } == true
    }
}

@Composable
internal fun rememberPhoneCollectionLibrary(
    controller: CollectionAuthoringController?,
    binding: CollectionAuthoringBinding?,
    collectionId: String?,
    transport: LibraryIndexTransport?,
    resolver: CollectionOccurrenceResolver?,
    libraries: List<LibraryInfo>,
    movieLibraries: List<CachedMovieLibrary>,
    seriesLibraries: List<CachedSeriesLibrary>,
    cacheScope: ServerCacheScope?,
    backdropSize: BackdropImageSize?,
    online: Boolean,
    visible: Boolean,
    viewCurrent: () -> Boolean,
    onConfirmed: (String) -> Unit,
    allowMemberEditing: Boolean = false,
    authoringAvailable: Boolean = true,
    ownedSummary: CollectionSummary? = null,
): PhoneCollectionLibraryBinding {
    val empty = remember { mutableStateOf(CollectionAuthoringState()) }
    val observed by controller?.state?.collectAsState() ?: empty
    val state = (observed.takeIf { authoringAvailable && it.binding == binding } ?: CollectionAuthoringState()).forCollection(collectionId)
    val definition = state.definition?.takeIf { it.collection_id == collectionId }
    val projection = remember(definition, binding) {
        if (definition == null || binding == null) null else definition.libraryView(binding)
    }
    val view = (projection as? CollectionLibraryProjection.Supported)?.view
    val library = libraries.firstOrNull { it.id == view?.libraryId &&
        (it.kind == LibraryKind.Movies && view.mediaType == BrowseMediaType.Movie ||
            it.kind == LibraryKind.Series && view.mediaType == BrowseMediaType.Series) }
    val liveCurrent by rememberUpdatedState(viewCurrent)
    val liveConfirmed by rememberUpdatedState(onConfirmed)
    val scope = rememberCoroutineScope()
    var saving by remember(binding, collectionId) { mutableStateOf(false) }
    // Sibling movable groups can have equal scope data while an inspection is unresolved/closed.
    // Keep their saveable roles distinct so registration order cannot swap Boolean/String values.
    var editorVisit by key("collection-library-editor-visit", binding, collectionId) { rememberSaveable { mutableStateOf<String?>(null) } }
    var membersEditing by key("collection-library-members-editing", binding, collectionId, definition?.definition_revision) { rememberSaveable { mutableStateOf(false) } }
    val receipt = state.lastReceipt?.takeIf { it.collection_id == collectionId }
    // GET only. Wait for the existing actor instead of losing a changed inspection while it is busy.
    LaunchedEffect(controller, binding, collectionId, receipt?.operation_id, authoringAvailable) {
        if (!authoringAvailable || controller == null || binding == null || collectionId == null) return@LaunchedEffect
        controller.state.first { !it.busy || it.binding != binding }
        if (controller.state.value.binding != binding) return@LaunchedEffect
        val retained = controller.state.value
        // Recreating the view must not replace a staged edit plan with a fresh GET.
        val sameDefinition = retained.definition?.collection_id == collectionId
        val sameReceipt = receipt == null || retained.draft != null
        if(!sameDefinition || !sameReceipt || retained.draftNeedsReload) controller.open(collectionId)?.join()
        if (receipt != null && controller.state.value.binding == binding) liveConfirmed(collectionId)
    }
    RereadAfterOutage { if (collectionId != null && definition == null && state.readNotice != null) controller?.open(collectionId) }
    val query = key("collection-library-query", binding, view?.viewportKey, view?.definitionRevision) {
        var encodedSelection by rememberSaveable { mutableStateOf<String?>(null) }
        val selection = encodedSelection?.let(::decodeCollectionSelection) ?: view?.query?.let { LibraryBrowseSelection(applied = it, draft = it) } ?: LibraryBrowseSelection()
        rememberPhoneBrowseQuery(transport, resolver, binding?.index.takeIf { view != null }, library, selection,
            movieLibraries.firstOrNull { it.library.id == library?.id }, seriesLibraries.firstOrNull { it.library.id == library?.id },
            cacheScope, backdropSize, online, visible && view != null) { captured, info, next ->
            if (captured == binding?.index && info.id == view?.libraryId) encodedSelection = encodeCollectionSelection(next)
        }
    }
    val renderedVisit = editorVisit
    fun authorityCurrent() = authoringAvailable && binding != null && controller?.state?.value?.binding == binding &&
        transport?.isCurrent(binding.index) == true
    fun pendingCurrent() = authorityCurrent() && controller?.state?.value?.let {
        it.generation == state.generation && it.pending == state.pending && !it.busy && !it.storageBlocked
    } == true
    fun editableCurrent() = authorityCurrent() && liveCurrent() && !saving &&
        controller?.state?.value?.let { !it.busy && !it.storageBlocked && it.pending == null && !it.draftNeedsReload && it.definition == definition } == true
    fun queryCurrent() = editableCurrent() && library != null && query.controls?.isBound(binding!!.index, library.id) == true
    fun editorCurrent() = editorVisit != null && editorVisit == renderedVisit && queryCurrent()
    fun cancelEditor() {
        if (editorVisit != renderedVisit) return
        if (queryCurrent()) scope.launch(start = CoroutineStart.UNDISPATCHED) { query.controls?.cancelDraft() }
        editorVisit = null
    }
    val callbacks = LibraryBrowseControlsCallbacks(
        onDraftChange = { next -> if (editorCurrent() && query.controls?.state?.value?.draft == query.state.draft) query.controls?.editDraft(next) },
        onInput = { input -> if (editorCurrent()) query.controls?.editInput(input) },
        onApply = {
            if (editorCurrent() && query.state.canApply) scope.launch(start = CoroutineStart.UNDISPATCHED) {
                val controls = query.controls ?: return@launch
                val requested = controls.state.value.selection
                if (!controls.state.value.canApply) return@launch
                controls.apply()
                val accepted = controls.state.value
                if (editorCurrent() && accepted.order?.let { controls.admitted(it) && it.query == requested.draft } == true &&
                    !accepted.draftDiffers && accepted.selection.inputs == requested.inputs) editorVisit = null
            }
        }, onCancel = ::cancelEditor,
        onClearFilters = { if (editorCurrent()) query.controls?.clearFilters() },
    )
    val order = query.admittedOrder
    val queryChanged = view != null && order != null && order.query != view.query
    val querySaveMessage = when {
        queryChanged && collectionTitleError(view!!.title) != null -> collectionTitleError(view.title)
        queryChanged && state.capabilities?.supports(order!!.query, view!!.mediaType) != true -> "This server cannot save these Library controls"
        else -> null
    }
    val canSaveQuery = queryChanged && definition != null && querySaveMessage == null &&
        !query.state.draftDiffers && editorVisit == null && editableCurrent() && query.controls?.admitted(order) == true
    val memberDraft = (state.draft as? CollectionAuthoringDraft.Members)?.takeIf { it.plan.snapshot.state == definition }
    val memberSelection = if (allowMemberEditing && membersEditing && memberDraft != null)
        rememberPhoneCollectionMemberSelection(binding, state, { controller?.state?.value },
            { membersEditing && editableCurrent() }) else null
    val memberDirty = memberDraft?.plan?.let { it.title != it.snapshot.state.title || it.removedKeys.isNotEmpty() ||
        it.additions.isNotEmpty() || it.orderKeys != it.snapshot.items.map { item -> item.item_key } } == true
    return PhoneCollectionLibraryBinding(state, view,
        (projection as? CollectionLibraryProjection.Unavailable)?.message?.takeIf { memberDraft == null }, library, query,
        editorVisit != null, callbacks,
        { if (queryCurrent()) editorVisit = UUID.randomUUID().toString() }, queryChanged, querySaveMessage, canSaveQuery, saving,
        onSaveQuery = {
            if (canSaveQuery && queryCurrent() && controller != null && binding != null &&
                query.controls?.state?.value?.let { it.order === order && !it.draftDiffers && it.applied == order.query } == true) {
                val captured = runCatching { CollectionBrowseCapture(binding, order) }.getOrNull()
                if (captured != null) {
                    saving = true
                    scope.launch {
                        try {
                            controller.beginBrowse(captured, view.title, definition)?.join()
                            val live = controller.state.value
                            val draft = live.draft as? CollectionAuthoringDraft.Browse
                            // A changed route/order/definition cannot turn an earlier preview into a write.
                            if (authorityCurrent() && liveCurrent() && query.controls?.admitted(order) == true &&
                                query.controls.state.value.let { it.order === order && !it.draftDiffers && it.applied == order.query } && live.definition == definition && draft?.capture == captured &&
                                draft.base == definition && !live.busy && live.pending == null && !live.draftNeedsReload)
                                controller.save(draft.id)?.join()
                        } finally { saving = false }
                    }
                }
            }
        }, allowMemberEditing && membersEditing && memberDraft != null, allowMemberEditing && memberDraft != null && editableCurrent(), memberDirty && state.canSave && editableCurrent(),
        { if (allowMemberEditing && memberDraft != null && editableCurrent()) membersEditing = true },
        { if (memberDraft != null && authorityCurrent() && liveCurrent()) {
            membersEditing = false
            if (controller?.state?.value?.let { !it.busy && it.pending == null && !it.storageBlocked } == true)
                controller.open(memberDraft.plan.snapshot.state.collection_id)
        } },
        { if (membersEditing && memberDirty && editableCurrent() && memberDraft != null) controller?.save(memberDraft.id) },
        { if (authorityCurrent() && collectionId != null && !state.busy) controller?.open(collectionId) },
        { if (pendingCurrent()) controller?.checkPending() },
        { if (pendingCurrent()) {
            when (state.pendingProtocol) {
                CollectionAuthoringProtocol.ProposalCreation -> if (state.canRetryPendingProposal) controller?.retryPendingProposal()
                CollectionAuthoringProtocol.BrowseEdit -> if (state.capabilities?.terminal_operation_resolution_v1 == true) controller?.resolvePending()
                null -> Unit
            }
        } },
        artwork = phoneCollectionArtworkEntry(binding, collectionId, state, { controller?.state?.value },
            { authorityCurrent() && !saving }, viewCurrent),
        memberSelection = memberSelection,
        collectionId = collectionId,
        ownedSummary = ownedSummary?.takeIf { it.identity.id == collectionId && authoringAvailable },
    )
}
