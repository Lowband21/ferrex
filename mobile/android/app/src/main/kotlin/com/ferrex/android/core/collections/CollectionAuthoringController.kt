package com.ferrex.android.core.collections

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*
import java.util.UUID

internal sealed interface CollectionAuthoringDraft {
    val id: String
    val title: String
    data class Browse(
        override val id: String, override val title: String, val capture: CollectionBrowseCapture,
        val preview: CollectionBrowsePreview, val base: CollectionAuthoringDefinitionState? = null,
    ) : CollectionAuthoringDraft
    data class Members(override val id: String, val plan: CollectionEditPlan,
        val undoPlans: List<CollectionEditPlan> = emptyList()) : CollectionAuthoringDraft {
        override val title get() = plan.title
    }
}
internal data class CollectionAuthoringReadNotice(val collectionId: String, val message: String)

internal data class CollectionAuthoringState(
    val binding: CollectionAuthoringBinding? = null, val generation: Long = 0,
    val busy: Boolean = false, val capabilities: CollectionAuthoringCapabilities? = null,
    val definition: CollectionAuthoringDefinitionState? = null, val draft: CollectionAuthoringDraft? = null,
    val draftNeedsReload: Boolean = false, val priorDraft: CollectionAuthoringDraft? = null,
    val pending: CollectionAuthoringRecord? = null, val lastReceipt: CollectionAuthoringReceipt? = null,
    val lastProposalResult: CollectionProposalSaveResult? = null,
    val storageBlocked: Boolean = false, val message: String? = null,
    val messageCollectionId: String? = null, val readNotice: CollectionAuthoringReadNotice? = null,
) {
    val titleError get() = draft?.title?.let(::collectionTitleError)
    val canSave get() = binding != null && draft != null && titleError == null && !busy && !storageBlocked && pending == null && !draftNeedsReload
    val pendingProtocol get() = pending?.command?.protocol
    val canRetryPendingProposal get() = !busy && !storageBlocked && binding != null &&
        pendingProtocol == CollectionAuthoringProtocol.ProposalCreation &&
        proposalAuthorityMatches(requireNotNull(pending).command.proposalRequest.authority, binding)
}
internal data class CollectionAuthoringAddTarget(val binding: CollectionAuthoringBinding, val libraryId: String, val mediaId: CollectionMediaId)

/** IO is serialized separately from immediate authority invalidation. View dismissal never clears recovery. */
internal class CollectionAuthoringController(
    private val transport: CollectionAuthoringTransport,
    private val journal: CollectionAuthoringJournal,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val onStorageFailure: (Exception) -> Unit = {},
) {
    private val lock = Any()
    private val io = Mutex()
    private val mutable = MutableStateFlow(CollectionAuthoringState())
    val state: StateFlow<CollectionAuthoringState> = mutable.asStateFlow()
    private var closed = false
    private data class ProposalOrigin(val binding: CollectionAuthoringBinding, val generation: Long, val requestId: String, val visitId: String)
    private var proposalOrigin: ProposalOrigin? = null
    fun bind(binding: CollectionAuthoringBinding?) {
        val generation = synchronized(lock) {
            if (closed || mutable.value.binding == binding) return
            val generation = mutable.value.generation + 1
            proposalOrigin = null
            mutable.value = CollectionAuthoringState(binding = binding, generation = generation)
            generation
        }
        if (binding != null) scope.launch(dispatcher) { io.withLock { restore(binding, generation) } }
    }
    fun close() = synchronized(lock) {
        closed = true; proposalOrigin = null; mutable.value = CollectionAuthoringState(generation = mutable.value.generation + 1)
    }
    private fun current(binding: CollectionAuthoringBinding, generation: Long) = synchronized(lock) {
        !closed && mutable.value.binding == binding && mutable.value.generation == generation && transport.isCurrent(binding)
    }
    private fun publish(binding: CollectionAuthoringBinding, generation: Long, change: (CollectionAuthoringState) -> CollectionAuthoringState) = synchronized(lock) {
        if (current(binding, generation)) mutable.value = change(mutable.value)
    }
    private fun restore(binding: CollectionAuthoringBinding, generation: Long) {
        if (!current(binding, generation)) return
        try {
            val saved = journal.read(binding.scope)
            publish(binding, generation) { it.copy(pending = saved?.takeIf { r -> r.resolution == null },
                lastReceipt = saved?.resolution?.receipt,
                lastProposalResult = saved?.resolution?.proposalReceipt?.takeIf { r -> proposalAuthorityMatches(r.authority, binding) }
                    ?.let { r -> proposalResult(binding, generation, r) }, storageBlocked = false) }
        } catch (failure: Exception) {
            onStorageFailure(failure)
            publish(binding, generation) { it.copy(storageBlocked = true, message = "Collection recovery storage needs inspection; Save is unavailable") }
        }
    }
    private fun proposalResult(binding: CollectionAuthoringBinding, generation: Long, receipt: CollectionProposalCreationReceipt): CollectionProposalSaveResult {
        val origin = proposalOrigin?.takeIf { it.binding == binding && it.generation == generation && it.requestId == receipt.request_id }
        return CollectionProposalSaveResult(receipt, binding, generation, origin?.visitId)
    }
    private fun action(expectedDraft: String? = null, readCollectionId: String? = null, messageCollectionId: String? = null, work: suspend (CollectionAuthoringBinding, Long) -> Unit): Job? {
        val captured = synchronized(lock) {
            val s = mutable.value
            val binding = s.binding ?: return null
            if (closed || s.busy || s.storageBlocked || !transport.isCurrent(binding) || (expectedDraft != null && (s.draft?.id != expectedDraft || s.draftNeedsReload || s.titleError != null))) return null
            mutable.value = if (readCollectionId != null) s.copy(busy = true, readNotice = null,
                message = s.message.takeIf { s.pending != null },
                messageCollectionId = s.messageCollectionId.takeIf { s.pending != null })
            else s.copy(busy = true, message = null,
                messageCollectionId = s.pending?.command?.collection ?: messageCollectionId ?: s.draft?.takeIf { it.id == expectedDraft }?.collectionId())
            binding to s.generation
        }
        return scope.launch(dispatcher) {
            io.withLock {
                val (binding, generation) = captured
                try {
                    if (current(binding, generation)) work(binding, generation)
                } catch (cancelled: CancellationException) { throw cancelled }
                catch (_: Exception) { publish(binding, generation) {
                    if (readCollectionId != null) it.copy(readNotice = CollectionAuthoringReadNotice(readCollectionId,
                        "Collection editing could not be loaded"))
                    else it.copy(message = if (it.pending != null) "Save outcome unknown; original operation retained"
                        else "Collection changes could not be prepared")
                } }
                finally { publish(binding, generation) { it.copy(busy = false) } }
            }
        }
    }
    private suspend fun capabilities(binding: CollectionAuthoringBinding, generation: Long): CollectionAuthoringCapabilities {
        val reply = transport.capabilities(binding)
        val capabilities = (reply as? CollectionAuthoringReply.Success)?.value
        require(capabilities?.schema_version == 1) { "Collection authoring unsupported" }
        publish(binding, generation) { it.copy(capabilities = capabilities) }
        return capabilities
    }
    /** Caller supplies the exact admitted shared Browse result again if filters/order change. */
    fun beginBrowse(capture: CollectionBrowseCapture, title: String, base: CollectionAuthoringDefinitionState? = null) = action(messageCollectionId = base?.collection_id) { binding, generation ->
        require(capture.binding == binding)
        if (base != null) {
            val current = synchronized(lock) { mutable.value }
            require(!current.draftNeedsReload && current.definition == base)
            authoringUuid(base.collection_id)
            require(base.schema_version == 1 && base.authority == binding.observationAuthority && base.definition_revision >= 0)
            require(base.definition["kind"]?.jsonPrimitive?.content == "browse_query")
        }
        val supported = capabilities(binding, generation)
        require(supported.supports(capture.order.query, capture.mediaType) && capture.order.items.size <= supported.max_query_members)
        val preview = (transport.preview(binding, capture.input) as? CollectionAuthoringReply.Success)?.value
            ?: error("Collection preview unavailable")
        capture.validate(preview)
        publish(binding, generation) { it.copy(definition = base,
            draft = CollectionAuthoringDraft.Browse(UUID.randomUUID().toString(), title, capture, preview, base),
            priorDraft = if (it.draftNeedsReload) it.draft else it.priorDraft, draftNeedsReload = false) }
    }
    /** Open is read-only. A Browse query is handed to the shared Library view; no Save is inferred. */
    fun open(collectionId: String) = action(readCollectionId = collectionId) { binding, generation ->
        authoringUuid(collectionId)
        val supported = capabilities(binding, generation)
        val reply = transport.definition(binding, collectionId)
        if (reply == CollectionAuthoringReply.Unsupported) {
            publish(binding, generation) { it.copy(readNotice = CollectionAuthoringReadNotice(collectionId,
                "Editing is unavailable for this collection")) }
            return@action
        }
        val definition = (reply as? CollectionAuthoringReply.Success)?.value
            ?: error("Collection definition unavailable")
        require(definition.schema_version == 1 && definition.collection_id == collectionId && definition.authority == binding.observationAuthority)
        val kind = definition.definition["kind"]?.jsonPrimitive?.content
        val plan = if (supported.atomic_edit_v1 && (kind == "manual" || kind == "live")) {
            val snapshot = (transport.members(binding, collectionId) as? CollectionAuthoringReply.Success)?.value
                ?: error("Complete collection edit base unavailable")
            snapshot.validate(binding)
            require(snapshot.state == definition)
            CollectionAuthoringDraft.Members(UUID.randomUUID().toString(), CollectionEditPlan(snapshot))
        } else null
        publish(binding, generation) { it.copy(definition = definition, draft = plan,
            priorDraft = if (it.draftNeedsReload) it.draft else it.priorDraft, draftNeedsReload = false,
            readNotice = if (plan == null && kind != "browse_query") CollectionAuthoringReadNotice(collectionId,
                "This collection's definition is preserved; editing is unavailable") else null) }
    }
    fun dismiss(expectedDraft: String) = synchronized(lock) {
        val s = mutable.value
        if (!s.busy && s.draft?.id == expectedDraft) mutable.value = s.copy(draft = null, definition = null, draftNeedsReload = false)
    }
    private fun edit(expectedDraft: String, recordUndo: Boolean = true, change: (CollectionAuthoringDraft) -> CollectionAuthoringDraft) = synchronized(lock) {
        val s = mutable.value; val binding = s.binding ?: return@synchronized
        if (s.busy || s.storageBlocked || s.pending != null || !transport.isCurrent(binding)) return@synchronized
        val draft = s.draft?.takeIf { it.id == expectedDraft } ?: return@synchronized
        val changed = change(draft)
        val next = if (recordUndo && draft is CollectionAuthoringDraft.Members && changed is CollectionAuthoringDraft.Members && changed.plan != draft.plan)
            changed.copy(undoPlans = (draft.undoPlans + draft.plan).takeLast(s.capabilities?.max_batch_edits?.coerceIn(1, 512) ?: 512)) else changed
        mutable.value = s.copy(draft = next, message = null)
    }
    fun undo(expectedDraft: String) = edit(expectedDraft, recordUndo = false) { draft ->
        if (draft !is CollectionAuthoringDraft.Members || draft.undoPlans.isEmpty()) draft
        else draft.copy(id = UUID.randomUUID().toString(), plan = draft.undoPlans.last(), undoPlans = draft.undoPlans.dropLast(1))
    }
    fun rename(expectedDraft: String, title: String) = edit(expectedDraft) { draft ->
        // Preserve an editable invalid name and expose its error; never journal it.
        if (title.toByteArray(Charsets.UTF_8).size > 4096) return@edit draft
        when (draft) {
            is CollectionAuthoringDraft.Browse -> draft.copy(id = UUID.randomUUID().toString(), title = title)
            is CollectionAuthoringDraft.Members -> draft.copy(id = UUID.randomUUID().toString(), plan = draft.plan.copy(title = title))
        }
    }
    fun remove(expectedDraft: String, key: String) = edit(expectedDraft) { draft ->
        require(draft is CollectionAuthoringDraft.Members && key in draft.plan.orderKeys)
        val plan = draft.plan
        draft.copy(id = UUID.randomUUID().toString(), plan = plan.copy(
            removedKeys = if (plan.snapshot.items.any { it.item_key == key }) plan.removedKeys + key else plan.removedKeys,
            additions = plan.additions.filterNot { it.clientKey == key }, orderKeys = plan.orderKeys - key))
    }
    fun move(expectedDraft: String, key: String, delta: Int) = edit(expectedDraft) { draft ->
        require(draft is CollectionAuthoringDraft.Members && delta in setOf(-1, 1))
        val keys = draft.plan.orderKeys.toMutableList(); val from = keys.indexOf(key); require(from >= 0)
        val to = (from + delta).coerceIn(keys.indices)
        keys.removeAt(from); keys.add(to, key)
        draft.copy(id = UUID.randomUUID().toString(), plan = draft.plan.copy(orderKeys = keys))
    }
    fun add(expectedDraft: String, target: CollectionAuthoringAddTarget) = edit(expectedDraft) { draft ->
        require(draft is CollectionAuthoringDraft.Members && target.binding == mutable.value.binding &&
            target.libraryId in target.binding.index.route.permittedLibraries)
        val plan = draft.plan
        val existing = plan.snapshot.items.firstOrNull { it.media_id == target.mediaId }
        when {
            existing != null && existing.item_key in plan.removedKeys -> draft.copy(id = UUID.randomUUID().toString(),
                plan = plan.copy(removedKeys = plan.removedKeys - existing.item_key, orderKeys = plan.orderKeys + existing.item_key))
            existing != null || plan.additions.any { it.mediaId == target.mediaId } -> draft
            else -> {
                val added = CollectionStagedAddition(UUID.randomUUID().toString(), target.mediaId)
                draft.copy(id = UUID.randomUUID().toString(), plan = plan.copy(
                    additions = plan.additions + added, orderKeys = plan.orderKeys + added.clientKey))
            }
        }
    }
    fun save(expectedDraft: String) = action(expectedDraft) { binding, generation ->
        // Re-read recovery on the IO owner before minting a command. A restored pending write wins.
        restore(binding, generation)
        val s = synchronized(lock) { mutable.value }
        require(s.binding == binding && s.generation == generation && s.pending == null && !s.storageBlocked)
        val draft = requireNotNull(s.draft).also { require(it.id == expectedDraft) }
        val command = when (draft) {
            is CollectionAuthoringDraft.Browse -> {
                require(draft.capture.binding == binding)
                draft.capture.validate(draft.preview)
                collectionBrowseCommand(draft.title, draft.capture.input, draft.preview, draft.base?.collection_id, draft.base?.definition_revision)
            }
            is CollectionAuthoringDraft.Members -> { draft.plan.snapshot.validate(binding); draft.plan.command(requireNotNull(s.capabilities)) }
        }
        val record = CollectionAuthoringRecord.pending(binding.scope, command)
        if (!current(binding, generation)) return@action
        try { journal.pending(record) }
        catch (_: Exception) {
            publish(binding, generation) { it.copy(storageBlocked = true, message = "Save was not sent; collection recovery could not be stored") }
            return@action
        }
        publish(binding, generation) { it.copy(pending = record) }
        if (!current(binding, generation)) return@action
        when (val reply = transport.submit(binding, command)) {
            is CollectionAuthoringReply.Success -> accept(binding, generation, record, CollectionAuthoringResolution(receipt = reply.value))
            else -> publish(binding, generation) { it.copy(message = "Save outcome unknown; Check saved result keeps this operation identity") }
        }
    }
    /** Capture is detached at the action boundary; the creation ID is minted only after recovery admission. */
    fun saveProposal(capture: CollectionProposalSaveCapture): Job? {
        val frozen = capture.snapshot()
        return action { binding, generation ->
            require(frozen.binding == binding)
            restore(binding, generation)
            val s = synchronized(lock) { mutable.value }
            require(s.binding == binding && s.generation == generation && s.pending == null && !s.storageBlocked)
            if (!current(binding, generation)) return@action
            val command = frozen.request(UUID.randomUUID().toString()).command()
            val record = CollectionAuthoringRecord.pending(binding.scope, command)
            try { journal.pending(record) }
            catch (_: Exception) {
                publish(binding, generation) { it.copy(storageBlocked = true, message = "Save was not sent; collection recovery could not be stored") }
                return@action
            }
            publish(binding, generation) {
                proposalOrigin = ProposalOrigin(binding, generation, command.operation, frozen.reviewVisitId)
                it.copy(pending = record, lastProposalResult = null, lastReceipt = null)
            }
            if (!current(binding, generation)) return@action
            when (val reply = transport.submitProposal(binding, command)) {
                is CollectionAuthoringReply.Success -> accept(binding, generation, record, CollectionAuthoringResolution(proposalReceipt = reply.value))
                else -> publish(binding, generation) { it.copy(message = "Save outcome unknown; Check saved result keeps this request identity") }
            }
        }
    }
    /** GET only: absence, offline or generic rejection is not permission to send the write again. */
    fun checkPending() = action { binding, generation ->
        restore(binding, generation)
        val record = synchronized(lock) { mutable.value.pending } ?: return@action
        if (record.command.protocol == CollectionAuthoringProtocol.ProposalCreation) {
            val reply = transport.proposalReceipt(binding, record.command)
            if (reply is CollectionAuthoringReply.Success)
                accept(binding, generation, record, CollectionAuthoringResolution(proposalReceipt = reply.value))
            else publish(binding, generation) { it.copy(message = "Saved result is still unknown; original request retained") }
            return@action
        }
        val supported = capabilities(binding, generation)
        if (supported.terminal_operation_resolution_v1) {
            val reply = transport.outcome(binding, record.command)
            if (reply is CollectionAuthoringReply.Success) acceptOutcome(binding, generation, record, reply.value)
            else publish(binding, generation) { it.copy(message = "Saved result is still unknown; operation retained") }
        } else {
            val reply = transport.receipt(binding, record.command)
            if (reply is CollectionAuthoringReply.Success) accept(binding, generation, record, CollectionAuthoringResolution(receipt = reply.value))
            else publish(binding, generation) { it.copy(message = "No confirmed receipt; operation retained. This server does not support terminal resolution") }
        }
    }
    /** Explicit exact resolution is negotiated separately; never invoked by bind, reconnect or Back. */
    fun resolvePending() = action { binding, generation ->
        restore(binding, generation)
        val record = synchronized(lock) { mutable.value.pending } ?: return@action
        require(record.command.protocol == CollectionAuthoringProtocol.BrowseEdit)
        require(capabilities(binding, generation).terminal_operation_resolution_v1)
        val reply = transport.resolve(binding, record.command)
        if (reply is CollectionAuthoringReply.Success) acceptOutcome(binding, generation, record, reply.value)
        else publish(binding, generation) { it.copy(message = "Resolution remains unknown; operation retained") }
    }
    /** Deliberate retry only: same stored ID/body, never a fresh creation or a legacy resolver. */
    fun retryPendingProposal() = action { binding, generation ->
        restore(binding, generation)
        val record = synchronized(lock) { mutable.value.pending } ?: return@action
        require(record.command.protocol == CollectionAuthoringProtocol.ProposalCreation)
        record.command.validate(); record.command.proposalRequest.validateBinding(binding)
        if (!current(binding, generation)) return@action
        val reply = transport.submitProposal(binding, record.command)
        if (reply is CollectionAuthoringReply.Success)
            accept(binding, generation, record, CollectionAuthoringResolution(proposalReceipt = reply.value))
        else publish(binding, generation) { it.copy(message = "Retry outcome unknown; original request retained") }
    }
    private fun acceptOutcome(binding: CollectionAuthoringBinding, generation: Long, record: CollectionAuthoringRecord, result: CollectionAuthoringOperationResult) {
        require(result.schema_version == 1 && result.server_id == record.scope.server && result.account_id == record.scope.account)
        when (result.outcome.getValue("kind").jsonPrimitive.content) {
            "committed" -> accept(binding, generation, record, CollectionAuthoringResolution(receipt = collectionAuthoringJson.decodeFromJsonElement(result.outcome.getValue("receipt"))))
            "rejected" -> {
                val rejection = result.outcome.getValue("rejection").jsonObject
                require(rejection.getValue("operation_id").jsonPrimitive.content == record.command.operation)
                require(rejection.getValue("payload_hash").jsonPrimitive.content == record.command.payloadHash)
                accept(binding, generation, record, CollectionAuthoringResolution(rejection = rejection.getValue("reason").jsonPrimitive.content))
            }
            "unresolved" -> {
                require(result.outcome.getValue("operation_id").jsonPrimitive.content == record.command.operation)
                publish(binding, generation) { it.copy(message = "Operation is unresolved; keep its identity") }
            }
            else -> error("Unsupported collection outcome")
        }
    }
    private fun accept(binding: CollectionAuthoringBinding, generation: Long, record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution) {
        resolution.validate(record.command)
        if (resolution.proposalReceipt != null) record.command.proposalRequest.validateBinding(binding)
        // Persist even if UI authority changed after a request completed; never disclose across scopes.
        try { journal.resolve(record, resolution) }
        catch (_: Exception) {
            publish(binding, generation) { it.copy(storageBlocked = true, message = "Server result received; local recovery durability is uncertain") }
            return
        }
        publish(binding, generation) { s -> s.copy(pending = null, lastReceipt = resolution.receipt,
            lastProposalResult = resolution.proposalReceipt?.let { proposalResult(binding, generation, it) },
            draft = if (resolution.receipt != null) null else s.draft,
            draftNeedsReload = if (resolution.proposalReceipt != null) s.draftNeedsReload else resolution.rejection != null,
            message = when {
                resolution.proposalReceipt?.collection_available == false -> "Collection was saved; it is no longer available"
                resolution.proposalReceipt != null || resolution.receipt != null -> "Collection saved"
                else -> "Collection changed; reload and review before saving again"
            }) }
    }
}

internal fun CollectionAuthoringDraft.collectionId(): String? = when (this) {
    is CollectionAuthoringDraft.Browse -> base?.collection_id
    is CollectionAuthoringDraft.Members -> plan.snapshot.state.collection_id
}

/** Presentation scope only. Pending recovery remains account-wide and continues to fence all writes. */
internal fun CollectionAuthoringState.forCollection(collectionId: String?): CollectionAuthoringState {
    val definition = definition?.takeIf { it.collection_id == collectionId }
    val draft = draft?.takeIf { it.collectionId() == collectionId && collectionId != null }
    return copy(definition = definition, draft = draft,
        draftNeedsReload = draftNeedsReload && (definition != null || draft != null),
        message = message.takeIf { storageBlocked || pending != null || collectionId != null && messageCollectionId == collectionId },
        readNotice = readNotice?.takeIf { it.collectionId == collectionId })
}
