package com.ferrex.android.core.image

import com.ferrex.android.core.contentaccess.ContentAccessAuthority

import android.content.Context
import coil.ImageLoader
import coil.disk.DiskCache
import coil.memory.MemoryCache
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.flow.StateFlow
import okhttp3.OkHttpClient
import java.util.concurrent.ConcurrentHashMap

/**
 * Scope-aware Coil pipeline for manifest-resolved immutable blob URLs.
 *
 * The OkHttp client is the same auth-enabled client used by protected API calls.
 * Disk cache directories sit under the server/user scope so selected/all cache
 * recovery actions can remove image metadata and blobs without an OS app-data wipe.
 */
class FerrexImagePipeline(
    private val context: Context,
    private val authenticatedHttpClient: OkHttpClient,
    private val imageDiskCache: ImageDiskCache,
    private val loaderInvalidations: ScopedImageLoaderInvalidations = ScopedImageLoaderInvalidations(),
) : ScopedImageLoaderClearer {
    private val loaders = ConcurrentHashMap<String, ImageLoader>()
    private val loaderLifetime = Any()
    val imageLoaderGenerations: StateFlow<Map<String, Long>> = loaderInvalidations.generations

    fun imageLoader(scope: ServerCacheScope): ImageLoader = synchronized(loaderLifetime) {
        check(ContentAccessAuthority.isCurrent(scope)) { "Content access verification required" }
        loaders.getOrPut(scope.directoryName) {
            val seedCache = PosterSeedMemoryCache(MemoryCache.Builder(context.applicationContext)
                .maxSizePercent(0.25).build(), scope, loaderInvalidations.generationFor(scope)) {
                    loaderInvalidations.generationFor(scope)
                }
            ImageLoader.Builder(context.applicationContext)
                .okHttpClient(authenticatedHttpClient)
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
    }

    override fun clearImageLoaderState(scope: ServerCacheScope) = synchronized(loaderLifetime) {
        loaders.remove(scope.directoryName)?.let { loader ->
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
    }
}
