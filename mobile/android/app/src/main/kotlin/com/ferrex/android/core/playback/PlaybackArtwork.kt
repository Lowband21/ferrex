package com.ferrex.android.core.playback

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.drawable.BitmapDrawable
import coil.ImageLoader
import coil.request.ImageRequest
import coil.request.SuccessResult
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.ImageResolver
import com.ferrex.android.core.image.PosterSeedRead
import com.ferrex.android.core.image.ReflectedArtReducer
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import kotlin.math.max

/** Presentation only, captured with the same authorized detail that admitted playback. */
internal data class PlaybackArtworkMedia(val mediaId: String, val images: List<ImageRequestKey>) {
    companion object {
        fun from(detail: DetailLoadResult): PlaybackArtworkMedia? = when (detail) {
            is DetailLoadResult.Movie -> PlaybackArtworkMedia(detail.detail.id,
                listOfNotNull(detail.detail.images.backdrop, detail.detail.images.poster))
            is DetailLoadResult.Episode -> PlaybackArtworkMedia(detail.detail.id,
                listOfNotNull(detail.detail.images.still, detail.parentSeries?.images?.backdrop,
                    detail.detail.images.poster, detail.parentSeries?.images?.poster))
            else -> null
        }?.let { media -> media.copy(images = media.images.map { key ->
            if (key.category == BrowseImageCategory.Backdrop) key.copy(backdropSize = BackdropImageSize.W300) else key
        }.distinct()) }
    }
}

internal class PlaybackArtworkSource(
    val identity: Any,
    val current: () -> Boolean,
    val load: suspend () -> PlaybackArtwork?,
)

internal data class PlaybackArtwork(val bitmap: Bitmap, val encoded: ByteArray)

/** One cancellable load; a late response may never decorate a different title or account. */
internal class PlaybackArtworkController(
    private val scope: CoroutineScope,
    private val changed: () -> Unit,
) {
    private var source: PlaybackArtworkSource? = null
    private var job: Job? = null
    private var artwork: PlaybackArtwork? = null
    val value: PlaybackArtwork? get() = artwork?.takeIf { source?.current?.invoke() == true }

    fun select(next: PlaybackArtworkSource?) {
        if (source?.identity == next?.identity && (source == null || source?.current?.invoke() == true)) return
        job?.cancel()
        source = next
        artwork = null
        if (next == null) return
        job = scope.launch {
            val result = try { if (next.current()) next.load() else null }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { null } // Decorative artwork must never interrupt playback.
            currentCoroutineContext().ensureActive()
            if (source === next && next.current()) {
                artwork = result
                changed()
            }
        }
    }

    fun close() { job?.cancel(); job = null; source = null; artwork = null }
}

/** Use the existing scoped manifest and authenticated Coil loader. No credentials enter metadata. */
internal suspend fun loadPlaybackArtwork(context: Context, cache: ServerCacheScope, media: PlaybackArtworkMedia,
    images: ImageResolver, loader: ImageLoader, current: () -> Boolean): PlaybackArtwork? {
    if (media.images.isEmpty() || !current()) return null
    var resolutions = images.resolveImages(cache, media.images)
    // Pending server artwork gets a bounded chance to finish. Never poll on playback-position ticks.
    repeat(3) { attempt ->
        currentCoroutineContext().ensureActive()
        if (!current()) return null
        for (key in media.images) {
            val ready = resolutions[key] as? ImageResolution.Ready ?: continue
            val result = loader.execute(ImageRequest.Builder(context.applicationContext)
                .data(ready.url).size(512, 288).allowHardware(false).build()) as? SuccessResult ?: continue
            if (!current()) return null
            val bitmap = (result.drawable as? BitmapDrawable)?.bitmap ?: continue
            val prepared = withContext(Dispatchers.Default) { blurredPlaybackArtwork(bitmap) }
            if (!current()) return null
            if (prepared != null) return prepared
        }
        val pending = resolutions.values.filterIsInstance<ImageResolution.Pending>()
        if (attempt == 2 || pending.isEmpty()) return null
        delay(pending.minOf { it.retryAfterMillis }.coerceAtLeast(250L))
        if (!current()) return null
        resolutions = images.retryPendingOrFailed(cache, media.images)
    }
    return null
}

/** Reuse Ferrex's bounded, premultiplied artwork blur; Android supplies its own contrast scrim. */
internal fun blurredPlaybackArtwork(original: Bitmap): PlaybackArtwork? {
    val small = Bitmap.createBitmap(128, 72, Bitmap.Config.ARGB_8888)
    try {
        val scale = max(128f / original.width, 72f / original.height)
        val width = original.width * scale
        val height = original.height * scale
        Canvas(small).drawBitmap(original, null, RectF((128 - width) / 2, (72 - height) / 2,
            (128 + width) / 2, (72 + height) / 2), Paint(Paint.FILTER_BITMAP_FLAG))
        val pixels = ReflectedArtReducer.prepare(object : PosterSeedRead {
            override val width = small.width
            override val height = small.height
            override val hardware = false
            override val config = "ARGB_8888"
            override val colorSpace = "sRGB"
            override fun unchanged() = true
            override fun prepare() = 0L
            override fun pixel(x: Int, y: Int) = small.getPixel(x, y)
            override fun close() {}
        }, { true }) ?: return null
        small.setPixels(pixels.pixels, 0, pixels.width, 0, 0, pixels.width, pixels.height)
        val bitmap = Bitmap.createScaledBitmap(small, 512, 288, true)
        val encoded = ByteArrayOutputStream().use { output ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, output)
            output.toByteArray()
        }
        return PlaybackArtwork(bitmap, encoded)
    } finally { small.recycle() }
}
