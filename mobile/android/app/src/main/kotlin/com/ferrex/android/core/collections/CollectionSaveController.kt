package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import java.util.UUID

enum class CollectionSavePhase {
    ReadingBeforeSave, Submitting, Added, AlreadyPresent, Unavailable, Rejected, Conflict,
    Unknown, ReadingSave, PresentAfterRead, AbsentAfterRead,
    Undoing, UndoUnknown, ReadingUndo, Removed, PresentAfterUndoRead,
}
data class CollectionSaveOperation(
    val id: String,
    val target: CollectionSaveTarget,
    val destination: CollectionSummary,
    val phase: CollectionSavePhase,
    val requestGeneration: Long = 0,
    val expectedRevision: Long? = null,
    val undoRevision: Long? = null,
    val message: String? = null,
    val undoAttempted: Boolean = false,
) {
    val busy get() = phase in setOf(CollectionSavePhase.ReadingBeforeSave, CollectionSavePhase.Submitting, CollectionSavePhase.Undoing, CollectionSavePhase.ReadingSave, CollectionSavePhase.ReadingUndo)
    val canRead get() = phase in setOf(CollectionSavePhase.Unknown, CollectionSavePhase.UndoUnknown, CollectionSavePhase.Conflict, CollectionSavePhase.PresentAfterUndoRead)
    val canRetrySave get() = phase == CollectionSavePhase.AbsentAfterRead
    val canUndo get() = phase == CollectionSavePhase.Added && undoRevision != null
}
data class CollectionChooser(
    val id: String, val target: CollectionSaveTarget,
    val loading: Boolean = true, val destinations: List<CollectionSummary> = emptyList(),
    val error: String? = null,
)
data class CollectionInspection(
    val id: String, val collectionId: String, val title: String, val caller: CollectionCaller,
    val loading: Boolean = true, val snapshot: CollectionSnapshot? = null, val error: String? = null,
    val navigationId: String = id,
)
data class CollectionOccurrence(val authority: CollectionAuthority, val collectionId: String, val visitId: String, val itemKey: String, val mediaId: CollectionMediaId, val snapshotRevision: Long)

/** A read-only directory selection; never owns an inspection/Back frame. */
data class CollectionPreview(
    val requestId: String,
    val collectionId: String,
    val loading: Boolean = true,
    val snapshot: CollectionSnapshot? = null,
    val error: String? = null,
)
data class CollectionSaveState(
    val authority: CollectionAuthority? = null,
    val chooser: CollectionChooser? = null,
    val operations: List<CollectionSaveOperation> = emptyList(),
    val visibleOperationId: String? = null,
    val inspection: CollectionInspection? = null,
    val destinations: List<CollectionSummary> = emptyList(),
    val directoryGeneration: Long = 0,
    val directoryLoading: Boolean = false,
    val directoryError: String? = null,
    val observedRevisions: Map<String, Long> = emptyMap(),
    val inspectionParents: List<CollectionInspection> = emptyList(),
    val preview: CollectionPreview? = null,
) {
    val visibleOperation get() = operations.firstOrNull { it.id == visibleOperationId }
}

/** Phone/TV shared membership authority. Navigation dismissal never cancels a submitted write. */
class CollectionSaveController(private val transport: CollectionTransport, private val scope: CoroutineScope, private val authorityStillCurrent: (CollectionAuthority) -> Boolean = { true }) {
    private val lock = Any()
    private val mutable = MutableStateFlow(CollectionSaveState())
    val state: StateFlow<CollectionSaveState> = mutable.asStateFlow()
    fun bind(authority: CollectionAuthority?) = synchronized(lock) {
        if (mutable.value.authority != authority) mutable.value = CollectionSaveState(authority = authority)
    }
    fun open(target: CollectionSaveTarget) = synchronized(lock) {
        val authority = mutable.value.authority ?: return@synchronized
        // Do not mint another write for the same unresolved intent. Recovery is independent of modal/caller.
        val pending = mutable.value.operations.lastOrNull {
            it.target.mediaId == target.mediaId && (it.busy || it.canRead)
        }
        if (pending != null) {
            mutable.value = mutable.value.copy(chooser = null, visibleOperationId = pending.id)
            return@synchronized
        }
        val chooser = CollectionChooser(UUID.randomUUID().toString(), target)
        mutable.value = mutable.value.copy(chooser = chooser, visibleOperationId = null)
        scope.launch {
            val result = transport.destinations(authority)
            synchronized(lock) {
                if (!authorityStillCurrent(authority) || mutable.value.authority != authority || mutable.value.chooser?.id != chooser.id) return@synchronized
                mutable.value = mutable.value.copy(chooser = when (result) {
                    is ApiResult.Success -> chooser.copy(loading = false, destinations = result.data)
                    else -> chooser.copy(loading = false, error = "Couldn't load collections")
                })
            }
        }
    }
    fun dismiss(expectedLayerId: String? = null) = synchronized(lock) {
        if (expectedLayerId != null && expectedLayerId != mutable.value.chooser?.id && expectedLayerId != mutable.value.visibleOperationId) return@synchronized
        mutable.value = mutable.value.copy(chooser = null, visibleOperationId = null)
    }
    fun reopen(id: String) = synchronized(lock) {
        if (mutable.value.operations.any { it.id == id }) mutable.value = mutable.value.copy(chooser = null, visibleOperationId = id)
    }
    fun choose(chooserId: String, destinationId: String) = synchronized(lock) {
        val s = mutable.value
        val chooser = s.chooser?.takeIf { it.id == chooserId && !it.loading } ?: return@synchronized
        val destination = chooser.destinations.firstOrNull { it.identity.id == destinationId } ?: return@synchronized
        val authority = s.authority ?: return@synchronized
        if (destination.kind != "manual" || destination.owner.type != "user" || destination.owner.userId != authority.userId) return@synchronized
        val op = CollectionSaveOperation(UUID.randomUUID().toString(), chooser.target, destination, CollectionSavePhase.ReadingBeforeSave)
        mutable.value = s.copy(chooser = null, operations = s.operations + op, visibleOperationId = op.id)
        submitAfterRead(authority, op)
    }
    private fun submitAfterRead(authority: CollectionAuthority, op: CollectionSaveOperation) {
        scope.launch {
            val result = transport.snapshot(authority, op.destination.identity.id)
            synchronized(lock) {
                if (!current(authority, op)) return@synchronized
                if (result !is ApiResult.Success) {
                    replace(op.copy(phase = CollectionSavePhase.Rejected, message = "Couldn't read collection; no Save sent"))
                    return@synchronized
                }
                val snapshot = result.data
                if (snapshot.revision < (mutable.value.observedRevisions[snapshot.collectionId] ?: -1L)) {
                    replace(op.copy(phase = CollectionSavePhase.Rejected, message = "Collection changed; open Save again"))
                    return@synchronized
                }
                invalidateUndo(snapshot.collectionId, snapshot.revision)
                if (snapshot.members.any { it.mediaId == op.target.mediaId }) {
                    replace(op.copy(phase = CollectionSavePhase.AlreadyPresent))
                } else {
                    val submitting = op.copy(phase = CollectionSavePhase.Submitting, expectedRevision = snapshot.revision)
                    replace(submitting)
                    submit(authority, submitting)
                }
            }
        }
    }
    private fun submit(authority: CollectionAuthority, op: CollectionSaveOperation) {
        scope.launch {
            val reply = transport.add(authority, op.destination.identity.id, CollectionAddRequest(
                listOf(CollectionAddItem(op.target.mediaId)), expectedRevision = requireNotNull(op.expectedRevision),
            ))
            synchronized(lock) {
                if (!current(authority, op)) return@synchronized
                val result = (reply as? ApiResult.Success)?.data
                if (result != null && result.collectionId == op.destination.identity.id && result.results.size == 1 &&
                    result.results.single().itemKey == op.target.mediaId.itemKey && result.version.revision >= requireNotNull(op.expectedRevision)) {
                    val phase = when (result.results.single().status) {
                        "added" -> CollectionSavePhase.Added
                        "already_present", "duplicate_skipped" -> CollectionSavePhase.AlreadyPresent
                        "unavailable" -> CollectionSavePhase.Unavailable
                        else -> CollectionSavePhase.Unknown
                    }
                    invalidateUndo(result.collectionId, result.version.revision)
                    replace(op.copy(phase = phase, undoRevision = result.version.revision.takeIf { phase == CollectionSavePhase.Added && it > op.expectedRevision && it == mutable.value.observedRevisions[result.collectionId] }))
                } else {
                    replace(op.copy(phase = writeFailure(reply), message = if (reply is ApiResult.HttpError && reply.code == 409) "Collection changed; read membership" else null))
                }
            }
        }
    }
    /** A new intentional Save is allowed only after a complete read establishes absence. */
    fun retryAbsent(id: String) = synchronized(lock) {
        val op = mutable.value.operations.firstOrNull { it.id == id && it.canRetrySave } ?: return@synchronized
        val authority = mutable.value.authority ?: return@synchronized
        val retry = op.copy(id = UUID.randomUUID().toString(), phase = CollectionSavePhase.ReadingBeforeSave, expectedRevision = null, undoRevision = null, requestGeneration = 0, message = null)
        mutable.value = mutable.value.copy(operations = mutable.value.operations + retry, visibleOperationId = retry.id)
        submitAfterRead(authority, retry)
    }
    fun undo(id: String) = synchronized(lock) {
        val op = mutable.value.operations.firstOrNull { it.id == id && it.canUndo } ?: return@synchronized
        val authority = mutable.value.authority ?: return@synchronized
        val busy = op.copy(phase = CollectionSavePhase.Undoing, undoAttempted = true, requestGeneration = op.requestGeneration + 1)
        replace(busy)
        scope.launch {
            val reply = transport.remove(authority, op.destination.identity.id, CollectionRemoveRequest(listOf(op.target.mediaId.itemKey), requireNotNull(op.undoRevision)))
            synchronized(lock) {
                if (!current(authority, busy)) return@synchronized
                val data = (reply as? ApiResult.Success)?.data
                val valid = data != null && data.collectionId == op.destination.identity.id &&
                    (data.removedItemKeys + data.missingItemKeys) == listOf(op.target.mediaId.itemKey) && data.version.revision >= requireNotNull(op.undoRevision)
                if (valid) {
                    invalidateUndo(data!!.collectionId, data.version.revision)
                    replace(busy.copy(phase = CollectionSavePhase.Removed, undoRevision = null))
                } else {
                    val phase = if (reply is ApiResult.HttpError && reply.code == 409) CollectionSavePhase.Conflict else if (knownRejection(reply)) CollectionSavePhase.Rejected else CollectionSavePhase.UndoUnknown
                    replace(busy.copy(phase = phase, undoRevision = null))
                }
            }
        }
    }
    fun readMembership(id: String) = synchronized(lock) {
        val op = mutable.value.operations.firstOrNull { it.id == id && it.canRead } ?: return@synchronized
        val authority = mutable.value.authority ?: return@synchronized
        val undo = op.undoAttempted
        val busy = op.copy(phase = if (undo) CollectionSavePhase.ReadingUndo else CollectionSavePhase.ReadingSave, requestGeneration = op.requestGeneration + 1)
        replace(busy)
        scope.launch {
            val result = transport.snapshot(authority, op.destination.identity.id)
            synchronized(lock) {
                if (!current(authority, busy)) return@synchronized
                if (result is ApiResult.Success) {
                    val snapshot = result.data
                    if (snapshot.revision < (mutable.value.observedRevisions[snapshot.collectionId] ?: -1L)) {
                        replace(op.copy(requestGeneration = busy.requestGeneration, message = "Collection changed; read again"))
                        return@synchronized
                    }
                    invalidateUndo(snapshot.collectionId, snapshot.revision)
                    val present = snapshot.members.any { it.mediaId == op.target.mediaId }
                    replace(busy.copy(phase = when {
                        undo && !present -> CollectionSavePhase.Removed
                        undo -> CollectionSavePhase.PresentAfterUndoRead
                        present -> CollectionSavePhase.PresentAfterRead
                        else -> CollectionSavePhase.AbsentAfterRead
                    }, undoRevision = null, expectedRevision = snapshot.revision, message = null))
                } else replace(op.copy(requestGeneration = busy.requestGeneration, message = "Read failed; outcome still unconfirmed"))
            }
        }
    }
    fun loadDirectory() = synchronized(lock) {
        val authority = mutable.value.authority ?: return@synchronized
        val generation = mutable.value.directoryGeneration + 1
        mutable.value = mutable.value.copy(directoryGeneration = generation, directoryLoading = true, directoryError = null)
        scope.launch {
            val result = transport.directory(authority)
            synchronized(lock) {
                if (!authorityStillCurrent(authority) || mutable.value.authority != authority || mutable.value.directoryGeneration != generation) return@synchronized
                mutable.value = when (result) {
                    is ApiResult.Success -> mutable.value.copy(destinations = result.data, directoryLoading = false)
                    else -> mutable.value.copy(directoryLoading = false, directoryError = "Couldn't load collections")
                }
            }
        }
    }
    /** Select a directory preview without navigating. Null clears and fences an in-flight reply. */
    fun preview(collectionId: String?) = synchronized(lock) {
        val authority = mutable.value.authority ?: return@synchronized
        if (!authorityStillCurrent(authority)) return@synchronized
        if (collectionId == null) {
            mutable.value = mutable.value.copy(preview = null)
            return@synchronized
        }
        // Only the server-owned admitted directory can supply an identifier for this surface.
        if (mutable.value.destinations.none { it.identity.id == collectionId }) return@synchronized
        val preview = CollectionPreview(UUID.randomUUID().toString(), collectionId)
        mutable.value = mutable.value.copy(preview = preview)
        scope.launch {
            val result = gallerySnapshot(authority, collectionId)
            synchronized(lock) {
                if (!authorityStillCurrent(authority) || mutable.value.authority != authority ||
                    mutable.value.preview?.requestId != preview.requestId) return@synchronized
                val snapshot = (result as? ApiResult.Success)?.data
                val next = when {
                    snapshot == null -> preview.copy(loading = false, error = "Couldn't load collection preview")
                    snapshot.collectionId != collectionId -> preview.copy(loading = false, error = "Collection preview did not match selection")
                    snapshot.revision < (mutable.value.observedRevisions[collectionId] ?: -1L) ->
                        preview.copy(loading = false, error = "Collection changed; select again to refresh")
                    else -> {
                        invalidateUndo(collectionId, snapshot.revision)
                        preview.copy(loading = false, snapshot = snapshot)
                    }
                }
                mutable.value = mutable.value.copy(preview = next)
            }
        }
    }
    fun inspect(collectionId: String, title: String, caller: CollectionCaller) = synchronized(lock) {
        val authority = mutable.value.authority ?: return@synchronized
        val inspection = CollectionInspection(UUID.randomUUID().toString(), collectionId, title, caller)
        mutable.value = mutable.value.copy(inspection = inspection, inspectionParents = mutable.value.inspectionParents + listOfNotNull(mutable.value.inspection), chooser = null, visibleOperationId = null)
        loadInspection(authority, inspection)
    }
    fun refreshInspection() = synchronized(lock) {
        val old = mutable.value.inspection ?: return@synchronized
        val authority = mutable.value.authority ?: return@synchronized
        val fresh = old.copy(id = UUID.randomUUID().toString(), loading = true, error = null)
        mutable.value = mutable.value.copy(inspection = fresh)
        loadInspection(authority, fresh)
    }
    private suspend fun gallerySnapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
        val ownedManual = synchronized(lock) {
            (mutable.value.destinations + mutable.value.operations.map { it.destination }).any {
                it.identity.id == collectionId && it.kind == "manual" && it.owner.type == "user" && it.owner.userId == authority.userId
            }
        }
        return if (ownedManual) transport.snapshot(authority, collectionId) else transport.browseSnapshot(authority, collectionId)
    }
    private fun loadInspection(authority: CollectionAuthority, inspection: CollectionInspection) {
        scope.launch {
            val result = gallerySnapshot(authority, inspection.collectionId)
            synchronized(lock) {
                if (!authorityStillCurrent(authority) || mutable.value.authority != authority || mutable.value.inspection?.id != inspection.id) return@synchronized
                val next = when (result) {
                    is ApiResult.Success -> {
                        if (result.data.revision < (mutable.value.observedRevisions[result.data.collectionId] ?: -1L)) {
                            inspection.copy(loading = false, error = "Collection changed; refresh again")
                        } else {
                            invalidateUndo(result.data.collectionId, result.data.revision)
                            inspection.copy(loading = false, snapshot = result.data)
                        }
                    }
                    else -> inspection.copy(loading = false, error = "Couldn't refresh collection")
                }
                mutable.value = mutable.value.copy(inspection = next)
            }
        }
    }
    fun occurrence(member: CollectionMember): CollectionOccurrence? = synchronized(lock) {
        val s = mutable.value
        val authority = s.authority?.takeIf(authorityStillCurrent) ?: return@synchronized null
        val snapshot = s.inspection?.snapshot ?: s.preview?.snapshot ?: return@synchronized null
        val visit = s.inspection?.id ?: s.preview?.requestId ?: return@synchronized null
        val actual = snapshot.members.firstOrNull { it.itemKey == member.itemKey && it.mediaId == member.mediaId }
            ?.takeIf { it.availability.status == "available" } ?: return@synchronized null
        CollectionOccurrence(authority, snapshot.collectionId, visit, actual.itemKey, actual.mediaId, snapshot.revision)
    }
    fun isCurrentOccurrence(occurrence: CollectionOccurrence): Boolean = synchronized(lock) {
        val s = mutable.value
        val snapshot = s.inspection?.snapshot ?: s.preview?.snapshot
        val visit = s.inspection?.id ?: s.preview?.requestId
        authorityStillCurrent(occurrence.authority) && s.authority == occurrence.authority &&
            snapshot?.collectionId == occurrence.collectionId && snapshot.revision == occurrence.snapshotRevision && visit == occurrence.visitId &&
            snapshot.members.any { it.itemKey == occurrence.itemKey && it.mediaId == occurrence.mediaId && it.availability.status == "available" }
    }
    /** Root destination selection discards navigation frames without refreshing old parents. */
    fun clearInspection() = synchronized(lock) {
        mutable.value = mutable.value.copy(inspection = null, inspectionParents = emptyList())
    }
    fun closeInspection(): CollectionCaller? = synchronized(lock) {
        val caller = mutable.value.inspection?.caller
        val parents = mutable.value.inspectionParents
        val parent = parents.lastOrNull()
        mutable.value = mutable.value.copy(inspection = parent, inspectionParents = parents.dropLast(1))
        // Refresh the preserved caller gallery without changing its navigation or scroll ownership.
        if (parent != null) refreshInspection()
        caller
    }
    private fun current(authority: CollectionAuthority, op: CollectionSaveOperation): Boolean = authorityStillCurrent(authority) && mutable.value.authority == authority && mutable.value.operations.any { it.id == op.id && it.phase == op.phase && it.requestGeneration == op.requestGeneration }
    private fun replace(op: CollectionSaveOperation) { mutable.value = mutable.value.copy(operations = mutable.value.operations.map { if (it.id == op.id) op else it }) }
    private fun invalidateUndo(collectionId: String, revision: Long) {
        val highest = maxOf(revision, mutable.value.observedRevisions[collectionId] ?: -1L)
        mutable.value = mutable.value.copy(
            observedRevisions = mutable.value.observedRevisions + (collectionId to highest),
            operations = mutable.value.operations.map {
                if (it.destination.identity.id == collectionId && it.undoRevision != null && it.undoRevision != highest) it.copy(undoRevision = null) else it
            },
        )
    }
    private fun knownRejection(result: ApiResult<*>): Boolean = result is ApiResult.HttpError && result.code in setOf(400, 401, 403, 404, 409, 422)
    private fun writeFailure(result: ApiResult<*>): CollectionSavePhase = when {
        result is ApiResult.HttpError && result.code == 409 -> CollectionSavePhase.Conflict
        knownRejection(result) -> CollectionSavePhase.Rejected
        else -> CollectionSavePhase.Unknown
    }
}
