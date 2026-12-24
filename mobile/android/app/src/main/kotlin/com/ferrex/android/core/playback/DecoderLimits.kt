package com.ferrex.android.core.playback

/** The picture that a decoder works on. [codec] is the server's name for it, [rate] is in pictures a second. */
internal data class DecodedPicture(val codec: String, val width: Int, val height: Int, val rate: Double)

/** Pixels a second that everything with a decoder for H.264 does in time: HD at 60 pictures a second. */
private const val HD = 1920 * 1080 * 60.0

/**
 * What turned out to be too much for the decoders of this device, whatever they promise: pixels a second for each codec.
 * It holds for every film until the app ends.
 */
internal class DecoderLimits {
    @Volatile var known: Map<String, Double> = emptyMap()
        private set

    /** [picture] did not come in time. One of half its size may. False where that is known already. */
    @Synchronized fun lower(picture: DecodedPicture): Boolean {
        val half = picture.width * picture.height * picture.rate / 2
        if (known[picture.codec].let { it != null && it <= half }) return false
        known = known + (picture.codec to half)
        // Or the server makes H.264 as large as before, and without HDR. No decoder is faster with that.
        if (picture.codec == "hevc") known = known + ("h264" to minOf(maxOf(half, HD), known["h264"] ?: Double.MAX_VALUE))
        return true
    }

    @Synchronized fun forget() { known = emptyMap() }
}
