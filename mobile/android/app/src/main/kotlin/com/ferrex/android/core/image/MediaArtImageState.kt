package com.ferrex.android.core.image

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import coil.ImageLoader
import coil.compose.AsyncImagePainter
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

internal data class MediaArtImageBinding(
    val requestKey: ImageRequestKey?,
    val manifest: ImageResolution?,
    val url: String?,
    val sourceQuality: String?,
    val category: BrowseImageCategory,
) {
    val identity = listOf(requestKey, url, (manifest as? ImageResolution.Ready)?.token, sourceQuality, category)
}

/** Opt-in per-displayed-occurrence owner. It exposes no bitmap, cache or load operation. */
class MediaArtImageState internal constructor(
    private val scope: ServerCacheScope,
    private val imageLoader: ImageLoader?,
    private val enabled: Boolean,
    private val coroutineScope: CoroutineScope,
    private val reflectionEnabled: Boolean = false,
) {
    private var observed by mutableStateOf(MediaArtImageSnapshot())
    private var closed = false
    private val display = MediaArtRequestFence()
    private var requestId = 0L
    private var memo: PosterSeedMemo? = null
    private var permit: PosterSeedPermit? = null
    private var observer: Job? = null
    private var source: PosterSeedSource? = null
    private var reflectedEntry: DerivedArtEntry<PreparedReflectedArt>? = null
    private var reflected by mutableStateOf<PreparedReflectedArt?>(null)
    private var activeBinding: MediaArtImageBinding? = null

    /** Expected parent binding is checked before the foreground child can rebind this owner. */
    internal fun reflectedFor(expected: MediaArtImageBinding): PreparedReflectedArt? = reflected.takeIf {
        !closed && activeBinding?.identity == expected.identity && permit?.current() == true && source?.valid() == true &&
            ContentAccessAuthority.isCurrent(scope) && (reflectedEntry?.state?.value as? DerivedArtValue.Ready)?.artwork?.value === it
    }

    val snapshot: MediaArtImageSnapshot
        get() = if (closed || !ContentAccessAuthority.isCurrent(scope) ||
            (memo != null && (permit?.current() != true || source?.valid() != true))) observed.copy(posterSeed = null,
                seedStatus = PosterSeedStatus.NotRequested, seedReason = "scope-or-loader-invalidated") else observed

    /** Only the displayed composition may advance the request; callbacks cannot select a source. */
    internal fun begin(binding: MediaArtImageBinding, loader: ImageLoader, token: Any) {
        if (closed || loader !== imageLoader) return
        if (display.begin(binding.identity, token)) {
            detach()
            activeBinding = binding
            requestId = requestIds.incrementAndGet()
            observed = MediaArtImageSnapshot(binding.requestKey, binding.manifest, sourceUrl = binding.url)
        } else observed = observed.copy(requestKey = binding.requestKey, manifest = binding.manifest, sourceUrl = binding.url)
        if (binding.url != null && observed.decodeStatus == MediaArtDecodeStatus.NoSource) {
            observed = observed.copy(decodeStatus = MediaArtDecodeStatus.Loading)
        }
    }

    internal fun bind(binding: MediaArtImageBinding, decode: AsyncImagePainter.State?, loader: ImageLoader, token: Any) {
        if (closed || loader !== imageLoader || !display.current(binding.identity, token)) return
        val success = decode as? AsyncImagePainter.State.Success
        val status = when {
            binding.url == null -> MediaArtDecodeStatus.NoSource
            success != null && success.result.request.data == binding.url -> MediaArtDecodeStatus.Decoded
            decode is AsyncImagePainter.State.Error && decode.result.request.data == binding.url -> MediaArtDecodeStatus.DecodeError
            else -> MediaArtDecodeStatus.Loading
        }
        observed = observed.copy(decodeStatus = status)
        val needsReflection = reflectionEnabled && binding.category in setOf(BrowseImageCategory.Poster, BrowseImageCategory.Episode)
        if (status != MediaArtDecodeStatus.Decoded || (!needsReflection && (!enabled || binding.category != BrowseImageCategory.Poster))) {
            detach(); observed = observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NotRequested, seedReason = null); return
        }
        if (!ContentAccessAuthority.isCurrent(scope)) { invalidateAuthority(); return }
        val cache = loader.memoryCache as? PosterSeedMemoryCache
        val hit = cache?.hit(checkNotNull(success).result, requestId)
        if (cache == null || hit == null) {
            detach(); observed = observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NoResult,
                seedReason = "no-current-immutable-cache-bitmap"); return
        }
        if (memo === hit.first && permit?.current() == true) return
        detach()
        val activeMemo = hit.first
        val activePermit = cache.permit(scope)
        val activeRequest = requestId
        memo = activeMemo; permit = activePermit; source = hit.second
        if (needsReflection) {
            val entry = cache.reflectedEntry(activeMemo)
            if (entry == null) { detach(); return }
            reflectedEntry = entry
            entry.attach(activePermit)
            observer = coroutineScope.launch(start = CoroutineStart.UNDISPATCHED) {
                combine(entry.state, cache.open) { value, open -> value to open }.collect { (value, open) ->
                    if (closed || requestId != activeRequest || reflectedEntry !== entry) return@collect
                    if (!open || !activePermit.current() || !hit.second.valid()) {
                        reflected = null
                        observed = observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NotRequested, seedReason = "scope-or-loader-invalidated")
                    } else {
                        reflected = (value as? DerivedArtValue.Ready)?.artwork?.value
                        observed = observed.copy(posterSeed = reflected?.seed, seedStatus = when (value) {
                            is DerivedArtValue.Ready -> PosterSeedStatus.Ready
                            is DerivedArtValue.Pending -> PosterSeedStatus.Pending
                            is DerivedArtValue.NoResult -> PosterSeedStatus.NoResult
                            DerivedArtValue.Idle -> PosterSeedStatus.NotRequested
                        }, seedReason = (value as? DerivedArtValue.NoResult)?.reason)
                    }
                }
            }
            cache.submitReflected(entry, hit.second)
            return
        }
        activeMemo.attach(activePermit)
        observer = coroutineScope.launch(start = CoroutineStart.UNDISPATCHED) {
            combine(activeMemo.state, cache.open) { value, open -> value to open }.collect { (value, open) ->
                if (closed || requestId != activeRequest || memo !== activeMemo) return@collect
                if (!open || !activePermit.current() || !hit.second.valid()) {
                    observed = observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NotRequested,
                        seedReason = "scope-or-loader-invalidated")
                    return@collect
                }
                observed = when (value) {
                    PosterSeedMemoValue.Idle -> observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NotRequested, seedReason = null)
                    is PosterSeedMemoValue.Pending -> observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.Pending, seedReason = null)
                    is PosterSeedMemoValue.Ready -> observed.copy(posterSeed = value.seed, seedStatus = PosterSeedStatus.Ready, seedReason = null)
                    is PosterSeedMemoValue.NoResult -> observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NoResult, seedReason = value.reason)
                }
            }
        }
        cache.submit(activeMemo, hit.second)
    }

    internal fun end(token: Any) {
        if (display.end(token)) {
            detach(); requestId = requestIds.incrementAndGet()
            observed = MediaArtImageSnapshot()
            activeBinding = null
        }
    }

    internal fun invalidateAuthority() {
        detach()
        observed = observed.copy(posterSeed = null, seedStatus = PosterSeedStatus.NotRequested,
            seedReason = "scope-or-loader-invalidated")
    }

    internal fun close() { closed = true; invalidateAuthority() }
    private fun detach() {
        observer?.cancel(); observer = null
        permit?.let { reflectedEntry?.release(it) }
        reflectedEntry = null; reflected = null
        permit?.let { memo?.release(it) }
        permit = null; memo = null; source = null
    }

    private companion object { val requestIds = AtomicLong() }
}
