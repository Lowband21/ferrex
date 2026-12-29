package com.ferrex.android.core.image

import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.toJavaUuidOrNull
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Pure Kotlin state exposed to phone and TV surfaces that render manifest-resolved artwork.
 *
 * The controller owns the retry loop for visible artwork so composables only need to publish
 * the current visible key window and collect this snapshot. Delays happen in this coroutine
 * layer, never inside OkHttp calls or interceptors.
 */
data class ImageResolutionControllerState(
    val scope: ServerCacheScope? = null,
    val visibleKeys: Set<ImageRequestKey> = emptySet(),
    val resolutions: Map<ImageRequestKey, ImageResolution> = emptyMap(),
    val resolving: Boolean = false,
    val scheduledRetryAtMillis: Long? = null,
) {
    fun resolutionFor(key: ImageRequestKey): ImageResolution? =
        resolutions[key] ?: resolutions.entries.firstOrNull { it.key.cacheKey == key.cacheKey }?.value
}

internal fun imageClockMillis(): Long = System.nanoTime() / 1_000_000L

data class ImageResolutionRetryPolicy(
    val failedOrMissingRetryDelayMillis: Long = DEFAULT_FAILED_OR_MISSING_RETRY_DELAY_MILLIS,
    val minimumPendingRetryDelayMillis: Long = DEFAULT_MINIMUM_PENDING_RETRY_DELAY_MILLIS,
) {
    init {
        require(failedOrMissingRetryDelayMillis >= 0L) { "failedOrMissingRetryDelayMillis must be non-negative" }
        require(minimumPendingRetryDelayMillis >= 0L) { "minimumPendingRetryDelayMillis must be non-negative" }
    }

    internal fun retryDelayFor(key: ImageRequestKey, resolution: ImageResolution?, nowMillis: Long): Long? {
        if (key.iid.toJavaUuidOrNull() == null) return null
        return when (resolution) {
            is ImageResolution.Pending -> maxOf(
                minimumPendingRetryDelayMillis,
                (resolution.retryAtMillis - nowMillis).coerceAtLeast(0L),
            )
            is ImageResolution.Failed -> if (resolution.retryable) failedOrMissingRetryDelayMillis else null
            is ImageResolution.Placeholder -> null
            is ImageResolution.Ready -> null
            null -> failedOrMissingRetryDelayMillis
        }
    }

    companion object {
        const val DEFAULT_FAILED_OR_MISSING_RETRY_DELAY_MILLIS: Long = 5_000L
        const val DEFAULT_MINIMUM_PENDING_RETRY_DELAY_MILLIS: Long = 250L
    }
}

class ImageResolutionController(
    private val resolver: ImageResolver,
    private val coroutineScope: CoroutineScope,
    private val retryPolicy: ImageResolutionRetryPolicy = ImageResolutionRetryPolicy(),
    private val clockMillis: () -> Long = ::imageClockMillis,
    private val maximumReadyEntries: Int = Int.MAX_VALUE,
) {
    init { require(maximumReadyEntries > 0) }
    private val _state = MutableStateFlow(ImageResolutionControllerState())
    val state: StateFlow<ImageResolutionControllerState> = _state.asStateFlow()

    // Each visible window owns a single sequential resolver. Only a key that was
    // actually attempted gets a new deadline when its result arrives.
    private class Window(val scope: ServerCacheScope, val keys: List<ImageRequestKey>) {
        val wake = Channel<Unit>(Channel.CONFLATED)
        val resolved = mutableSetOf<ImageRequestKey>()
        val deadlines = mutableMapOf<ImageRequestKey, Long>()
        val failures = mutableMapOf<ImageRequestKey, Int>()
        val revalidate = mutableSetOf<ImageRequestKey>()
        val rejected = mutableMapOf<ImageRequestKey, String>()

        // Apply the server's limit equally to timers, a broken cached token and explicit wakes.
        fun schedule(key: ImageRequestKey, value: ImageResolution?, at: Long) {
            deadlines[key] = maxOf(at, value?.retryNotBeforeMillis ?: at)
        }

        // Adding a neighbour to the viewport cannot restart the retry budget
        // of an image still on screen or shorten its server-provided delay.
        fun retain(previous: Window) {
            for (key in keys) {
                if (key !in previous.resolved) continue
                resolved.add(key)
                previous.deadlines[key]?.let { deadlines[key] = it }
                previous.failures[key]?.let { failures[key] = it }
                if (key in previous.revalidate) revalidate.add(key)
                previous.rejected[key]?.let { rejected[key] = it }
            }
        }
    }

    private val readyCache = linkedMapOf<String, ImageResolution.Ready>()
    private var active: Window? = null
    private var job: Job? = null

    fun setVisibleImages(scope: ServerCacheScope, visibleKeys: Collection<ImageRequestKey>) {
        val keys = visibleKeys.distinctBy { it.cacheKey }
        if (active?.scope == scope && active?.keys == keys) return
        job?.cancel()
        val sameScope = active?.scope == scope
        if (!sameScope) readyCache.clear()
        val window = Window(scope, keys)
        if (sameScope) active?.let(window::retain)
        active = window
        val retained = if (sameScope) _state.value.resolutions else emptyMap()
        _state.value = ImageResolutionControllerState(
            scope = scope,
            visibleKeys = keys.toCollection(LinkedHashSet()),
            resolutions = mergeVisibleResolutions(keys, retained, emptyMap()),
            resolving = keys.size > window.resolved.size,
            scheduledRetryAtMillis = window.deadlines.values.minOrNull(),
        )
        if (keys.isNotEmpty()) job = coroutineScope.launch { resolveWindow(window) }
    }

    /** An explicit access restoration can also retry an earlier authentication miss. */
    fun retryVisibleNow(restored: Boolean = true) {
        val window = active ?: return
        val now = clockMillis()
        for (key in window.keys) {
            val value = _state.value.resolutionFor(key)
            val retry = when (value) {
                is ImageResolution.Failed -> value.retryable || restored && value.requiresAuthentication
                is ImageResolution.Ready -> key in window.revalidate
                null -> key in window.failures
                else -> false
            }
            if (retry) {
                window.failures.remove(key)
                window.schedule(key, value, now)
            }
        }
        window.wake.trySend(Unit)
    }

    internal fun current(ready: ImageResolution.Ready): Boolean {
        val visible = _state.value.resolutions[ready.key] as? ImageResolution.Ready ?: return false
        return visible.token == ready.token && visible.url == ready.url
    }

    /** A missing or undecodable blob can have an obsolete Ready record on disk.
     * Bypass that record once per visible key. Coalesce concurrent card misses. */
    internal fun checkToken(ready: ImageResolution.Ready) {
        val window = active ?: return
        if (!current(ready) || ready.key in window.rejected) return
        window.rejected[ready.key] = ready.token
        window.revalidate.add(ready.key)
        window.schedule(ready.key, _state.value.resolutionFor(ready.key), clockMillis() + 50)
        window.wake.trySend(Unit)
    }

    fun clearCachedReady(scope: ServerCacheScope? = null) {
        val current = _state.value
        if (scope == null || current.scope?.directoryName == scope.directoryName) {
            readyCache.clear()
            active?.resolved?.clear()
            _state.value = current.copy(resolutions = current.resolutions.filterValues { it !is ImageResolution.Ready })
        }
    }

    fun close() {
        active = null
        job?.cancel()
        job = null
        readyCache.clear()
        _state.value = ImageResolutionControllerState()
    }

    private suspend fun resolveWindow(window: Window) {
        val initial = window.keys.filterNot { it in window.resolved }
        if (initial.isNotEmpty()) resolve(window, initial, fresh = true)
        while (active === window) {
            val next = window.deadlines.values.minOrNull()
            _state.value = _state.value.copy(resolving = false, scheduledRetryAtMillis = next)
            if (next == null) {
                window.wake.receive()
                continue
            }
            val wait = next - clockMillis()
            if (wait > 0) {
                withTimeoutOrNull(wait) { window.wake.receive() }
                continue
            }
            val now = clockMillis()
            val due = window.keys.filter { (window.deadlines[it] ?: Long.MAX_VALUE) <= now }
            val (fresh, retry) = due.partition { it in window.revalidate }
            if (fresh.isNotEmpty()) resolve(window, fresh, fresh = true)
            if (retry.isNotEmpty() && active === window) resolve(window, retry, fresh = false)
        }
    }

    private suspend fun resolve(window: Window, keys: List<ImageRequestKey>, fresh: Boolean) {
        _state.value = _state.value.copy(resolving = true, scheduledRetryAtMillis = null)
        val result = try {
            if (fresh) resolver.resolveImages(window.scope, keys)
            else resolver.retryPendingOrFailed(window.scope, keys)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            keys.associateWith { ImageResolution.Failed(it, "Image lookup failed", retryable = true) }
        }
        if (active !== window) return
        val merged = mergeVisibleResolutions(window.keys, _state.value.resolutions, result).toMutableMap()
        val now = clockMillis()
        for (key in keys) {
            window.resolved.add(key)
            val value = merged[key]
            window.deadlines.remove(key)
            if (value is ImageResolution.Ready && window.rejected[key] == value.token && !value.stale) {
                merged[key] = ImageResolution.Placeholder(key, "Image unavailable")
                readyCache.remove(key.cacheKey)
                window.revalidate.remove(key)
                continue
            }
            if (value is ImageResolution.Ready) {
                // retryPendingOrFailed trusts Ready records on disk. Recheck a transient
                // cache hit through the manifest without rejecting its usable blob.
                if (value.stale && value.retryManifest) window.revalidate.add(key)
                else window.revalidate.remove(key)
            }
            if (value is ImageResolution.Ready && key !in window.revalidate) {
                readyCache.remove(key.cacheKey)
                readyCache[key.cacheKey] = value
            } else {
                readyCache.remove(key.cacheKey)
            }
            val retryValue = when {
                value is ImageResolution.Ready && key in window.revalidate -> null
                result[key] == null && value !is ImageResolution.Ready -> null
                else -> value
            }
            val delay = retryPolicy.retryDelayFor(key, retryValue, now)
            if (delay == null) {
                window.failures.remove(key)
                continue
            }
            if (retryValue is ImageResolution.Pending) {
                window.failures.remove(key)
            } else {
                val count = (window.failures[key] ?: 0) + 1
                window.failures[key] = count
                if (count > 3) continue
            }
            window.schedule(key, value, now + delay.coerceAtLeast(1))
        }
        while (readyCache.size > maximumReadyEntries) readyCache.remove(readyCache.keys.first())
        _state.value = _state.value.copy(resolutions = merged, resolving = false)
    }

    private fun mergeVisibleResolutions(
        visibleKeys: Collection<ImageRequestKey>,
        current: Map<ImageRequestKey, ImageResolution>,
        updates: Map<ImageRequestKey, ImageResolution>,
    ): Map<ImageRequestKey, ImageResolution> {
        if (visibleKeys.isEmpty()) return emptyMap()
        val currentByCacheKey = current.values.associateBy { it.key.cacheKey }
        val updatesByCacheKey = updates.values.associateBy { it.key.cacheKey }
        return visibleKeys.mapNotNull { key ->
            val resolution = updates[key]
                ?: updatesByCacheKey[key.cacheKey]
                ?: current[key]
                ?: currentByCacheKey[key.cacheKey]
                ?: readyCache[key.cacheKey]
            resolution?.withRequestKey(key)?.let { key to it }
        }.toMap(LinkedHashMap())
    }

    private fun ImageResolution.withRequestKey(key: ImageRequestKey): ImageResolution = when (this) {
        is ImageResolution.Ready -> copy(key = key)
        is ImageResolution.Pending -> copy(key = key)
        is ImageResolution.Failed -> copy(key = key)
        is ImageResolution.Placeholder -> copy(key = key)
    }
}
