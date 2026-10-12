package com.ferrex.android.core.browse

import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

internal fun RouteRestoreBinding.layoutScope() = LayoutPreferenceScope(identity.serverUrl, identity.serverId, identity.accountId)

internal data class LayoutPreferenceState(
    val binding: RouteRestoreBinding? = null,
    val choices: LayoutChoices = LayoutChoices(),
    val intentRevision: Long = 0,
    val durableIntentRevision: Long? = null,
    val loading: Boolean = false,
    val storageFailed: Boolean = false,
)

/** Process owner, serialized off-main IO. Visit restoration never calls select(). */
internal class LayoutPreferenceRepository(
    private val store: LayoutPreferenceStore,
    private val currentBinding: () -> RouteRestoreBinding?,
    private val worker: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.IO),
) {
    private sealed interface Work {
        val binding: RouteRestoreBinding
        val generation: Long
        data class Read(override val binding: RouteRestoreBinding, override val generation: Long) : Work
        data class Write(override val binding: RouteRestoreBinding, override val generation: Long, val intent: Long) : Work
    }
    private val lock = Any()
    private val mutable = MutableStateFlow(LayoutPreferenceState())
    val state: StateFlow<LayoutPreferenceState> = mutable.asStateFlow()
    private val queue = Channel<Work>(64)
    private var generation = 0L
    private var intent = 0L
    private var diskRevision = 0L
    private val dirty = mutableSetOf<LayoutView>()
    private var closed = false

    init { worker.launch { for (work in queue) when (work) { is Work.Read -> read(work); is Work.Write -> write(work) } } }

    private fun current(binding: RouteRestoreBinding, token: Long) =
        !closed && token == generation && mutable.value.binding == binding && currentBinding() == binding

    fun bind(next: RouteRestoreBinding?) = synchronized(lock) {
        if (closed || next == mutable.value.binding) return@synchronized
        val previous = mutable.value
        val sameScope = next != null && previous.binding?.layoutScope() == next.layoutScope()
        generation++; intent++; diskRevision = 0
        if (!sameScope) dirty.clear()
        mutable.value = LayoutPreferenceState(next, if (sameScope) previous.choices else LayoutChoices(),
            intentRevision = intent, loading = next != null)
        if (next != null) {
            enqueue(Work.Read(next, generation))
            if (dirty.isNotEmpty()) enqueue(Work.Write(next, generation, intent))
        }
    }

    /** Called only for an explicit admitted user choice; accepted intent is immediate, durability is not. */
    fun select(expected: RouteRestoreBinding, view: LayoutView, choice: LayoutChoice): Boolean = synchronized(lock) {
        if (!current(expected, generation)) return@synchronized false
        intent++; dirty.add(view)
        mutable.value = mutable.value.copy(choices = mutable.value.choices.with(view, choice),
            intentRevision = intent, storageFailed = false)
        enqueue(Work.Write(expected, generation, intent))
        true
    }

    private fun enqueue(work: Work) {
        if (queue.trySend(work).isFailure) mutable.value = mutable.value.copy(loading = false, storageFailed = true)
    }

    private suspend fun read(work: Work.Read) {
        if (!synchronized(lock) { current(work.binding, work.generation) }) return
        val loaded = store.read(work.binding.layoutScope())
        synchronized(lock) {
            if (!current(work.binding, work.generation)) return
            diskRevision = loaded.record?.revision ?: 0
            var choices = loaded.record?.choices ?: LayoutChoices()
            for (view in dirty) choices = choices.with(view, mutable.value.choices.explicit(view))
            mutable.value = mutable.value.copy(choices = choices, loading = false,
                storageFailed = loaded.unreadable,
                durableIntentRevision = mutable.value.intentRevision.takeIf { dirty.isEmpty() && loaded.record != null })
        }
    }

    private suspend fun write(work: Work.Write) {
        val record = synchronized(lock) {
            if (!current(work.binding, work.generation) || work.intent != mutable.value.intentRevision) return
            if (diskRevision == Long.MAX_VALUE) {
                mutable.value = mutable.value.copy(storageFailed = true)
                return
            }
            // Reserve even if fsync later fails: rename may already have made that revision visible.
            diskRevision++
            LayoutPreferenceRecord(scope = work.binding.layoutScope(), revision = diskRevision,
                choices = mutable.value.choices)
        }
        val success = runCatching {
            store.write(record) { rename -> synchronized(lock) {
                if (!current(work.binding, work.generation) || mutable.value.intentRevision != work.intent) false
                else { rename(); true }
            } }
        }.isSuccess
        synchronized(lock) {
            if (!current(work.binding, work.generation)) return
            if (mutable.value.intentRevision != work.intent) return
            if (success) dirty.clear()
            mutable.value = mutable.value.copy(storageFailed = !success,
                durableIntentRevision = if (success) work.intent else mutable.value.durableIntentRevision)
        }
    }

    fun close() = synchronized(lock) {
        closed = true; generation++
        mutable.value = LayoutPreferenceState(intentRevision = ++intent)
        queue.close(); worker.cancel()
    }
}
