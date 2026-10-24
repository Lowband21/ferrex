package com.ferrex.android.core.image

import okhttp3.Interceptor
import okhttp3.Response
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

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
    /**
     * Coil fetcher concurrency for this loader: requests currently between fetchStart
     * and fetchEnd/success/error/cancel. Includes Coil disk-cache reads and network
     * calls still waiting in the OkHttp dispatcher queue, so it is NOT capped by the
     * dispatcher limit; on a cold page it tracks roughly the visible poster count.
     */
    val activeCoilFetches: Int = 0,
    /** Peak of [activeCoilFetches]. */
    val maxConcurrentCoilFetches: Int = 0,
    /** Successful loads by Coil DataSource; MEMORY_CACHE successes are [memoryHits]. */
    val diskSuccesses: Long = 0,
    val networkSuccesses: Long = 0,
    /**
     * Blob HTTP calls the image client's dispatcher has promoted and that have not yet
     * returned response headers ([ImageBlobCallGauge]). Pipeline-wide (one blob client
     * serves every scope) and bounded by the dispatcher's maxRequestsPerHost, which
     * blob calls share with API calls on the same dispatcher, so this shows how much of
     * the per-host budget blobs hold. Body reads continue after the slot is released
     * and are not counted.
     */
    val blobCallsInFlight: Int = 0,
    /** Peak of [blobCallsInFlight] since the pipeline was created. */
    val maxBlobCallsInFlight: Int = 0,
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
    private var activeFetches = 0
    private var fetchMax = 0
    private var diskSuccesses = 0L
    private var networkSuccesses = 0L
    private val recent = ArrayDeque<PosterSeedMeasurement>()
    fun request() = synchronized(lock) { requests++ }
    fun fetchStart() = synchronized(lock) {
        fetches++
        activeFetches++
        fetchMax = maxOf(fetchMax, activeFetches)
    }
    fun fetchFinished() = synchronized(lock) { activeFetches = maxOf(0, activeFetches - 1) }
    fun decode() = synchronized(lock) { decodes++ }
    fun success(source: PosterSeedLoadSource) = synchronized(lock) {
        successes++
        when (source) {
            PosterSeedLoadSource.MemoryCache -> hits++
            PosterSeedLoadSource.Disk -> diskSuccesses++
            PosterSeedLoadSource.Network -> networkSuccesses++
            PosterSeedLoadSource.Other -> Unit
        }
    }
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
            rejected, active, activeMax, recent.toList(), activeFetches, fetchMax, diskSuccesses, networkSuccesses)
    }
}

/** Counts-only mirror of Coil's DataSource, keeping PosterSeedCounters independent of Coil. */
internal enum class PosterSeedLoadSource { MemoryCache, Disk, Network, Other }

/**
 * One per Coil request (eventListenerFactory). Coil skips fetchEnd when the fetcher
 * throws, so an open fetch is also released on success/error/cancel; each fetch is
 * released at most once, and a new fetchStart closes a still-open previous fetch.
 */
internal class PosterSeedFetchTracker(private val counters: PosterSeedCounters) {
    private val fetching = AtomicBoolean(false)
    fun start() {
        release()
        fetching.set(true)
        counters.fetchStart()
    }
    fun release() {
        if (fetching.compareAndSet(true, false)) counters.fetchFinished()
    }
}

/**
 * Counts-only in-flight gauge for blob HTTP calls; installed as the image client's
 * outermost application interceptor. Application interceptors run only after the
 * Dispatcher promotes a call, and proceed() returns at response headers (when Coil's
 * await() callback releases the dispatcher slot), so for enqueued calls to the one
 * server host [current] never exceeds maxRequestsPerHost. (A synchronous execute(),
 * which Coil uses only on the main thread, bypasses the dispatcher and is counted
 * too.) No URLs, tokens or keys are recorded.
 */
internal class ImageBlobCallGauge : Interceptor {
    private val inFlight = AtomicInteger()
    private val peak = AtomicInteger()
    val current: Int get() = inFlight.get()
    val maximum: Int get() = peak.get()

    override fun intercept(chain: Interceptor.Chain): Response {
        peak.accumulateAndGet(inFlight.incrementAndGet()) { a, b -> maxOf(a, b) }
        try {
            return chain.proceed(chain.request())
        } finally {
            inFlight.decrementAndGet()
        }
    }
}
