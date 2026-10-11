package com.ferrex.android.core.appearance.background

import java.nio.ByteBuffer
import java.security.MessageDigest

/** Exact crate-owned table bytes. Loading and IO belong to the caller. */
class BackgroundTables private constructor(
    private val exp: ByteArray,
    private val taperX: ByteArray,
    private val taperY: ByteArray,
    private val trig: ByteArray,
) {
    val retainedBytes: Int get() = exp.size + taperX.size + taperY.size + trig.size

    internal fun exponential(z: Long): Long {
        if (z < 0) backgroundFail(BackgroundError.ArithmeticRange, "Negative exponential argument")
        if (z >= 16 * BackgroundFixed.Q) return 0
        val index = (z / 256).toInt()
        val start = unsigned(exp, index)
        return BackgroundFixed.add(start, BackgroundFixed.md(BackgroundFixed.sub(unsigned(exp, index + 1), start), z % 256, 256))
    }

    internal fun taper(x: Int, y: Int): Long = BackgroundFixed.qm(unsigned(taperX, x), unsigned(taperY, y))
    internal fun sine(hue: Int): Long = signed(trig, hue).toLong()
    internal fun cosine(hue: Int): Long = signed(trig, (hue + 16384) % 65536).toLong()

    companion object {
        const val RETAINED_BYTES = 288772
        val FILES: Map<String, Pair<Int, String>> = mapOf(
            "exp-q16.u32le" to (16388 to "b3f7868bda0577936fed7de96ab4172e3f9a958d54493707a713eced09f123f0"),
            "taper-x-q16.u32le" to (6144 to "8926221e289d2c822d244a470793877266e70a5a8e558065b3ccbbe3918ef8a4"),
            "taper-y-q16.u32le" to (4096 to "cae9d3eae3f9430776476dd1dae1a9b491e649cb0105d80092374bf7b4ad31f7"),
            "trig-q30.i32le" to (262144 to "6e699ea4ff420efc9136bea3ef416606b851675d0873e94028e6fe5902ad28c8"),
        )

        fun fromBytes(exp: ByteArray, taperX: ByteArray, taperY: ByteArray, trig: ByteArray): BackgroundTables {
            FILES.values.zip(listOf(exp, taperX, taperY, trig)).forEach { (expected, bytes) ->
                if (bytes.size != expected.first) backgroundFail(BackgroundError.SourceMismatch, "Invalid background table length")
            }
            val inputs = listOf(exp.copyOf(), taperX.copyOf(), taperY.copyOf(), trig.copyOf())
            FILES.values.zip(inputs).forEach { (expected, bytes) ->
                if (bytes.size != expected.first || backgroundSha256(bytes) != expected.second) {
                    backgroundFail(BackgroundError.SourceMismatch, "Frozen background table does not match")
                }
            }
            return BackgroundTables(inputs[0], inputs[1], inputs[2], inputs[3])
        }

        private fun signed(bytes: ByteArray, index: Int): Int {
            val offset = index * 4
            return (bytes[offset].toInt() and 255) or ((bytes[offset + 1].toInt() and 255) shl 8) or
                ((bytes[offset + 2].toInt() and 255) shl 16) or ((bytes[offset + 3].toInt() and 255) shl 24)
        }

        private fun unsigned(bytes: ByteArray, index: Int): Long = signed(bytes, index).toLong() and 0xffff_ffffL
    }
}

/** Validated source owns a defensive copy; all jobs share this one immutable owner. */
class CanonicalSource private constructor(internal val bytes: ByteArray) {
    fun rgba(): ByteBuffer = ByteBuffer.wrap(bytes).asReadOnlyBuffer()

    companion object {
        fun fromRgba(bytes: ByteArray): CanonicalSource {
            if (bytes.size != BACKGROUND_RGBA_BYTES) backgroundFail(BackgroundError.SourceMismatch, "Invalid RGBA dimensions")
            val owned = bytes.copyOf()
            validateBackgroundRgba(owned)
            if (backgroundSha256(owned) != BACKGROUND_SOURCE_SHA256) {
                backgroundFail(BackgroundError.SourceMismatch, "Canonical source pixels do not match")
            }
            return CanonicalSource(owned)
        }
    }
}

internal fun validateBackgroundRgba(bytes: ByteArray) {
    if (bytes.size != BACKGROUND_RGBA_BYTES) backgroundFail(BackgroundError.SourceMismatch, "Invalid RGBA dimensions")
    for (i in 3 until bytes.size step 4) {
        if (bytes[i] != (-1).toByte()) backgroundFail(BackgroundError.SourceMismatch, "Background must be opaque")
    }
}

internal fun backgroundSha256(bytes: ByteArray): String = backgroundHex(MessageDigest.getInstance("SHA-256").digest(bytes))
internal fun backgroundHex(bytes: ByteArray): String = buildString(bytes.size * 2) {
    val digits = "0123456789abcdef"
    for (byte in bytes) { val value = byte.toInt() and 255; append(digits[value ushr 4]); append(digits[value and 15]) }
}
