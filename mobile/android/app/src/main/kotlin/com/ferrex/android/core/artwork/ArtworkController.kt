package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.File

interface ArtworkJournal { fun load(): ArtworkDraft?; fun save(draft: ArtworkDraft?) }
/** Account-bound owner: exact command is durable before dispatch; presentation reads never change programming. */
class ArtworkController(val authority: CollectionAuthority, private val transport: ArtworkTransport, private val scope: CoroutineScope,
    private val journal: ArtworkJournal, private val current: () -> Boolean, private val changed: (ArtworkEntity) -> Unit = {}) {
    private val mutable = MutableStateFlow(ArtworkState())
    val state: StateFlow<ArtworkState> = mutable
    private val reads = mutableSetOf<ArtworkEntity>()
    private var closed = false
    private var storageBlocked = false
    private var candidateJob: Job? = null
    private var candidateSerial = 0L
    private fun admitted() = !closed && !storageBlocked && current()
    init {
        try { mutable.value = mutable.value.copy(draft = journal.load(), message = null) }
        catch (_: Exception) { storageBlocked = true; mutable.value = mutable.value.copy(message = "Artwork recovery could not be read. Editing is unavailable.") }
        checkAvailability()
    }
    fun checkAvailability() {
        if(!admitted()) return
        scope.launch { when (val r = transport.capabilities(authority)) {
            is ApiResult.Success -> if (admitted()) mutable.value = mutable.value.copy(supported = r.data.supported, sourceMetadataVersion = r.data.sourceMetadataVersion)
            else -> if(admitted()) mutable.value = mutable.value.copy(supported = false, sourceMetadataVersion = null)
        } }
    }
    fun close() { closed = true; clearCandidateSearch() }
    fun clearCandidateSearch() {
        candidateJob?.cancel(); candidateJob = null
        mutable.value = mutable.value.copy(search = ArtworkCandidateSearch(serial = ++candidateSerial))
    }
    private fun canSearch() = admitted() && state.value.supported && !state.value.busy &&
        state.value.draft?.let { !it.pending && !it.conflict } == true

    fun searchCandidates(slot: ArtworkSlot, text: String, retry: Boolean = false) {
        val d = state.value.draft
        if (!canSearch() || d == null) { clearCandidateSearch(); return }
        val query = text.trim()
        val previous = state.value.search
        if (!retry && previous.commandId == d.command.command_id && previous.slot == slot && previous.query == query) return
        clearCandidateSearch()
        val serial = candidateSerial
        val tooLong = query.codePointCount(0, query.length) > ArtworkSearchLimits.QUERY
        mutable.value = mutable.value.copy(search = ArtworkCandidateSearch(serial, d.command.command_id, slot, query,
            loading = query.isNotEmpty() && !tooLong, error = if (tooLong) "Use at most 256 characters." else null))
        if (query.isEmpty() || tooLong) return
        candidateJob = scope.launch {
            delay(ArtworkSearchLimits.DEBOUNCE_MS)
            val result = transport.candidates(authority, slot, query)
            currentCoroutineContext().ensureActive()
            if (!canSearch()) { if (state.value.search.serial == serial) clearCandidateSearch(); return@launch }
            val active = state.value.search
            if (active.serial != serial || state.value.draft?.command?.command_id != d.command.command_id) return@launch
            mutable.value = mutable.value.copy(search = when (result) {
                is ApiResult.Success -> active.copy(loading = false, choices = result.data.choices.take(ArtworkSearchLimits.CHOICES), more = result.data.more)
                else -> active.copy(loading = false, error = "Artwork search could not be completed. Try again.")
            })
        }
    }
    fun selectCandidate(serial: Long, choice: ArtworkChoice): Boolean {
        val s = state.value.search
        val d = state.value.draft ?: return false
        if (!canSearch() || s.loading || s.serial != serial || s.commandId != d.command.command_id ||
            s.slot == null || choice !in s.choices || (s.slot != ArtworkSlot.Thumbnail && choice.key.category != s.slot.category)) return false
        val value = ArtworkOverride(ArtworkSource("existing", iid = choice.key.iid))
        edit(s.slot, value)
        return state.value.draft?.command?.variant(s.slot) == value
    }
    fun refresh(entity: ArtworkEntity) {
        if (!admitted() || !state.value.supported || !reads.add(entity)) return
        scope.launch { try { when(val r = transport.read(authority, entity)) {
            is ApiResult.Success -> if(admitted()) mutable.value = mutable.value.copy(presentations = (mutable.value.presentations + (entity to r.data)).entries.toList().takeLast(128).associate { it.toPair() })
            else -> if(admitted()) mutable.value = mutable.value.copy(presentations = mutable.value.presentations - entity)
        } } finally { reads.remove(entity) } }
    }
    fun open(entity: ArtworkEntity, title: String) {
        if (!admitted() || !state.value.supported || state.value.busy || state.value.draft != null) return
        mutable.value = mutable.value.copy(busy = true, message = null)
        scope.launch { when(val r = transport.read(authority, entity)) {
            is ApiResult.Success -> if(admitted()) {
                setDraft(ArtworkDraft(entity, title, r.data, r.data.command()))
                mutable.value = mutable.value.copy(presentations = mutable.value.presentations + (entity to r.data), busy = false)
            }
            else -> if(admitted()) mutable.value = mutable.value.copy(busy = false, message = "Artwork could not be opened. Try again.")
        } }
    }
    private fun setDraft(draft: ArtworkDraft?): Boolean = try {
        journal.save(draft); mutable.value = mutable.value.copy(draft = draft); true
    } catch (_: Exception) { mutable.value = mutable.value.copy(message = "Could not preserve artwork changes. Free storage and try again.", busy = false); false }
    fun edit(slot: ArtworkSlot, value: ArtworkOverride?) {
        val d = state.value.draft ?: return
        if (!admitted() || d.pending || d.conflict || state.value.busy) return
        if(setDraft(d.copy(command = d.command.replacing(slot, value)))) { pruneStages(); mutable.value = mutable.value.copy(message = null) }
    }
    fun reset() { ArtworkSlot.entries.forEach { edit(it, null) } }
    fun importImage(slot: ArtworkSlot, copyImage: suspend () -> Pair<String, String>?) {
        if(!admitted() || !state.value.supported || state.value.busy || state.value.draft?.pending != false) return
        mutable.value = mutable.value.copy(busy = true, message = null)
        scope.launch {
            val image = withContext(NonCancellable) { copyImage() }
            if(!admitted()) { image?.let { File(it.first).delete() }; return@launch }
            mutable.value = mutable.value.copy(busy = false)
            if(image == null) message("Choose a JPEG, PNG or WebP up to 8 MiB, 20 megapixels and 8192 pixels per side.")
            else stage(slot, image.first, image.second)
        }
    }
    fun stage(slot: ArtworkSlot, path: String, mime: String) {
        val d = state.value.draft ?: return
        if (!admitted() || d.pending || d.conflict || state.value.busy || d.stages.size >= 8) { File(path).delete(); return }
        val stage = ArtworkStage(java.util.UUID.randomUUID().toString(), path, mime, slot)
        if (setDraft(d.copy(stages = d.stages + stage))) upload(stage.id) else File(path).delete()
    }
    fun upload(id: String) {
        val d = state.value.draft ?: return
        val stage = d.stages.find { it.id == id && it.uploaded == null } ?: return
        if (!admitted() || !state.value.supported || d.pending || state.value.busy) return
        mutable.value = mutable.value.copy(busy = true, message = null)
        scope.launch {
            val r = withContext(Dispatchers.IO) { try {
                val file = File(stage.path)
                if (file.length() !in 1..8 * 1024 * 1024) ApiResult.ParseError("Image file unavailable")
                else transport.upload(authority, stage.id, file.readBytes(), stage.mime)
            } catch (_: Exception) { ApiResult.ParseError("Image file unavailable") } }
            if(!admitted()) return@launch
            mutable.value = mutable.value.copy(busy = false)
            when(r) {
                is ApiResult.Success -> {
                    val latest = state.value.draft ?: return@launch
                    setDraft(latest.copy(stages = latest.stages.map { if(it.id == stage.id) it.copy(uploaded = r.data) else it },
                        command = latest.command.replacing(stage.slot, ArtworkOverride(ArtworkSource("upload", upload_id = stage.id)))))
                    pruneStages()
                }
                else -> mutable.value = mutable.value.copy(message = when((r as? ApiResult.HttpError)?.code) {
                    413, 422, 400 -> "This image could not be processed. Choose a JPEG, PNG or WebP up to 8 MiB and 20 megapixels."
                    409 -> "Upload could not be accepted. Discard this upload and choose the image again."
                    else -> "Upload not confirmed. Retry the same image, or discard it."
                })
            }
        }
    }
    fun message(value: String) { mutable.value = mutable.value.copy(message = value) }
    fun save() {
        val d = state.value.draft ?: return
        if(!admitted() || state.value.busy || d.conflict) return
        if(!state.value.supported) { message("Artwork editing is unavailable. Check the connection and server version."); return }
        // Do not silently commit with a selected upload still unresolved.
        if(d.stages.any { it.uploaded == null }) { message("Retry or discard the unfinished upload before saving."); return }
        if(!d.canSave()) return
        clearCandidateSearch()
        if(!d.pending && !setDraft(d.copy(pending = true))) return
        dispatch()
    }
    private fun dispatch() {
        val d = state.value.draft?.takeIf { it.pending } ?: return
        mutable.value = mutable.value.copy(busy = true, message = null)
        scope.launch {
            val result = transport.save(authority, d.entity, d.command)
            if (!admitted()) return@launch
            mutable.value = mutable.value.copy(busy = false)
            when(result) {
                is ApiResult.Success -> {
                    mutable.value = mutable.value.copy(presentations = mutable.value.presentations + (d.entity to result.data))
                    // Journal must acknowledge before cleanup. A crash before this point safely retries the exact receipt.
                    if(setDraft(null)) { cleanup(d.stages, attached = setOfNotNull(d.command.poster?.source?.upload_id, d.command.backdrop?.source?.upload_id, d.command.thumbnail?.source?.upload_id)); changed(d.entity) }
                }
                is ApiResult.HttpError -> if(result.code in setOf(400,403,404,409,413,422)) {
                    setDraft(d.copy(pending = false, conflict = result.code == 409))
                    message(if(result.code == 409) "Artwork changed elsewhere. Reload the latest artwork before editing again." else "Artwork was not saved (HTTP ${result.code}). Your draft is retained.")
                } else message("Save not confirmed. Retry to check and finish this save before leaving.")
                else -> message("Save not confirmed. Retry to check and finish this save before leaving.")
            }
        }
    }
    fun discardStage(id: String) {
        val d = state.value.draft ?: return
        if(!admitted() || state.value.busy || d.pending) return
        val stage = d.stages.find { it.id == id } ?: return
        var command = d.command
        ArtworkSlot.entries.forEach { slot -> if(command.variant(slot)?.source?.upload_id == id) command = command.replacing(slot, null) }
        if(setDraft(d.copy(stages = d.stages.filterNot { it.id == id }, command = command))) cleanup(listOf(stage))
    }
    fun dismiss(): Boolean {
        val d = state.value.draft ?: return true
        if(!admitted() || state.value.busy || d.pending) { message("Wait for the current operation, or retry the unconfirmed save before leaving."); return false }
        clearCandidateSearch()
        if(!setDraft(null)) return false
        cleanup(d.stages); mutable.value = mutable.value.copy(message = null); return true
    }
    fun reload() {
        val d = state.value.draft ?: return
        if(d.pending || state.value.busy || !admitted()) return
        if(dismiss()) open(d.entity, d.title)
    }
    private fun pruneStages() {
        val d = state.value.draft ?: return
        if(d.pending) return
        val referenced = ArtworkSlot.entries.mapNotNull { d.command.variant(it)?.source?.upload_id }.toSet()
        val unused = d.stages.filter { it.uploaded != null && it.id !in referenced }
        if(unused.isNotEmpty() && setDraft(d.copy(stages = d.stages - unused.toSet()))) cleanup(unused)
    }
    private fun cleanup(stages: List<ArtworkStage>, attached: Set<String> = emptySet()) {
        scope.launch { withContext(Dispatchers.IO) { stages.forEach {
            if(it.id !in attached) transport.cancel(authority, it.id) // Server's 24-hour expiry also bounds interrupted cleanup.
            File(it.path).delete()
        } } }
    }
}
