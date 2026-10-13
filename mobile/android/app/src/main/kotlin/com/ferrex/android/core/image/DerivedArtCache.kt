package com.ferrex.android.core.image

import java.lang.ref.WeakReference
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class DerivedArtwork<T>(val value: T, val bytes: Int)
internal sealed interface DerivedArtValue<out T> {
    data object Idle : DerivedArtValue<Nothing>
    data class Pending(val claim: Long) : DerivedArtValue<Nothing>
    data class Ready<T>(val artwork: DerivedArtwork<T>) : DerivedArtValue<T>
    data class NoResult(val reason: String, val deferred: Boolean = false) : DerivedArtValue<Nothing>
}

internal class DerivedArtEntry<T> {
    private val lock = Any()
    private val permits = mutableListOf<WeakReference<PosterSeedPermit>>()
    private var sequence = 0L
    private var retired = false
    private val mutable = MutableStateFlow<DerivedArtValue<T>>(DerivedArtValue.Idle)
    val state = mutable.asStateFlow()
    private fun authorized(): Boolean {
        permits.removeAll { it.get()?.current() != true }
        return !retired && permits.isNotEmpty()
    }
    fun attach(permit: PosterSeedPermit) = synchronized(lock) {
        if (!authorized() && mutable.value is DerivedArtValue.Pending) mutable.value = DerivedArtValue.Idle
        if (!retired) permits += WeakReference(permit)
    }
    fun release(permit: PosterSeedPermit) = synchronized(lock) {
        permit.close()
        if (!authorized() && mutable.value is DerivedArtValue.Pending) mutable.value = DerivedArtValue.Idle
    }
    fun claim(): Long? = synchronized(lock) {
        val value = mutable.value
        if (!authorized() || (value != DerivedArtValue.Idle && (value !is DerivedArtValue.NoResult || !value.deferred))) null
        else (++sequence).also { mutable.value = DerivedArtValue.Pending(it) }
    }
    fun current(claim: Long) = synchronized(lock) {
        authorized() && (mutable.value as? DerivedArtValue.Pending)?.claim == claim
    }
    fun complete(claim: Long, value: DerivedArtValue<T>) = synchronized(lock) {
        if ((mutable.value as? DerivedArtValue.Pending)?.claim == claim)
            mutable.value = if (authorized()) value else DerivedArtValue.Idle
    }
    fun abandon(claim: Long) = synchronized(lock) {
        if ((mutable.value as? DerivedArtValue.Pending)?.claim == claim) mutable.value = DerivedArtValue.Idle
    }
    fun retire() = synchronized(lock) {
        retired = true; sequence++; permits.clear(); mutable.value = DerivedArtValue.Idle
        // Drop published references. Never recycle pixels that an in-flight frame may still hold.
    }
}

/** Owned by the existing scoped Coil cache. Queue sources contain only weak bitmap references. */
internal class DerivedArtCache<T>(
    private val scope: CoroutineScope,
    private val prepare: (PosterSeedRead, () -> Boolean) -> DerivedArtwork<T>?,
) {
    private data class Work<T>(val entry: DerivedArtEntry<T>, val claim: Long, val source: PosterSeedSource)
    private val lock = Any()
    private val entries = LinkedHashMap<Any, DerivedArtEntry<T>>(MAX_ENTRIES + 1, .75f, true)
    private val queue = ArrayDeque<Work<T>>()
    private var running = false
    @Volatile private var closed = false

    fun entry(identity: Any): DerivedArtEntry<T>? = synchronized(lock) {
        if (closed) return@synchronized null
        val value = entries.getOrPut(identity) { DerivedArtEntry() }
        while (entries.size > MAX_ENTRIES) entries.remove(entries.keys.first())?.retire()
        value
    }
    fun submit(entry: DerivedArtEntry<T>, source: PosterSeedSource) {
        val claim = entry.claim() ?: return
        synchronized(lock) {
            if (closed || queue.size >= MAX_QUEUED) {
                entry.complete(claim, DerivedArtValue.NoResult(if (closed) "loader-closed" else "queue-full", deferred = !closed)); return
            }
            queue.addLast(Work(entry, claim, source))
            if (!running) { running = true; scope.launch { drain() } }
        }
    }
    fun close() {
        synchronized(lock) {
            closed = true
            entries.values.forEach { it.retire() }; entries.clear()
            queue.forEach { it.entry.abandon(it.claim) }; queue.clear()
        }
        scope.cancel()
    }
    private suspend fun drain() {
        while (true) {
            val work = synchronized(lock) {
                if (closed || queue.isEmpty()) { running = false; return }
                queue.removeFirst()
            }
            prepare(work)
        }
    }
    private suspend fun prepare(work: Work<T>) {
        val (entry, claim, source) = work
        if (closed || !entry.current(claim) || !source.valid()) { entry.abandon(claim); return }
        var read: PosterSeedRead? = null
        try {
            read = source.borrow() ?: return
            val activeRead = read
            val context = currentCoroutineContext()
            fun current(): Boolean {
                context.ensureActive()
                return !closed && entry.current(claim) && source.current(activeRead)
            }
            if (!current()) return
            val pixels = activeRead.width.toLong() * activeRead.height.toLong()
            if (activeRead.width <= 0 || activeRead.height <= 0 || pixels > PosterSeedWorker.MAX_SOURCE_PIXELS) {
                entry.complete(claim, DerivedArtValue.NoResult("source-size-limit")); return
            }
            if (activeRead.hardware && pixels * 4L > PosterSeedWorker.MAX_COPY_BYTES) {
                entry.complete(claim, DerivedArtValue.NoResult("copy-size-limit")); return
            }
            if (activeRead.prepare() > PosterSeedWorker.MAX_COPY_BYTES) {
                entry.complete(claim, DerivedArtValue.NoResult("copy-allocation-limit")); return
            }
            if (!current()) return
            val result = prepare(activeRead, ::current)
            if (!current()) return
            entry.complete(claim, if (result != null && result.bytes in 1..MAX_ENTRY_BYTES) DerivedArtValue.Ready(result)
                else DerivedArtValue.NoResult(if (result == null) "no-visible-pixels" else "derived-size-limit"))
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: OutOfMemoryError) { entry.complete(claim, DerivedArtValue.NoResult("allocation-failed")) }
        catch (_: Exception) { entry.complete(claim, DerivedArtValue.NoResult("bitmap-read-failed")) }
        finally { entry.abandon(claim); runCatching { read?.close() } }
    }
    companion object {
        const val MAX_ENTRIES = 32
        const val MAX_ENTRY_BYTES = 128 * 128 * 4
        const val MAX_BYTES = MAX_ENTRIES * MAX_ENTRY_BYTES
        const val MAX_QUEUED = 8
    }
}
