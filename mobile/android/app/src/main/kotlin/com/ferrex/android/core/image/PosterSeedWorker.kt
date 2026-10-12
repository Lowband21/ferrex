package com.ferrex.android.core.image

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/** Queue adapters hold weak bitmap references; only borrow() may hold the active source strongly. */
internal interface PosterSeedSource {
    val requestId: Long
    fun borrow(): PosterSeedRead?
    fun valid(): Boolean
    fun current(read: PosterSeedRead): Boolean
}

internal interface PosterSeedRead : AutoCloseable {
    val width: Int
    val height: Int
    val hardware: Boolean
    val config: String
    val colorSpace: String
    fun unchanged(): Boolean
    /** Hardware readback only; returns actual temporary allocation bytes, zero for software. */
    fun prepare(): Long
    fun pixel(x: Int, y: Int): Int
}

/** Poster-only bounded work, independent of image fetching, decoding and rendering. */
internal class PosterSeedWorker(
    private val scope: CoroutineScope,
    private val counters: PosterSeedCounters,
    private val nanoTime: () -> Long = System::nanoTime,
) {
    private data class Work(val memo: PosterSeedMemo, val claim: Long, val source: PosterSeedSource)
    private val lock = Any()
    private val queue = ArrayDeque<Work>()
    private var running = false
    @Volatile private var closed = false

    fun submit(memo: PosterSeedMemo, source: PosterSeedSource) {
        val claim = memo.claim() ?: return
        synchronized(lock) {
            if (closed) { memo.abandon(claim); return }
            if (queue.size == MAX_QUEUED) {
                counters.rejected()
                memo.complete(claim, PosterSeedMemoValue.NoResult("queue-full", deferred = true))
                return
            }
            queue.addLast(Work(memo, claim, source))
            counters.queued(queue.size)
            if (!running) {
                running = true
                scope.launch { drain() }
            }
        }
    }

    fun close() {
        synchronized(lock) {
            closed = true
            queue.forEach { it.memo.abandon(it.claim) }
            queue.clear()
        }
        scope.cancel()
    }

    private suspend fun drain() {
        while (true) {
            val work = synchronized(lock) {
                if (closed || queue.isEmpty()) { running = false; return }
                queue.removeFirst()
            }
            sample(work)
        }
    }

    private suspend fun sample(work: Work) {
        val (memo, claim, source) = work
        if (closed || !memo.current(claim)) { memo.abandon(claim); return }
        val read = try { source.borrow() } catch (_: OutOfMemoryError) {
            memo.complete(claim, PosterSeedMemoValue.NoResult("allocation-failed")); return
        } catch (_: Exception) {
            memo.complete(claim, PosterSeedMemoValue.NoResult("bitmap-read-failed")); return
        } ?: run { memo.abandon(claim); return }
        val sampleId = counters.start()
        var allocation = 0L
        var sampleBufferBytes = 0
        var copyNanos = 0L
        var samplingNanos = 0L
        var count = 0
        var outcome = "cancelled-or-replaced"
        fun current() = !closed && memo.current(claim) && read.unchanged() && source.current(read)
        try {
            currentCoroutineContext().ensureActive()
            if (!current()) return
            val pixels = read.width.toLong() * read.height.toLong()
            if (read.width <= 0 || read.height <= 0 || pixels > MAX_SOURCE_PIXELS) {
                outcome = "source-size-limit"
                memo.complete(claim, PosterSeedMemoValue.NoResult(outcome)); return
            }
            if (read.hardware && pixels * 4L > MAX_COPY_BYTES) {
                outcome = "copy-size-limit"
                memo.complete(claim, PosterSeedMemoValue.NoResult(outcome)); return
            }
            val copyStart = nanoTime()
            try {
                if (read.hardware) counters.copy()
                allocation = read.prepare()
            } finally { copyNanos = nanoTime() - copyStart }
            currentCoroutineContext().ensureActive()
            if (!current()) return
            if (allocation > MAX_COPY_BYTES) {
                outcome = "actual-copy-allocation-limit"
                memo.complete(claim, PosterSeedMemoValue.NoResult(outcome)); return
            }
            val sampleStart = nanoTime()
            try {
                val samples = IntArray(PosterSeedReducer.SAMPLE_COUNT)
                sampleBufferBytes = samples.size * Int.SIZE_BYTES
                for (i in samples.indices) {
                    if (i % PosterSeedReducer.EDGE == 0) {
                        currentCoroutineContext().ensureActive()
                        if (!current()) return
                    }
                    samples[i] = read.pixel(PosterSeedReducer.coordinate(i % PosterSeedReducer.EDGE, read.width),
                        PosterSeedReducer.coordinate(i / PosterSeedReducer.EDGE, read.height))
                    count++
                }
                val seed = PosterSeedReducer.reduce(samples)
                if (!current()) return
                outcome = if (seed == null) "no-visible-pixels" else "ready"
                memo.complete(claim, seed?.let { PosterSeedMemoValue.Ready(it) } ?: PosterSeedMemoValue.NoResult(outcome))
            } finally { samplingNanos = nanoTime() - sampleStart }
        } catch (error: CancellationException) {
            throw error
        } catch (_: OutOfMemoryError) {
            outcome = "allocation-failed"
            memo.complete(claim, PosterSeedMemoValue.NoResult(outcome))
        } catch (_: Exception) {
            outcome = "bitmap-read-failed"
            memo.complete(claim, PosterSeedMemoValue.NoResult(outcome))
        } finally {
            // Cancelling a native copy cannot preempt it; its temporary is retired only after return.
            memo.abandon(claim)
            try {
                counters.measured(PosterSeedMeasurement(sampleId, source.requestId, read.width, read.height,
                    read.config, read.colorSpace, read.hardware, allocation, sampleBufferBytes, copyNanos, samplingNanos, count, outcome))
            } finally { try { read.close() } catch (_: Exception) { /* Retire this read without wedging later work. */ } }
        }
    }

    companion object {
        const val MAX_QUEUED = 8
        const val MAX_SOURCE_PIXELS = 262_144L
        const val MAX_COPY_BYTES = 1_048_576L
    }
}
