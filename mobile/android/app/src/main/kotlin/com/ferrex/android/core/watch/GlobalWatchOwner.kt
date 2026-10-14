package com.ferrex.android.core.watch

import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.home.homeHash
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import java.util.UUID

/** Owned by the existing WatchRepository. The main service scope orders publication; IO only forces storage/HTTP. */
internal class GlobalWatchOwner(private val transport: GlobalWatchTransport, private val store: ManualWatchStore,
    parent: CoroutineScope, private val authority: () -> GlobalWatchBinding?,
    private val features: (GlobalWatchBinding) -> GlobalWatchFeatures,
    private val committed: (ManualWatchReceipt) -> Unit,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val newId: () -> WireUuid = { WireUuid(UUID.randomUUID().toString()) }) : GlobalWatchPresentationPort {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Main.immediate)
    private val serial = Mutex()
    private val mutable = MutableStateFlow(GlobalWatchState())
    override val state = mutable.asStateFlow()
    private var publication = 0L
    private var readSerial = 0L
    private var factVersion = 0L
    private var restored: GlobalWatchBinding? = null
    private var record: ManualWatchRecord? = null
    private var closed = false
    private fun current(binding: GlobalWatchBinding) = !closed && mutable.value.binding == binding && authority() == binding && transport.current(binding)
    private fun update(binding: GlobalWatchBinding, change: (GlobalWatchState) -> GlobalWatchState) {
        if (current(binding)) mutable.value = change(mutable.value)
    }

    /** Binding/expiry is a publication fence. Restore reads a record; it never dispatches it. */
    fun bind(binding: GlobalWatchBinding?, force: Boolean = false) {
        if (closed || !force && mutable.value.binding == binding) return
        publication++; readSerial++; factVersion++; restored = null; record = null
        mutable.value = GlobalWatchState(binding, mutable.value.generation + 1,
            features = binding?.let(features) ?: GlobalWatchFeatures())
        if (binding == null) return
        scope.launch { serial.withLock {
            val stored = withContext(io) { store.read(binding.scope) }
            if (!current(binding)) return@withLock
            restored = binding
            record = (stored as? ManualWatchStored.Record)?.value
            update(binding) { it.copy(generation = it.generation + 1, manual = status(stored), lastReceipt = record?.receipt) }
        } }
    }
    fun invalidateResident() { scope.launch { bind(authority(), force = true) } }
    fun invalidateFacts() {
        readSerial++; factVersion++
        mutable.value = mutable.value.copy(generation = mutable.value.generation + 1, items = emptyMap(), watchRevision = null, loading = false)
    }
    fun capabilitiesChanged() {
        val binding = mutable.value.binding ?: return
        if (current(binding)) {
            val next = features(binding)
            if (next != mutable.value.features) mutable.value = mutable.value.copy(generation = mutable.value.generation + 1, features = next)
        }
    }
    private fun status(stored: ManualWatchStored): ManualWatchStatus? = when (stored) {
        ManualWatchStored.Empty -> null
        is ManualWatchStored.Blocked -> ManualWatchStatus(null, ManualWatchPhase.StorageBlocked, stored.message)
        is ManualWatchStored.Record -> ManualWatchStatus(stored.value.request().commandId, when (stored.value.phase) {
            ManualWatchRecordPhase.Pending -> ManualWatchPhase.RecoveryRequired
            ManualWatchRecordPhase.Committed -> ManualWatchPhase.Committed
            ManualWatchRecordPhase.Rejected -> ManualWatchPhase.Rejected
        }, stored.value.rejection)
    }
    override fun refresh(targets: List<MediaId>): Deferred<Boolean> = scope.async {
        val binding = mutable.value.binding ?: return@async false
        val query = GlobalWatchQuery(mediaIds = targets.distinct())
        if (!current(binding) || runCatching { query.validate() }.isFailure) return@async false
        val stamp = publication; val request = ++readSerial; val facts = factVersion
        update(binding) { it.copy(generation = it.generation + 1, loading = true, error = null) }
        val reply = transport.query(binding, query)
        if (!current(binding) || stamp != publication || request != readSerial) return@async false
        if (facts != factVersion) { update(binding) { it.copy(loading = false) }; return@async false }
        when (reply) {
            is GlobalWatchReply.Success -> {
                if (runCatching { reply.value.validateFor(query) }.isFailure) {
                    update(binding) { it.copy(loading = false, error = "Watch response did not match the displayed items") }; false
                } else {
                    val response = reply.value
                    if (mutable.value.watchRevision?.let { response.watchRevision < it } == true) {
                        update(binding) { it.copy(loading = false) }; false
                    } else {
                        val items = mergeItems(mutable.value.items, response.items, replaceIdentity = true)
                        update(binding) { it.copy(generation = it.generation + 1, items = items,
                            watchRevision = response.watchRevision, loading = false, error = null) }; true
                    }
                }
            }
            is GlobalWatchReply.Failure -> {
                update(binding) { it.copy(generation = it.generation + 1, loading = false, error = reply.code ?: reply.message) }; false
            }
        }
    }
    private fun mergeItems(existing: Map<MediaId, GlobalWatchItem>, incoming: List<GlobalWatchItem>, replaceIdentity: Boolean = false): Map<MediaId, GlobalWatchItem> =
        existing.toMutableMap().apply { incoming.forEach { item ->
            val previous = get(item.mediaId)
            if (previous == null || replaceIdentity && previous.canonicalMediaKey != item.canonicalMediaKey ||
                previous.canonicalMediaKey == item.canonicalMediaKey && item.revision >= previous.revision) put(item.mediaId, item)
        }; while (size > 512) remove(keys.first()) }.toMap()

    override fun presentation(target: MediaId, visitCurrent: () -> Boolean): GlobalWatchPresentation {
        val shown = mutable.value
        val binding = shown.binding
        val item = shown.items[target]
        val fence = binding?.let { GlobalWatchFence(it, shown.generation) }
        fun eligible() = fence != null && current(fence.binding) && mutable.value.generation == fence.generation &&
            restored == fence.binding && mutable.value.items[target] == item && visitCurrent() && !mutable.value.loading &&
            mutable.value.error == null && mutable.value.manual?.phase !in setOf(ManualWatchPhase.Sending, ManualWatchPhase.RecoveryRequired, ManualWatchPhase.StorageBlocked)
        val canMark = item != null && eligible() && features(requireNotNull(binding)).manual
        val receipt = shown.lastReceipt?.takeIf { it.undoneActionId == null && it.items.singleOrNull()?.mediaId == target &&
            it.items.single().canonicalMediaKey == item?.canonicalMediaKey }
        val canUndo = item != null && receipt != null && eligible() && features(requireNotNull(binding)).undo
        val pending = record?.takeIf { it.scope == binding?.scope && it.phase == ManualWatchRecordPhase.Pending && it.target.mediaId == target }
        fun callback(command: ManualWatchCommand) = {
            scope.async { serial.withLock {
                if (!eligible() || item == null || fence == null) ManualWatchOutcome.Unavailable("Displayed watch action changed")
                else start(fence.binding, item, command, ::eligible)
            } }
        }
        val recovery: (() -> Deferred<ManualWatchOutcome>)? = pending?.let { original ->
            { scope.async { serial.withLock {
                recoverOriginal(original.request().commandId) {
                    fence != null && current(fence.binding) && mutable.value.generation == fence.generation && visitCurrent()
                }
            } } }
        }
        return GlobalWatchPresentation(target, item, shown.loading, shown.error, shown.manual,
            if (canMark) callback(ManualWatchCommand.MarkWatched(target, requireNotNull(item).revision)) else null,
            if (canMark) callback(ManualWatchCommand.MarkUnwatched(target, requireNotNull(item).revision)) else null,
            if (canUndo) callback(ManualWatchCommand.Undo(requireNotNull(receipt).actionId)) else null, recovery)
    }
    private fun completed(value: ManualWatchOutcome): Deferred<ManualWatchOutcome> = CompletableDeferred<ManualWatchOutcome>().also { it.complete(value) }
    private suspend fun start(binding: GlobalWatchBinding, target: GlobalWatchItem, command: ManualWatchCommand,
        admissionCurrent: () -> Boolean): ManualWatchOutcome {
        if (!allowed(binding, command)) return ManualWatchOutcome.Unavailable("Watch action is unavailable")
        val stored = withContext(io) { store.read(binding.scope) }
        if (stored is ManualWatchStored.Blocked || stored is ManualWatchStored.Record && stored.value.phase == ManualWatchRecordPhase.Pending)
            return ManualWatchOutcome.Unavailable("Recover the original watch operation first")
        if (!admissionCurrent()) return ManualWatchOutcome.Unavailable("Displayed watch action changed")
        val request = ManualWatchRequest(commandId = newId(), command = command)
        val body = manualWatchStrictJson.encodeToString(request)
        val original = ManualWatchRecord(scope = binding.scope, target = target, originalBody = body, bodyHash = homeHash(body.toByteArray()))
        return try {
            withContext(io) { store.write(original) }; record = original
            dispatch(binding, original, admissionCurrent)
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { blocked(binding, request.commandId) }
    }
    private fun allowed(binding: GlobalWatchBinding, command: ManualWatchCommand) = current(binding) &&
        features(binding).let { if (command is ManualWatchCommand.Undo) it.undo else it.manual }
    override fun recover(originalCommandId: WireUuid): Deferred<ManualWatchOutcome> = scope.async { serial.withLock {
        recoverOriginal(originalCommandId) { true }
    } }
    private suspend fun recoverOriginal(originalCommandId: WireUuid, admissionCurrent: () -> Boolean): ManualWatchOutcome {
        if (!admissionCurrent()) return ManualWatchOutcome.Unavailable("Displayed recovery changed")
        val binding = mutable.value.binding ?: return ManualWatchOutcome.Unavailable("Watch authority unavailable")
        val stored = withContext(io) { store.read(binding.scope) }
        val original = (stored as? ManualWatchStored.Record)?.value
            ?: return ManualWatchOutcome.Unavailable("No readable original watch operation")
        if (original.request().commandId != originalCommandId) return ManualWatchOutcome.Unavailable("Original watch operation changed")
        if (original.phase == ManualWatchRecordPhase.Committed) return ManualWatchOutcome.Committed(requireNotNull(original.receipt))
        if (original.phase == ManualWatchRecordPhase.Rejected) return ManualWatchOutcome.Rejected(requireNotNull(original.rejection))
        if (!allowed(binding, original.request().command)) return ManualWatchOutcome.Unavailable("Watch recovery unavailable")
        // New authority may verify the original identity; it can never retarget or update the original revision/body.
        val read = transport.query(binding, GlobalWatchQuery(mediaIds = listOf(original.target.mediaId)))
        if (read !is GlobalWatchReply.Success || read.value.items.singleOrNull()?.canonicalMediaKey != original.target.canonicalMediaKey || !current(binding))
            return ManualWatchOutcome.RecoveryRequired(originalCommandId, "Original watch identity needs reload")
        return try { dispatch(binding, original, admissionCurrent) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { blocked(binding, originalCommandId) }
    }
    private suspend fun dispatch(binding: GlobalWatchBinding, original: ManualWatchRecord, admissionCurrent: () -> Boolean = { true }): ManualWatchOutcome {
        val request = original.request()
        if (!allowed(binding, request.command) || !admissionCurrent()) return uncertain(binding, request.commandId, "Watch action changed before dispatch")
        val attempted = original.copy(dispatchMayHaveOccurred = true)
        withContext(io) { store.write(attempted) }; record = attempted
        if (!allowed(binding, request.command) || !admissionCurrent()) return uncertain(binding, request.commandId, "Watch action changed before dispatch")
        update(binding) { it.copy(generation = it.generation + 1, manual = ManualWatchStatus(request.commandId, ManualWatchPhase.Sending)) }
        return when (val reply = transport.command(binding, request, original.originalBody)) {
            is GlobalWatchReply.Success -> {
                if (runCatching { reply.value.validateFor(request, original.target) }.isFailure)
                    return uncertain(binding, request.commandId, "Watch receipt did not match the original command")
                val resolved = attempted.copy(phase = ManualWatchRecordPhase.Committed, receipt = reply.value)
                withContext(NonCancellable + io) { store.write(resolved) }; record = resolved
                factVersion++
                update(binding) { it.copy(generation = it.generation + 1, items = mergeItems(it.items, reply.value.items), watchRevision = null,
                    manual = ManualWatchStatus(request.commandId, ManualWatchPhase.Committed), lastReceipt = reply.value, loading = false, error = null) }
                if (current(binding)) committed(reply.value)
                ManualWatchOutcome.Committed(reply.value)
            }
            is GlobalWatchReply.Failure -> {
                val knownRejection = !original.dispatchMayHaveOccurred && reply.delivery == GlobalWatchDelivery.Rejected &&
                    reply.code in setOf("watch_revision_changed", "watch_state_initialization_required", "watch_upgrade_required", "watch_concrete_target_required")
                if (knownRejection) {
                    val rejected = attempted.copy(phase = ManualWatchRecordPhase.Rejected, rejection = requireNotNull(reply.code))
                    withContext(io) { store.write(rejected) }; record = rejected
                    update(binding) { it.copy(generation = it.generation + 1, manual = status(ManualWatchStored.Record(rejected)), error = rejected.rejection) }
                    ManualWatchOutcome.Rejected(rejected.rejection!!)
                } else uncertain(binding, request.commandId, reply.code ?: reply.message)
            }
        }
    }
    private fun uncertain(binding: GlobalWatchBinding, id: WireUuid, message: String): ManualWatchOutcome {
        update(binding) { it.copy(generation = it.generation + 1, manual = ManualWatchStatus(id, ManualWatchPhase.RecoveryRequired, message)) }
        return ManualWatchOutcome.RecoveryRequired(id, message)
    }
    private fun blocked(binding: GlobalWatchBinding, id: WireUuid): ManualWatchOutcome {
        update(binding) { it.copy(generation = it.generation + 1, manual = ManualWatchStatus(id, ManualWatchPhase.StorageBlocked, "Watch operation durability is unconfirmed")) }
        return ManualWatchOutcome.RecoveryRequired(id, "Watch operation durability is unconfirmed")
    }
    fun close() { closed = true; scope.cancel() }
}
