package com.ferrex.android.core.image

/** Bounded read-only instrumentation; no image URLs, tokens, pixels or account identifiers. */
data class PosterSeedMeasurement(
    val sampleId: Long,
    val requestId: Long,
    val width: Int,
    val height: Int,
    val config: String,
    val colorSpace: String,
    val hardware: Boolean,
    val copyAllocationBytes: Long,
    val sampleBufferPayloadBytes: Int,
    val copyNanos: Long,
    val samplingNanos: Long,
    val samples: Int,
    val outcome: String,
)

data class PosterSeedDiagnostics(
    val requestStarts: Long,
    val fetchStarts: Long,
    val decodeStarts: Long,
    val loadSuccesses: Long,
    val memoryHits: Long,
    val loadErrors: Long,
    val samplingStarts: Long,
    val hardwareCopyStarts: Long,
    val queueMaximum: Int,
    val queueRejected: Long,
    val activeSamples: Int,
    val activeMaximum: Int,
    val recentSamples: List<PosterSeedMeasurement>,
)

internal class PosterSeedCounters {
    private val lock = Any()
    private var requests = 0L
    private var fetches = 0L
    private var decodes = 0L
    private var successes = 0L
    private var hits = 0L
    private var errors = 0L
    private var starts = 0L
    private var copies = 0L
    private var queueMax = 0
    private var rejected = 0L
    private var active = 0
    private var activeMax = 0
    private val recent = ArrayDeque<PosterSeedMeasurement>()
    fun request() = synchronized(lock) { requests++ }
    fun fetch() = synchronized(lock) { fetches++ }
    fun decode() = synchronized(lock) { decodes++ }
    fun success(memory: Boolean) = synchronized(lock) { successes++; if (memory) hits++ }
    fun error() = synchronized(lock) { errors++ }
    fun start(): Long = synchronized(lock) { active++; activeMax = maxOf(activeMax, active); ++starts }
    fun copy() = synchronized(lock) { copies++ }
    fun queued(size: Int) = synchronized(lock) { queueMax = maxOf(queueMax, size) }
    fun rejected() = synchronized(lock) { rejected++ }
    fun measured(value: PosterSeedMeasurement) = synchronized(lock) {
        active--
        if (recent.size == 16) recent.removeFirst()
        recent.addLast(value)
    }
    fun snapshot(): PosterSeedDiagnostics = synchronized(lock) {
        PosterSeedDiagnostics(requests, fetches, decodes, successes, hits, errors, starts, copies, queueMax,
            rejected, active, activeMax, recent.toList())
    }
}
