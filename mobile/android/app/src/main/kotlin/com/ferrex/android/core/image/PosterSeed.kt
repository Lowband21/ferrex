package com.ferrex.android.core.image

/** Client-local metadata from the actual decoded poster, before crop/clip/overlays. */
data class PosterSeed(val argb: Int, val samplerVersion: String = PosterSeedReducer.VERSION)

enum class MediaArtDecodeStatus { NoSource, Loading, Decoded, DecodeError }

enum class PosterSeedStatus { NotRequested, Pending, Ready, NoResult }

/** Manifest readiness, actual Coil decode and optional seed availability are independent. */
data class MediaArtImageSnapshot(
    val requestKey: ImageRequestKey? = null,
    val manifest: ImageResolution? = null,
    val decodeStatus: MediaArtDecodeStatus = MediaArtDecodeStatus.NoSource,
    val posterSeed: PosterSeed? = null,
    val seedStatus: PosterSeedStatus = PosterSeedStatus.NotRequested,
    val seedReason: String? = null,
    val sourceUrl: String? = null,
) {
    /** Parent paint can precede child rebinding; never borrow its previous request's seed. */
    fun posterSeedFor(key: ImageRequestKey?, resolution: ImageResolution?, displayedUrl: String?): PosterSeed? =
        posterSeed.takeIf { displayedUrl != null && requestKey == key && manifest == resolution && sourceUrl == displayedUrl }
}

/** Fixed work:64 alpha-weighted sRGB samples; no full-image allocation or palette framework. */
internal object PosterSeedReducer {
    const val VERSION = "poster-seed-1-alpha-mean-8x8-srgb"
    const val EDGE = 8
    const val SAMPLE_COUNT = EDGE * EDGE

    fun coordinate(cell: Int, length: Int): Int =
        (((2L * cell + 1L) * length) / (2L * EDGE)).toInt().coerceIn(0, length - 1)

    fun reduce(samples: IntArray): PosterSeed? {
        require(samples.size == SAMPLE_COUNT)
        var alpha = 0L
        var red = 0L
        var green = 0L
        var blue = 0L
        for (pixel in samples) {
            val a = (pixel ushr 24).toLong()
            alpha += a
            red += ((pixel ushr 16) and 255) * a
            green += ((pixel ushr 8) and 255) * a
            blue += (pixel and 255) * a
        }
        if (alpha == 0L) return null
        fun channel(value: Long) = ((value + alpha / 2) / alpha).toInt()
        return PosterSeed((255 shl 24) or (channel(red) shl 16) or (channel(green) shl 8) or channel(blue))
    }
}
