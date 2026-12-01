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
import coil.size.Scale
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
import kotlin.math.min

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
            if (key.category == BrowseImageCategory.Backdrop) key.copy(backdropSize = BackdropImageSize.W780) else key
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
                .data(ready.url).size(512, 288).scale(Scale.FIT).allowHardware(false).build()) as? SuccessResult ?: continue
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

/** Keep the subject recognizable; Android supplies its own contrast scrim and final card crop. */
internal fun blurredPlaybackArtwork(original: Bitmap): PlaybackArtwork? {
    val bitmap = Bitmap.createBitmap(512, 288, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bitmap)
    val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    // Landscape art fits without extra zoom. Limit portrait fallback to a modest vertical crop
    // so it remains substantial without enlarging a narrow strip until the face leaves the frame.
    val contentHeight = if (original.height > original.width) 360f else 288f
    val scale = min(512f / original.width, contentHeight / original.height)
    val width = original.width * scale
    val height = original.height * scale
    if (width < 512f || height < 288f) {
        val backdrop = playbackArtworkEdgeFill(original)
        if (backdrop != null) {
            canvas.drawBitmap(backdrop, null, RectF(0f, 0f, 512f, 288f), paint)
            backdrop.recycle()
        }
    }
    canvas.drawBitmap(original, null, RectF((512 - width) / 2, (288 - height) / 2,
        (512 + width) / 2, (288 + height) / 2), paint)
    softenPlaybackArtwork(bitmap)
    val encoded = ByteArrayOutputStream().use { output ->
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, output)
        output.toByteArray()
    }
    return PlaybackArtwork(bitmap, encoded)
}

/** Strong blur is only the edge fill, behind the lightly softened subject. */
private fun playbackArtworkEdgeFill(original: Bitmap): Bitmap? {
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
        return small.copy(Bitmap.Config.ARGB_8888, false)
    } finally { small.recycle() }
}

/** Three small box passes at output resolution, about one tenth of the old effective blur. */
private fun softenPlaybackArtwork(bitmap: Bitmap) {
    val width = bitmap.width
    val height = bitmap.height
    val pixels = IntArray(width * height)
    bitmap.getPixels(pixels, 0, width, 0, 0, width, height)
    // Blur premultiplied channels so transparent source edges do not acquire dark fringes.
    val channels = Array(4) { c -> IntArray(pixels.size) { i ->
        val alpha = pixels[i] ushr 24
        if (c == 0) alpha else ((pixels[i] ushr ((3 - c) * 8)) and 255) * alpha / 255
    } }
    val scratch = IntArray(pixels.size)
    fun pass(input: IntArray, output: IntArray, horizontal: Boolean) {
        val length = if (horizontal) width else height
        val lines = if (horizontal) height else width
        fun index(line: Int, at: Int) = if (horizontal) line * width + at else at * width + line
        for (line in 0 until lines) {
            var sum = 0
            for (i in -2..2) sum += input[index(line, i.coerceIn(0, length - 1))]
            for (i in 0 until length) {
                output[index(line, i)] = (sum + 2) / 5
                sum -= input[index(line, (i - 2).coerceIn(0, length - 1))]
                sum += input[index(line, (i + 3).coerceIn(0, length - 1))]
            }
        }
    }
    channels.forEach { channel -> repeat(3) {
        pass(channel, scratch, true)
        pass(scratch, channel, false)
    } }
    for (i in pixels.indices) {
        val alpha = channels[0][i]
        pixels[i] = if (alpha == 0) 0 else (alpha shl 24) or
            ((channels[1][i] * 255 / alpha).coerceAtMost(255) shl 16) or
            ((channels[2][i] * 255 / alpha).coerceAtMost(255) shl 8) or
            (channels[3][i] * 255 / alpha).coerceAtMost(255)
    }
    bitmap.setPixels(pixels, 0, width, 0, 0, width, height)
}
