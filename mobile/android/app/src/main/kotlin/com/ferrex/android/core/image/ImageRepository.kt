package com.ferrex.android.core.image

import com.ferrex.android.core.contentaccess.ContentAccessAuthority

import com.ferrex.android.core.library.LibrarySyncFailure
import com.ferrex.android.core.library.CacheClearReadback
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.library.RetryClassification
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.toJavaUuidOrNull
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

interface ImageCacheClearer {
    fun clearSelectedImages(scope: ServerCacheScope, keys: Collection<ImageRequestKey>): CacheClearReadback
    fun clearAllImages(scope: ServerCacheScope): CacheClearReadback
}

interface ImageResolver {
    suspend fun resolveImages(
        scope: ServerCacheScope,
        requestedKeys: Collection<ImageRequestKey>,
    ): Map<ImageRequestKey, ImageResolution>

    suspend fun retryPendingOrFailed(
        scope: ServerCacheScope,
        visibleKeys: Collection<ImageRequestKey>,
    ): Map<ImageRequestKey, ImageResolution>
}

class ImageRepository(
    private val transport: ImageManifestTransport,
    private val cache: ImageDiskCache,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMillis: () -> Long = ::imageClockMillis,
) : ImageCacheClearer, ImageResolver {
    override suspend fun resolveImages(
        scope: ServerCacheScope,
        requestedKeys: Collection<ImageRequestKey>,
    ): Map<ImageRequestKey, ImageResolution> = withContext(ioDispatcher) {
        if (!ContentAccessAuthority.isCurrent(scope)) return@withContext denied(requestedKeys)
        val keys = requestedKeys.distinct()
        val invalid = keys.filter { it.iid.toJavaUuidOrNull() == null }
            .associateWith { key -> ImageResolution.Placeholder(key, "Image iid is not a valid UUID") as ImageResolution }
        val valid = keys.filter { it.iid.toJavaUuidOrNull() != null }
        invalid + refreshManifest(scope, valid, ImageManifestBatchKind.Resolve)
    }

    /**
     * Refresh visible pending/failed/missing images while returning a complete
     * visible-key snapshot. Ready images stay cached and no OkHttp thread sleeps
     * while waiting for server-side cache fills.
     */
    override suspend fun retryPendingOrFailed(
        scope: ServerCacheScope,
        visibleKeys: Collection<ImageRequestKey>,
    ): Map<ImageRequestKey, ImageResolution> = withContext(ioDispatcher) {
        if (!ContentAccessAuthority.isCurrent(scope)) return@withContext denied(visibleKeys)
        val distinct = visibleKeys.distinct()
        // Valid non-Ready records read here let mergeManifest skip rewriting records the
        // server returns unchanged; Missing/Corrupt keys have no entry and always write.
        val previous = HashMap<ImageRequestKey, ImageManifestRecord>()
        val retryKeys = distinct.filter { key ->
            if (key.iid.toJavaUuidOrNull() == null) return@filter false
            when (val cached = cache.readManifestEntry(scope, key)) {
                is ManifestCacheRead.Valid -> {
                    val retry = cached.record.status !is ManifestImageStatus.Ready
                    if (retry) previous[key] = cached.record
                    retry
                }
                is ManifestCacheRead.Corrupt -> true
                ManifestCacheRead.Missing -> true
            }
        }
        val refreshed = if (retryKeys.isEmpty()) emptyMap() else refreshManifest(scope, retryKeys, ImageManifestBatchKind.Retry, previous)
        distinct.associateWith { key ->
            if (key.iid.toJavaUuidOrNull() == null) {
                ImageResolution.Placeholder(key, "Image iid is not a valid UUID")
            } else {
                refreshed[key] ?: cachedOrPlaceholder(scope, key)
            }
        }
    }

    override fun clearSelectedImages(scope: ServerCacheScope, keys: Collection<ImageRequestKey>): CacheClearReadback =
        cache.clearManifestEntries(scope, keys)

    override fun clearAllImages(scope: ServerCacheScope): CacheClearReadback = cache.clearAll(scope)

    private suspend fun refreshManifest(
        scope: ServerCacheScope,
        keys: Collection<ImageRequestKey>,
        batchKind: ImageManifestBatchKind,
        previous: Map<ImageRequestKey, ImageManifestRecord>? = null,
    ): Map<ImageRequestKey, ImageResolution> {
        val distinct = keys.distinct()
        if (distinct.isEmpty()) return emptyMap()
        // Keep the two wire formats sequential. A transient backdrop failure must not
        // discard fresh poster tokens, but an access refusal still applies to the batch.
        val (ordinary, sized) = distinct.partition { it.backdropSize == null }
        val first = transport.fetchManifest(ordinary.ifEmpty { sized })
        if (!ContentAccessAuthority.isCurrent(scope)) return denied(distinct)
        val manifest = if (first is LibrarySyncResult.Success && ordinary.isNotEmpty() && sized.isNotEmpty()) {
            val second = transport.fetchManifest(sized)
            if (!ContentAccessAuthority.isCurrent(scope)) return denied(distinct)
            when (second) {
                is LibrarySyncResult.Success -> LibrarySyncResult.Success(first.value + second.value)
                is LibrarySyncResult.Failure -> {
                    if (second.error.classification == RetryClassification.Retryable) {
                        cache.recordManifestBatchSuccess(scope, batchKind, ordinary.size, first.value)
                        val resolved = mergeManifest(scope, ordinary, first.value, previous)
                        cache.recordManifestBatchFailure(scope, batchKind, sized.size, second.error)
                        return resolved + staleOrFailure(scope, sized, second.error)
                    }
                    second
                }
            }
        } else first
        return when (manifest) {
            is LibrarySyncResult.Success -> {
                cache.recordManifestBatchSuccess(scope, batchKind, distinct.size, manifest.value)
                mergeManifest(scope, distinct, manifest.value, previous)
            }
            is LibrarySyncResult.Failure -> {
                cache.recordManifestBatchFailure(scope, batchKind, distinct.size, manifest.error)
                staleOrFailure(scope, distinct, manifest.error)
            }
        }
    }

    /**
     * Persists returned records synchronously before resolving them (cache-clear
     * readback, quarantine and access clears depend on on-disk state). An identical
     * record already on disk is not rewritten. No in-memory memo is consulted:
     * - [previous] == null (resolve path): each entry is compared with a fresh,
     *   non-quarantining disk read.
     * - [previous] != null (retry path): it holds the Valid records this retry read
     *   before its network call. A key absent from it (Missing or Corrupt) always
     *   writes. If a concurrent resolve rewrites a key between that read and this
     *   merge and the server returns the record read earlier, the write is skipped
     *   and the concurrent writer's (equally server-sourced) record stays on disk.
     */
    private fun mergeManifest(
        scope: ServerCacheScope,
        requestedKeys: Collection<ImageRequestKey>,
        records: List<ImageManifestRecord>,
        previous: Map<ImageRequestKey, ImageManifestRecord>?,
    ): Map<ImageRequestKey, ImageResolution> {
        val byKey = records.associateBy { it.key }
        cache.clearStaleOffline(scope)
        return requestedKeys.associateWith { key ->
            val record = byKey[key]
                ?: return@associateWith ImageResolution.Failed(
                    key = key,
                    reason = "Image manifest did not include ${key.category.wireName} ${key.iid}",
                    retryable = true,
                )
            val known = previous?.get(key)
            when {
                previous == null -> cache.writeManifestEntryIfChanged(scope, record)
                known == null -> cache.writeManifestEntry(scope, record)
                else -> cache.writeManifestEntryIfChanged(scope, record, knownPrevious = known)
            }
            record.toResolution(scope, stale = false, offlineMessage = null)
        }
    }

    private fun denied(keys: Collection<ImageRequestKey>): Map<ImageRequestKey, ImageResolution> =
        keys.associateWith { ImageResolution.Placeholder(it, "Library access verification required") }

    private fun staleOrFailure(
        scope: ServerCacheScope,
        keys: Collection<ImageRequestKey>,
        failure: LibrarySyncFailure,
    ): Map<ImageRequestKey, ImageResolution> {
        if (!ContentAccessAuthority.isCurrent(scope)) return denied(keys)
        if (failure is LibrarySyncFailure.Http && failure.code in listOf(401, 403, 404)) {
            cache.clearManifestEntries(scope, keys)
            return keys.associateWith { ImageResolution.Failed(it, "Image access is unavailable", retryable = false,
                requiresAuthentication = failure.code == 401) }
        }
        cache.markStaleOffline(scope, failure.message)
        val notBefore = (failure as? LibrarySyncFailure.Http)?.retryAfterMillis
            ?.takeIf { it > 0 }?.let { clockMillis() + it }
        return keys.associateWith { key ->
            when (val cached = cache.readManifestEntry(scope, key)) {
                is ManifestCacheRead.Valid -> when (val old = cached.record.toResolution(scope, stale = true, offlineMessage = failure.message)) {
                    is ImageResolution.Ready -> old.copy(
                        retryNotBeforeMillis = notBefore,
                        retryManifest = failure.classification == RetryClassification.Retryable,
                    )
                    is ImageResolution.Pending -> old.copy(retryAtMillis = maxOf(old.retryAtMillis, notBefore ?: old.retryAtMillis))
                    is ImageResolution.Failed -> old.copy(retryNotBeforeMillis = notBefore)
                    else -> old
                }
                is ManifestCacheRead.Corrupt -> ImageResolution.Failed(
                    key = key,
                    reason = "Corrupt image manifest cache was quarantined: ${cached.message}",
                    retryable = true,
                    stale = true,
                    retryNotBeforeMillis = notBefore,
                )
                ManifestCacheRead.Missing -> ImageResolution.Failed(
                    key = key,
                    reason = "Image manifest unavailable: ${failure.message}",
                    retryable = failure.classification == RetryClassification.Retryable,
                    retryNotBeforeMillis = notBefore,
                )
            }
        }
    }

    private fun cachedOrPlaceholder(scope: ServerCacheScope, key: ImageRequestKey): ImageResolution =
        when (val cached = cache.readManifestEntry(scope, key)) {
            is ManifestCacheRead.Valid -> cached.record.toResolution(scope, stale = false, offlineMessage = null)
            is ManifestCacheRead.Corrupt -> ImageResolution.Failed(
                key = key,
                reason = "Corrupt image manifest cache was quarantined: ${cached.message}",
                retryable = true,
            )
            ManifestCacheRead.Missing -> ImageResolution.Placeholder(key, "No manifest status has been requested for this image yet")
        }

    private fun ImageManifestRecord.toResolution(
        scope: ServerCacheScope,
        stale: Boolean,
        offlineMessage: String?,
    ): ImageResolution = when (val manifestStatus = status) {
        is ManifestImageStatus.Ready -> ImageResolution.Ready(
            key = key,
            url = "${artworkBase(scope.canonicalServerUrl)}${OkHttpImageManifestTransport.Routes.blob(manifestStatus.token)}",
            token = manifestStatus.token,
            stale = stale,
            offlineMessage = offlineMessage,
        )
        is ManifestImageStatus.Pending -> ImageResolution.Pending(
            key = key,
            retryAfterMillis = manifestStatus.retryAfterMillis,
            retryAtMillis = clockMillis() + manifestStatus.retryAfterMillis,
            stale = stale,
            offlineMessage = offlineMessage,
        )
        is ManifestImageStatus.Failed -> ImageResolution.Failed(
            key = key,
            reason = manifestStatus.reason,
            retryable = true,
            stale = stale,
        )
    }
}
