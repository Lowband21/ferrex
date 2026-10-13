package com.ferrex.android.core.image

import kotlin.math.max

internal data class ReflectedArtPixels(val width: Int, val height: Int, val pixels: IntArray, val seed: PosterSeed)

/** Fixed maximum payload, premultiplied blur, no frame-loop work or platform blur dependency. */
internal object ReflectedArtReducer {
    const val VERSION = "search-reflection-1-128-box6x3"
    const val MAX_EDGE = 128
    private const val RADIUS = 6
    fun prepare(read: PosterSeedRead, current: () -> Boolean): ReflectedArtPixels? {
        val longest = max(max(read.width, read.height), MAX_EDGE)
        val width = (read.width.toLong() * MAX_EDGE / longest).toInt().coerceIn(1, MAX_EDGE)
        val height = (read.height.toLong() * MAX_EDGE / longest).toInt().coerceIn(1, MAX_EDGE)
        val original = IntArray(width * height)
        for (y in 0 until height) {
            if (!current()) return null
            for (x in 0 until width) original[y * width + x] = read.pixel(
                (((2L * x + 1) * read.width) / (2L * width)).toInt().coerceAtMost(read.width - 1),
                (((2L * y + 1) * read.height) / (2L * height)).toInt().coerceAtMost(read.height - 1))
        }
        val samples = IntArray(64) { i -> original[PosterSeedReducer.coordinate(i / 8, height) * width + PosterSeedReducer.coordinate(i % 8, width)] }
        val seed = PosterSeedReducer.reduce(samples) ?: return null
        val channels = Array(4) { IntArray(original.size) }
        for (i in original.indices) {
            val a = original[i] ushr 24
            channels[0][i] = a
            for (c in 1..3) channels[c][i] = ((original[i] ushr ((3 - c) * 8)) and 255) * a / 255
        }
        for (c in channels.indices) repeat(3) {
            if (!current()) return null
            channels[c] = pass(pass(channels[c], width, height, true), width, height, false)
        }
        val blurred = IntArray(original.size) { i ->
            val a = channels[0][i]
            if (a == 0) 0 else (a shl 24) or ((channels[1][i] * 255 / a).coerceAtMost(255) shl 16) or
                ((channels[2][i] * 255 / a).coerceAtMost(255) shl 8) or (channels[3][i] * 255 / a).coerceAtMost(255)
        }
        return ReflectedArtPixels(width, height, blurred, seed)
    }
    private fun pass(input: IntArray, width: Int, height: Int, horizontal: Boolean): IntArray {
        val length = if (horizontal) width else height
        val lines = if (horizontal) height else width
        val output = IntArray(input.size)
        fun index(line: Int, at: Int) = if (horizontal) line * width + at else at * width + line
        for (line in 0 until lines) {
            var sum = 0
            for (i in -RADIUS..RADIUS) sum += input[index(line, i.coerceIn(0, length - 1))]
            for (i in 0 until length) {
                output[index(line, i)] = (sum + RADIUS) / (2 * RADIUS + 1)
                sum -= input[index(line, (i - RADIUS).coerceIn(0, length - 1))]
                sum += input[index(line, (i + RADIUS + 1).coerceIn(0, length - 1))]
            }
        }
        return output
    }
}
