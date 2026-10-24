package com.ferrex.android.core.image

import android.graphics.Bitmap
import android.graphics.drawable.BitmapDrawable
import coil.EventListener
import coil.ImageLoader
import coil.decode.DataSource
import coil.decode.Decoder
import coil.fetch.FetchResult
import coil.fetch.Fetcher
import coil.memory.MemoryCache
import coil.request.ErrorResult
import coil.request.ImageRequest
import coil.request.Options
import coil.request.SuccessResult
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import java.lang.ref.WeakReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** The same Coil cache, with one tiny memo installed at insertion. Completion never rewrites it. */
internal class PosterSeedMemoryCache(
    private val delegate: MemoryCache,
    private val scope: ServerCacheScope,
    val loaderGeneration: Long,
    private val currentLoaderGeneration: () -> Long,
    private val blobCalls: ImageBlobCallGauge? = null,
) : MemoryCache by delegate {
    private val lifetimeLock = Any()
    private val mutableOpen = MutableStateFlow(true)
    val open = mutableOpen.asStateFlow()
    val counters = PosterSeedCounters()
    private val worker = PosterSeedWorker(CoroutineScope(SupervisorJob() + Dispatchers.Default), counters)
    private val reflected = DerivedArtCache(CoroutineScope(SupervisorJob() + Dispatchers.Default)) { read, current ->
        ReflectedArtReducer.prepare(read, current)?.let { prepared ->
            if (!current()) null else {
                val bitmap = Bitmap.createBitmap(prepared.pixels, prepared.width, prepared.height, Bitmap.Config.ARGB_8888)
                DerivedArtwork(PreparedReflectedArt(bitmap, prepared.seed), bitmap.allocationByteCount)
            }
        }
    }

    override fun set(key: MemoryCache.Key, value: MemoryCache.Value) = synchronized(lifetimeLock) {
        if (open.value) delegate[key] = value.copy(extras = posterSeedEntryExtras(value.extras, value.bitmap.generationId))
    }

    fun close() {
        synchronized(lifetimeLock) {
            mutableOpen.value = false
            delegate.clear()
        }
        worker.close()
        reflected.close()
    }

    fun permit(requestScope: ServerCacheScope): PosterSeedPermit =
        // Storage may survive grant renewal; every occurrence still requires its exact current epoch.
        PosterSeedPermit { requestScope.directoryName == scope.directoryName &&
            requestScope.authorizationKey == scope.authorizationKey && currentLoader() &&
            ContentAccessAuthority.isCurrent(requestScope) }

    private fun currentLoader() = open.value && loaderGeneration == currentLoaderGeneration()

    fun hit(result: SuccessResult, sampleRequestId: Long): Pair<PosterSeedMemo, PosterSeedSource>? {
        if (!currentLoader()) return null
        val bitmap = (result.drawable as? BitmapDrawable)?.bitmap ?: return null
        // Mutable drawables have no change notification for a cached seed; keep them neutral.
        if (bitmap.isRecycled || bitmap.isMutable) return null
        val key = result.memoryCacheKey ?: return null
        val entry = delegate[key] ?: return null
        val memo = entry.extras[POSTER_SEED_MEMO_EXTRA] as? PosterSeedMemo ?: return null
        if (entry.bitmap !== bitmap || memo.bitmapGeneration != bitmap.generationId || memo.version != PosterSeedReducer.VERSION) return null
        val weak = WeakReference(bitmap)
        val source = object : PosterSeedSource {
            override val requestId = sampleRequestId
            override fun borrow(): PosterSeedRead? = weak.get()?.takeUnless { it.isRecycled }?.let { AndroidPosterSeedRead(it) }
            override fun current(read: PosterSeedRead): Boolean = read.unchanged() && valid()
            override fun valid(): Boolean {
                val actual = weak.get() ?: return false
                val current = delegate[key] ?: return false
                return currentLoader() && !actual.isRecycled && !actual.isMutable && current.bitmap === actual &&
                    current.extras[POSTER_SEED_MEMO_EXTRA] === memo && actual.generationId == memo.bitmapGeneration
            }
        }
        return memo to source
    }

    fun submit(memo: PosterSeedMemo, source: PosterSeedSource) = worker.submit(memo, source)
    fun reflectedEntry(memo: PosterSeedMemo) = reflected.entry(memo)
    fun submitReflected(entry: DerivedArtEntry<PreparedReflectedArt>, source: PosterSeedSource) = reflected.submit(entry, source)

    fun diagnostics(): PosterSeedDiagnostics = counters.snapshot().let { snapshot ->
        if (blobCalls == null) snapshot
        else snapshot.copy(blobCallsInFlight = blobCalls.current, maxBlobCallsInFlight = blobCalls.maximum)
    }

    /**
     * One listener per request (eventListenerFactory); fetch open/close bookkeeping is
     * in [PosterSeedFetchTracker]. Counts only: no URLs, tokens or keys are recorded.
     */
    fun eventListener(): EventListener = object : EventListener {
        private val fetch = PosterSeedFetchTracker(counters)
        override fun onStart(request: ImageRequest) { counters.request() }
        override fun fetchStart(request: ImageRequest, fetcher: Fetcher, options: Options) { fetch.start() }
        override fun fetchEnd(request: ImageRequest, fetcher: Fetcher, options: Options, result: FetchResult?) {
            fetch.release()
        }
        override fun decodeStart(request: ImageRequest, decoder: Decoder, options: Options) { counters.decode() }
        override fun onSuccess(request: ImageRequest, result: SuccessResult) {
            fetch.release()
            counters.success(when (result.dataSource) {
                DataSource.MEMORY_CACHE -> PosterSeedLoadSource.MemoryCache
                DataSource.DISK -> PosterSeedLoadSource.Disk
                DataSource.NETWORK -> PosterSeedLoadSource.Network
                else -> PosterSeedLoadSource.Other
            })
        }
        override fun onError(request: ImageRequest, result: ErrorResult) { fetch.release(); counters.error() }
        override fun onCancel(request: ImageRequest) { fetch.release() }
    }
}

internal data class PreparedReflectedArt(val bitmap: Bitmap, val seed: PosterSeed)

private class AndroidPosterSeedRead(private val original: Bitmap) : PosterSeedRead {
    private val generation = original.generationId
    override val width = original.width
    override val height = original.height
    override val hardware = original.config == Bitmap.Config.HARDWARE
    override val config = original.config?.name ?: "unknown"
    override val colorSpace = original.colorSpace?.name ?: "unknown"
    private var temporary: Bitmap? = null
    override fun unchanged() = !original.isRecycled && original.generationId == generation
    override fun prepare(): Long {
        if (!hardware) return 0L
        val copied = checkNotNull(original.copy(Bitmap.Config.ARGB_8888, false)) { "hardware readback unavailable" }
        check(copied !== original) { "readback did not produce a temporary" }
        temporary = copied
        return copied.allocationByteCount.toLong()
    }
    override fun pixel(x: Int, y: Int): Int = (temporary ?: original).getPixel(x, y)
    override fun close() { temporary?.let { if (!it.isRecycled) it.recycle() }; temporary = null }
}

/** Measurement only; does not change an image request or enable sampling. */
fun ImageLoader.posterSeedDiagnostics(): PosterSeedDiagnostics? =
    (memoryCache as? PosterSeedMemoryCache)?.diagnostics()
