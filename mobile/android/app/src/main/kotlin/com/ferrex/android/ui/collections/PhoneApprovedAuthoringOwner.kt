package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.listSaver
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.search.SearchResultRow
import com.ferrex.android.ui.home.*
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.launch
import java.util.UUID

/** Foundation adapts these ports to its one fenced Home actor, not another mutation owner. */
internal data class PhoneHomeActorPorts(
    val begin: () -> Deferred<HomeActionResult>,
    val edit: (String, List<HomePreference>) -> Deferred<HomeActionResult>,
    val save: (String, List<HomePreference>, HomeSuggestionAction?, Long, String) -> Deferred<HomeActionResult>,
    val discard: (String) -> Deferred<HomeActionResult>,
    val copy: (String, String, String) -> Deferred<HomeActionResult>,
    val recover: (String) -> Deferred<HomeActionResult>,
    val detach: (String, Long, String) -> Deferred<HomeActionResult>,
)
internal data class PhoneNameSheetState(val heading: String, val title: String, val error: String?, val canEdit: Boolean,
    val canConfirm: Boolean, val message: String?, val confirmLabel: String, val change: (String) -> Unit,
    val confirm: () -> Unit, val cancel: () -> Unit, val canCancel: Boolean = true, val visitId: String? = null)
internal class PhoneApprovedAuthoringBinding(
    val homeRecovery: PhoneHomeRecoveryBinding?,
    val home: PhoneHomeManagementBinding?, val choosingHome: Boolean, val name: PhoneNameSheetState?,
    val adding: Boolean, val addVisitKey: String?, val modalVisible: Boolean,
    val openHome: (Boolean) -> Unit, val chooseHomeRows: () -> Unit, val skipHome: () -> Unit,
    val copyHomeRow: (HomeRow) -> Unit, val createBrowse: () -> Unit, val renameMembers: () -> Unit,
    val startAdd: () -> Unit, val cancelAdd: () -> Unit, val selectAdd: (SearchResultRow.Resolved) -> Unit,
    val closeHome: () -> Unit, val leaveHome: () -> Unit,
    val homeNeedsReload: Boolean, val reloadHome: () -> Unit,
    val canChangeHomeCollectionRows: Boolean, val addHomeCollection: (() -> Unit) -> Unit, val removeHomeCollection: (HomeRow) -> Unit,
    val stagedTitles: Map<CollectionMediaId, SearchResultRow.Resolved>,
)
private data class HomeEditorVisit(val id: String, val choosing: Boolean, val fromManagement: Boolean)
private data class HomeCopyVisit(val id: String, val home: HomeResponse, val row: HomeRow)
private data class CollectionNameVisit(val id: String, val origin: CollectionAuthoringDraft, val create: Boolean,
    val pendingOperation: String? = null, val savedTitle: String? = null)
private data class CollectionAddVisit(val id: String, val snapshot: CollectionEditableSnapshot)

/** Retained Root presentation visits. All reads/writes delegate existing admitted controllers/ports. */
@Composable
internal fun rememberPhoneApprovedAuthoring(
    controller: CollectionAuthoringController?, binding: CollectionAuthoringBinding?,
    collectionFeature: PhoneCollectionLibraryBinding, homeState: HomeState, homePorts: PhoneHomeActorPorts?,
    currentHome: () -> HomeState?, current: () -> Boolean,
    browseOrder: ResolvedLibraryQueryIndex?, browseAdmitted: (ResolvedLibraryQueryIndex) -> Boolean,
    selectionCurrent: (SearchResultRow.Resolved) -> Boolean,
    onSavedCollection: (String, String) -> Unit,
): PhoneApprovedAuthoringBinding {
    val scope = rememberCoroutineScope()
    // Presentation restores only onto the exact draft still owned by the admitted Home actor.
    // Neither saved preferences nor a replacement draft are reconstructed from UI state.
    val homeVisitSaver = listSaver<HomeEditorVisit?, String>(save = { visit ->
        val draft = currentHome()?.draft
        if (visit == null || draft == null || binding == null || !current()) emptyList()
        else listOf(visit.id, draft.id, visit.choosing.toString(), visit.fromManagement.toString())
    }, restore = { saved ->
        if (saved.size != 4 || binding == null || !current() || currentHome()?.draft?.id != saved[1]) null
        else HomeEditorVisit(saved[0], saved[2].toBoolean(), saved[3].toBoolean())
    })
    var homeVisit by key(binding) { rememberSaveable(stateSaver = homeVisitSaver) { mutableStateOf<HomeEditorVisit?>(null) } }
    var homeRecoveryBusy by remember(binding) { mutableStateOf(false) }
    var copyPendingOperation by remember(binding) { mutableStateOf<String?>(null) }
    var homeActionMessage by remember(binding) { mutableStateOf<String?>(null) }
    var homeSourceSaving by remember(binding) { mutableStateOf(false) }
    // Save only visit/draft identities. Restore against the retained, authority-bound controller.
    val nameSaver = listSaver<CollectionNameVisit?, String>(save = { visit ->
        visit?.let { value ->
            // Typing a new collection name rotates the actor's draft ID. Retain the
            // current ID only while it still belongs to this exact naming subject.
            controller?.state?.value?.takeIf { it.binding == binding }?.draft?.takeIf { it.sameNameSubject(value.origin) }?.let {
                listOf(value.id, it.id, value.create.toString(), value.pendingOperation.orEmpty(), value.savedTitle.orEmpty())
            }
        } ?: emptyList()
    }, restore = { saved ->
        if (saved.size != 5 || controller?.state?.value?.binding != binding) null else
            controller?.state?.value?.draft?.takeIf { it.id == saved[1] }?.let {
                CollectionNameVisit(saved[0], it, saved[2].toBoolean(), saved[3].ifEmpty { null }, saved[4].ifEmpty { null })
            }
    })
    var nameVisit by key(binding) { rememberSaveable(stateSaver = nameSaver) { mutableStateOf<CollectionNameVisit?>(null) } }
    var copyVisit by remember(binding) { mutableStateOf<HomeCopyVisit?>(null) }
    var copyTitle by remember(binding) { mutableStateOf("") }
    var copySaving by remember(binding) { mutableStateOf(false) }
    var renameTitle by key(binding) { rememberSaveable { mutableStateOf("") } }
    var creatingVisit by remember(binding) { mutableStateOf<String?>(null) }
    var creatingMessage by remember(binding) { mutableStateOf<String?>(null) }
    val addSaver = listSaver<CollectionAddVisit?, String>(save = { visit ->
        visit?.let { listOf(it.id, it.snapshot.state.collection_id, it.snapshot.state.definition_revision.toString(), it.snapshot.observation.ordered_membership_hash) } ?: emptyList()
    }, restore = { saved ->
        if (saved.size != 4 || controller?.state?.value?.binding != binding) null else
            (controller?.state?.value?.draft as? CollectionAuthoringDraft.Members)?.plan?.snapshot?.takeIf {
                it.state.collection_id == saved[1] && it.state.definition_revision.toString() == saved[2] && it.observation.ordered_membership_hash == saved[3]
            }?.let { CollectionAddVisit(saved[0], it) }
    })
    var addVisit by key(binding) { rememberSaveable(stateSaver = addSaver) { mutableStateOf<CollectionAddVisit?>(null) } }
    var staged by remember(binding, collectionFeature.authoring.definition?.collection_id) { mutableStateOf<Map<CollectionMediaId, SearchResultRow.Resolved>>(emptyMap()) }
    val empty = remember { mutableStateOf(CollectionAuthoringState()) }
    val authoring by controller?.state?.collectAsState() ?: empty
    fun active() = current() && binding != null && controller?.state?.value?.binding == binding
    val homeToken = homeVisit?.id
    val choosing = homeVisit?.choosing == true
    val homeOrigin = homeState.home
    val homeDraft = homeState.draft
    val unchangedHome = homeOrigin != null && homeDraft != null &&
        homeDraft.rows.sortedBy { it.position } == homeOrigin.rows.map { it.preference() }.sortedBy { it.position }
    val homeNeedsReload = homeDraft?.let { it.staleBase || homeOrigin == null || it.baseRevision != homeOrigin.layout_revision || it.baseCatalogRevision != homeOrigin.catalog_revision } == true
    fun closeHome() { if (homeVisit?.id == homeToken) { homeVisit = null } }
    fun dismissHome() {
        if (homeVisit?.id != homeToken) return
        if (homeDraft == null || homePorts == null) { closeHome(); return }
        scope.launch {
            if (current() && homeVisit?.id == homeToken && homePorts.discard(homeDraft.id).await() == HomeActionResult.Done && homeVisit?.id == homeToken) closeHome()
        }
    }
    fun backHome() {
        if (homeVisit?.id != homeToken) return
        if (choosing && homeVisit?.fromManagement == true) {
            // Choose rows edits the same draft as its Manage Home parent.
            // Returning to that parent must not discard staged row changes.
            homeVisit = homeVisit?.copy(choosing = false, fromManagement = false)
        } else dismissHome()
    }
    val recovery = phoneHomeRecoveryBinding(homeState, currentHome, current, homeRecoveryBusy) { operation ->
        if (!homeRecoveryBusy && current() && currentHome()?.recovery?.operation == operation && homePorts != null) {
            val pending = homeState.recovery
            homeRecoveryBusy = true
            scope.launch { try {
                val result = homePorts.recover(operation).await()
                if (current() && homeVisit?.id == homeToken && result == HomeActionResult.Done && pending?.kind == HomeCommandKind.Layout) closeHome()
                if (result is HomeActionResult.Rejected) homeActionMessage = result.reason
                if (result is HomeActionResult.RecoveryRequired) homeActionMessage = result.reason
            } finally { homeRecoveryBusy = false } }
        }
    }
    val home = if (homeToken != null && homePorts != null) phoneHomeManagementBinding(homeState, currentHome,
        { current() && homeVisit?.id == homeToken },
        edit = { id, rows -> scope.launch { if (homeVisit?.id == homeToken && current()) homePorts.edit(id, rows).await() } },
        save = { id, rows, action -> scope.launch {
            if (homeVisit?.id == homeToken && current() && homeOrigin != null) {
                val result = homePorts.save(id, rows, action, homeOrigin.layout_revision, homeOrigin.catalog_revision).await()
                if (homeVisit?.id == homeToken) when (result) {
                    HomeActionResult.Done -> closeHome()
                    is HomeActionResult.Rejected -> homeActionMessage = result.reason
                    is HomeActionResult.RecoveryRequired -> homeActionMessage = result.reason
                }
            }
        } },
        cancel = { id -> scope.launch { if (homeVisit?.id == homeToken && current()) { homePorts.discard(id).await(); closeHome() } } }).let { it.copy(visitId = homeToken, canEdit = it.canEdit && !homeNeedsReload && !homeSourceSaving,
            message = homeActionMessage ?: if (homeNeedsReload) "Home changed; reload choices" else it.message, onCancel = ::backHome) } else null
    val capturedName = nameVisit
    fun nameSourceCurrent() = (capturedName?.origin as? CollectionAuthoringDraft.Browse)?.let {
        browseAdmitted(it.capture.order)
    } ?: true
    val named = if (capturedName != null) rememberPhoneCollectionNameBinding(controller, binding, capturedName.origin,
        { active() && nameVisit?.id == capturedName.id && nameSourceCurrent() },
        confirm = { id ->
            if (!capturedName.create) {
                // Apply has already staged the validated local name through this same binding.
                nameVisit = null
            }
            else scope.launch {
                val before = controller?.state?.value?.lastReceipt?.operation_id
                val title = controller?.state?.value?.draft?.title.orEmpty()
                controller?.save(id)?.join()
                val result = controller?.state?.value
                val receipt = result?.lastReceipt
                if (active() && nameVisit?.id == capturedName.id && receipt != null && receipt.operation_id != before && result.pending == null) {
                    nameVisit = null
                    onSavedCollection(receipt.collection_id, title)
                } else if (active() && nameVisit?.id == capturedName.id && result?.pending != null) {
                    nameVisit = capturedName.copy(pendingOperation = result.pending.command.operation, savedTitle = title)
                }
            }
        }, cancel = { id ->
            if (active() && nameVisit?.id == capturedName.id) {
                if (capturedName.create) controller?.dismiss(id)
                nameVisit = null
            }
        }) else null
    // Correlated GET recovery may complete after an unknown Save. An old receipt cannot close a new visit.
    LaunchedEffect(authoring.lastReceipt?.operation_id, authoring.pending, capturedName?.id) {
        val receipt = authoring.lastReceipt
        if (capturedName?.create == true && capturedName.pendingOperation != null &&
            receipt?.operation_id == capturedName.pendingOperation && authoring.pending == null &&
            active() && nameVisit?.id == capturedName.id) {
            nameVisit = null
            onSavedCollection(receipt.collection_id, capturedName.savedTitle ?: capturedName.origin.title)
        }
    }
    val capturedCopy = copyVisit
    val copied = if (capturedCopy != null) phoneHomeCopyNameBinding(capturedCopy.home, capturedCopy.row.row_key, copyTitle,
        currentHome, { copyTitle }, { current() && copyVisit?.id == capturedCopy.id }, { copyTitle = it },
        copy = { row, title, catalog -> if (!copySaving && current() && copyVisit?.id == capturedCopy.id) {
            copySaving = true
            scope.launch {
                try {
                    val prior = currentHome()?.lastCopy?.request_id
                    if (copyVisit?.id == capturedCopy.id && current() && homePorts?.copy?.invoke(row, title, catalog)?.await() == HomeActionResult.Done) {
                        val receipt = currentHome()?.lastCopy
                        if (copyVisit?.id == capturedCopy.id && receipt?.request_id != prior && receipt?.outcome == HomeCopyOutcome.Created && receipt.collection_id != null) {
                            copyVisit = null; homeVisit = null; onSavedCollection(receipt.collection_id, title)
                        } else creatingMessage = "Source unavailable"
                    }
                } finally {
                    if (copyVisit?.id == capturedCopy.id && currentHome()?.recovery?.kind == HomeCommandKind.Copy)
                        copyPendingOperation = currentHome()?.recovery?.operation
                    copySaving = false
                }
            }
        } }, cancel = { if (!copySaving && copyVisit?.id == capturedCopy.id) copyVisit = null }) else null
    LaunchedEffect(homeState.lastCopy?.request_id, copyPendingOperation, capturedCopy?.id) {
        val receipt = homeState.lastCopy
        if (capturedCopy != null && copyPendingOperation != null && receipt != null && receipt.request_id == copyPendingOperation &&
            receipt.outcome == HomeCopyOutcome.Created && receipt.collection_id != null &&
            current() && copyVisit?.id == capturedCopy.id && homeState.recovery == null) {
            copyVisit = null; copyPendingOperation = null; homeVisit = null
            onSavedCollection(receipt.collection_id, copyTitle)
        }
    }
    val sheet = when {
        named != null -> PhoneNameSheetState(if (capturedName!!.create) "Save collection" else "Rename collection",
            if (capturedName.create) named.title else renameTitle,
            if (capturedName.create) named.error else collectionTitleError(renameTitle), named.canEdit,
            if (capturedName.create) named.canConfirm else named.canEdit && collectionTitleError(renameTitle) == null,
            if (!nameSourceCurrent()) "Library changed; reopen Save collection" else named.message, if (capturedName.create) "Save collection" else "Apply",
            if (capturedName.create) named.onChange else { value -> if (named.canEdit && active() && nameVisit?.id == capturedName.id &&
                controller?.state?.value?.let { !it.busy && it.pending == null && !it.storageBlocked && !it.draftNeedsReload } == true &&
                value.toByteArray(Charsets.UTF_8).size <= 4096) renameTitle = value },
            { if (capturedName.create) named.onConfirm() else if (collectionTitleError(renameTitle) == null) { named.onChange(renameTitle); named.onConfirm() } },
            { if (controller?.state?.value?.busy != true && active() && nameVisit?.id == capturedName.id) {
                if (authoring.pending == null && !authoring.storageBlocked && !authoring.draftNeedsReload) named.onCancel()
                nameVisit = null
            } }, canCancel = !authoring.busy, visitId = capturedName.id)
        copied != null -> PhoneNameSheetState("Copy as collection", copied.title, copied.error, copied.canEdit && !copySaving, copied.canConfirm && !copySaving,
            if (copySaving) "Saving…" else creatingMessage ?: homeState.message, "Save collection", copied.onChange, copied.onConfirm, copied.onCancel, canCancel = !copySaving, visitId = capturedCopy?.id)
        creatingVisit != null -> PhoneNameSheetState("Save collection", "", null, false, false,
            creatingMessage ?: "Preparing collection…", "Save collection", {}, {}, { creatingVisit = null }, visitId = creatingVisit)
        else -> null
    }
    val capturedAdd = addVisit
    val add = if (capturedAdd != null) rememberPhoneCollectionAddBinding(controller, binding, capturedAdd.snapshot,
        { active() && addVisit?.id == capturedAdd.id && collectionFeature.membersEditing },
        { it.binding == binding }) else null
    return PhoneApprovedAuthoringBinding(recovery, home, choosing, sheet, capturedAdd != null, capturedAdd?.id,
        homeVisit != null || sheet != null || capturedAdd != null,
        // The automatic enrollment offer may repeat after Activity recreation.
        // It must not replace a restored Manage Home / Choose rows visit.
        openHome = { first -> if (current() && homePorts != null && (!first || homeVisit == null)) {
            val token = UUID.randomUUID().toString(); homeVisit = HomeEditorVisit(token, first, false); homeActionMessage = null
            scope.launch { if (homeVisit?.id == token && current()) homePorts.begin().await() }
        } }, chooseHomeRows = { if (homeVisit?.id == homeToken && current() && !choosing) { homeVisit = homeVisit?.copy(choosing = true, fromManagement = true) } },
        skipHome = { val draft = homeState.draft; val homeValue = homeState.home
            if (homeToken != null && draft != null && homeValue != null && homePorts != null && current()) scope.launch {
                val rows = homeValue.rows.map { it.preference().let { value -> if (value.row_key == "continue_watching") value else value.copy(hidden = true) } }
                if (homeVisit?.id == homeToken && homePorts.save(draft.id, rows, HomeSuggestionAction.Skip, homeValue.layout_revision, homeValue.catalog_revision).await() == HomeActionResult.Done && homeVisit?.id == homeToken) closeHome()
            }
        }, copyHomeRow = { row -> currentHome()?.home?.let { value -> if (current() && value.rows.any { it == row }) {
            copyVisit = HomeCopyVisit(UUID.randomUUID().toString(), value, row); copyTitle = row.title; creatingMessage = null; copyPendingOperation = null
        } } },
        createBrowse = { if (active() && browseOrder != null && browseAdmitted(browseOrder) && authoring.pending == null && !authoring.busy) {
            val token = UUID.randomUUID().toString(); creatingVisit = token; creatingMessage = null
            scope.launch {
                val capture = runCatching { CollectionBrowseCapture(binding!!, browseOrder) }.getOrNull()
                if (capture != null) controller?.beginBrowse(capture, "")?.join()
                val draft = controller?.state?.value?.draft as? CollectionAuthoringDraft.Browse
                if (active() && creatingVisit == token && browseAdmitted(browseOrder) && draft != null && capture != null && draft.capture == capture && draft.base == null) {
                    nameVisit = CollectionNameVisit(token, draft, true); creatingVisit = null
                } else if (creatingVisit == token) creatingMessage = controller?.state?.value?.message ?: "Collection unavailable"
            }
        } },
        renameMembers = { (controller?.state?.value?.draft as? CollectionAuthoringDraft.Members)?.let { draft -> if (active() && collectionFeature.membersEditing)
            { renameTitle = draft.title; nameVisit = CollectionNameVisit(UUID.randomUUID().toString(), draft, false) } } },
        startAdd = { (controller?.state?.value?.draft as? CollectionAuthoringDraft.Members)?.let { draft -> if (active() && collectionFeature.membersEditing) addVisit = CollectionAddVisit(UUID.randomUUID().toString(), draft.plan.snapshot) } },
        cancelAdd = { if (addVisit?.id == capturedAdd?.id) addVisit = null },
        selectAdd = { row -> if (capturedAdd != null && addVisit?.id == capturedAdd.id && add?.canAdd == true && active() && selectionCurrent(row)) {
            collectionAddTargetFromSearch(binding!!, row, selectionCurrent)?.let { target ->
                add.onAdd(target); staged = staged + (target.mediaId to row); if (addVisit?.id == capturedAdd?.id) addVisit = null
            }
        } },
        // Reuse the current header binding. A local function reference here can be
        // memoized with the pre-open visit token while retaining the live state object.
        closeHome = home?.onCancel ?: {}, leaveHome = { closeHome() },
        homeNeedsReload = homeNeedsReload,
        reloadHome = { if (homeNeedsReload && homeDraft != null && homePorts != null && current() && homeVisit?.id == homeToken && !homeSourceSaving) {
            homeSourceSaving = true
            scope.launch { try {
                if (homeVisit?.id == homeToken && current() && homePorts.discard(homeDraft.id).await() == HomeActionResult.Done && homeVisit?.id == homeToken && current()) {
                    homeActionMessage = null; homePorts.begin().await()
                }
            } finally { homeSourceSaving = false } }
        } },
        canChangeHomeCollectionRows = unchangedHome && home?.canEdit == true && !homeSourceSaving,
        addHomeCollection = { navigate -> if (unchangedHome && home?.canEdit == true && !homeSourceSaving && homeDraft != null && homeOrigin != null && homePorts != null) {
            homeSourceSaving = true
            scope.launch {
                try {
                    if (current() && homeVisit?.id == homeToken && homePorts.discard(homeDraft.id).await() == HomeActionResult.Done &&
                        currentHome()?.let { it.draft == null && it.home?.layout_revision == homeOrigin.layout_revision && it.home.catalog_revision == homeOrigin.catalog_revision } == true &&
                        current() && homeVisit?.id == homeToken) { closeHome(); navigate() }
                } finally { homeSourceSaving = false }
            }
        } },
        removeHomeCollection = { row -> val id = (row.source as? HomeSource.Collection)?.collection_id
            if (id != null && unchangedHome && home?.canEdit == true && !homeSourceSaving && homeDraft != null && homeOrigin != null &&
                row in homeOrigin.rows && homePorts != null) {
                homeSourceSaving = true
                scope.launch {
                    try {
                        if (current() && homeVisit?.id == homeToken && homePorts.discard(homeDraft.id).await() == HomeActionResult.Done &&
                            current() && homeVisit?.id == homeToken && homePorts.detach(id, homeOrigin.layout_revision, homeOrigin.catalog_revision).await() == HomeActionResult.Done &&
                            current() && homeVisit?.id == homeToken) homePorts.begin().await()
                    } finally { homeSourceSaving = false }
                }
            }
        }, stagedTitles = staged)
}
