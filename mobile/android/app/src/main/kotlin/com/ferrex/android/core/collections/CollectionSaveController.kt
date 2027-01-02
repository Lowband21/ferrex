package com.ferrex.android.core.collections

import com.ferrex.android.core.playback.elapsedNow
import com.ferrex.android.core.api.ApiResult
import com.ferrex.presentation.core.AddReceipt
import com.ferrex.presentation.core.AddStatus
import com.ferrex.presentation.core.AddedItem
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.CollectionSaveEffect
import com.ferrex.presentation.core.CollectionSaveEvent
import com.ferrex.presentation.core.CollectionSaveView
import com.ferrex.presentation.core.Destination
import com.ferrex.presentation.core.MediaScope
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.RemoveReceipt
import com.ferrex.presentation.core.SaveActionKind
import com.ferrex.presentation.core.SaveBinding
import com.ferrex.presentation.core.SaveFailure
import com.ferrex.presentation.core.SaveLayer
import com.ferrex.presentation.core.SaveMedia
import com.ferrex.presentation.core.SaveMediaKind
import com.ferrex.presentation.core.SaveNotice
import com.ferrex.presentation.core.SaveResult
import com.ferrex.presentation.ffi.CollectionSaveHandle
import com.ferrex.presentation.ffi.collectionSaveSlot
import com.ferrex.presentation.ffi.windowMax
import java.io.File
import java.util.UUID
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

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

/** Where View collection goes; navigation stays with the host (I6). */
data class CollectionOpenRequest(val collectionId: String, val title: String, val target: CollectionSaveTarget?)

/** Host storage for the bytes the shared controller persists (I5); Rust validates them. */
interface CollectionSaveStore {
    fun load(): ByteArray?
    /** Empty bytes mean nothing is pending. */
    fun save(bytes: ByteArray)
}

class InMemoryCollectionSaveStore : CollectionSaveStore {
    @Volatile var bytes: ByteArray? = null
    override fun load(): ByteArray? = bytes
    override fun save(bytes: ByteArray) { this.bytes = bytes.takeIf { it.isNotEmpty() } }
}

/** One small file, replaced atomically; it survives process death. */
class FileCollectionSaveStore(private val file: File) : CollectionSaveStore {
    override fun load(): ByteArray? = runCatching {
        file.takeIf { it.isFile && it.length() in 1..MAX_STORED_BYTES }?.readBytes()
    }.getOrNull()
    override fun save(bytes: ByteArray) {
        runCatching {
            if (bytes.isEmpty()) { file.delete(); return }
            file.parentFile?.mkdirs()
            val temporary = File(file.parentFile, file.name + ".tmp")
            temporary.writeBytes(bytes)
            if (!temporary.renameTo(file)) { file.delete(); temporary.renameTo(file) }
        }
    }
    private companion object { const val MAX_STORED_BYTES = 64L * 1024L }
}

data class CollectionSaveState(
    val authority: CollectionAuthority? = null,
    /** The shared controller's view: the visible Save layer, recent operations, observed revisions. */
    val save: CollectionSaveView = EMPTY_SAVE_VIEW,
    val inspection: CollectionInspection? = null,
    val destinations: List<CollectionSummary> = emptyList(),
    val directoryGeneration: Long = 0,
    val directoryLoading: Boolean = false,
    val directoryError: String? = null,
    val inspectionParents: List<CollectionInspection> = emptyList(),
    val preview: CollectionPreview? = null,
) {
    /** The visible Save layer, a chooser or one operation. */
    val layer: SaveLayer? get() = save.layer
    /** Highest observed revision per collection, monotonic, from the shared controller. */
    val observedRevisions: Map<String, Long> get() = save.observed.associate { it.collection to it.revision.toLong() }
}

val EMPTY_SAVE_VIEW = CollectionSaveView(layer = null, recent = emptyList(), observed = emptyList(), notice = null)

/**
 * Phone/TV host for the shared collection-save controller (D1). Rust owns every phase, gate,
 * late-result fence and line of status copy; this host runs its effects over [CollectionTransport],
 * stores its pending bytes and keeps the collection directory, preview and inspection, which stay
 * native. Navigation dismissal never cancels a submitted write.
 */
class CollectionSaveController(
    private val transport: CollectionTransport,
    private val scope: CoroutineScope,
    private val authorityStillCurrent: (CollectionAuthority) -> Boolean = { true },
    private val store: CollectionSaveStore = InMemoryCollectionSaveStore(),
    /** Suspend-inclusive host time (user plan, section 2.5); `System.nanoTime` stops in deep sleep. */
    private val clock: () -> Now = ::elapsedNow,
    /** Where store writes run; production keeps file I/O off the main thread. */
    private val storeContext: CoroutineContext = EmptyCoroutineContext,
    /** The native scope requests are sent under, read as each one starts. */
    private val requestScope: () -> CollectionAuthority? = { null },
) {
    private val lock = Any()
    private val handle = CollectionSaveHandle(PAGE_SIZE)
    private val mutable = MutableStateFlow(CollectionSaveState())
    val state: StateFlow<CollectionSaveState> = mutable.asStateFlow()
    /** The connection lifecycle's session the shared controller is bound to (D6). */
    private var session: Authority? = null
    private val targets = mutableMapOf<String, CollectionSaveTarget>()
    private var opened: CollectionOpenRequest? = null
    /** Destinations Rust offered for writing; their inspection reads in edit mode. */
    private val writable = mutableSetOf<String>()
    @Volatile private var persistGeneration = 0L
    /**
     * The last bytes Rust persisted in this process. Once set they are authoritative: the store may
     * still hold an older copy while a write is in flight, and restoring it would revive dropped saves.
     */
    private var persisted: ByteArray? = null
    private val persistLock = Mutex()

    /** The native scope the directory, preview, inspection and transport credentials run under. */
    fun scope(authority: CollectionAuthority?) = synchronized(lock) {
        if (mutable.value.authority == authority) return@synchronized
        mutable.value = CollectionSaveState(authority = authority, save = mutable.value.save)
        targets.clear()
        writable.clear()
    }

    /**
     * The connection lifecycle's session (D6 `AuthorityChanged`, its only producer): any change drops
     * every operation (S9). Restores once per binding (S8).
     */
    fun bind(authority: Authority?) = synchronized(lock) {
        if (authority == session) return@synchronized
        session = authority
        targets.clear()
        step(CollectionSaveEvent.Bind(authority?.let { SaveBinding(it, admin = false) }))
        // Only a process that has persisted nothing yet reads the store (S8).
        if (authority != null) (persisted ?: store.load())?.takeIf { it.isNotEmpty() }?.let { step(CollectionSaveEvent.Restored(collectionSaveSlot(), it)) }
    }

    fun open(target: CollectionSaveTarget) = synchronized(lock) {
        if (session == null) return@synchronized
        val media = target.mediaId.saveMedia() ?: return@synchronized
        targets[media.id] = target
        val library = target.caller.route?.libraryId?.takeIf { runCatching { UUID.fromString(it) }.isSuccess }
        step(CollectionSaveEvent.Open(media, target.title.takeIf { it.isNotBlank() }, library))
    }
    /** Close the visible layer, or only [layer] if it is still the visible one. */
    fun dismiss(layer: ULong? = null) = synchronized(lock) {
        val id = layer ?: mutable.value.layer?.id ?: return@synchronized
        step(CollectionSaveEvent.Dismiss(id))
    }
    fun reopen(op: ULong) = synchronized(lock) { step(CollectionSaveEvent.Reopen(op)); Unit }
    /** The connection lifecycle's `AuthorityRestored` or `Foregrounded` (D24). Sent blindly: Rust checks what is unresolved. */
    fun resumed() = synchronized(lock) { step(CollectionSaveEvent.Resumed); Unit }
    /** `AuthorityRestored` after an outage. What could not be read then is read again as well. */
    fun restored() = synchronized(lock) {
        step(CollectionSaveEvent.Resumed)
        val failed = mutable.value
        if (failed.directoryError != null) loadDirectory()
        failed.preview?.takeIf { it.error != null }?.let { preview(it.collectionId) }
        if (failed.inspection?.error != null) refreshInspection()
    }
    /** The host showed the notice for [op]: it clears and counts as seen. */
    fun noticeShown(op: ULong) = synchronized(lock) { step(CollectionSaveEvent.NoticeShown(op)); Unit }
    /**
     * Each notice (D24) once, as it appears: it is marked shown as it is handed over. Hosts show it
     * without the Save layer and [reopen] its operation when it is selected.
     */
    fun notices(): Flow<SaveNotice> =
        state.map { it.save.notice }.distinctUntilChanged().filterNotNull().onEach { noticeShown(it.op) }
    /** One tap: select the destination and save to it. */
    fun choose(layer: ULong, destinationId: String) = synchronized(lock) {
        step(CollectionSaveEvent.Choose(layer, destinationId))
        val live = mutable.value.layer
        if (live?.id == layer && !live.operation && live.destinations.any { it.key == destinationId && it.selected }) {
            step(CollectionSaveEvent.Activate(layer, SaveActionKind.SUBMIT))
        }
    }
    fun nameChanged(layer: ULong, name: String) = synchronized(lock) { step(CollectionSaveEvent.NameChanged(layer, name)); Unit }
    /** Create the named collection with a fresh create-once key; Try again resends that key. */
    fun createAndSave(layer: ULong) = synchronized(lock) {
        step(CollectionSaveEvent.CreateAndSave(layer, UUID.randomUUID().toString())); Unit
    }
    /** Take one of a layer's actions. View collection returns where to navigate. */
    fun activate(layer: ULong, action: SaveActionKind): CollectionOpenRequest? = synchronized(lock) {
        if (action == SaveActionKind.CREATE_AND_SAVE) return@synchronized createAndSave(layer).let { null }
        opened = null
        val media = mutable.value.layer?.takeIf { it.id == layer }?.media?.id
        step(CollectionSaveEvent.Activate(layer, action))
        opened?.copy(target = media?.let(targets::get)).also { opened = null }
    }

    internal fun sharingSession(authority: CollectionAuthority) = SharingSession(
        authority, transport,
        current = { state.value.authority == authority && authorityStillCurrent(authority) },
        refreshCollection = {
            if (state.value.authority == authority && authorityStillCurrent(authority)) {
                loadDirectory()
                refreshInspection()
            }
        },
    )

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
                        observe(collectionId, snapshot.revision)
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
        val visible = mutable.value.layer?.id
        mutable.value = mutable.value.copy(inspection = inspection, inspectionParents = mutable.value.inspectionParents + listOfNotNull(mutable.value.inspection))
        visible?.let { step(CollectionSaveEvent.Dismiss(it)) }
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
            mutable.value.destinations.any {
                it.identity.id == collectionId && it.kind == "manual" && it.owner.type == "user" && it.owner.userId == authority.userId
            } || collectionId in writable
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
                            observe(result.data.collectionId, result.data.revision)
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

    /** A collection view or preview read this revision; Rust revokes Undo it outdates. */
    private fun observe(collectionId: String, revision: Long) {
        if (revision >= 0 && isKey(collectionId)) step(CollectionSaveEvent.ObservedRevision(collectionId, revision.toULong()))
    }

    private fun step(event: CollectionSaveEvent) {
        val step = handle.step(event, clock())
        step.view?.let { view ->
            view.layer?.destinations?.forEach { writable += it.key }
            mutable.value = mutable.value.copy(save = view)
        }
        step.effects.forEach(::execute)
    }

    /** The effect executor: one transport call per effect; Rust decides whether its result counts. */
    private fun execute(effect: CollectionSaveEffect) {
        if (effect is CollectionSaveEffect.Persist) {
            val generation = ++persistGeneration
            val bytes = effect.bytes
            persisted = bytes
            scope.launch(storeContext) { persistLock.withLock { if (generation == persistGeneration) store.save(bytes) } }
            return
        }
        // Without a current native scope the request cannot be sent: its outcome is unknown, and the
        // lifecycle's next Resumed checks it again (D24).
        val authority = requestScope() ?: mutable.value.authority
            ?: return effectOp(effect)?.let { deliver(it, SaveResult.Failed(SaveFailure.Network)) } ?: Unit
        when (effect) {
            is CollectionSaveEffect.ListDestinations -> scope.launch {
                // Collection keys are UUIDs; a malformed listing entry can never be a destination.
                val results = runCatching {
                    when (val listed = transport.destinations(authority)) {
                        is ApiResult.Success -> destinationWindows(listed.data.filter { isKey(it.identity.id) }
                            .map { it.toDestination(effect.itemKey) })
                        else -> listOf(listed.map { INVALID })
                    }
                }.getOrElse { listOf(SaveResult.Failed(SaveFailure.Network)) }
                // I3: each window is one crossing of at most windowMax() destinations.
                results.forEach { deliver(effect.op, it) }
            }
            is CollectionSaveEffect.ReadMembership -> run(effect.op) {
                val target = effect.media.collectionMediaId()
                transport.snapshot(authority, effect.collection).map { snapshot ->
                    if (!isKey(snapshot.collectionId) || snapshot.revision < 0) INVALID
                    else SaveResult.Membership(snapshot.collectionId, snapshot.revision.toULong(), snapshot.members.any { it.mediaId == target })
                }
            }
            is CollectionSaveEffect.Add -> run(effect.op) {
                transport.add(authority, effect.collection, CollectionAddRequest(
                    listOf(CollectionAddItem(effect.media.collectionMediaId())), expectedRevision = effect.expectedRevision.toLong(),
                )).map { reply ->
                    if (!isKey(reply.collectionId) || reply.version.revision < 0) INVALID
                    else SaveResult.Added(AddReceipt(reply.collectionId, reply.results.map { AddedItem(it.itemKey, addStatus(it.status)) }, reply.version.revision.toULong()))
                }
            }
            is CollectionSaveEffect.Remove -> run(effect.op) {
                transport.remove(authority, effect.collection, CollectionRemoveRequest(
                    listOf(effect.media.collectionMediaId().itemKey), effect.expectedRevision.toLong(),
                )).map { reply ->
                    if (!isKey(reply.collectionId) || reply.version.revision < 0) INVALID
                    else SaveResult.Removed(RemoveReceipt(reply.collectionId, reply.removedItemKeys, reply.missingItemKeys, reply.version.revision.toULong()))
                }
            }
            is CollectionSaveEffect.Create -> run(effect.op) {
                transport.create(authority, CollectionCreateRequest(effect.request,
                    CollectionCreateBody(effect.name, CollectionOwner("user", authority.userId)))).map { reply ->
                    if (!isKey(reply.requestId) || !isKey(reply.collection.summary.identity.id)) INVALID
                    else SaveResult.Created(reply.requestId, reply.collection.summary.toDestination(null))
                }
            }
            is CollectionSaveEffect.OpenCollection -> opened = CollectionOpenRequest(effect.collection, effect.title, null)
            is CollectionSaveEffect.Persist -> Unit
        }
    }

    private fun run(op: ULong, call: suspend () -> SaveResult) {
        scope.launch {
            val result = runCatching { call() }.getOrElse { SaveResult.Failed(SaveFailure.Network) }
            deliver(op, result)
        }
    }

    /** Rust drops a result whose session moved on (I2); never filter here. */
    private fun deliver(op: ULong, result: SaveResult) = synchronized(lock) {
        step(CollectionSaveEvent.Effect(op, result))
    }

    private fun effectOp(effect: CollectionSaveEffect): ULong? = when (effect) {
        is CollectionSaveEffect.ListDestinations -> effect.op
        is CollectionSaveEffect.ReadMembership -> effect.op
        is CollectionSaveEffect.Add -> effect.op
        is CollectionSaveEffect.Remove -> effect.op
        is CollectionSaveEffect.Create -> effect.op
        is CollectionSaveEffect.OpenCollection, is CollectionSaveEffect.Persist -> null
    }

    companion object {
        /** Phone and TV list every destination on one page (I3 caps it at 256). */
        const val PAGE_SIZE = 256u
    }
}

private inline fun <T> ApiResult<T>.map(success: (T) -> SaveResult): SaveResult = when (this) {
    is ApiResult.Success -> success(data)
    is ApiResult.HttpError -> SaveResult.Failed(SaveFailure.Http(code.coerceIn(0, 65_535).toUShort()))
    is ApiResult.NetworkError -> SaveResult.Failed(SaveFailure.Network)
    ApiResult.EmptyBody, is ApiResult.ParseError, is ApiResult.ServerError -> SaveResult.Failed(SaveFailure.Invalid)
}

private val INVALID = SaveResult.Failed(SaveFailure.Invalid)

/** Destinations in windows of at most windowMax(), in server order (I3); always at least one. */
private fun destinationWindows(destinations: List<Destination>): List<SaveResult> {
    val windows = destinations.chunked(windowMax().toInt())
    if (windows.isEmpty()) return listOf(SaveResult.Destinations(emptyList(), false))
    return windows.mapIndexed { index, window -> SaveResult.Destinations(window, index < windows.lastIndex) }
}

/** Collection and request keys cross the bridge as UUIDs. */
private fun isKey(value: String): Boolean = runCatching { UUID.fromString(value).toString() == value.lowercase() }.getOrDefault(false)

private fun addStatus(status: String): AddStatus = when (status) {
    "added" -> AddStatus.ADDED
    "already_present" -> AddStatus.ALREADY_PRESENT
    "duplicate_skipped" -> AddStatus.DUPLICATE_SKIPPED
    // Anything else is unavailable to add; the receipt check still applies.
    else -> AddStatus.UNAVAILABLE
}

internal fun CollectionMediaId.saveMedia(): SaveMedia? = when (kind) {
    "movie" -> SaveMedia(SaveMediaKind.MOVIE, id)
    "series" -> SaveMedia(SaveMediaKind.SERIES, id)
    else -> null
}

internal fun SaveMedia.collectionMediaId(): CollectionMediaId =
    CollectionMediaId(if (kind == SaveMediaKind.MOVIE) "movie" else "series", id)

/**
 * The facts the shared eligibility rule needs; the rule itself runs in Rust. An explicit-items
 * scope carries only [itemKey], the title's own key, when it admits it (I3).
 */
internal fun CollectionSummary.toDestination(itemKey: String?): Destination = Destination(
    key = identity.id,
    title = title,
    kindManual = kind == "manual",
    sourceManual = source == "manual",
    archived = timestamps?.archivedAt != null,
    ownerUser = owner.userId.takeIf { owner.type == "user" },
    `private` = visibility == "private",
    userScope = scope == "user",
    mediaScope = when (mediaScope.type) {
        "all" -> MediaScope.All
        "types" -> MediaScope.Kinds("movie" in mediaScope.mediaTypes, "series" in mediaScope.mediaTypes)
        "library" -> {
            val any = mediaScope.mediaTypes.isEmpty()
            mediaScope.libraryId?.let { MediaScope.Library(it, any || "movie" in mediaScope.mediaTypes, any || "series" in mediaScope.mediaTypes) }
                ?: MediaScope.Kinds(false, false)
        }
        "explicit_items" -> MediaScope.Items(listOfNotNull(itemKey?.takeIf { it in mediaScope.itemKeys }))
        else -> MediaScope.Kinds(false, false)
    },
    revision = version.revision.coerceAtLeast(0).toULong(),
)
