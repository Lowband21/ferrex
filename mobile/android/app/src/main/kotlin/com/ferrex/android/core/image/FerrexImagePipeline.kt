package com.ferrex.android.core.image

import com.ferrex.android.core.contentaccess.ContentAccessAuthority

import android.content.Context
import coil.ImageLoader
import coil.disk.DiskCache
import coil.memory.MemoryCache
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.StateFlow
import com.ferrex.android.core.api.NoReachabilityEvidence
import com.ferrex.android.core.api.ServerConfig
import okhttp3.Interceptor
import okhttp3.OkHttpClient

/**
 * Scope-aware Coil pipeline for manifest-resolved immutable blob URLs.
 *
 * The OkHttp client is the same auth-enabled client used by protected API calls
 * (same dispatcher, interceptors, authenticator and connection pool), plus a
 * counts-only blob call gauge (see [imageHttpClient]).
 * Disk cache directories sit under the server/user scope so selected/all cache
 * recovery actions can remove image metadata and blobs without an OS app-data wipe.
 */
class FerrexImagePipeline(
    private val context: Context,
    private val authenticatedHttpClient: OkHttpClient,
    private val imageDiskCache: ImageDiskCache,
    private val loaderInvalidations: ScopedImageLoaderInvalidations = ScopedImageLoaderInvalidations(),
) : ScopedImageLoaderClearer {
    private class ScopedLoader(val scope: ServerCacheScope, val loader: ImageLoader)
    private val loaders = mutableMapOf<String, ScopedLoader>()
    private val loaderLifetime = Any()
    private val blobCalls = ImageBlobCallGauge()
    private val blobHttpClient: OkHttpClient by lazy { imageHttpClient(authenticatedHttpClient, blobCalls) }
    val imageLoaderGenerations: StateFlow<Map<String, Long>> = loaderInvalidations.generations

    fun imageLoader(scope: ServerCacheScope): ImageLoader = synchronized(loaderLifetime) {
        check(ContentAccessAuthority.isCurrent(scope)) { "Content access verification required" }
        // A fresh login may share the disk namespace while the old loader
        // still holds a retired bridge and an old access epoch.
        loaders[scope.directoryName]?.let { previous ->
            if (previous.scope == scope) return@synchronized previous.loader
            clearImageLoaderState(previous.scope)
        }
        val loader = run {
            val seedCache = PosterSeedMemoryCache(MemoryCache.Builder(context.applicationContext)
                .maxSizePercent(0.25).build(), scope, loaderInvalidations.generationFor(scope),
                currentLoaderGeneration = { loaderInvalidations.generationFor(scope) }, blobCalls = blobCalls)
            ImageLoader.Builder(context.applicationContext)
                .okHttpClient(if (ServerConfig.isDirect(scope.canonicalServerUrl)) {
                    directArtworkClient(blobHttpClient, scope.canonicalServerUrl,
                        ServerConfig.transportUrl(scope.canonicalServerUrl)) { ContentAccessAuthority.isCurrent(scope) }
                } else blobHttpClient)
                .memoryCache(seedCache)
                .eventListenerFactory { seedCache.eventListener() }
                .diskCache {
                    DiskCache.Builder()
                        .directory(imageDiskCache.coilDiskCacheDir(scope))
                        .maxSizeBytes(MAX_DISK_CACHE_BYTES)
                        .build()
                }
                .crossfade(true)
                .build()
        }
        loaders[scope.directoryName] = ScopedLoader(scope, loader)
        loader
    }

    override fun clearImageLoaderState(scope: ServerCacheScope) = synchronized(loaderLifetime) {
        loaders.remove(scope.directoryName)?.loader?.let { loader ->
            (loader.memoryCache as? PosterSeedMemoryCache)?.close()
            loader.shutdown()
        }
        imageDiskCache.clearCoilDiskCache(scope)
        loaderInvalidations.invalidate(scope)
    }

    fun clear(scope: ServerCacheScope) {
        clearImageLoaderState(scope)
        imageDiskCache.clearAll(scope)
    }

    companion object {
        const val MAX_DISK_CACHE_BYTES: Long = 100L * 1024L * 1024L

        /**
         * `newBuilder()` keeps the API client's dispatcher, interceptors, auth and
         * connection pool, so enqueued blob calls share one per-host request budget
         * with enqueued API calls (e.g. collection card summaries), which wait in that
         * queue before their call timeout starts. A dedicated, wider blob dispatcher
         * was tried and reverted after a series-collection regression on device.
         *
         * [blobCalls] is inserted as the outermost application interceptor so a call is
         * counted from the moment the dispatcher promotes it (including time spent in the
         * auth interceptors) until its response headers return.
         */
        internal fun imageHttpClient(
            authenticatedHttpClient: OkHttpClient,
            blobCalls: ImageBlobCallGauge = ImageBlobCallGauge(),
        ): OkHttpClient =
            authenticatedHttpClient.newBuilder()
                .apply { interceptors().add(0, blobCalls) }
                // Next, ahead of the API chain: a failed image is no reachability evidence (D6).
                .apply { interceptors().add(1, Interceptor { it.proceed(NoReachabilityEvidence.tag(it.request().newBuilder()).build()) }) }
                .build()
    }
}
